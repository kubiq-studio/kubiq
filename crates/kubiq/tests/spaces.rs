//! The window's half of spaces, from the bus to the screen: what a mode asks for, under which project
//! a space opens, what the switches of the settings stop, and what an agent may bring forward.

#[cfg(feature = "gpui-fast")]
extern crate gpui_fast as gpui;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use chrono::Utc;
use gpui::{AppContext as _, Entity, TestAppContext, Window, WindowHandle};
use gpui_component::Root;
use kubiq::app::{AppState, BusHub};
use kubiq::state::new_agent::{NewAgentTab, OpenList};
use kubiq::state::{FileDialog, PanelKind, RailMode, UrlTarget, WindowRegistry};
use kubiq::ui::spaces::code::Code;
use kubiq::ui::spaces::dev::Tool;
use kubiq::ui::spaces::library::opens;
use kubiq::ui::spaces::shell::Place;
use kubiq::ui::spaces::view::{Phase, SpaceView};
use kubiq_proto::bus::{self, FromClient, To};
use kubiq_proto::ids::ProjectId;
use kubiq_proto::messages::Message;
use kubiq_proto::projects::{ProjectHealth, ProjectRecord, ProjectSnapshot};
use kubiq_proto::spaces::{
    Event, Listed, Look, Request, SpacesEvent, SpacesRequest, WorkOp, WorkReply,
};
use kubiq_proto::work::{Activity, AgentId, WorkAgent, WorkSession};
use kubiq_proto::workspace::{WorkspaceOrigin, WorkspaceRecord};
use kubiq_spaces::manifest::{Manifest, Pane};
use kubiq_spaces::permissions::{PermissionRow, Risk};
use kubiq_spaces::proto::Source;
use kubiq_spaces::proto::{
    Candidate, Dialog, Held, PickAsk, PickWhat, Quoted, Setup, SetupAsk, SetupDefinition,
    SetupHarness, Verb,
};
use kubiq_spaces::proto::{Command, DockedPanel, Layout, Panel, Region};
use kubiq_spaces::work::{FileInfo, Files, Kind, Progress, Step, Taken};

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
                    SpacesRequest::Picture { .. } => {}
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

    /// Ask for a picture as the host does, and wait as long as the window may take.
    fn picture(&self, instance: u64, view: Option<&str>, cx: &mut TestAppContext) -> String {
        self.said(cx);
        let event = SpacesEvent::Picture {
            ticket: 7,
            instance,
            view: view.map(str::to_string),
            max: 1000,
        };
        self.event(event, cx);
        for _ in 0..60 {
            cx.executor().advance_clock(Duration::from_millis(100));
            cx.run_until_parked();
        }
        let mut answers = Vec::new();
        while let Ok(event) = self.host.recv_timeout(Duration::from_millis(20)) {
            if let FromClient::Said { message, .. } = event
                && let Message::Spaces(SpacesRequest::Picture { ticket, result }) = message
            {
                assert_eq!(ticket, 7);
                answers.push(result.expect_err("a test window has no renderer"));
            }
        }
        assert_eq!(answers.len(), 1, "{answers:?}");
        answers.remove(0)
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

    /// The host read the manifest of an open space. `more` is what it has under `[space]`.
    fn read(&self, instance: u64, more: &str, cx: &mut TestAppContext) {
        let text = format!(
            "manifest = 1\n[space]\nid = \"a.b\"\nname = \"Board\"\nversion = \"1\"\n{more}\n"
        );
        let manifest: Manifest = Manifest::parse(&text).expect("a manifest");
        self.engine(
            Event::Opened {
                instance,
                manifest: Box::new(manifest),
                source: Source::Folder,
                signer: None,
                keeps: false,
            },
            cx,
        );
    }

    /// The kinds of the panels that spaces have in the docks now: the key up to the first `/`.
    fn panels(&self, cx: &mut TestAppContext) -> Vec<String> {
        cx.run_until_parked();
        let keys = self.state.read_with(cx, |app, cx| app.space_panels(cx));
        let kind = |key: String| {
            let key = key.trim_start_matches("kubiq.");
            key.split('/').next().unwrap_or_default().to_string()
        };
        let mut kinds: Vec<String> = keys.into_iter().map(kind).collect();
        kinds.sort();
        kinds
    }

    /// The space that opened last, in view or not.
    fn newest(&self, cx: &mut TestAppContext) -> u64 {
        self.state.read_with(cx, |app, cx| {
            let hub = app.spaces.hub().unwrap().read(cx);
            hub.open.last().expect("a space").0
        })
    }

    fn view(&self, instance: u64, cx: &mut TestAppContext) -> Entity<SpaceView> {
        self.state.read_with(cx, |app, cx| {
            let open = &app.spaces.hub().unwrap().read(cx).open;
            let found = open.iter().find(|(id, _)| *id == instance);
            found.expect("the space is open").1.clone()
        })
    }

    fn active(&self, cx: &mut TestAppContext) -> u64 {
        self.state.read_with(cx, |app, cx| {
            app.spaces.hub().unwrap().read(cx).active.expect("a space")
        })
    }

    fn code<R>(
        &self,
        cx: &mut TestAppContext,
        f: impl FnOnce(&mut Code, &mut Window, &mut gpui::Context<Code>) -> R,
    ) -> R {
        self.act(cx, |app, window, cx| {
            let code = app.spaces_shell(window, cx).read(cx).code.clone();
            code.update(cx, |code, cx| f(code, window, cx))
        })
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
        let front = Some(f.front);
        f.code(cx, |code, window, cx| {
            code.open(PATH.into(), front, window, cx)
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
    assert!(f.panels(cx).is_empty(), "nobody knows yet where it stands");
    let id = f.active(cx);
    f.read(id, "", cx);
    assert_eq!(f.panels(cx), ["space-area"]);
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

/// A space that runs, with the panels `main` and `side`.
fn a_board(f: &Fixture, project: ProjectId, cx: &mut TestAppContext) -> u64 {
    f.show(project, cx);
    let instance = f.state.read_with(cx, |app, cx| {
        app.spaces.hub().unwrap().read(cx).open.last().unwrap().0
    });
    f.read(instance, "", cx);
    let region = |id: &str| {
        let panel = Panel {
            id: id.into(),
            title: id.into(),
            surface: format!("{id}-form"),
            ..Panel::default()
        };
        Some(Region {
            panels: vec![panel],
            ..Region::default()
        })
    };
    let layout = Layout {
        centre: region("main"),
        right: region("side"),
        ..Layout::default()
    };
    f.engine(Event::Layout { instance, layout }, cx);
    for id in ["main-form", "side-form"] {
        let envelope = serde_json::json!({
            "version": "v1.0",
            "createSurface": { "surfaceId": id, "components": [
                { "id": "root", "component": "Text", "text": "Hello" },
            ] },
        });
        let surface = id.into();
        let event = Event::A2ui {
            instance,
            surface,
            envelope,
        };
        f.engine(event, cx);
    }
    ready(f, instance, cx);
    instance
}

fn ready(f: &Fixture, instance: u64, cx: &mut TestAppContext) {
    let event = Event::Ready {
        instance,
        ms: 1,
        reload: false,
    };
    f.engine(event, cx);
}

/// The test window cannot give the pixels, so this error is the end of each way that is free.
const NO_PIXELS: &str = "The window could not be drawn";

#[gpui::test]
fn an_agent_gets_a_picture_of_a_view_that_exists(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    let id = a_board(&f, f.front, cx);
    for view in [None, Some("main"), Some("side"), Some("side-form")] {
        let no = f.picture(id, view, cx);
        assert!(no.starts_with(NO_PIXELS), "{view:?}: {no}");
    }
    let no = f.picture(id, Some("x"), cx);
    for word in ["`x`", "main, side", "main-form, side-form"] {
        assert!(no.contains(word), "{no}");
    }
    assert!(f.picture(id + 9, None, cx).contains("no tab"));

    // From a mode with no place for a space, the window goes to the spaces.
    f.mode(RailMode::GIT, cx);
    assert!(f.picture(id, None, cx).starts_with(NO_PIXELS));
    assert_eq!(f.rail_mode(cx), RailMode::SPACES);
}

#[gpui::test]
fn nothing_of_kubiq_gets_into_a_picture(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    let id = a_board(&f, f.front, cx);
    f.act(cx, |app, _, cx| app.toggle_settings(cx));
    assert!(f.picture(id, None, cx).contains("stands over the window"));
    f.act(cx, |app, _, cx| app.toggle_settings(cx));
    let front = f.front;
    f.act(cx, |app, _, cx| {
        app.open_workspace_menu(front, (64., 110.), false, cx)
    });
    assert!(f.picture(id, None, cx).contains("stands over the window"));
    f.act(cx, |app, _, cx| app.close_menu(cx));
    // A message goes by itself, and the picture waits for that.
    let done = kubiq::state::settings::Status::Ok;
    f.act(cx, |app, _, cx| app.toast(done, "Saved", cx));
    let no = f.picture(id, None, cx);
    assert!(no.starts_with(NO_PIXELS), "{no}");

    // The card is for the user.
    let rows = Vec::new();
    let card = Event::Consent {
        instance: id,
        rows,
        proxy: false,
        held: Vec::new(),
    };
    f.engine(card, cx);
    assert!(f.picture(id, None, cx).contains("permission card is open"));
    ready(&f, id, cx);
    let reason = "too slow".to_string();
    let end = Event::Crashed {
        instance: id,
        reason,
    };
    f.engine(end, cx);
    assert!(f.picture(id, None, cx).contains("too slow"));
}

/// The dialog of the picker: what the user selects goes to the host, and to no other place.
#[gpui::test]
fn the_picker_gives_only_what_the_user_selects(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    let id = a_board(&f, f.front, cx);
    let view = |cx: &mut TestAppContext| {
        f.state.read_with(cx, |app, cx| {
            app.spaces.hub().unwrap().read(cx).front().unwrap().clone()
        })
    };
    let ask = |pick, what, candidates: &[&str]| {
        let candidates = candidates.iter().map(|id| Candidate {
            id: id.to_string(),
            label: format!("The {id}"),
            detail: "me".into(),
        });
        Event::Pick {
            instance: id,
            pick,
            ask: Box::new(PickAsk {
                what,
                gives: "Read the selected project.".into(),
                reason: Some("For the list".into()),
                candidates: candidates.collect(),
            }),
        }
    };
    let github = || PickWhat::Connection {
        provider: "github".into(),
    };
    let secret = PickWhat::Secret {
        name: "key".into(),
        label: None,
        hosts: vec!["example.com".into()],
    };
    let answers = |cx: &mut TestAppContext| -> Vec<(u64, Vec<String>)> {
        let picked = |r: Request| match r {
            Request::Picked { pick, chosen, .. } => Some((pick, chosen.0)),
            _ => None,
        };
        f.said(cx).0.into_iter().filter_map(picked).collect()
    };
    f.engine(ask(1, github(), &["c1", "c2"]), cx);
    assert!(f.picture(id, None, cx).contains("A dialog"));
    let space = view(cx);
    assert!(space.read_with(cx, |s, _| s.covered()));
    f.act(cx, |_, window, cx| {
        space.update(cx, |s, cx| s.choose(vec!["c2".into()], window, cx))
    });
    assert_eq!(answers(cx), [(1, vec!["c2".to_string()])]);

    f.engine(ask(2, secret, &[]), cx);
    f.act(cx, |_, window, cx| {
        space.update(cx, |s, cx| {
            // Nothing typed is no answer.
            s.answer_secret(window, cx);
            assert!(s.pick.is_some());
            s.secret
                .update(cx, |i, cx| i.set_value("very-secret", window, cx));
            s.answer_secret(window, cx);
            assert_eq!(s.secret.read(cx).value().as_ref(), "");
        })
    });
    assert_eq!(answers(cx), [(2, vec!["very-secret".to_string()])]);
    space.read_with(cx, |s, _| {
        assert!(s.dev.messages.iter().any(|m| m.kind == "picked"));
        assert!(
            !s.dev
                .messages
                .iter()
                .any(|m| m.body.contains("very-secret"))
        );
    });

    // The runtime that asked is gone, and only its own dialog closes.
    f.engine(ask(3, github(), &["c1"]), cx);
    let over = |pick| Event::PickOver { instance: id, pick };
    f.engine(over(2), cx);
    assert!(space.read_with(cx, |s, _| s.pick.is_some()));
    f.engine(over(3), cx);
    assert!(space.read_with(cx, |s, _| s.pick.is_none() && !s.covered()));

    // The card lists what was selected, and takes it back.
    let held = Held {
        key: "k1".into(),
        kind: "Connection".into(),
        label: "Work".into(),
        detail: "me".into(),
        until_close: true,
    };
    let card = Event::Consent {
        instance: id,
        rows: Vec::new(),
        proxy: false,
        held: vec![held],
    };
    f.engine(card, cx);
    f.act(cx, |_, _, cx| {
        space.update(cx, |s, cx| s.unpick("k1".into(), cx))
    });
    assert!(space.read_with(cx, |s, _| s.selected.is_empty()));
    let (asked, _) = f.said(cx);
    let unpicks = |r: &Request| matches!(r, Request::Unpick { key, .. } if key == "k1");
    assert!(asked.iter().any(unpicks));
}

/// A space opens the dialog whenever it wants, so what the user types for another place must not
/// get into it.
#[gpui::test]
fn the_picker_takes_no_key_that_was_for_another_place(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    cx.update(kubiq::ui::spaces::code::bind_keys);
    f.mode(RailMode::SPACES, cx);
    let id = a_board(&f, f.front, cx);
    ready(&f, id, cx);
    let space = f.state.read_with(cx, |app, cx| {
        app.spaces.hub().unwrap().read(cx).front().unwrap().clone()
    });
    let ask = |pick, secret: bool| Event::Pick {
        instance: id,
        pick,
        ask: Box::new(PickAsk {
            what: match secret {
                true => PickWhat::Secret {
                    name: "key".into(),
                    label: Some("Your password".into()),
                    hosts: vec!["example.com".into()],
                },
                false => PickWhat::Project,
            },
            gives: "It is kept.".into(),
            reason: None,
            candidates: vec![Candidate {
                id: "p1".into(),
                label: "One".into(),
                detail: String::new(),
            }],
        }),
    };
    let prompt = Event::Dialog {
        instance: id,
        dialog: 9,
        spec: Dialog::Prompt {
            title: "Name".into(),
            text: String::new(),
            value: String::new(),
            placeholder: String::new(),
        },
    };
    let answers = |cx: &mut TestAppContext| -> Vec<(u64, usize)> {
        let answer = |r: Request| match r {
            Request::Picked { pick, chosen, .. } => Some((pick, chosen.0.len())),
            Request::Answer { dialog, value, .. } => Some((dialog, value.iter().count())),
            _ => None,
        };
        f.said(cx).0.into_iter().filter_map(answer).collect()
    };
    let mut keys = gpui::VisualTestContext::from_window(f.window.into(), cx);

    // The user types into a terminal beside the space.
    let terminal = cx.update(|cx| cx.focus_handle());
    f.act(cx, |_, window, cx| terminal.focus(window, cx));
    for (pick, secret) in [(1, true), (2, false)] {
        f.engine(ask(pick, secret), cx);
        f.engine(prompt.clone(), cx);
        keys.simulate_input("hunter22");
        keys.simulate_keystrokes("enter escape");
        assert_eq!(answers(cx), []);
        f.act(cx, |_, window, cx| {
            assert!(terminal.is_focused(window));
            let s = space.read(cx);
            assert!(s.pick.is_some() && s.marked.is_none());
            assert_eq!(s.secret.read(cx).value().as_ref(), "");
            assert_eq!(s.prompt.read(cx).value().as_ref(), "");
        });
    }

    // The keyboard is in the space: the field does not take it, and Escape is a cancel.
    let inside = space.read_with(cx, gpui::Focusable::focus_handle);
    f.act(cx, |_, window, cx| inside.focus(window, cx));
    f.engine(ask(3, true), cx);
    keys.simulate_input("hunter22");
    keys.simulate_keystrokes("enter");
    assert_eq!(answers(cx), []);
    keys.simulate_keystrokes("escape");
    assert_eq!(answers(cx), [(3, 0)]);
    // The prompt of the script was under the dialog, and gets its turn now.
    f.act(cx, |_, window, cx| {
        space.update(cx, |s, cx| {
            assert!(gpui::Focusable::focus_handle(s.prompt.read(cx), cx).is_focused(window));
            s.dialogs.clear();
        })
    });

    // The user goes into the field.
    f.engine(ask(4, true), cx);
    let field = |cx: &mut TestAppContext| {
        f.act(cx, |_, window, cx| {
            space.update(cx, |s, cx| {
                s.secret.update(cx, |input, cx| input.focus(window, cx))
            })
        })
    };
    field(cx);
    keys.simulate_input("typed");
    // The runtime closes its dialog and opens another one. The rest of the word is not for it.
    f.engine(ask(5, true), cx);
    keys.simulate_input("rest");
    keys.simulate_keystrokes("enter");
    assert_eq!(answers(cx), []);
    field(cx);
    keys.simulate_input("typed");
    keys.simulate_keystrokes("enter");
    assert_eq!(answers(cx), [(5, 1)]);
    f.engine(ask(6, true), cx);
    field(cx);
    keys.simulate_keystrokes("escape");
    assert_eq!(answers(cx), [(6, 0)]);
}

/// The yes of a dialog that a script opened: it needs a click of its own, it is not for longer than the
/// user says, and a long text says that there is more.
#[gpui::test]
fn a_dialog_takes_a_yes_only_from_a_click_of_its_own(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    cx.update(kubiq::ui::spaces::code::bind_keys);
    f.mode(RailMode::SPACES, cx);
    let id = a_board(&f, f.front, cx);
    ready(&f, id, cx);
    let space = f.state.read_with(cx, |app, cx| {
        app.spaces.hub().unwrap().read(cx).front().unwrap().clone()
    });
    let ask = |pick, what| Event::Pick {
        instance: id,
        pick,
        ask: Box::new(PickAsk {
            what,
            gives: "Valid one time.".into(),
            reason: None,
            candidates: Vec::new(),
        }),
    };
    let step = |body: String| PickWhat::Confirm {
        title: "Run a cell.".into(),
        body: Quoted(body),
        verb: Verb::Run,
    };
    let site = || PickWhat::Site {
        origin: "https://example.com".into(),
    };
    let answers = |cx: &mut TestAppContext| -> Vec<(u64, usize, bool)> {
        let answer = |r: Request| match r {
            Request::Picked {
                pick,
                chosen,
                remember,
                ..
            } => Some((pick, chosen.0.len(), remember)),
            _ => None,
        };
        f.said(cx).0.into_iter().filter_map(answer).collect()
    };
    let press = |cx: &mut TestAppContext| {
        f.act(cx, |_, window, cx| {
            kubiq::ui::spaces::pick::confirm(&space, window, cx)
        })
    };
    let set = |event, cx: &mut TestAppContext| {
        f.event(
            SpacesEvent::Engine {
                event: Box::new(event),
            },
            cx,
        );
        for _ in 0..200 {
            if space.read_with(cx, |s, _| s.pick.is_some()) {
                return;
            }
            cx.executor().advance_clock(Duration::from_millis(1));
            cx.run_until_parked();
        }
        panic!("no dialog");
    };
    let mut keys = gpui::VisualTestContext::from_window(f.window.into(), cx);
    // The keyboard is in the space, and no key is a yes.
    let inside = space.read_with(cx, gpui::Focusable::focus_handle);
    f.act(cx, |_, window, cx| inside.focus(window, cx));

    // A click at once was for what stood there before.
    set(ask(1, step("print(1)".into())), cx);
    press(cx);
    assert_eq!(answers(cx), []);
    cx.executor().advance_clock(Duration::from_secs(1));
    keys.simulate_keystrokes("enter space tab enter space");
    assert_eq!(answers(cx), []);
    // A short text is whole on the screen.
    assert!(space.read_with(cx, |s, _| s.step.as_ref().unwrap().seen()));
    // A confirm is never remembered, whatever the state of the view says.
    space.update(cx, |s, _| s.keep = true);
    press(cx);
    assert_eq!(answers(cx), [(1, 1, false)]);
    // The Tab key took the keyboard out of the space.
    f.act(cx, |_, window, cx| inside.focus(window, cx));

    let long = (1..=500).map(|n| format!("row {n}\n")).collect();
    f.engine(ask(2, step(long)), cx);
    let seen = |cx: &mut TestAppContext| {
        space.read_with(cx, |s, _| {
            let step = s.step.as_ref().unwrap();
            (step.lines(), step.seen())
        })
    };
    assert_eq!(seen(cx), (500, false));
    space.update(cx, |s, cx| {
        s.step.as_ref().unwrap().to_end();
        cx.notify();
    });
    cx.run_until_parked();
    assert_eq!(seen(cx), (500, true));
    keys.simulate_keystrokes("escape");
    assert_eq!(answers(cx), [(2, 0, false)]);

    // The tick is off in each dialog, and a cancel keeps nothing.
    f.engine(ask(3, site()), cx);
    space.update(cx, |s, _| {
        assert!(!s.keep && s.step.is_none());
        s.keep = true;
    });
    press(cx);
    assert_eq!(answers(cx), [(3, 1, true)]);
    f.engine(ask(4, site()), cx);
    space.update(cx, |s, _| {
        assert!(!s.keep);
        s.keep = true;
    });
    keys.simulate_keystrokes("escape");
    assert_eq!(answers(cx), [(4, 0, false)]);

    // A setup with an open question has no yes.
    let start = Default::default();
    f.engine(ask(5, PickWhat::Setup { start }), cx);
    press(cx);
    assert_eq!(answers(cx), []);
    keys.simulate_keystrokes("escape");
    assert_eq!(answers(cx), [(5, 0, false)]);

    // In a list nothing is selected at the start, also with one row, and the button gives nothing.
    let tab = Candidate {
        id: "t1".into(),
        label: "One".into(),
        ..Candidate::default()
    };
    f.engine(
        Event::Pick {
            instance: id,
            pick: 6,
            ask: Box::new(PickAsk {
                what: PickWhat::Tab,
                gives: String::new(),
                reason: None,
                candidates: vec![tab],
            }),
        },
        cx,
    );
    assert!(space.read_with(cx, |s, _| s.marked.is_none()));
    press(cx);
    assert_eq!(answers(cx), []);
    space.update(cx, |s, _| s.marked = Some("t1".into()));
    press(cx);
    assert_eq!(answers(cx), [(6, 1, false)]);
}

/// Two spaces side by side, each as the docks draw it.
struct Both([Entity<SpaceView>; 2]);

impl gpui::Render for Both {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::{ParentElement as _, Styled as _};
        let half = |space: &Entity<SpaceView>| gpui::div().flex_1().h_full().child(space.clone());
        gpui::div()
            .size_full()
            .flex()
            .children(self.0.iter().map(half))
    }
}

type Heard = std::sync::Arc<std::sync::Mutex<Vec<(u64, Request)>>>;

struct Pair {
    window: WindowHandle<Root>,
    both: [Entity<SpaceView>; 2],
    heard: Heard,
}

impl Pair {
    fn open(cx: &mut TestAppContext) -> Self {
        cx.update(|cx| {
            gpui_component::init(cx);
            kubiq::theme::set_mode(kubiq::app::boot_theme(), cx);
        });
        let heard = Heard::default();
        let held: Rc<RefCell<Option<[Entity<SpaceView>; 2]>>> = Rc::default();
        let (taken, all) = (held.clone(), heard.clone());
        let window = cx.add_window(move |window, cx| {
            let both = [0u64, 1].map(|id| {
                let all = all.clone();
                let send = Rc::new(move |r: Request| all.lock().unwrap().push((id, r)));
                cx.new(|cx| SpaceView::new(id, "/x".into(), None, send, window, cx))
            });
            *taken.borrow_mut() = Some(both.clone());
            let root = cx.new(|_| Both(both));
            Root::new(root, window, cx)
        });
        cx.run_until_parked();
        let both = held.borrow_mut().take().unwrap();
        Self {
            window,
            both,
            heard,
        }
    }

    fn act<R>(
        &self,
        at: usize,
        cx: &mut TestAppContext,
        f: impl FnOnce(&mut SpaceView, &mut gpui::Window, &mut gpui::Context<SpaceView>) -> R,
    ) -> R {
        let space = self.both[at].clone();
        let window = self.window.into();
        let done = cx
            .update_window(window, |_, window, cx| {
                space.update(cx, |s, cx| f(s, window, cx))
            })
            .unwrap();
        cx.run_until_parked();
        done
    }

    fn take(&self, at: usize, event: Event, cx: &mut TestAppContext) {
        self.act(at, cx, |s, window, cx| s.take(event, window, cx));
    }

    /// Open the dialog of a site.
    fn ask(&self, at: usize, pick: u64, cx: &mut TestAppContext) {
        let what = PickWhat::Site {
            origin: "https://example.com".into(),
        };
        let ask = Box::new(PickAsk {
            what,
            gives: String::new(),
            reason: None,
            candidates: Vec::new(),
        });
        let instance = at as u64;
        self.take(
            at,
            Event::Pick {
                instance,
                pick,
                ask,
            },
            cx,
        );
    }

    fn press(&self, at: usize, cx: &mut TestAppContext) {
        let space = self.both[at].clone();
        cx.update_window(self.window.into(), |_, window, cx| {
            kubiq::ui::spaces::pick::confirm(&space, window, cx)
        })
        .unwrap();
        cx.run_until_parked();
    }

    /// The dialogs that got a yes, by space.
    fn yes(&self) -> Vec<(u64, u64)> {
        let all = std::mem::take(&mut *self.heard.lock().unwrap());
        let yes = all.into_iter().filter_map(|(id, r)| match r {
            Request::Picked { pick, chosen, .. } if !chosen.0.is_empty() => Some((id, pick)),
            _ => None,
        });
        yes.collect()
    }

    /// How many layers a space draws over its panels.
    fn layers(&self, at: usize, cx: &mut TestAppContext) -> usize {
        self.act(at, cx, |s, window, cx| {
            kubiq::ui::spaces::overlay::layers(s, window, cx).len()
        })
    }
}

fn later(cx: &mut TestAppContext, ms: u64) {
    cx.executor().advance_clock(Duration::from_millis(ms));
    cx.run_until_parked();
}

/// A script brings a toast, a menu and a dialog of its own at the moment of a dialog of Kubiq. None of
/// them is drawn with it, and the toasts get their whole time after it.
#[gpui::test]
fn nothing_of_a_script_is_over_a_dialog_of_kubiq(cx: &mut TestAppContext) {
    let p = Pair::open(cx);
    let toast = |text: &str| Event::Toast {
        instance: 0,
        tone: Default::default(),
        text: text.into(),
        id: None,
    };
    let texts = |cx: &mut TestAppContext| -> Vec<String> {
        p.act(0, cx, |s, _, _| {
            s.toasts.iter().map(|t| t.text.clone()).collect()
        })
    };
    let card = || Event::Consent {
        instance: 0,
        rows: Vec::new(),
        proxy: false,
        held: Vec::new(),
    };
    for by_card in [false, true] {
        p.take(0, toast("before"), cx);
        p.act(0, cx, |s, _, cx| {
            s.menu = true;
            cx.notify();
        });
        assert_eq!(p.layers(0, cx), 2, "the menu and the toast");
        later(cx, 3000);
        match by_card {
            true => p.take(0, card(), cx),
            false => p.ask(0, 1, cx),
        }
        let own = Dialog::Confirm {
            title: "Go".into(),
            text: String::new(),
            ok: None,
            danger: false,
        };
        p.take(
            0,
            Event::Dialog {
                instance: 0,
                dialog: 5,
                spec: own,
            },
            cx,
        );
        for n in 0..4 {
            p.take(0, toast(&format!("{n}")), cx);
        }
        // What stands under the dialog, and the dialog.
        assert_eq!(p.layers(0, cx), 2);
        assert!(!p.act(0, cx, |s, _, _| s.menu));
        later(cx, 60_000);
        assert_eq!(texts(cx), ["1", "2", "3"]);
        p.act(0, cx, |s, window, cx| match by_card {
            true => s.answer_consent(cx),
            false => s.choose(Vec::new(), window, cx),
        });
        assert_eq!(
            p.layers(0, cx),
            2,
            "the dialog of the script and the toasts"
        );
        later(cx, 3400);
        assert_eq!(texts(cx).len(), 3);
        later(cx, 200);
        assert!(texts(cx).is_empty());
        p.act(0, cx, |s, window, cx| s.answer(None, window, cx));
    }
}

/// A dialog takes a yes only when the user had it on screen for a moment: not the one under a card,
/// and not the one of a space that waits for the dialog of another space.
#[gpui::test]
fn the_time_of_a_dialog_starts_when_it_is_on_screen(cx: &mut TestAppContext) {
    let p = Pair::open(cx);
    // Under the card of the same space.
    let card = Event::Consent {
        instance: 0,
        rows: Vec::new(),
        proxy: false,
        held: Vec::new(),
    };
    p.take(0, card, cx);
    p.ask(0, 1, cx);
    later(cx, 10_000);
    p.press(0, cx);
    assert_eq!(p.yes(), []);
    p.act(0, cx, |s, _, cx| s.answer_consent(cx));
    p.press(0, cx);
    assert_eq!(p.yes(), [], "it is on screen only now");
    later(cx, 600);
    p.press(0, cx);
    assert_eq!(p.yes(), [(0, 1)]);

    // Two spaces: one dialog at a time.
    for (first, second) in [(0, 1), (1, 0)] {
        p.ask(first, 2, cx);
        p.ask(second, 3, cx);
        later(cx, 10_000);
        assert_eq!((p.layers(first, cx), p.layers(second, cx)), (2, 0));
        p.press(second, cx);
        assert_eq!(p.yes(), []);
        p.press(first, cx);
        // A double click meets the other dialog.
        p.press(second, cx);
        assert_eq!(p.yes(), [(first as u64, 2)]);
        assert_eq!(p.layers(second, cx), 2, "it came by itself");
        later(cx, 600);
        p.press(second, cx);
        assert_eq!(p.yes(), [(second as u64, 3)]);
    }

    // A dialog that was away for a frame starts again.
    p.ask(0, 4, cx);
    later(cx, 600);
    let hide = |shown: bool, cx: &mut TestAppContext| {
        p.act(0, cx, |s, _, cx| {
            s.phase = match shown {
                true => Phase::Ready,
                false => Phase::Consent,
            };
            cx.notify();
        })
    };
    hide(false, cx);
    hide(true, cx);
    p.press(0, cx);
    assert_eq!(p.yes(), []);
    later(cx, 600);
    p.press(0, cx);
    assert_eq!(p.yes(), [(0, 4)]);
}

/// The card of the permissions: a click at once is not for it, and a row that is new or that changed
/// does not come with a yes.
#[gpui::test]
fn a_card_that_comes_again_starts_its_new_rows_with_a_no(cx: &mut TestAppContext) {
    let p = Pair::open(cx);
    let row = |key: &str, hash: &str, risk: Risk| PermissionRow {
        key: key.into(),
        namespace: "http".into(),
        text: key.into(),
        description: None,
        risk,
        scopes: Vec::new(),
        program: None,
        hash: hash.into(),
        answered: None,
        again: false,
    };
    let show = |rows: Vec<PermissionRow>, cx: &mut TestAppContext| {
        let event = Event::Consent {
            instance: 0,
            rows,
            proxy: false,
            held: Vec::new(),
        };
        p.take(0, event, cx)
    };
    let denied = |cx: &mut TestAppContext| -> Vec<String> {
        let mut all: Vec<_> = p.act(0, cx, |s, _, _| s.denied.iter().cloned().collect());
        all.sort();
        all
    };
    let answered = |p: &Pair| {
        let all = std::mem::take(&mut *p.heard.lock().unwrap());
        all.iter()
            .any(|(_, r)| matches!(r, Request::Consent { .. }))
    };
    let (low, high) = (Risk::Low, Risk::High);
    show(vec![row("a", "1", low), row("b", "1", high)], cx);
    assert_eq!(denied(cx), ["b"]);
    p.act(0, cx, |s, _, cx| {
        s.set_grant("b", true, cx);
        s.press_consent(cx);
    });
    assert!(!answered(&p));
    assert_eq!(denied(cx), ["b"]);
    later(cx, 600);
    p.act(0, cx, |s, _, cx| s.set_grant("b", true, cx));
    assert!(denied(cx).is_empty());

    // The manifest changes under the hand of the user.
    show(
        vec![row("a", "2", low), row("b", "1", high), row("c", "1", low)],
        cx,
    );
    assert_eq!(denied(cx), ["a", "c"]);
    p.act(0, cx, |s, _, cx| s.press_consent(cx));
    assert!(!answered(&p), "the click was for the card before");
    later(cx, 600);
    p.act(0, cx, |s, _, cx| s.press_consent(cx));
    assert!(answered(&p));

    // The next version, in the same view and in a new one.
    show(vec![row("a", "2", low), row("d", "1", low)], cx);
    assert_eq!(denied(cx), ["a", "d"]);
    let again = PermissionRow {
        again: true,
        ..row("d", "2", low)
    };
    p.take(
        1,
        Event::Consent {
            instance: 1,
            rows: vec![row("a", "2", low), again],
            proxy: false,
            held: Vec::new(),
        },
        cx,
    );
    let other = p.act(1, cx, |s, _, _| {
        s.denied.iter().cloned().collect::<Vec<_>>()
    });
    assert_eq!(other, ["d"]);
}

/// The dialog of a start says that there is more below, as long as its end is not on screen.
#[gpui::test]
fn a_dialog_that_goes_on_below_says_it(cx: &mut TestAppContext) {
    let p = Pair::open(cx);
    let start = |servers: usize| Event::Pick {
        instance: 0,
        pick: 1,
        ask: Box::new(PickAsk {
            what: PickWhat::Setup {
                start: Box::new(SetupAsk {
                    prompt: Quoted("Say hi".into()),
                    first: Setup {
                        mcps: (0..servers).map(|n| format!("server-{n}")).collect(),
                        ..Setup::default()
                    },
                    ..SetupAsk::default()
                }),
            },
            gives: String::new(),
            reason: None,
            candidates: Vec::new(),
        }),
    };
    let more = |cx: &mut TestAppContext| {
        later(cx, 50);
        p.act(0, cx, |s, _, _| {
            (s.more_below(), s.step.as_ref().unwrap().seen())
        })
    };
    p.take(0, start(60), cx);
    assert_eq!(more(cx), (true, true));
    let mut keys = gpui::VisualTestContext::from_window(p.window.into(), cx);
    let size = keys.update(|window, _| window.viewport_size());
    keys.simulate_event(gpui::ScrollEvent {
        source: Default::default(),
        position: gpui::point(size.width / 2., size.height / 2.),
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(-9000.))),
        ..Default::default()
    });
    assert_eq!(more(cx), (false, true));
}

/// The dialog of a start answers with what is on screen, and offers nothing that the host refused.
#[gpui::test]
fn the_user_sets_how_an_agent_starts(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    cx.update(kubiq::ui::spaces::code::bind_keys);
    f.mode(RailMode::SPACES, cx);
    let id = a_board(&f, f.front, cx);
    ready(&f, id, cx);
    let space = f.state.read_with(cx, |app, cx| {
        app.spaces.hub().unwrap().read(cx).front().unwrap().clone()
    });
    let some = |text: &str| Some(text.to_string());
    let own = Setup {
        harness: some("claude-code"),
        mode: some("manual"),
        ..Setup::default()
    };
    let harness = |id: &str, refused: Option<String>| SetupHarness {
        id: id.into(),
        label: id.into(),
        accounts: vec!["work".into()],
        bare: true,
        modes: ["manual", "plan"]
            .map(|id| Candidate {
                id: id.into(),
                ..Candidate::default()
            })
            .into(),
        own: Setup {
            harness: some(id),
            ..own.clone()
        },
        refused,
    };
    let first = Setup {
        mcps: vec!["kubiq-kb".into()],
        ..own.clone()
    };
    let ask = |pick| Event::Pick {
        instance: id,
        pick,
        ask: Box::new(PickAsk {
            what: PickWhat::Setup {
                start: Box::new(SetupAsk {
                    prompt: Quoted("Say hi".into()),
                    first: first.clone(),
                    definitions: vec![SetupDefinition {
                        id: "reviewer".into(),
                        own: Setup {
                            model: some("big"),
                            ..own.clone()
                        },
                        bare: true,
                        ..SetupDefinition::default()
                    }],
                    harnesses: vec![
                        harness("claude-code", None),
                        harness("codex", None),
                        harness("opencode", some("No asking mode.")),
                    ],
                    ..SetupAsk::default()
                }),
            },
            gives: String::new(),
            reason: None,
            candidates: Vec::new(),
        }),
    };
    let answer = |cx: &mut TestAppContext| -> Vec<(bool, Option<Setup>)> {
        cx.executor().advance_clock(Duration::from_secs(1));
        f.act(cx, |_, window, cx| {
            kubiq::ui::spaces::pick::confirm(&space, window, cx)
        });
        let answer = |r: Request| match r {
            Request::Picked {
                remember, setup, ..
            } => Some((remember, setup.map(|s| *s))),
            _ => None,
        };
        f.said(cx).0.into_iter().filter_map(answer).collect()
    };
    let change = |cx: &mut TestAppContext,
                  change: &dyn Fn(&mut SpaceView, &mut gpui::Context<SpaceView>)| {
        space.update(cx, |s, cx| change(s, cx));
        cx.run_until_parked();
    };
    let models = |harness: &str, account: Option<&str>| Message::HarnessCatalogue {
        agent_type: harness.into(),
        account: account.map(str::to_string),
        models: Vec::new(),
        last_model: String::new(),
        last_thinking: String::new(),
        error: None,
    };

    // As it is. The dialog asks for the models of the harness.
    f.said(cx);
    f.engine(ask(1), cx);
    cx.run_until_parked();
    let mut asked = false;
    while let Ok(event) = f.host.recv_timeout(Duration::from_millis(20)) {
        if let FromClient::Said { message, .. } = event
            && let Message::ListHarnessCatalogue {
                agent_type,
                account,
            } = message
        {
            asked |= agent_type == "claude-code" && account.is_none();
        }
    }
    assert!(asked);
    f.host.send(To::Everyone, models("claude-code", None));
    assert_eq!(answer(cx), [(false, Some(first.clone()))]);

    // Another account keeps the rest, and a refused or unknown row changes nothing.
    f.engine(ask(2), cx);
    change(cx, &|s, cx| {
        s.keep = true;
        s.pick_setup_pair(("opencode".into(), None), cx);
        s.pick_setup_pair(("claude-code".into(), Some("work".into())), cx);
        s.pick_setup_definition("other".into(), cx);
    });
    let mine = Setup {
        account: some("work"),
        ..first.clone()
    };
    assert_eq!(answer(cx), [(true, Some(mine))]);

    // The saved agent comes with its model. Its tab with no agent selected has no yes.
    f.engine(ask(3), cx);
    change(cx, &|s, cx| s.set_setup_tab(NewAgentTab::Agents, cx));
    assert_eq!(answer(cx), []);
    change(cx, &|s, cx| s.pick_setup_definition("reviewer".into(), cx));
    let saved = Setup {
        definition: some("reviewer"),
        model: some("big"),
        ..first.clone()
    };
    assert_eq!(answer(cx), [(false, Some(saved))]);

    // Back on the tab of the harnesses, the agent does not start.
    f.engine(ask(4), cx);
    change(cx, &|s, cx| {
        s.set_setup_tab(NewAgentTab::Agents, cx);
        s.pick_setup_definition("reviewer".into(), cx);
        s.set_setup_tab(NewAgentTab::Harness, cx);
        s.pick_setup_pair(("codex".into(), None), cx);
    });
    let codex = Setup {
        harness: some("codex"),
        ..first.clone()
    };
    assert_eq!(answer(cx), [(false, Some(codex))]);

    // Escape closes the list first.
    let mut keys = gpui::VisualTestContext::from_window(f.window.into(), cx);
    let inside = space.read_with(cx, gpui::Focusable::focus_handle);
    f.act(cx, |_, window, cx| inside.focus(window, cx));
    f.engine(ask(5), cx);
    change(cx, &|s, _| {
        s.setup.as_mut().unwrap().open = Some(OpenList::Mode)
    });
    keys.simulate_keystrokes("escape");
    assert!(space.read_with(cx, |s, _| s.pick.is_some()
        && s.setup.as_ref().unwrap().open.is_none()));
    keys.simulate_keystrokes("escape");
    assert!(space.read_with(cx, |s, _| s.pick.is_none() && s.setup.is_none()));
}

#[gpui::test]
fn a_picture_follows_the_settings_and_the_project_of_the_user(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    let id = a_board(&f, f.other, cx);
    let before = f.rail_mode(cx);
    let front = |cx: &mut TestAppContext| {
        f.state
            .read_with(cx, |app, cx| app.spaces.hub().unwrap().read(cx).project())
    };
    let project = front(cx);
    assert!(f.picture(id, None, cx).contains("Another project"));
    assert_eq!((f.rail_mode(cx), front(cx)), (before, project));

    let id = a_board(&f, f.front, cx);
    f.act(cx, |app, _, _| {
        app.workbench.settings.ui.capture_enabled = false
    });
    assert!(f.picture(id, None, cx).contains("window capture is off"));
}

#[gpui::test]
fn an_agent_stops_a_space_with_its_tab(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    let id = a_board(&f, f.front, cx);
    f.said(cx);
    f.event(SpacesEvent::Stop { instance: id + 9 }, cx);
    assert_eq!(f.open_count(cx), 1);
    f.event(SpacesEvent::Stop { instance: id }, cx);
    assert_eq!(f.open_count(cx), 0);
    let (asked, _) = f.said(cx);
    let closes = |r: &&Request| matches!(r, Request::Close { instance } if *instance == id);
    assert_eq!(asked.iter().filter(closes).count(), 1);
    assert!(!f.panels(cx).contains(&"space-area".to_string()));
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

/// A panel of a side region stands in the docks beside its space, and in the IDE inside of it.
#[gpui::test]
fn a_side_panel_goes_and_comes_with_the_mode(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    f.show(f.front, cx);
    let instance = f.active(cx);
    f.read(instance, "", cx);
    let region = |id: &str| {
        let panel = Panel {
            id: id.into(),
            title: id.into(),
            surface: id.into(),
            ..Panel::default()
        };
        Some(Region {
            panels: vec![panel],
            ..Region::default()
        })
    };
    let layout = Layout {
        centre: region("map"),
        right: region("side"),
        ..Layout::default()
    };
    f.engine(Event::Layout { instance, layout }, cx);
    let inside = |cx: &mut TestAppContext| {
        f.state.read_with(cx, |app, cx| {
            let hub = app.spaces.hub().unwrap().read(cx);
            hub.front().unwrap().read(cx).docked.is_empty()
        })
    };
    assert_eq!(f.panels(cx), ["space-area", "space-right"]);
    assert!(!inside(cx));
    f.mode(RailMode::IDE, cx);
    assert_eq!(f.panels(cx), ["space-area"]);
    assert!(inside(cx));
    f.mode(RailMode::SPACES, cx);
    assert_eq!(f.panels(cx), ["space-area", "space-right"]);
}

/// A panel of `layout.dock` stands in each mode where its space has a tab.
#[gpui::test]
fn a_panel_that_a_script_opens_stands_in_each_mode(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    let instance = a_board(&f, f.front, cx);
    let centre = f.state.read_with(cx, |app, cx| {
        let hub = app.spaces.hub().unwrap().read(cx);
        hub.front().unwrap().read(cx).layout.centre.clone()
    });
    let docks = |raise| Layout {
        centre: centre.clone(),
        docks: vec![DockedPanel {
            side: Pane::Bottom,
            panel: Panel {
                id: "log".into(),
                title: "Log".into(),
                surface: "side-form".into(),
                closable: true,
                ..Panel::default()
            },
            raise,
        }],
        ..Layout::default()
    };
    let layout = docks(1);
    f.engine(Event::Layout { instance, layout }, cx);
    for mode in [RailMode::SPACES, RailMode::IDE, RailMode::EXPLORER] {
        f.mode(mode, cx);
        let panels = f.panels(cx);
        assert!(panels.contains(&"space-bottom".to_string()), "{panels:?}");
    }
    let layout = docks(2);
    f.engine(Event::Layout { instance, layout }, cx);
    let layout = Layout {
        centre: centre.clone(),
        ..Layout::default()
    };
    f.engine(Event::Layout { instance, layout }, cx);
    assert!(!f.panels(cx).contains(&"space-bottom".to_string()));
}

/// The event of a script or a page brings the file of the project of the space, at its line.
#[gpui::test]
fn a_space_opens_a_file_of_its_project(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    let instance = a_board(&f, f.front, cx);
    let event = Event::OpenFile {
        instance,
        path: "src/main.rs".into(),
        line: Some(12),
    };
    f.engine(event, cx);
    assert_eq!(f.rail_mode(cx), RailMode::IDE);
    assert_eq!(edited(&f, cx).as_deref(), Some("src/main.rs"));
}

/// Kubiq shows the address of a link, and the user selects the browser. A dialog that is open stays.
#[gpui::test]
fn a_link_of_a_space_opens_in_the_browser_that_the_user_selects(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    f.mode(RailMode::SPACES, cx);
    let instance = a_board(&f, f.front, cx);
    let link = |url: &str| Event::OpenLink {
        instance,
        url: url.into(),
    };
    let asked = |cx: &mut TestAppContext| {
        f.state.read_with(cx, |app, _| match &app.workbench.file_dialog {
            Some(FileDialog::OpenUrl { url, .. }) => Some(url.clone()),
            _ => None,
        })
    };
    f.engine(link("https://a.com/1"), cx);
    assert_eq!(asked(cx).as_deref(), Some("https://a.com/1"));
    f.engine(link("https://a.com/2"), cx);
    assert_eq!(asked(cx).as_deref(), Some("https://a.com/1"));
    assert_eq!(cx.opened_url(), None);
    f.act(cx, |app, _, cx| app.answer_open_url(UrlTarget::System, cx));
    assert_eq!(cx.opened_url().as_deref(), Some("https://a.com/1"));
    assert_eq!(asked(cx), None);

    // A click on a link in a text of the space goes the same way. Another scheme does nothing.
    let space = f.state.read_with(cx, |app, cx| {
        app.spaces.hub().unwrap().read(cx).front().unwrap().clone()
    });
    for url in ["javascript:alert(1)", "https://me@a.com", "https://a.com/3"] {
        space.update(cx, |space, cx| space.follow(url, cx));
        cx.run_until_parked();
        let shown = url.ends_with('3').then_some(url);
        assert_eq!(asked(cx).as_deref(), shown, "{url}");
    }
    f.act(cx, |app, _, cx| app.answer_open_url(UrlTarget::Kubiq, cx));
    f.state.read_with(cx, |app, cx| {
        let tabs = &app.open_project(cx).unwrap().browser.tabs;
        assert!(tabs.iter().any(|tab| tab.url == "https://a.com/3"));
    });

    // An answer that is kept for the other links of Kubiq opens no link of a space. One that is kept in
    // this dialog holds for this space and this site alone.
    f.act(cx, |app, _, cx| {
        app.follow_link("", "https://b.com/", cx);
        app.toggle_url_remember(cx);
        app.answer_open_url(UrlTarget::Kubiq, cx);
    });
    f.engine(link("https://a.com/4"), cx);
    assert_eq!(asked(cx).as_deref(), Some("https://a.com/4"));
    f.act(cx, |app, _, cx| {
        app.toggle_url_remember(cx);
        app.answer_open_url(UrlTarget::System, cx);
    });
    f.engine(link("https://A.com?q=5"), cx);
    assert_eq!(asked(cx), None);
    assert_eq!(cx.opened_url().as_deref(), Some("https://A.com?q=5"));
    f.engine(link("https://a.com.evil.com/6"), cx);
    assert_eq!(asked(cx).as_deref(), Some("https://a.com.evil.com/6"));
}

/// The browser of the system opens with the yes of the user, and not before it.
#[gpui::test]
fn a_sign_in_opens_the_browser_after_the_yes(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    f.mode(RailMode::SPACES, cx);
    let instance = a_board(&f, f.front, cx);
    let space = f.state.read_with(cx, |app, cx| {
        app.spaces.hub().unwrap().read(cx).front().unwrap().clone()
    });
    let url = "https://login.a.com/authorize?state=s";
    let ask = PickAsk {
        what: PickWhat::SignIn {
            origin: "https://login.a.com".into(),
            url: Quoted(url.into()),
        },
        gives: "One sign-in.".into(),
        reason: None,
        candidates: Vec::new(),
    };
    let pick = Event::Pick {
        instance,
        pick: 1,
        ask: Box::new(ask),
    };
    f.engine(pick, cx);
    later(cx, 2000);
    assert_eq!(cx.opened_url(), None);
    f.said(cx);
    f.act(cx, |_, window, cx| {
        kubiq::ui::spaces::pick::confirm(&space, window, cx)
    });
    assert_eq!(cx.opened_url().as_deref(), Some(url));
    let (asked, _) = f.said(cx);
    let yes =
        |r: &Request| matches!(r, Request::Picked { pick: 1, chosen, .. } if chosen.0.len() == 1);
    assert!(asked.iter().any(yes));
}

/// A space says on which side it opens. The one that is written here is in the main view of the IDE.
#[gpui::test]
fn a_companion_stands_at_its_side(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    f.show(f.front, cx);
    let first = f.active(cx);
    f.read(first, "pane = \"right\"", cx);
    assert_eq!(f.panels(cx), ["space-area-right"]);
    f.mode(RailMode::IDE, cx);
    assert_eq!(f.panels(cx), ["space-area"]);

    // With a second one, each has the side that it asks for.
    let front = Some(f.front);
    f.code(cx, |code, window, cx| {
        code.open("/tmp/front/spaces/list".into(), front, window, cx)
    });
    let second = f.active(cx);
    f.read(second, "pane = \"bottom\"", cx);
    assert_eq!(f.panels(cx), ["space-area-bottom", "space-area-right"]);

    // One of another project has no tab in the IDE of this one.
    f.show(f.other, cx);
    f.state.read_with(cx, |app, cx| {
        assert_eq!(app.spaces.hub().unwrap().read(cx).open.len(), 3);
    });
    assert_eq!(f.panels(cx).len(), 2);
}

/// A package that runs as a companion is not what the user writes, so it keeps its side.
#[gpui::test]
fn a_package_keeps_its_side_in_the_ide(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    f.mode(RailMode::SPACES, cx);
    let front = Some(f.front);
    f.code(cx, |code, window, cx| {
        code.open("/registry/pods.kspace".into(), front, window, cx)
    });
    let id = f.active(cx);
    f.read(id, "pane = \"left\"", cx);
    f.mode(RailMode::IDE, cx);
    assert_eq!(f.panels(cx), ["space-area-left"]);
}

/// What the manifest of a space of the application has under `[space]`.
const APP: &str = "scope = \"app\"";

const MODES: [RailMode; 3] = [RailMode::SPACES, RailMode::IDE, RailMode::EXPLORER];

fn take(f: &Fixture, project: ProjectId, cx: &mut TestAppContext) {
    f.act(cx, |app, _, cx| app.take_project(project, cx));
    f.state
        .read_with(cx, |app, cx| assert_eq!(app.project(cx), Some(project)));
}

/// A space of the application is in view under each project, and with none.
#[gpui::test]
fn a_space_of_the_application_is_always_visible(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    f.show(f.front, cx);
    let id = f.active(cx);
    f.read(id, APP, cx);
    assert_eq!(in_front(&f, cx), (PATH.to_string(), None));
    let all = |what: &str, cx: &mut TestAppContext| {
        for mode in MODES {
            f.mode(mode, cx);
            assert_eq!(f.panels(cx), ["space-area"], "{what} {mode:?}");
        }
    };
    all("its own project", cx);
    take(&f, f.other, cx);
    all("another project", cx);
    for project in [f.front, f.other] {
        f.act(cx, |app, _, cx| app.close_project(project, true, cx));
        assert_eq!(f.open_count(cx), 1);
    }
    f.state
        .read_with(cx, |app, cx| assert_eq!(app.project(cx), None));
    all("no project", cx);
}

/// One of a project has its tab in that project only, and it closes with it.
#[gpui::test]
fn a_space_of_a_project_stays_with_it(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    f.show(f.front, cx);
    let id = f.active(cx);
    f.read(id, "", cx);
    f.mode(RailMode::IDE, cx);
    assert_eq!(f.panels(cx), ["space-area"]);
    take(&f, f.other, cx);
    f.mode(RailMode::IDE, cx);
    assert!(f.panels(cx).is_empty());
    f.mode(RailMode::SPACES, cx);
    assert!(f.panels(cx).is_empty());
    assert_eq!(f.open_count(cx), 1, "it goes on");
    let front = f.front;
    f.act(cx, |app, _, cx| app.close_project(front, true, cx));
    assert_eq!(f.open_count(cx), 0);
}

#[gpui::test]
fn a_space_of_the_application_runs_once_for_all_projects(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    f.show(f.front, cx);
    let first = f.active(cx);
    f.read(first, APP, cx);
    f.said(cx);
    let open = |project, cx: &mut TestAppContext| {
        f.code(cx, |code, window, cx| {
            code.open(PATH.into(), project, window, cx)
        })
    };
    open(Some(f.other), cx);
    open(None, cx);
    assert!(opened(&f.said(cx).0).is_empty());
    assert_eq!((f.open_count(cx), f.active(cx)), (1, first));

    // An agent of a project that is not in front brings it forward too.
    f.mode(RailMode::IDE, cx);
    f.show(f.other, cx);
    assert_eq!((f.open_count(cx), f.rail_mode(cx)), (1, RailMode::SPACES));

    // Two that ran for two projects become one when the manifest changes.
    f.read(first, "", cx);
    open(Some(f.other), cx);
    let second = f.newest(cx);
    f.read(second, "", cx);
    assert_eq!(f.open_count(cx), 2);
    f.read(first, APP, cx);
    f.read(second, APP, cx);
    assert_eq!((f.open_count(cx), f.active(cx)), (1, first));
}

/// Nobody knows what a space is before its manifest is read. Then one of the application comes to the
/// front, also when its agent works in another project.
#[gpui::test]
fn a_new_space_of_the_application_comes_to_the_front(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    f.mode(RailMode::SPACES, cx);
    let front = Some(f.front);
    f.code(cx, |code, window, cx| {
        code.open("/tmp/front/spaces/list".into(), front, window, cx)
    });
    let list = f.active(cx);
    f.read(list, "", cx);
    for (more, forward) in [("", false), (APP, true)] {
        f.show(f.other, cx);
        assert_eq!(f.active(cx), list);
        let board = f.state.read_with(cx, |app, cx| {
            app.spaces.hub().unwrap().read(cx).open.last().unwrap().0
        });
        f.read(board, more, cx);
        assert_eq!(f.active(cx) == board, forward, "{more}");
        f.event(SpacesEvent::Stop { instance: board }, cx);
    }
}

/// It is in view under each project, so an agent gets a picture of it there.
#[gpui::test]
fn a_picture_of_a_space_of_the_application_needs_no_project(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    let id = a_board(&f, f.other, cx);
    f.read(id, APP, cx);
    ready(&f, id, cx);
    let why = f.picture(id, None, cx);
    assert!(why.contains(NO_PIXELS), "{why}");
}

/// The engine reads the scope at each load, and it gets the project of the first start again.
#[gpui::test]
fn a_space_keeps_the_project_that_it_opened_in(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    f.show(f.front, cx);
    let id = f.active(cx);
    f.read(id, APP, cx);
    f.said(cx);
    f.engine(Event::Closed { instance: id }, cx);
    f.act(cx, |app, window, cx| {
        let hub = app.spaces_hub(window, cx);
        hub.update(cx, |hub, cx| hub.restart(id, cx));
    });
    let front = Some(f.front.to_string());
    assert_eq!(opened(&f.said(cx).0), [(PATH.to_string(), front)]);
    f.read(id, "", cx);
    assert_eq!(in_front(&f, cx), (PATH.to_string(), Some(f.front)));
}

/// Only the spaces of the project count for the one that stands in the main view.
#[gpui::test]
fn a_space_of_the_application_leaves_the_main_view_to_the_project(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    f.mode(RailMode::SPACES, cx);
    let front = Some(f.front);
    f.code(cx, |code, window, cx| {
        code.open("/registry/pods.kspace".into(), front, window, cx)
    });
    let pods = f.active(cx);
    f.read(pods, &format!("{APP}\npane = \"left\""), cx);
    f.show(f.front, cx);
    let board = f.active(cx);
    f.read(board, "pane = \"right\"", cx);
    assert_eq!(f.panels(cx), ["space-area-left", "space-area-right"]);
    f.mode(RailMode::IDE, cx);
    assert_eq!(f.panels(cx), ["space-area", "space-area-left"]);
}

/// A space of the application opens a file of the project in front.
#[gpui::test]
fn a_space_of_the_application_opens_a_file_of_the_project_in_front(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    f.show(f.front, cx);
    let instance = f.active(cx);
    f.read(instance, APP, cx);
    let file = || Event::OpenFile {
        instance,
        path: "src/main.rs".into(),
        line: None,
    };
    let refused = |cx: &mut TestAppContext| {
        f.state.read_with(cx, |app, cx| {
            let hub = app.spaces.hub().unwrap().read(cx);
            let console = &hub.front().unwrap().read(cx).console;
            console
                .iter()
                .any(|l| l.text.contains("open in no project"))
        })
    };
    take(&f, f.other, cx);
    f.engine(file(), cx);
    f.state
        .read_with(cx, |app, cx| assert_eq!(app.project(cx), Some(f.other)));
    assert_eq!(edited(&f, cx).as_deref(), Some("src/main.rs"));
    assert!(!refused(cx));
    for project in [f.front, f.other] {
        f.act(cx, |app, _, cx| app.close_project(project, true, cx));
    }
    f.engine(file(), cx);
    assert!(refused(cx));
}

#[gpui::test]
fn the_tools_are_one_panel_of_the_bottom_dock(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    f.show(f.front, cx);
    let id = f.active(cx);
    f.read(id, "", cx);
    let view = f.view(id, cx);
    let change = |f: fn(&mut kubiq::ui::spaces::dev::Dev), cx: &mut TestAppContext| {
        view.update(cx, |view, cx| {
            f(&mut view.dev);
            cx.notify();
        });
        cx.run_until_parked();
    };
    let tool = |cx: &mut TestAppContext| view.read_with(cx, |view, _| view.tool());
    change(|dev| dev.toggle(), cx);
    let both = ["space-area", "space-tool"];
    assert_eq!(f.panels(cx), both);
    assert_eq!(tool(cx), Tool::Console);
    let all = [
        Tool::Console,
        Tool::Inspector,
        Tool::Messages,
        Tool::Stats,
        Tool::Checks,
    ];
    assert_eq!(view.read_with(cx, |view, _| view.tools()), all);
    f.mode(RailMode::IDE, cx);
    assert_eq!(f.panels(cx), both);

    // The host gives the numbers of the Inspector when it comes in front.
    f.said(cx);
    change(|dev| dev.show(Tool::Inspector), cx);
    let inspects = |r: &Request| matches!(r, Request::Inspect { instance } if *instance == id);
    assert!(f.said(cx).0.iter().any(inspects));

    // The × takes the panel away, and it comes back with the tool that was in front.
    change(|dev| dev.show(Tool::Messages), cx);
    let kind = PanelKind::Extension("kubiq.space-tool/all".into());
    f.state.update(cx, |app, cx| app.close_ext_panel(kind, cx));
    cx.run_until_parked();
    assert_eq!(f.panels(cx), ["space-area"]);
    view.read_with(cx, |view, _| assert!(!view.dev.open));
    change(|dev| dev.toggle(), cx);
    assert_eq!((f.panels(cx).len(), tool(cx)), (2, Tool::Messages));

    // The errors are in the Console, whichever tool is in front.
    change(|dev| dev.show_errors(), cx);
    assert_eq!(tool(cx), Tool::Console);

    // A package has no Checks.
    let checks =
        |cx: &mut TestAppContext| f.state.read_with(cx, |app, _| app.spaces.has_checks(id));
    assert!(!checks(cx));
    change(|dev| dev.show(Tool::Checks), cx);
    assert_eq!(tool(cx), Tool::Checks);
    assert!(checks(cx));
    view.update(cx, |view, cx| {
        view.source = Source::Package;
        cx.notify();
    });
    assert_eq!(tool(cx), Tool::Console);
    assert_eq!(view.read_with(cx, |view, _| view.tools()), all[..4]);
}

/// The same space can run in two projects at a time, with an instance for each.
#[gpui::test]
fn a_space_runs_once_for_each_project(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    f.mode(RailMode::SPACES, cx);
    let package = "/registry/pods.kspace";
    let open = |f: &Fixture, cx: &mut TestAppContext| {
        f.code(cx, |code, window, cx| {
            let front = code.hub.read(cx).project();
            code.open(package.into(), front, window, cx)
        });
        f.active(cx)
    };
    let one = open(&f, cx);
    f.read(one, "", cx);
    take(&f, f.other, cx);
    f.mode(RailMode::SPACES, cx);
    assert!(f.panels(cx).is_empty());
    let hub = f
        .state
        .read_with(cx, |app, _| app.spaces.hub().unwrap().clone());
    assert_eq!(hub.read_with(cx, |hub, _| hub.active), None);

    let two = open(&f, cx);
    f.read(two, "", cx);
    assert_ne!(one, two);
    assert_eq!((f.open_count(cx), f.panels(cx).len()), (2, 1));
    assert_eq!(open(&f, cx), two, "the one that runs comes forward");
    assert_eq!(f.open_count(cx), 2);

    // Each project has the one that was in front there, and only that tab.
    take(&f, f.front, cx);
    f.mode(RailMode::SPACES, cx);
    assert_eq!((f.active(cx), f.panels(cx).len()), (one, 1));
    // One that closes behind leaves the one in front.
    f.event(SpacesEvent::Stop { instance: two }, cx);
    assert_eq!((f.active(cx), f.open_count(cx)), (one, 1));
}

/// The tools are of the space in front, and that is another one after a switch.
#[gpui::test]
fn the_tools_follow_the_project(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    let one = a_board(&f, f.front, cx);
    let view = f.view(one, cx);
    view.update(cx, |view, cx| {
        view.dev.toggle();
        cx.notify();
    });
    assert_eq!(f.panels(cx), ["space-area", "space-right", "space-tool"]);
    let two = a_board(&f, f.other, cx);
    assert_eq!(f.active(cx), one);
    take(&f, f.other, cx);
    f.mode(RailMode::SPACES, cx);
    assert_eq!(f.active(cx), two);
    assert_eq!(f.panels(cx), ["space-area", "space-right"]);
    take(&f, f.front, cx);
    f.mode(RailMode::SPACES, cx);
    assert_eq!(f.panels(cx).len(), 3);
}

/// The list of the running spaces has those of each project, and a click goes to the project.
#[gpui::test]
fn the_running_spaces_are_of_every_project(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    take(&f, f.other, cx);
    take(&f, f.front, cx);
    let one = a_board(&f, f.front, cx);
    let two = a_board(&f, f.other, cx);
    let clock = "/tmp/other/spaces/clock";
    let other = Some(f.other);
    f.code(cx, |code, window, cx| {
        code.open(clock.into(), other, window, cx)
    });
    let app = f.newest(cx);
    assert_eq!(f.active(cx), one);
    // Its card says the scope, but the window knows it only now.
    f.read(app, APP, cx);
    assert_eq!(f.active(cx), app);

    let scope = |id: u64, cx: &mut TestAppContext| {
        let view = f.view(id, cx);
        cx.update(|cx| kubiq::ui::spaces::hub::scope_name(view.read(cx), cx))
    };
    assert_eq!(scope(one, cx), "front");
    assert_eq!(scope(two, cx), "other");
    assert_eq!(scope(app, cx), "App");
    assert_eq!(
        f.panels(cx).iter().filter(|p| *p == "space-area").count(),
        2
    );

    let go = |id, cx: &mut TestAppContext| {
        f.act(cx, |app, window, cx| app.go_to_space(id, window, cx));
        assert_eq!(f.active(cx), id);
        assert_eq!(f.rail_mode(cx), RailMode::SPACES);
        f.state.read_with(cx, |app, cx| app.project(cx))
    };
    assert_eq!(go(two, cx), Some(f.other));
    // One of the application is there too, so the project stays.
    assert_eq!(go(app, cx), Some(f.other));
    assert_eq!(go(one, cx), Some(f.front));
}

/// The window shows the main folder of a project, and a space of it runs under a linked workspace.
#[gpui::test]
fn a_space_of_a_linked_workspace_comes_to_the_front(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    let linked = ProjectId::generate();
    cx.update(|cx| {
        let registry = cx.global_mut::<WindowRegistry>();
        let mut front = registry.project(f.front).unwrap().clone();
        front.record.workspaces.push(WorkspaceRecord {
            id: linked,
            name: "tree".into(),
            path: "/tmp/front-tree".into(),
            branch: Some("tree".into()),
            base: Some("main".into()),
            origin: WorkspaceOrigin::Created,
            binding: None,
            item: None,
        });
        registry.apply(front);
    });
    take(&f, f.front, cx);
    f.code(cx, |code, window, cx| {
        code.open("/tmp/front-tree/spaces/b".into(), Some(linked), window, cx)
    });
    let space = f.newest(cx);
    take(&f, f.other, cx);
    f.act(cx, |app, window, cx| app.go_to_space(space, window, cx));
    assert_eq!(f.active(cx), space);
    f.state
        .read_with(cx, |app, cx| assert_eq!(app.project(cx), Some(f.front)));
}

/// The space after the closed one comes to the front, also when the closed one was the first.
#[gpui::test]
fn the_next_space_follows_the_first_one(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    let one = a_board(&f, f.front, cx);
    f.code(cx, |code, window, cx| {
        code.open("/tmp/front/spaces/two".into(), Some(f.front), window, cx)
    });
    let two = f.newest(cx);
    let hub = f.state.read_with(cx, |app, _| app.spaces.hub().unwrap().clone());
    hub.update(cx, |hub, cx| {
        hub.show(one, cx);
        hub.close(one, cx);
    });
    assert_eq!(f.active(cx), two);
}

/// The scope can change at a reload, and the space in front is always one that shows.
#[gpui::test]
fn a_space_that_leaves_the_application_leaves_the_other_projects(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    f.show(f.front, cx);
    let id = f.active(cx);
    f.read(id, APP, cx);
    take(&f, f.other, cx);
    f.mode(RailMode::SPACES, cx);
    assert_eq!((f.active(cx), f.panels(cx).len()), (id, 1));
    f.read(id, "", cx);
    assert!(f.panels(cx).is_empty());
    let hub = f
        .state
        .read_with(cx, |app, _| app.spaces.hub().unwrap().clone());
    assert_eq!(hub.read_with(cx, |hub, _| hub.active), None);
}

/// The row of a space has one button, and all is in its menu.
#[gpui::test]
fn the_menu_of_a_space_has_its_commands_with_the_pinned_ones_first(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    let id = a_board(&f, f.front, cx);
    let command = |id: &str, pinned| Command {
        id: id.into(),
        title: id.into(),
        icon: None,
        key: None,
        pinned,
    };
    let commands = vec![command("sort", false), command("add", true)];
    f.engine(
        Event::Commands {
            instance: id,
            commands,
        },
        cx,
    );
    let view = f.view(id, cx);
    let ids = view.read_with(cx, |view, _| {
        let all = view.menu_commands().into_iter();
        all.map(|c| c.id.clone()).collect::<Vec<_>>()
    });
    assert_eq!(ids, ["add", "sort"]);
    // A native page under the menu goes away, and Escape closes the menu.
    view.update(cx, |view, cx| {
        view.menu = true;
        cx.notify();
        assert!(view.covered());
    });
    cx.run_until_parked();
    f.act(cx, |app, window, cx| {
        app.cancel_dialog(&kubiq::app::DialogCancel, window, cx)
    });
    view.read_with(cx, |view, _| assert!(!view.menu));
}

/// An agent makes a space and shows it while the mode of spaces is in front.
#[gpui::test]
fn a_space_that_the_list_lacks_is_looked_for_once(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    f.mode(RailMode::SPACES, cx);
    let none = |op: &WorkOp| match op {
        WorkOp::List => Some(WorkReply::List { spaces: Vec::new() }),
        _ => None,
    };
    f.serve(cx, none);
    f.show(f.front, cx);
    let lists = |ops: Vec<WorkOp>| ops.iter().filter(|op| matches!(op, WorkOp::List)).count();
    let asked = lists(f.serve(cx, none));
    assert!(asked > 0, "the list is read again");
    let id = f.active(cx);
    f.read(id, "", cx);
    assert_eq!(lists(f.serve(cx, none)), 0, "and only once");
}

/// The list of the running spaces had no way out when the last one closed.
#[gpui::test]
fn the_last_space_that_closes_leads_back_to_the_list(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    f.show(f.front, cx);
    let id = f.active(cx);
    f.read(id, "", cx);
    let place = |cx: &mut TestAppContext| {
        f.state
            .read_with(cx, |app, cx| app.spaces.shell().unwrap().read(cx).place())
    };
    f.act(cx, |app, window, cx| {
        let shell = app.spaces_shell(window, cx);
        shell.update(cx, |shell, cx| shell.go(Place::Running, cx));
    });
    assert_eq!(place(cx), Place::Running);

    // The × of its tab closes the space.
    let key = f
        .state
        .read_with(cx, |app, cx| app.space_panels(cx)[0].clone());
    f.state.update(cx, |app, cx| {
        app.close_ext_panel(PanelKind::Extension(key), cx)
    });
    cx.run_until_parked();
    assert_eq!(f.open_count(cx), 0);
    assert!(f.panels(cx).is_empty());
    assert_eq!(place(cx), Place::Home);
}

/// A space needs no project, so its tab does not need one.
#[gpui::test]
fn a_space_has_a_tab_in_a_window_with_no_project(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    let front = f.front;
    f.act(cx, |app, _, cx| app.close_project(front, true, cx));
    f.mode(RailMode::SPACES, cx);
    f.state
        .read_with(cx, |app, cx| assert_eq!(app.project(cx), None));
    f.code(cx, |code, window, cx| {
        code.open("/registry/pods.kspace".into(), None, window, cx)
    });
    let id = f.active(cx);
    f.read(id, "", cx);
    assert_eq!(f.panels(cx), ["space-area"]);
}

#[gpui::test]
fn the_spaces_of_a_project_end_when_it_leaves(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    f.show(f.front, cx);
    f.show(f.other, cx);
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

fn edit(f: &Fixture, path: &'static str, cx: &mut TestAppContext) {
    f.code(cx, |code, _, cx| code.edit("Pong".into(), path.into(), cx));
}

/// The space in front, and its project.
fn in_front(f: &Fixture, cx: &mut TestAppContext) -> (String, Option<ProjectId>) {
    f.state.read_with(cx, |app, cx| {
        let hub = app.spaces.hub().expect("a hub").read(cx);
        let view = hub.front().expect("a space").read(cx);
        (view.path.clone(), view.project)
    })
}

/// The file of the project in front that the editor of the window shows.
fn edited(f: &Fixture, cx: &mut TestAppContext) -> Option<String> {
    f.state.read_with(cx, |app, cx| {
        let open = app.open_project(cx)?;
        open.editor
            .open
            .get(open.editor.active)
            .map(|file| file.path.clone())
    })
}

/// The bug behind `D314`: an agent may write only in the folder of its project, so a space from the
/// library is written with its own folder as the project.
#[gpui::test]
fn a_space_with_a_folder_of_its_own_is_edited_as_a_project(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    f.mode(RailMode::SPACES, cx);
    added(&f, cx);
    edit(&f, OWN, cx);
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
    assert_eq!(f.rail_mode(cx), RailMode::IDE);
    assert_eq!(in_front(&f, cx), (OWN.to_string(), Some(id)));

    // The IDE has the module that the space starts with in its editor.
    f.serve(cx, a_folder);
    assert_eq!(edited(&f, cx).as_deref(), Some("main.ts"));
    let space = f.active(cx);
    f.read(space, "", cx);
    assert_eq!(f.panels(cx), ["space-area"]);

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
    assert_eq!(f.rail_mode(cx), RailMode::IDE);
    assert_eq!(f.panels(cx), ["space-area"]);
    assert_eq!(edited(&f, cx).as_deref(), Some("main.ts"));

    // The second time the project is known, so the window only goes there.
    let front = f.front;
    f.act(cx, |app, _, cx| app.activate_project(front, cx));
    edit(&f, OWN, cx);
    assert!(added(&f, cx).is_empty());
    assert_eq!(in_front(&f, cx).1, Some(id));
}

#[gpui::test]
fn a_space_of_the_project_is_edited_in_that_project(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    f.mode(RailMode::SPACES, cx);
    edit(&f, PATH, cx);
    assert!(added(&f, cx).is_empty());
    assert_eq!(f.rail_mode(cx), RailMode::IDE);
    assert_eq!(in_front(&f, cx), (PATH.to_string(), Some(f.front)));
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
    assert_eq!(in_front(&f, cx), (path, Some(f.other)));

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
    edit(&f, OWN, cx);
    let now = f.state.read_with(cx, |app, cx| app.project(cx));
    assert_eq!(now, Some(id), "it moved to this window");
    assert_eq!(in_front(&f, cx), (OWN.to_string(), Some(id)));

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
            code.confirm(cx);
        });
    });
    let (asked, _) = f.said(cx);
    let publishes =
        |r: &Request| matches!(r, Request::Work { op, .. } if matches!(op, WorkOp::Publish { .. }));
    assert!(!asked.iter().any(publishes), "{asked:?}");
}

#[gpui::test]
fn a_publish_waits_for_files_that_are_not_saved(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    f.mode(RailMode::SPACES, cx);
    f.serve(cx, a_folder);
    let asks = |file: &'static str, cx: &mut TestAppContext| {
        let front = Some(f.front);
        f.code(cx, |code, _, cx| {
            code.hub
                .update(cx, |hub, _| hub.unsaved = [file.into()].into());
            code.publish("Board", PATH.into(), front, cx);
        });
        let (asked, _) = f.said(cx);
        asked
            .iter()
            .any(|r| matches!(r, Request::Work { op, .. } if matches!(op, WorkOp::Next { .. })))
    };
    assert!(!asks("/tmp/front/spaces/board/main.ts", cx));
    assert!(asks("/tmp/front/spaces/boards/main.ts", cx));
}

/// The host says each new project to every window.
#[gpui::test]
fn only_its_own_folder_answers_a_space_that_is_to_be_edited(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    f.mode(RailMode::SPACES, cx);
    edit(&f, OWN, cx);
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
    assert_eq!(in_front(&f, cx), (OWN.to_string(), Some(id)));
}

#[gpui::test]
fn a_publish_shows_how_far_it_is_and_can_be_cancelled(cx: &mut TestAppContext) {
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
        code.update(cx, |code, cx| code.confirm(cx));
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

    let part = |cx: &mut TestAppContext| f.code(cx, |code, _, _| code.published());
    assert_eq!(part(cx), Some(0.0));
    let progress = Progress {
        step: Step::Test,
        done: 2,
        total: 8,
    };
    f.engine(Event::WorkProgress { ticket, progress }, cx);
    assert_eq!(part(cx), Some(0.25));

    // A cancel goes to the host once, and the dialog waits for its answer.
    f.code(cx, |code, _, cx| {
        code.cancel(cx);
        code.cancel(cx);
    });
    let (asked, _) = f.said(cx);
    let stops = |r: &&Request| matches!(r, Request::CancelWork { ticket: t } if *t == ticket);
    assert_eq!(asked.iter().filter(stops).count(), 1);
    assert!(asks(cx));
    let result = Ok(WorkReply::Cancelled);
    f.engine(Event::Work { ticket, result }, cx);
    assert!(!asks(cx));
    assert_eq!(part(cx), None);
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

/// The host starts the agents of a space, so the window did not ask for either of these.
#[gpui::test]
fn the_agents_of_a_space_come_as_a_tab_or_only_in_the_lists(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    f.mode(RailMode::SPACES, cx);
    let (_, looks) = f.said(cx);
    let look = looks.last().expect("the window says what it shows");
    assert_eq!(look.open.first(), Some(&f.front));
    let session = look.session.expect("the session of the window");
    for (headless, name) in [(true, "Board: quiet"), (false, "Board: loud")] {
        let agent = AgentId::generate();
        f.event(SpacesEvent::Agent { agent, headless }, cx);
        let record = WorkAgent {
            id: agent,
            session,
            task: None,
            parent: None,
            name: "claude".into(),
            summary: None,
            title: Some(name.into()),
            definition: None,
            activity: Activity::Thinking,
            branch: String::new(),
            tokens: 0.0,
            harness: "Claude Code".into(),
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
        };
        let session = WorkSession {
            id: session,
            name: "front".into(),
            branch: String::new(),
            worktree: false,
        };
        let started = Message::ConversationStarted {
            project_id: f.front,
            agent: Box::new(record),
            session,
            accepts_input: true,
        };
        f.host.send(To::Everyone, started);
        cx.run_until_parked();
        let (listed, live, tab) = f.state.read_with(cx, |app, cx| {
            let open = app.open_project(cx).unwrap();
            let named = |a: &WorkAgent| a.id == agent && a.title.as_deref() == Some(name);
            (
                open.work.agents.iter().any(named),
                open.agents.live.contains(&agent),
                open.chats.iter().any(|tab| tab.attached == Some(agent)),
            )
        });
        assert!(listed && live, "{name} is in the lists");
        assert_eq!(tab, !headless, "{name}");
    }
}
