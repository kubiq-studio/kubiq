//! The switches of spaces in the settings, and the form over `space.toml`: what each one writes.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use chrono::Utc;
use gpui::{
    AppContext as _, Bounds, Context, Entity, IntoElement, Modifiers, Pixels, Render, ScrollDelta,
    ScrollWheelEvent, TestAppContext, VisualTestContext, Window, WindowHandle, point, px, size,
};
use gpui_component::Root;
use gpui_component::input::InputEvent;
use kubiq::app::{AppState, BusHub};
use kubiq::ext::settings::{SectionCtx, spec};
use kubiq::ext::{SlotId, ids};
use kubiq::state::WindowRegistry;
use kubiq::ui::sink::project::Form;
use kubiq::ui::spaces::editor::SourceEditor;
use kubiq::ui::spaces::manifest::ManifestForm;
use kubiq_proto::bus::{self, FromClient, To};
use kubiq_proto::ids::ProjectId;
use kubiq_proto::messages::Message;
use kubiq_proto::projects::{ProjectHealth, ProjectRecord, ProjectSnapshot};
use kubiq_proto::settings::{HostSettings, SettingsLayer};
use kubiq_proto::spaces::{
    Event, Listed, Request, SpaceSettings, SpacesEvent, SpacesRequest, WorkOp, WorkReply,
    manifest_edit::diagnose, scopes::wanted,
};
use kubiq_spaces::work::{FileInfo, Files, Kind, Text};

const PATH: &str = "/tmp/front/spaces/board";
const TOML: &str = r#"manifest = 1

[space]
id = "a.board" # the id of the board
name = "Board"
version = "0.1.0"
api = "0.3"

# the tracker
[permissions.http]
hosts = ["api.example.com"]
"#;

struct Fixture {
    state: Entity<AppState>,
    window: WindowHandle<Root>,
    host: bus::HostEnd,
    front: ProjectId,
}

impl Fixture {
    fn open(cx: &mut TestAppContext) -> Self {
        let project = a_project("front");
        let front = project.record.id;
        let (hub, host) = bus::hub();
        cx.update(|cx| {
            gpui_component::init(cx);
            kubiq::theme::set_mode(kubiq::app::boot_theme(), cx);
            BusHub::install(hub, cx);
            WindowRegistry::install(cx);
            cx.global_mut::<WindowRegistry>().apply(project);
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
        }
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

    /// What the window said since the last call.
    fn said(&self, cx: &mut TestAppContext) -> Vec<Message> {
        cx.run_until_parked();
        let mut said = Vec::new();
        while let Ok(event) = self.host.recv_timeout(Duration::from_millis(20)) {
            if let FromClient::Said { message, .. } = event {
                said.push(message);
            }
        }
        said
    }

    /// The rules in the last settings that the window sent to the host.
    fn written(&self, cx: &mut TestAppContext) -> Option<SpaceSettings> {
        let said = self.said(cx).into_iter().rev();
        let mut blobs = said.filter_map(|message| match message {
            Message::SetSettings {
                layer: SettingsLayer::Host,
                value,
            } => Some(value),
            _ => None,
        });
        let host: HostSettings = serde_json::from_str(&blobs.next()?).expect("host settings");
        Some(host.spaces)
    }

    /// Answer every question about files that the window asked, until it asks no more.
    fn serve(&self, cx: &mut TestAppContext, answer: impl Fn(&WorkOp) -> Option<WorkReply>) {
        // An answer passes through a thread of the bus, so one quiet look is not the end.
        let mut quiet = 0;
        while quiet < 5 {
            let asked = self.said(cx).into_iter().filter_map(|message| {
                let Message::Spaces(SpacesRequest::Engine { request }) = message else {
                    return None;
                };
                match *request {
                    Request::Work { ticket, op, .. } => Some((ticket, op)),
                    _ => None,
                }
            });
            let asked: Vec<_> = asked.collect();
            quiet = if asked.is_empty() { quiet + 1 } else { 0 };
            for (ticket, op) in asked {
                let Some(reply) = answer(&op) else { continue };
                let event = Box::new(Event::Work {
                    ticket,
                    result: Ok(reply),
                });
                let event = Message::SpacesEvent(SpacesEvent::Engine { event });
                self.host.send(To::Everyone, event);
            }
            cx.run_until_parked();
            // The hub waits a frame between two batches.
            cx.executor().advance_clock(Duration::from_millis(100));
            cx.run_until_parked();
        }
    }

    /// The editor of an open space, with its manifest in front.
    fn editor(&self, text: &'static str, editable: bool, cx: &mut TestAppContext) -> Editing {
        let (path, project) = (PATH.to_string(), self.front);
        self.act(cx, |app, window, cx| {
            app.show_space(path, project, window, cx)
        });
        let answer = move |op: &WorkOp| a_folder(op, text, editable);
        self.serve(cx, answer);
        // The code is in view only when the user asks for it.
        self.act(cx, |app, window, cx| {
            let code = app.spaces_shell(window, cx).read(cx).code.clone();
            code.update(cx, |code, cx| code.open(PATH.into(), true, window, cx));
        });
        self.serve(cx, answer);
        let editor = self.act(cx, |app, window, cx| {
            let shell = app.spaces_shell(window, cx).read(cx);
            let id = app.spaces.hub().unwrap().read(cx).active.unwrap();
            shell.code.read(cx).editor(id).expect("an editor").clone()
        });
        editor.update(cx, |editor, cx| {
            editor.open("space.toml".into(), cx);
            editor.show_form(true, cx);
        });
        self.serve(cx, answer);
        // A window of its own shows the same form, so the test has it in hand.
        let of = editor.clone();
        let held: Rc<RefCell<Option<Entity<ManifestForm>>>> = Rc::default();
        let taken = held.clone();
        let window = cx.add_window(move |window, cx| {
            let form = cx.new(|cx| ManifestForm::new(&of, cx));
            *taken.borrow_mut() = Some(form.clone());
            Root::new(form, window, cx)
        });
        cx.run_until_parked();
        let form = held.borrow_mut().take().expect("a form");
        Editing {
            editor,
            form,
            window,
        }
    }
}

struct Editing {
    editor: Entity<SourceEditor>,
    form: Entity<ManifestForm>,
    window: WindowHandle<Root>,
}

impl Editing {
    fn text(&self, cx: &mut TestAppContext) -> String {
        let text = self.editor.read_with(cx, |e, cx| e.manifest_text(cx));
        text.expect("the manifest is open")
    }

    /// Put a text into a field, without the commit.
    fn fill(&self, key: &str, text: &str, cx: &mut TestAppContext) {
        let input = self.form.read_with(cx, |f, _| f.input(key).cloned());
        let input = input.unwrap_or_else(|| panic!("no field `{key}`"));
        let done = self.window.update(cx, |_, window, cx| {
            input.update(cx, |input, cx| {
                input.set_value(text.to_string(), window, cx)
            })
        });
        done.expect("the window is there");
        cx.run_until_parked();
    }

    /// The user leaves a field.
    fn leave(&self, key: &str, cx: &mut TestAppContext) {
        let input = self.form.read_with(cx, |f, _| f.input(key).cloned());
        let input = input.expect("a field");
        input.update(cx, |_, cx| cx.emit(InputEvent::Blur));
        cx.run_until_parked();
    }

    fn enter(&self, key: &str, text: &str, cx: &mut TestAppContext) {
        self.fill(key, text, cx);
        self.leave(key, cx);
    }
}

fn a_folder(op: &WorkOp, manifest: &str, editable: bool) -> Option<WorkReply> {
    let file = |path: &str| FileInfo {
        path: path.into(),
        dir: false,
        size: 1,
        text: true,
    };
    Some(match op {
        WorkOp::List => WorkReply::List { spaces: Vec::new() },
        WorkOp::Files { .. } => WorkReply::Files(Files {
            kind: if editable {
                Kind::Project
            } else {
                Kind::Package
            },
            editable,
            entry: Some("main.ts".into()),
            files: vec![file("main.ts"), file("space.toml")],
            more: false,
        }),
        WorkOp::Read { file, .. } => WorkReply::Text(Text {
            text: match file.as_str() {
                "space.toml" => manifest.into(),
                _ => String::new(),
            },
            hash: "h1".into(),
        }),
        WorkOp::Check { .. } => WorkReply::Checked(Default::default()),
        _ => return None,
    })
}

/// A space of the list, with the manifest [`TOML`].
fn listed() -> Listed {
    let seen = diagnose(TOML);
    let manifest = seen.manifest.expect("the manifest reads");
    Listed {
        path: PATH.into(),
        id: manifest.space.id.clone(),
        name: manifest.space.name.clone(),
        description: "A board".into(),
        icon: None,
        version: manifest.space.version.clone(),
        asks: seen.asks,
        scopes: wanted(&manifest).into_iter().collect(),
        manifest: Some(Box::new(manifest)),
        signer: Some("0123456789abcdef0123456789abcdef".into()),
        error: None,
        kind: Kind::Project,
        editable: true,
        forgettable: false,
    }
}

fn broken() -> Listed {
    Listed {
        path: "/tmp/front/spaces/broken".into(),
        id: String::new(),
        name: "broken".into(),
        manifest: None,
        error: Some("space.name is empty.".into()),
        ..listed()
    }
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

/// One settings section, alone in a window.
struct Page {
    app: Entity<AppState>,
    section: SlotId,
    project: Option<ProjectId>,
}

impl Render for Page {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (section, project) = (spec(self.section).expect("a section"), self.project);
        // The page reads the state and makes its listeners on the same entity, as the overlay does.
        self.app.update(cx, |app, cx| {
            let ctx = SectionCtx {
                app,
                form: Form::Live,
                project,
            };
            (section.render)(&ctx, window, cx)
        })
    }
}

/// Where on a switch the pointer goes. The first option is Default, and the last one is Off.
#[derive(Clone, Copy)]
enum At {
    First,
    Middle,
    Last,
}

struct Shown {
    window: WindowHandle<Page>,
}

impl Fixture {
    fn page(
        &self,
        section: SlotId,
        project: Option<ProjectId>,
        spaces: Vec<Listed>,
        cx: &mut TestAppContext,
    ) -> Shown {
        self.act(cx, |app, _, _| {
            let page = &mut app.workbench.settings.spaces;
            page.listed = Some(Ok(spaces));
            page.expanded = Some(PATH.into());
        });
        self.said(cx);
        let app = self.state.clone();
        let window = cx.add_window(move |_, cx| {
            cx.observe(&app, |_, _, cx| cx.notify()).detach();
            Page {
                app,
                section,
                project,
            }
        });
        let shown = Shown { window };
        shown.view(cx).simulate_resize(size(px(1200.), px(900.)));
        cx.run_until_parked();
        shown
    }
}

impl Shown {
    fn view(&self, cx: &mut TestAppContext) -> VisualTestContext {
        VisualTestContext::from_window(self.window.into(), cx)
    }

    fn bounds(&self, id: &str, cx: &mut TestAppContext) -> Option<Bounds<Pixels>> {
        self.view(cx).debug_bounds(id.to_string().leak())
    }

    fn click(&self, id: &str, at: At, cx: &mut TestAppContext) {
        let mut view = self.view(cx);
        let id: &'static str = id.to_string().leak();
        let mut bounds = view.debug_bounds(id);
        for _ in 0..60 {
            if bounds.is_some_and(|b| b.top() > px(60.) && b.bottom() < px(400.)) {
                break;
            }
            let down = !bounds.is_some_and(|b| b.top() <= px(60.));
            view.simulate_event(ScrollWheelEvent {
                position: point(px(300.), px(200.)),
                delta: ScrollDelta::Pixels(point(px(0.), px(if down { -120. } else { 60. }))),
                ..Default::default()
            });
            view.run_until_parked();
            let next = view.debug_bounds(id);
            if next.is_some() && next == bounds {
                break;
            }
            bounds = next;
        }
        let bounds = bounds.unwrap_or_else(|| panic!("`{id}` is not on the page"));
        let x = match at {
            At::First => bounds.left() + px(8.),
            At::Middle => bounds.center().x,
            At::Last => bounds.right() - px(8.),
        };
        view.simulate_click(point(x, bounds.center().y), Modifiers::default());
        view.run_until_parked();
    }
}

#[gpui::test]
fn the_switch_of_the_application_writes_only_an_off(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    let page = f.page(ids::SPACES_APP, None, vec![listed()], cx);

    page.click("app-spaces-run", At::Middle, cx);
    let rules = f.written(cx).expect("the settings were written");
    assert_eq!(rules.app.enabled, Some(false));
    assert!(rules.projects.is_empty());
    page.click("app-spaces-run", At::Middle, cx);
    assert_eq!(f.written(cx).expect("written").app.enabled, None);

    page.click("app-spaces-scope-http", At::Middle, cx);
    let rules = f.written(cx).expect("written");
    assert_eq!(rules.app.scopes.get("http"), Some(&false));
}

#[gpui::test]
fn default_takes_the_rule_of_a_project_away(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    let page = f.page(ids::PROJECT_SPACES, Some(f.front), vec![listed()], cx);

    page.click("project-spaces-run", At::Last, cx);
    let rules = f.written(cx).expect("the settings were written");
    assert_eq!(rules.projects[&f.front].enabled, Some(false));
    assert_eq!(rules.app, Default::default());

    page.click("project-spaces-run", At::First, cx);
    let rules = f.written(cx).expect("written");
    let left = rules.projects.get(&f.front);
    assert!(left.is_none_or(|rules| rules.enabled.is_none()));
}

#[gpui::test]
fn a_part_can_be_off_for_one_space(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    let page = f.page(ids::SPACES_APP, None, vec![listed(), broken()], cx);

    let scope = format!("app-spaces-space-{PATH}-scope-http");
    page.click(&scope, At::Last, cx);
    let rules = f.written(cx).expect("the settings were written");
    assert_eq!(rules.app.spaces["a.board"].scopes.get("http"), Some(&false));
    assert!(rules.app.scopes.is_empty(), "the other spaces keep it");

    page.click(&scope, At::First, cx);
    let rules = f.written(cx).expect("written");
    let left = rules.app.spaces.get("a.board");
    assert!(left.is_none_or(|rule| rule.scopes.is_empty()));

    // A space that does not load has an error, and no switch.
    let run = |path: &str| format!("app-spaces-space-{path}-run");
    assert!(page.bounds(&run(PATH), cx).is_some());
    assert!(page.bounds(&run(&broken().path), cx).is_none());
}

#[gpui::test]
fn a_section_asks_for_the_list_when_it_comes_on_screen(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    f.said(cx);
    f.act(cx, |app, _, cx| {
        let ask = spec(ids::SPACES_APP).and_then(|s| s.on_show).unwrap();
        ask(app, cx)
    });
    f.serve(cx, |op| match op {
        WorkOp::List => Some(WorkReply::List {
            spaces: vec![listed()],
        }),
        _ => None,
    });
    f.state.read_with(cx, |app, _| {
        let page = &app.workbench.settings.spaces;
        assert!(!page.loading);
        let spaces = page.listed.as_ref().unwrap().as_ref().unwrap();
        assert_eq!(spaces[0].id, "a.board");
    });
}

#[gpui::test]
fn an_edit_in_the_form_keeps_the_comments(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    let edit = f.editor(TOML, true, cx);
    assert!(edit.form.read_with(cx, |form, _| form.is_live()));

    // Nothing is written while the user types.
    edit.fill("space/name", "The board", cx);
    assert_eq!(edit.text(cx), TOML);
    edit.leave("space/name", cx);
    let text = TOML.replace("\"Board\"", "\"The board\"");
    assert_eq!(edit.text(cx), text);

    // One more host, and the field for the next one is empty again.
    let add = "permissions/http/hosts/add";
    edit.enter(add, "*.example.org", cx);
    let text = edit.text(cx);
    assert!(
        text.contains("\"api.example.com\", \"*.example.org\""),
        "{text}"
    );
    assert!(text.contains("# the tracker") && text.contains("# the id of the board"));
    let input = edit
        .form
        .read_with(cx, |f, _| f.input(add).cloned())
        .unwrap();
    assert_eq!(input.read_with(cx, |i, _| i.value().to_string()), "");

    // An empty entry goes.
    edit.enter("permissions/http/hosts/[0]", "", cx);
    assert!(!edit.text(cx).contains("api.example.com"));
}

#[gpui::test]
fn a_bad_id_is_a_problem_of_the_form(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    let edit = f.editor(TOML, true, cx);
    edit.enter("space/id", "Not An Id", cx);
    edit.form.read_with(cx, |form, _| {
        let problem = form.problems().first().expect("a problem");
        assert!(problem.text.contains("space.id"), "{}", problem.text);
        assert_eq!(problem.line, 4);
        assert!(form.is_live(), "the user can correct it here");
    });

    // A number that is none stays in the field, and the file does not change.
    edit.enter("space/id", "a.board", cx);
    let text = edit.text(cx);
    edit.enter("limits/memory_mb", "much", cx);
    assert_eq!(edit.text(cx), text);
    edit.enter("limits/memory_mb", "128", cx);
    assert!(edit.text(cx).contains("memory_mb = 128"));
}

#[gpui::test]
fn what_the_user_will_be_asked_follows_the_text(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    let edit = f.editor(TOML, true, cx);
    let asks = |cx: &mut TestAppContext| edit.form.read_with(cx, |form, _| form.asks().to_vec());
    let before = asks(cx).len();
    assert!(before > 0);

    let text = format!("{TOML}\n[[permissions.fs]]\nroot = \"$project\"\n");
    let done = edit.window.update(cx, |_, window, cx| {
        let editor = edit.editor.clone();
        editor.update(cx, |e, cx| e.set_manifest_text(text, window, cx))
    });
    done.expect("the window is there");
    cx.run_until_parked();
    assert!(asks(cx).len() > before);

    // A text that does not read leaves the form as it was, to look at.
    let done = edit.window.update(cx, |_, window, cx| {
        let editor = edit.editor.clone();
        editor.update(cx, |e, cx| e.set_manifest_text("[space".into(), window, cx))
    });
    done.expect("the window is there");
    cx.run_until_parked();
    edit.form.read_with(cx, |form, _| {
        assert!(!form.is_live());
        assert!(!form.problems().is_empty());
        assert!(form.input("space/id").is_some());
    });
}

#[gpui::test]
fn the_manifest_of_a_package_is_read_only(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    let edit = f.editor(TOML, false, cx);
    assert!(!edit.form.read_with(cx, |form, _| form.is_live()));
    edit.enter("space/name", "Mine", cx);
    assert_eq!(edit.text(cx), TOML);
}
