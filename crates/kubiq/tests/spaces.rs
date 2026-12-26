//! The window's half of spaces, from the bus to the screen: what a mode asks for, under which project
//! a space opens, what the switches of the settings stop, and what an agent may bring forward.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use chrono::Utc;
use gpui::{AppContext as _, Entity, TestAppContext, Window, WindowHandle};
use gpui_component::Root;
use kubiq::app::{AppState, BusHub};
use kubiq::state::{RailMode, WindowRegistry};
use kubiq::ui::spaces::library::opens;
use kubiq::ui::spaces::shell::Place;
use kubiq_proto::bus::{self, FromClient, To};
use kubiq_proto::ids::ProjectId;
use kubiq_proto::messages::Message;
use kubiq_proto::projects::{ProjectHealth, ProjectRecord, ProjectSnapshot};
use kubiq_proto::spaces::{
    Event, Listed, Look, Request, SpacesEvent, SpacesRequest, WorkOp, WorkReply,
};
use kubiq_spaces::proto::{Layout, Panel, Region};
use kubiq_spaces::work::{FileInfo, Files, Kind, Taken, TestCase, TestReport, Text};

const PATH: &str = "/tmp/front/spaces/board";

struct Fixture {
    state: Entity<AppState>,
    window: WindowHandle<Root>,
    host: bus::HostEnd,
    /// The project in front, and one that is not.
    front: ProjectId,
    other: ProjectId,
}

impl Fixture {
    fn open(cx: &mut TestAppContext) -> Self {
        let (one, two) = (a_project("front"), a_project("other"));
        let (front, other) = (one.record.id, two.record.id);
        let (hub, host) = bus::hub();
        cx.update(|cx| {
            gpui_component::init(cx);
            kubiq::theme::set_mode(kubiq::app::boot_theme(), cx);
            BusHub::install(hub, cx);
            WindowRegistry::install(cx);
            cx.global_mut::<WindowRegistry>().apply(one);
            cx.global_mut::<WindowRegistry>().apply(two);
        });
        let held: Rc<RefCell<Option<Entity<AppState>>>> = Rc::default();
        let taken = held.clone();
        let window = cx.add_window(move |window, cx| {
            let state = cx.new(|cx| AppState::for_project(Some(front), 'A', window, cx));
            *taken.borrow_mut() = Some(state.clone());
            Root::new(state, window, cx)
        });
        cx.run_until_parked();
        let state = held.borrow_mut().take().expect("the window has its state");
        Self {
            state,
            window,
            host,
            front,
            other,
        }
    }

    fn mode(&self, mode: RailMode, cx: &mut TestAppContext) {
        self.state.update(cx, |app, cx| app.set_rail_mode(mode, cx));
        cx.run_until_parked();
    }

    fn act<R>(
        &self,
        cx: &mut TestAppContext,
        f: impl FnOnce(&mut AppState, &mut Window, &mut gpui::Context<AppState>) -> R,
    ) -> R {
        let state = self.state.clone();
        let done = self.window.update(cx, |_, window, cx| {
            state.update(cx, |app, cx| f(app, window, cx))
        });
        cx.run_until_parked();
        done.expect("the window is there")
    }

    /// What the window said to the engine since the last call, and what it looks at.
    fn said(&self, cx: &mut TestAppContext) -> (Vec<Request>, Vec<Look>) {
        cx.run_until_parked();
        let (mut asked, mut looks) = (Vec::new(), Vec::new());
        while let Ok(event) = self.host.recv_timeout(Duration::from_millis(20)) {
            if let FromClient::Said { message, .. } = event
                && let Message::Spaces(request) = message
            {
                match request {
                    SpacesRequest::Engine { request } => asked.push(*request),
                    SpacesRequest::Look { look } => looks.push(look),
                }
            }
        }
        (asked, looks)
    }

    fn event(&self, event: SpacesEvent, cx: &mut TestAppContext) {
        self.host.send(To::Everyone, Message::SpacesEvent(event));
        cx.run_until_parked();
    }

    fn engine(&self, event: Event, cx: &mut TestAppContext) {
        self.event(
            SpacesEvent::Engine {
                event: Box::new(event),
            },
            cx,
        );
        // The hub waits between two batches for as long as the last one took, which is real time.
        cx.executor().advance_clock(Duration::from_secs(10));
        cx.run_until_parked();
    }

    /// Answer every question about files that the window asked, until it asks no more.
    fn serve(
        &self,
        cx: &mut TestAppContext,
        answer: impl Fn(&WorkOp) -> Option<WorkReply>,
    ) -> Vec<WorkOp> {
        let mut heard = Vec::new();
        for _ in 0..10 {
            let (asked, _) = self.said(cx);
            let work = asked.into_iter().filter_map(|r| match r {
                Request::Work { ticket, op, .. } => Some((ticket, op)),
                _ => None,
            });
            let work: Vec<_> = work.collect();
            if work.is_empty() {
                break;
            }
            for (ticket, op) in work {
                if let Some(reply) = answer(&op) {
                    let result = Ok(reply);
                    self.engine(Event::Work { ticket, result }, cx);
                }
                heard.push(op);
            }
        }
        heard
    }

    fn show(&self, project: ProjectId, cx: &mut TestAppContext) {
        self.event(
            SpacesEvent::Show {
                path: PATH.into(),
                project,
            },
            cx,
        );
    }

    fn rail_mode(&self, cx: &mut TestAppContext) -> RailMode {
        self.state.read_with(cx, |app, _| app.workbench.rail_mode)
    }

    fn open_count(&self, cx: &mut TestAppContext) -> usize {
        self.state.read_with(cx, |app, cx| {
            app.spaces.hub().map_or(0, |hub| hub.read(cx).open.len())
        })
    }
}

/// The spaces that the window asked to run: `(path, project)`.
fn opened(asked: &[Request]) -> Vec<(String, Option<String>)> {
    let of = |r: &Request| match r {
        Request::Open { path, project, .. } => Some((path.clone(), project.clone())),
        _ => None,
    };
    asked.iter().filter_map(of).collect()
}

/// A folder with a manifest and one module.
fn a_folder(op: &WorkOp) -> Option<WorkReply> {
    let file = |path: &str| FileInfo {
        path: path.into(),
        dir: false,
        size: 1,
        text: true,
    };
    Some(match op {
        WorkOp::List => WorkReply::List { spaces: Vec::new() },
        WorkOp::Files { .. } => WorkReply::Files(Files {
            kind: Kind::Project,
            editable: true,
            entry: Some("main.ts".into()),
            files: vec![file("main.ts"), file("space.toml")],
            more: false,
        }),
        WorkOp::Read { file, .. } => WorkReply::Text(Text {
            text: format!("# {file}"),
            hash: "h1".into(),
        }),
        WorkOp::Check { .. } => WorkReply::Checked(Default::default()),
        WorkOp::Delete { .. } | WorkOp::Rename { .. } => WorkReply::Done,
        WorkOp::Test { .. } => WorkReply::Tested(TestReport {
            cases: vec![TestCase {
                name: "counts".into(),
                failures: vec!["1 is not 2".into()],
                ..TestCase::default()
            }],
        }),
        _ => return None,
    })
}

#[gpui::test]
fn a_window_that_shows_no_space_says_nothing(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    let (asked, looks) = f.said(cx);
    assert!(asked.is_empty() && looks.is_empty());
    f.state
        .read_with(cx, |app, _| assert!(app.spaces.hub().is_none()));
}

#[gpui::test]
fn a_mode_lists_the_spaces_of_the_project_in_front_and_looks_once(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    f.mode(RailMode::SPACES, cx);
    let (asked, looks) = f.said(cx);
    let front = Some(f.front.to_string());
    assert!(asked.iter().any(
        |r| matches!(r, Request::Work { op: WorkOp::List, project, .. } if *project == front)
    ));
    assert_eq!(looks.len(), 1);
    assert_eq!(looks[0].project, Some(f.front));
    // A frame with nothing new says nothing.
    f.state.update(cx, |_, cx| cx.notify());
    assert!(f.said(cx).1.is_empty());
}

#[gpui::test]
fn a_space_opens_under_the_project_in_front(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    f.mode(RailMode::SPACES, cx);
    f.said(cx);
    let open = |f: &Fixture, cx: &mut TestAppContext| {
        f.act(cx, |app, window, cx| {
            let shell = app.spaces_shell(window, cx);
            let code = shell.read(cx).code.clone();
            code.update(cx, |code, cx| code.open(PATH.into(), false, window, cx));
        })
    };
    open(&f, cx);
    open(&f, cx);
    let front = Some(f.front.to_string());
    assert_eq!(opened(&f.said(cx).0), [(PATH.to_string(), front)]);
    assert_eq!(f.rail_mode(cx), RailMode::SPACES);

    // The same path under another project is another space.
    let other = f.other;
    f.act(cx, |app, window, cx| {
        let hub = app.spaces_hub(window, cx);
        hub.update(cx, |hub, cx| hub.open(PATH.into(), Some(other), window, cx));
    });
    assert_eq!(f.open_count(cx), 2);
}

#[gpui::test]
fn an_agent_shows_a_space_that_runs(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    f.show(f.front, cx);
    assert_eq!(f.rail_mode(cx), RailMode::SPACES);
    let front = Some(f.front.to_string());
    assert_eq!(opened(&f.said(cx).0), [(PATH.to_string(), front)]);
    f.state.read_with(cx, |app, cx| {
        let shell = app.spaces.shell().expect("the mode is drawn").read(cx);
        assert_eq!(shell.place(), Place::Space);
        let id = app.spaces.hub().unwrap().read(cx).active.unwrap();
        assert!(
            !shell.code.read(cx).shows(id),
            "its source waits for the user"
        );
    });
    // The second time it only comes forward.
    f.mode(RailMode::IDE, cx);
    f.show(f.front, cx);
    assert_eq!(f.rail_mode(cx), RailMode::SPACES);
    assert!(opened(&f.said(cx).0).is_empty());
}

#[gpui::test]
fn a_space_of_another_project_does_not_take_the_screen(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    let before = f.rail_mode(cx);
    f.show(f.other, cx);
    assert_eq!(f.rail_mode(cx), before);
    let other = Some(f.other.to_string());
    assert_eq!(opened(&f.said(cx).0), [(PATH.to_string(), other)]);
    f.state.read_with(cx, |app, _| {
        let toast = app.workbench.toasts.queue.last().expect("a toast");
        assert!(toast.text.contains("board") && toast.text.contains("other"));
    });
}

#[gpui::test]
fn the_examples_follow_the_dev_settings(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    f.mode(RailMode::SPACES, cx);
    let shown = |cx: &mut TestAppContext| {
        f.state
            .read_with(cx, |app, cx| app.spaces.hub().unwrap().read(cx).examples())
    };
    assert!(!shown(cx));
    f.act(cx, |app, _, cx| app.toggle_dev_settings(cx));
    assert!(shown(cx));
    f.act(cx, |app, _, cx| app.toggle_dev_settings(cx));
    assert!(!shown(cx));
}

#[gpui::test]
fn a_space_that_is_off_in_the_settings_does_not_open(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    f.mode(RailMode::SPACES, cx);
    let front = f.front;
    f.act(cx, |app, _, cx| {
        let rules = &mut app.workbench.settings.host.spaces;
        rules.change(Some(front), |r| r.set_enabled(Some("a.off"), Some(false)));
        cx.notify();
    });
    let listed = |id: &str| Listed {
        path: format!("/{id}"),
        id: id.into(),
        name: id.into(),
        description: String::new(),
        icon: None,
        version: "1.0.0".into(),
        manifest: None,
        asks: Vec::new(),
        scopes: Vec::new(),
        signer: None,
        error: None,
        kind: Kind::Mine,
        editable: true,
        forgettable: false,
    };
    // The page draws both.
    f.serve(cx, |_| {
        Some(WorkReply::List {
            spaces: vec![listed("a.off"), listed("a.on")],
        })
    });
    f.state.read_with(cx, |app, cx| {
        let hub = app.spaces.hub().expect("a hub").read(cx);
        assert!(!opens(&listed("a.off"), !hub.allows("a.off")));
        assert!(opens(&listed("a.on"), !hub.allows("a.on")));
    });
}

#[gpui::test]
fn the_editor_edits_the_manifest_deletes_a_file_and_shows_a_failed_test(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    f.show(f.front, cx);
    f.act(cx, |app, window, cx| {
        let code = app.spaces_shell(window, cx).read(cx).code.clone();
        code.update(cx, |code, cx| code.open(PATH.into(), true, window, cx));
    });
    f.serve(cx, a_folder);
    let editor = f.act(cx, |app, window, cx| {
        let shell = app.spaces_shell(window, cx).read(cx);
        let id = app.spaces.hub().unwrap().read(cx).active.unwrap();
        shell.code.read(cx).editor(id).expect("an editor").clone()
    });
    editor.update(cx, |editor, cx| editor.open("space.toml".into(), cx));
    f.serve(cx, a_folder);

    // The form and the text are one buffer, and a write of the form is not saved yet.
    f.act(cx, |app, window, cx| {
        editor.update(cx, |editor, cx| {
            assert_eq!(editor.manifest_text(cx).as_deref(), Some("# space.toml"));
            editor.set_manifest_text("[space]".into(), window, cx);
            assert_eq!(editor.manifest_text(cx).as_deref(), Some("[space]"));
        });
        let hub = app.spaces.hub().unwrap().read(cx);
        assert_eq!(hub.unsaved(hub.active.unwrap()), 1);
    });
    editor.update(cx, |editor, cx| editor.show_form(true, cx));
    cx.run_until_parked();

    editor.update(cx, |editor, cx| editor.delete("main.ts".into(), cx));
    let heard = f.serve(cx, a_folder);
    assert!(
        heard
            .iter()
            .any(|op| matches!(op, WorkOp::Delete { file, .. } if file == "main.ts"))
    );
    editor.read_with(cx, |editor, cx| {
        assert_eq!(editor.text("main.ts", cx), None);
    });

    editor.update(cx, |editor, cx| editor.run_tests(cx));
    let heard = f.serve(cx, a_folder);
    assert!(heard.iter().any(|op| matches!(op, WorkOp::Test { .. })));
    editor.read_with(cx, |editor, _| {
        assert_eq!(editor.test_report().map(TestReport::failed), Some(1));
    });
}

/// A panel is open in a rail mode, so it comes back with the mode.
#[gpui::test]
fn a_docked_panel_goes_and_comes_with_the_mode(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    f.show(f.front, cx);
    let instance = f.state.read_with(cx, |app, cx| {
        app.spaces.hub().unwrap().read(cx).active.expect("a space")
    });
    let panel = Panel {
        id: "side".into(),
        title: "Side".into(),
        surface: "side".into(),
        dock: true,
        ..Panel::default()
    };
    let layout = Layout {
        right: Some(Region {
            panels: vec![panel],
            ..Region::default()
        }),
        ..Layout::default()
    };
    f.engine(Event::Layout { instance, layout }, cx);
    let shown = |f: &Fixture, cx: &mut TestAppContext| {
        f.state.read_with(cx, |app, cx| {
            app.space_panels(cx)
                .iter()
                .any(|key| key.starts_with("kubiq.space-right/"))
        })
    };
    assert!(shown(&f, cx));
    f.mode(RailMode::IDE, cx);
    assert!(!shown(&f, cx));
    f.mode(RailMode::SPACES, cx);
    assert!(shown(&f, cx));
}

#[gpui::test]
fn a_window_and_a_project_say_what_the_editor_did_not_save(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    f.show(f.front, cx);
    f.show(f.other, cx);
    f.act(cx, |app, _, cx| {
        let hub = app.spaces.hub().expect("the hub").clone();
        hub.update(cx, |hub, cx| {
            let ids: Vec<_> = hub.open.iter().map(|(id, _)| *id).collect();
            hub.set_unsaved(ids[0], 2, cx);
            hub.set_unsaved(ids[1], 1, cx);
        });
    });
    let rows = f.state.read_with(cx, |app, cx| app.unsaved_summary(cx));
    assert_eq!(rows, ["front — 2 unsaved files", "Spaces — 1 unsaved file"]);
    // The spaces of a project end when the project leaves the window, and no other does.
    let front = f.front;
    f.act(cx, |app, _, cx| app.close_project(front, true, cx));
    assert_eq!(f.open_count(cx), 1);
}

#[gpui::test]
fn the_spaces_close_with_the_window(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    f.show(f.front, cx);
    f.said(cx);
    let Fixture {
        state,
        window,
        host,
        ..
    } = f;
    drop(state);
    window
        .update(cx, |_, window, _| window.remove_window())
        .expect("the window is there");
    cx.run_until_parked();
    let mut closed = false;
    while let Ok(event) = host.recv_timeout(Duration::from_millis(20)) {
        closed |= match event {
            FromClient::Gone(_) => true,
            FromClient::Connected(_) => false,
            FromClient::Said { message, .. } => matches!(
                message,
                Message::Spaces(SpacesRequest::Engine { request })
                    if matches!(*request, Request::Close { .. })
            ),
        };
    }
    assert!(closed);
}

/// Where a space of a folder of its own is.
const OWN: &str = "/tmp/pong-play";

/// The folders that the window asked to take into the catalogue.
fn added(f: &Fixture, cx: &mut TestAppContext) -> Vec<String> {
    cx.run_until_parked();
    let mut out = Vec::new();
    while let Ok(event) = f.host.recv_timeout(Duration::from_millis(20)) {
        if let FromClient::Said { message, .. } = event
            && let Message::AddProject { path, .. } = message
        {
            out.push(path);
        }
    }
    out
}

fn edit(f: &Fixture, kind: Kind, path: &'static str, cx: &mut TestAppContext) {
    f.act(cx, |app, window, cx| {
        let code = app.spaces_shell(window, cx).read(cx).code.clone();
        code.update(cx, |code, cx| {
            code.edit(kind, "Pong".into(), path.into(), window, cx)
        });
    });
}

/// The space in front, its project and whether its code is in view.
fn in_front(f: &Fixture, cx: &mut TestAppContext) -> (String, Option<ProjectId>, bool) {
    f.state.read_with(cx, |app, cx| {
        let hub = app.spaces.hub().expect("a hub").read(cx);
        let view = hub.front().expect("a space").read(cx);
        let code = &app.spaces.shell().expect("the mode").read(cx).code;
        let shown = code.read(cx).shows(view.instance);
        (view.path.clone(), view.project, shown)
    })
}

/// The bug behind `D314`: an agent may write only in the folder of its project, so a space from the
/// library is written with its own folder as the project.
#[gpui::test]
fn a_space_with_a_folder_of_its_own_is_edited_as_a_project(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    f.mode(RailMode::SPACES, cx);
    added(&f, cx);
    edit(&f, Kind::Mine, OWN, cx);
    assert_eq!(added(&f, cx), [OWN]);
    assert_eq!(
        f.open_count(cx),
        0,
        "it does not open under the old project"
    );

    let project = a_project("pong-play");
    let id = project.record.id;
    f.host.send(To::Everyone, Message::ProjectAdded { project });
    cx.run_until_parked();
    let now = f.state.read_with(cx, |app, cx| app.project(cx));
    assert_eq!(now, Some(id));
    assert_eq!(f.rail_mode(cx), RailMode::SPACES);
    assert_eq!(in_front(&f, cx), (OWN.to_string(), Some(id), true));

    // What the project remembers comes later, and does not take the space off the screen.
    let view = kubiq::state::prefs::ViewPrefs {
        rail_mode: RailMode::GIT,
        ..Default::default()
    };
    let prefs = |view| Message::Preferences {
        scope: kubiq_proto::projects::Scope::Project(id),
        value: Some(kubiq::state::prefs::encode(view)),
    };
    f.host.send(To::Everyone, prefs(&view));
    cx.run_until_parked();
    assert_eq!(f.rail_mode(cx), RailMode::SPACES);

    // The second time the project is known, so the window only goes there.
    let front = f.front;
    f.act(cx, |app, _, cx| app.activate_project(front, cx));
    edit(&f, Kind::Mine, OWN, cx);
    assert!(added(&f, cx).is_empty());
    assert_eq!(in_front(&f, cx).1, Some(id));
}

#[gpui::test]
fn a_space_of_the_project_and_an_example_show_their_code_where_they_are(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    f.mode(RailMode::SPACES, cx);
    for (kind, path) in [(Kind::Project, PATH), (Kind::Example, "/examples/kanban")] {
        edit(&f, kind, path, cx);
        assert!(added(&f, cx).is_empty());
        assert_eq!(in_front(&f, cx), (path.to_string(), Some(f.front), true));
    }
}

#[gpui::test]
fn an_agent_for_a_space_starts_in_a_project_that_holds_it(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    f.mode(RailMode::SPACES, cx);
    let asks = |path: &'static str, cx: &mut TestAppContext| {
        added(&f, cx);
        f.act(cx, |app, window, cx| {
            app.ask_space_agent("Pong".into(), path.into(), window, cx)
        });
        added(&f, cx)
    };
    assert!(asks(PATH, cx).is_empty());
    assert_eq!(asks(OWN, cx), [OWN]);

    // One of a project that is not in front is written there, and not as a project in a project.
    assert!(asks("/tmp/other/spaces/list", cx).is_empty());
    let now = f.state.read_with(cx, |app, cx| app.project(cx));
    assert_eq!(now, Some(f.other));
    let path = "/tmp/other/spaces/list".to_string();
    assert_eq!(in_front(&f, cx), (path, Some(f.other), true));

    // The tools of an agent refuse one that is elsewhere in a project, so it is its own project.
    for path in ["/tmp/other/board", "/tmp/front/tools/spaces/board"] {
        assert_eq!(asks(path, cx), [path]);
    }
}

/// What came with the project is all that the window gets, so nothing waits for an answer.
#[gpui::test]
fn a_project_from_another_window_opens_where_it_was_left_the_next_time(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    let own = a_project("pong-play");
    let id = own.record.id;
    f.host
        .send(To::Everyone, Message::ProjectAdded { project: own });
    cx.run_until_parked();
    f.act(cx, |_, _, cx| kubiq::app::open_project_window(Some(id), cx));
    edit(&f, Kind::Mine, OWN, cx);
    let now = f.state.read_with(cx, |app, cx| app.project(cx));
    assert_eq!(now, Some(id), "it moved to this window");
    assert_eq!(in_front(&f, cx), (OWN.to_string(), Some(id), true));

    f.act(cx, |app, _, cx| app.close_project(id, true, cx));
    f.act(cx, |app, _, cx| app.take_project(id, cx));
    let view = kubiq::state::prefs::ViewPrefs {
        rail_mode: RailMode::GIT,
        ..Default::default()
    };
    f.host.send(
        To::Everyone,
        Message::Preferences {
            scope: kubiq_proto::projects::Scope::Project(id),
            value: Some(kubiq::state::prefs::encode(&view)),
        },
    );
    cx.run_until_parked();
    assert_eq!(f.rail_mode(cx), RailMode::GIT);
}

#[gpui::test]
fn a_late_version_does_not_replace_the_dialog_that_the_user_opened(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    f.mode(RailMode::SPACES, cx);
    f.serve(cx, a_folder);
    let front = f.front;
    f.act(cx, |app, window, cx| {
        let code = app.spaces_shell(window, cx).read(cx).code.clone();
        code.update(cx, |code, cx| {
            code.ask_publish(PATH.into(), Some(front), cx);
            code.ask_new(window, cx);
        });
    });
    f.serve(cx, |op| match op {
        WorkOp::Next { .. } => Some(WorkReply::Next {
            version: "0.3.0".into(),
            taken: None,
        }),
        op => a_folder(op),
    });
    f.act(cx, |app, window, cx| {
        let code = app.spaces_shell(window, cx).read(cx).code.clone();
        code.update(cx, |code, cx| {
            assert!(code.asks());
            code.confirm(window, cx);
        });
    });
    let (asked, _) = f.said(cx);
    let publishes =
        |r: &Request| matches!(r, Request::Work { op, .. } if matches!(op, WorkOp::Publish { .. }));
    assert!(!asked.iter().any(publishes), "{asked:?}");
}

#[gpui::test]
fn a_card_does_not_publish_past_an_editor_that_did_not_save(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    f.show(f.front, cx);
    f.serve(cx, a_folder);
    let asks = |unsaved: usize, cx: &mut TestAppContext| {
        f.act(cx, |app, window, cx| {
            let code = app.spaces_shell(window, cx).read(cx).code.clone();
            code.update(cx, |code, cx| {
                code.hub.update(cx, |hub, cx| {
                    let id = hub.active.expect("a space");
                    hub.set_unsaved(id, unsaved, cx);
                });
                code.publish_card("Board", PATH.into(), cx);
            });
        });
        let (asked, _) = f.said(cx);
        asked
            .iter()
            .any(|r| matches!(r, Request::Work { op, .. } if matches!(op, WorkOp::Next { .. })))
    };
    assert!(!asks(1, cx));
    assert!(asks(0, cx));
}

/// The host says each new project to every window.
#[gpui::test]
fn only_its_own_folder_answers_a_space_that_is_to_be_edited(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    f.mode(RailMode::SPACES, cx);
    edit(&f, Kind::Mine, OWN, cx);
    let come = |project: ProjectSnapshot, cx: &mut TestAppContext| {
        f.host.send(To::Everyone, Message::ProjectAdded { project });
        cx.run_until_parked();
        f.state.read_with(cx, |app, cx| app.project(cx))
    };
    assert_eq!(come(a_project("foreign"), cx), Some(f.front));
    assert_eq!(f.open_count(cx), 0);
    let own = a_project("pong-play");
    let id = own.record.id;
    assert_eq!(come(own, cx), Some(id));
    assert_eq!(in_front(&f, cx), (OWN.to_string(), Some(id), true));
}

/// The host does not stop a publish, so the dialog does not say that it did.
#[gpui::test]
fn the_dialog_of_a_publish_stays_until_the_answer(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    f.mode(RailMode::SPACES, cx);
    f.serve(cx, a_folder);
    let front = f.front;
    f.act(cx, |app, window, cx| {
        let code = app.spaces_shell(window, cx).read(cx).code.clone();
        code.update(cx, |code, cx| {
            code.ask_publish(PATH.into(), Some(front), cx)
        });
    });
    f.serve(cx, |op| match op {
        WorkOp::Next { .. } => Some(WorkReply::Next {
            version: "0.3.0".into(),
            taken: Some(Taken {
                id: "local.board".into(),
                folder: Some("/tmp/old/board".into()),
            }),
        }),
        op => a_folder(op),
    });
    let asks = |cx: &mut TestAppContext| {
        f.state.read_with(cx, |app, cx| {
            let shell = app.spaces.shell().expect("the mode").read(cx);
            shell.code.read(cx).asks()
        })
    };
    assert!(asks(cx));
    f.act(cx, |app, window, cx| {
        let code = app.spaces_shell(window, cx).read(cx).code.clone();
        code.update(cx, |code, cx| code.confirm(window, cx));
    });
    let (asked, _) = f.said(cx);
    let ticket = asked.iter().find_map(|r| match r {
        Request::Work {
            ticket,
            op: WorkOp::Publish {
                version, agreed, ..
            },
            ..
        } => Some((*ticket, version.clone(), agreed.clone())),
        _ => None,
    });
    let (ticket, version, agreed) = ticket.expect("a publish");
    assert_eq!(version, "0.3.0");
    // The dialog said whose id it is.
    assert_eq!(agreed.as_deref(), Some("local.board"));

    let leave = |cx: &mut TestAppContext| {
        f.act(cx, |app, window, cx| {
            let code = app.spaces_shell(window, cx).read(cx).code.clone();
            code.update(cx, |code, cx| {
                code.cancel(cx);
                code.ask_new(window, cx);
            });
        })
    };
    leave(cx);
    let result = Err("2 of 3 tests failed.".into());
    f.engine(Event::Work { ticket, result }, cx);
    assert!(
        asks(cx),
        "it is still the dialog of the publish, with the reason"
    );
    f.act(cx, |app, window, cx| {
        let code = app.spaces_shell(window, cx).read(cx).code.clone();
        code.update(cx, |code, cx| code.cancel(cx));
    });
    assert!(!asks(cx));
}

fn a_project(name: &str) -> ProjectSnapshot {
    ProjectSnapshot {
        record: ProjectRecord {
            id: ProjectId::generate(),
            name: name.to_string(),
            path: format!("/tmp/{name}"),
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
            workspaces: Vec::new(),
        },
        health: ProjectHealth::Ok,
        open_panes: 0,
        ephemeral: false,
        workarea: "/tmp/kubiq-workarea".to_string(),
    }
}
