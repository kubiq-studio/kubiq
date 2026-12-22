//! API mode's interface state: the tab's key, the environments merged over the sources, the form and
//! the text over `edit`, a late answer, and the wire of one tab in a real window.

use std::cell::RefCell;
use std::rc::Rc;

use chrono::Utc;
use gpui::{AppContext as _, Entity, TestAppContext, WindowHandle};
use gpui_component::Root;
use kubiq::app::{AppState, BusHub};
use kubiq::state::api::body::{self, BodyKind};
use kubiq::state::api::tab::{ApiTab, Doc, FileLoad, Outcome};
use kubiq::state::api::widgets::Table;
use kubiq::state::api::{
    ApiDialog, ApiState, Node, api_key, file_from_key, moved_path, source_from,
};
use kubiq::state::dock::{PanelKind, Region};
use kubiq::state::{RailMode, WindowRegistry, prefs};
use kubiq_http::edit::{Edit, Field};
use kubiq_http::model::{Auth, Pair, ParamKind};
use kubiq_proto::api::{
    ApiEnvironment, ApiEvent, ApiFile, ApiNode, ApiRequest, ApiSource, ApiTree, CollectionPlace,
    Exchange, ItemKind, Layer, OpenedFile, ResponseView, SaveRefusal, SendFailure, SentView,
    VariableView,
};
use kubiq_proto::bus::{self, FromClient};
use kubiq_proto::ids::{ApiSendId, ApiSourceId, ProjectId};
use kubiq_proto::messages::Message;
use kubiq_proto::projects::{ProjectHealth, ProjectRecord, ProjectSnapshot, Scope};

const LOGIN: &str = r#"info:
  name: Login
  type: http
http:
  method: POST
  url: "{{base_url}}/login"
  headers:
    - name: Accept
      value: application/json # always
  body:
    type: json
    data: '{ "user": "me" }'
"#;

fn file(path: &str) -> ApiFile {
    ApiFile {
        source: ApiSourceId::generate(),
        path: path.to_string(),
    }
}

fn opened(text: &str, revision: &str) -> OpenedFile {
    OpenedFile {
        text: text.to_string(),
        revision: revision.to_string(),
    }
}

fn login() -> ApiTab {
    let mut tab = ApiTab::new(file("login.yml"));
    tab.opened(Ok(opened(LOGIN, "1")));
    tab
}

fn source(name: &str) -> ApiSource {
    ApiSource {
        id: ApiSourceId::generate(),
        name: name.to_string(),
        collection: CollectionPlace::Folder {
            path: name.to_string(),
        },
    }
}

fn environment(name: &str, protected: bool) -> ApiEnvironment {
    ApiEnvironment {
        name: name.to_string(),
        path: format!("environments/{name}.yml"),
        protected,
        verify_off: false,
        ca_file: None,
        secrets: vec![("password".to_string(), false)],
        problem: None,
    }
}

fn node(path: &str, kind: ItemKind, children: Vec<ApiNode>) -> ApiNode {
    ApiNode {
        path: path.to_string(),
        name: path.to_string(),
        kind,
        method: (kind == ItemKind::Http).then(|| "GET".to_string()),
        problem: None,
        children,
    }
}

fn tree(source: ApiSourceId, environments: Vec<ApiEnvironment>) -> ApiTree {
    ApiTree {
        source,
        items: vec![
            node(
                "users",
                ItemKind::Folder,
                vec![node("users/list.yml", ItemKind::Http, Vec::new())],
            ),
            node("login.yml", ItemKind::Http, Vec::new()),
        ],
        environments,
        problem: None,
    }
}

fn exchange(body: &str) -> Box<Exchange> {
    Box::new(Exchange {
        sent: SentView::default(),
        response: ResponseView {
            status: 200,
            headers: vec![Pair::new("content-type", "application/json")],
            body: body.as_bytes().to_vec(),
            size: body.len() as u64,
            ..Default::default()
        },
    })
}

#[test]
fn a_key_names_its_source_and_its_path() {
    let file = file("users/a: b.yml");
    let key = api_key(&file);
    assert_eq!(file_from_key(&key), Some(file));
    for other in ["store:01J0:x", "api:nope:x.yml", "api:", "login.yml"] {
        assert_eq!(file_from_key(other), None, "{other}");
    }
    let kind = PanelKind::ApiRequest(key.clone());
    assert_eq!(kind.api_key(), Some(key.as_str()));
    assert_eq!(kind.home(), Region::Centre);
}

#[test]
fn an_item_in_a_moved_folder_follows_it() {
    assert_eq!(moved_path("a/x.yml", "a", "b").as_deref(), Some("b/x.yml"));
    assert_eq!(moved_path("a", "a", "b").as_deref(), Some("b"));
    assert_eq!(moved_path("ab/x.yml", "a", "b"), None);
}

#[test]
fn environments_merge_by_name_and_one_protected_marks_the_name() {
    let (a, b) = (source("a"), source("b"));
    let mut api = ApiState::default();
    api.take_sources(vec![a.clone(), b.clone()]);
    api.trees.insert(
        a.id,
        tree(
            a.id,
            vec![environment("dev", false), environment("prod", false)],
        ),
    );
    api.trees
        .insert(b.id, tree(b.id, vec![environment("prod", true)]));
    let merged: Vec<(String, bool)> = api
        .environments()
        .into_iter()
        .map(|choice| (choice.name, choice.protected))
        .collect();
    assert_eq!(
        merged,
        [("dev".to_string(), false), ("prod".to_string(), true)]
    );
}

#[test]
fn a_shut_folder_hides_its_requests_and_a_reveal_opens_it() {
    let a = source("a");
    let mut api = ApiState::default();
    api.take_sources(vec![a.clone()]);
    api.trees
        .insert(a.id, tree(a.id, vec![environment("dev", false)]));
    let request = ApiFile {
        source: a.id,
        path: "users/list.yml".to_string(),
    };
    let shows = |api: &ApiState| {
        api.rows()
            .iter()
            .any(|row| row.node == Node::Request(request.clone()))
    };
    assert!(!shows(&api));
    api.reveal(&request);
    assert!(shows(&api));
    assert_eq!(api.quick_entries().len(), 2);
}

#[test]
fn a_form_change_keeps_the_rest_of_the_text() {
    let mut tab = login();
    assert!(!tab.dirty());
    assert!(tab.edit(&tab.field(Field::Method("PUT".to_string()))));
    assert!(tab.dirty());
    assert!(tab.text.contains("method: PUT"));
    assert!(tab.text.contains("application/json # always"));
    assert_eq!(tab.request().unwrap().method, "PUT");
}

#[test]
fn a_text_change_reaches_the_form_and_a_broken_text_is_kept() {
    let mut tab = login();
    tab.set_text(LOGIN.replace("Login", "Sign in"));
    assert_eq!(tab.title(), "Sign in");
    tab.set_text("http: [".to_string());
    assert!(matches!(tab.doc, Doc::Broken(_)));
    assert!(!tab.edit(&Edit::Auth(Auth::None)));
    assert_eq!(tab.text, "http: [");
    assert!(tab.error.is_some());
}

#[test]
fn an_example_edit_leaves_the_request_alone() {
    let mut tab = login();
    assert!(tab.add_example());
    assert_eq!(tab.example, Some(0));
    assert!(tab.edit(&tab.field(Field::Method("DELETE".to_string()))));
    assert_eq!(tab.request().unwrap().method, "POST");
    assert_eq!(tab.shown().unwrap().method, "DELETE");
}

#[test]
fn a_changed_file_asks_only_a_tab_with_changes() {
    let newer = LOGIN.replace("POST", "PATCH");
    let mut clean = login();
    clean.opened(Ok(opened(&newer, "2")));
    assert!(clean.conflict.is_none());
    assert_eq!(clean.request().unwrap().method, "PATCH");

    let mut dirty = login();
    dirty.edit(&dirty.field(Field::Method("PUT".to_string())));
    dirty.saving = Some(dirty.text.clone());
    dirty.save_answered(Err(SaveRefusal::Changed(opened(&newer, "2"))));
    assert!(dirty.conflict.is_some());
    assert_eq!(dirty.request().unwrap().method, "PUT", "the text is kept");
}

#[test]
fn an_answer_to_an_older_send_is_dropped() {
    let mut tab = login();
    let send = |tab: &mut ApiTab| {
        let id = ApiSendId::generate();
        tab.running = Some(kubiq::state::api::tab::Running {
            id,
            spec: tab.spec(None),
            confirmed: false,
            started: std::time::Instant::now(),
        });
        id
    };
    let old = send(&mut tab);
    let new = send(&mut tab);
    let answer = || {
        let exchange = exchange("{\"a\":1}");
        let view = body::prepare(&exchange.response);
        Ok((exchange, view))
    };
    assert!(!tab.done(old, answer()));
    assert!(tab.running.is_some() && tab.outcome.is_none());
    assert!(tab.done(new, answer()));
    assert!(matches!(tab.outcome, Some(Outcome::Answered { .. })));
    assert!(matches!(tab.on_screen().unwrap().1.kind, BodyKind::Json(_)));
    assert!(!tab.done(new, Err(SendFailure::Cancelled)));
}

#[test]
fn a_refusal_ends_every_request_that_waits() {
    let mut tab = login();
    tab.running = Some(kubiq::state::api::tab::Running {
        id: ApiSendId::generate(),
        spec: tab.spec(None),
        confirmed: false,
        started: std::time::Instant::now(),
    });
    tab.saving = Some(tab.text.clone());
    let mut waiting = ApiTab::new(file("other.yml"));
    waiting.load = FileLoad::Loading;
    let mut api = ApiState {
        tabs: vec![tab, waiting],
        ..Default::default()
    };
    api.refused("Not on a drone.".to_string());
    let tab = &api.tabs[0];
    assert!(tab.running.is_none() && tab.saving.is_none());
    assert!(matches!(
        &tab.outcome,
        Some(Outcome::Failed { failure: SendFailure::Failed(why), .. }) if why == "Not on a drone."
    ));
    assert!(matches!(api.tabs[1].load, FileLoad::Failed(_)));
}

#[test]
fn a_source_needs_a_name_and_a_folder() {
    let id = ApiSourceId::generate();
    assert!(source_from(id, " ", false, "api").is_err());
    assert!(source_from(id, "Users", false, "").is_err());
    let internal = source_from(id, " Users ", true, "").unwrap();
    assert_eq!(internal.name, "Users");
    assert_eq!(internal.collection, CollectionPlace::Internal);
}

// ── A window ────────────────────────────────────────────────────────

struct Fixture {
    state: Entity<AppState>,
    window: WindowHandle<Root>,
    project: ProjectId,
    host: bus::HostEnd,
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
            project,
            host,
        }
    }

    fn act(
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

    fn event(&self, event: ApiEvent, cx: &mut TestAppContext) {
        self.host.send(
            bus::To::Everyone,
            Message::ApiEvent {
                project_id: self.project,
                event: Box::new(event),
            },
        );
        cx.run_until_parked();
    }

    /// Every message the window sent since the last call.
    fn said(&self) -> Vec<Message> {
        let mut said = Vec::new();
        while let Ok(event) = self.host.recv_timeout(std::time::Duration::from_millis(50)) {
            if let FromClient::Said { message, .. } = event {
                said.push(message);
            }
        }
        said
    }

    fn asked(&self) -> Vec<ApiRequest> {
        self.said()
            .into_iter()
            .filter_map(|message| match message {
                Message::Api { request, .. } => Some(*request),
                _ => None,
            })
            .collect()
    }

    /// API mode with one source and its login request open.
    fn with_login(&self, cx: &mut TestAppContext) -> ApiFile {
        let source = source("shop");
        let id = source.id;
        self.act(cx, |state, _, cx| state.set_rail_mode(RailMode::API, cx));
        self.event(ApiEvent::Sources(vec![source]), cx);
        self.event(
            ApiEvent::Tree(tree(
                id,
                vec![environment("dev", false), environment("prod", true)],
            )),
            cx,
        );
        let file = ApiFile {
            source: id,
            path: "login.yml".to_string(),
        };
        let open = file.clone();
        self.act(cx, move |state, _, cx| state.open_api_file(open, cx));
        self.event(
            ApiEvent::Opened {
                file: file.clone(),
                result: Ok(opened(LOGIN, "1")),
            },
            cx,
        );
        file
    }

    fn keys(&self, keys: &str, cx: &mut TestAppContext) {
        cx.simulate_keystrokes(self.window.into(), keys);
        cx.run_until_parked();
    }

    /// Give a tab that is open its own keys, and the keyboard.
    fn with_keys(&self, key: &str, cx: &mut TestAppContext) {
        cx.update(|cx| cx.bind_keys(kubiq::ui::api::key_bindings()));
        let focus = self.tab(key, cx, |tab| tab.widgets.as_ref().unwrap().focus.clone());
        self.act(cx, move |_, window, cx| window.focus(&focus, cx));
    }

    fn tab<R>(&self, key: &str, cx: &mut TestAppContext, read: impl FnOnce(&ApiTab) -> R) -> R {
        self.state.read_with(cx, |state, cx| {
            read(state.api(cx).unwrap().tab(key).expect("the tab is open"))
        })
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

#[gpui::test]
fn typing_in_the_form_writes_the_text_and_save_sends_it(cx: &mut TestAppContext) {
    let fx = Fixture::open(cx);
    let file = fx.with_login(cx);
    let key = api_key(&file);
    assert!(fx.asked().contains(&ApiRequest::Open(file.clone())));

    // The form is filled from the text, and filling it changes nothing.
    let url = fx.tab(&key, cx, |tab| tab.widgets.as_ref().unwrap().url.clone());
    assert_eq!(
        url.read_with(cx, |url, _| url.value().to_string()),
        "{{base_url}}/login"
    );
    assert!(!fx.tab(&key, cx, |tab| tab.dirty()));

    let input = url.clone();
    fx.act(cx, move |_, window, cx| {
        input.update(cx, |input, cx| input.insert("x", window, cx))
    });
    let typed = url.read_with(cx, |url, _| url.value().to_string());
    assert_eq!(
        fx.tab(&key, cx, |tab| tab.request().unwrap().url.clone()),
        typed
    );
    assert!(typed.contains('x'));

    let (k, text) = (key.clone(), fx.tab(&key, cx, |tab| tab.text.clone()));
    fx.act(cx, move |state, _, cx| state.save_api_tab(&k, cx));
    assert!(fx.asked().contains(&ApiRequest::Save {
        file: file.clone(),
        text,
        base: "1".to_string(),
    }));
    fx.event(
        ApiEvent::Saved {
            file,
            result: Ok("2".to_string()),
        },
        cx,
    );
    assert!(!fx.tab(&key, cx, |tab| tab.dirty()));
}

#[gpui::test]
fn a_new_row_reaches_the_text_when_it_has_a_name(cx: &mut TestAppContext) {
    let fx = Fixture::open(cx);
    let key = api_key(&fx.with_login(cx));
    let k = key.clone();
    fx.act(cx, move |state, window, cx| {
        state.add_api_row(&k, Table::Headers, ParamKind::Query, false, window, cx)
    });
    let rows = |cx: &mut TestAppContext| {
        fx.tab(&key, cx, |tab| {
            tab.widgets.as_ref().unwrap().rows(Table::Headers).len()
        })
    };
    assert_eq!(rows(cx), 2);
    assert!(!fx.tab(&key, cx, |tab| tab.dirty()), "a draft is not text");

    let name = fx.tab(&key, cx, |tab| {
        tab.widgets.as_ref().unwrap().rows(Table::Headers)[1]
            .name
            .clone()
    });
    fx.act(cx, move |_, window, cx| {
        name.update(cx, |input, cx| input.insert("X-Trace", window, cx))
    });
    assert_eq!(rows(cx), 2);
    let headers = fx.tab(&key, cx, |tab| tab.request().unwrap().headers.clone());
    assert_eq!(headers[1], Pair::new("X-Trace", ""));
}

#[gpui::test]
fn a_new_origin_asks_once_and_sends_again(cx: &mut TestAppContext) {
    let fx = Fixture::open(cx);
    let file = fx.with_login(cx);
    let key = api_key(&file);
    fx.act(cx, |state, _, cx| {
        state.choose_api_environment(Some("dev".to_string()), cx)
    });
    fx.asked();
    let k = key.clone();
    fx.act(cx, move |state, _, cx| state.send_api(&k, cx));
    let sent = |asked: Vec<ApiRequest>| {
        asked.into_iter().find_map(|request| match request {
            ApiRequest::Send { id, spec, .. } => Some((id, spec)),
            _ => None,
        })
    };
    let (id, spec) = sent(fx.asked()).expect("a send left");
    assert_eq!(spec.environment.as_deref(), Some("dev"));

    fx.event(
        ApiEvent::Done {
            id,
            result: Err(SendFailure::NeedsOrigin {
                origin: "https://shop.test".to_string(),
                secrets: vec!["password".to_string()],
            }),
        },
        cx,
    );
    fx.state.read_with(cx, |state, cx| {
        assert!(matches!(
            state.api(cx).unwrap().dialog,
            Some(ApiDialog::Origin { .. })
        ));
    });
    fx.act(cx, |state, _, cx| state.confirm_api_dialog(cx));
    let asked = fx.asked();
    assert!(asked.contains(&ApiRequest::AllowOrigin {
        source: file.source,
        environment: "dev".to_string(),
        origin: "https://shop.test".to_string(),
        secrets: vec!["password".to_string()],
    }));
    let (again, same) = sent(asked).expect("it sends again");
    assert_ne!(again, id);
    assert_eq!(same, spec);

    // The answer to the first send is late.
    fx.event(
        ApiEvent::Done {
            id,
            result: Ok(exchange("{}")),
        },
        cx,
    );
    assert!(fx.tab(&key, cx, |tab| tab.running.is_some()));
    fx.event(
        ApiEvent::Done {
            id: again,
            result: Ok(exchange("{\"ok\":true}")),
        },
        cx,
    );
    assert!(fx.tab(&key, cx, |tab| tab.running.is_none()
        && matches!(tab.outcome, Some(Outcome::Answered { .. }))));
}

#[gpui::test]
fn the_variables_answer_is_for_the_last_question(cx: &mut TestAppContext) {
    let fx = Fixture::open(cx);
    let key = api_key(&fx.with_login(cx));
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    cx.run_until_parked();
    let spec = fx
        .asked()
        .into_iter()
        .filter_map(|request| match request {
            ApiRequest::Variables(spec) => Some(spec),
            _ => None,
        })
        .next_back()
        .expect("the variables are asked for");
    let answer = |text: Option<&str>| ApiEvent::Variables {
        spec: Box::new(kubiq_proto::api::SendSpec {
            text: text.map_or(spec.text.clone(), |text| Some(text.to_string())),
            ..spec.clone()
        }),
        result: Ok(vec![VariableView {
            name: "base_url".to_string(),
            layer: Some(Layer::Environment),
            secret: false,
            value: Some("http://localhost".to_string()),
        }]),
    };
    fx.event(answer(Some("old")), cx);
    assert!(fx.tab(&key, cx, |tab| tab.variables.is_empty()));
    fx.event(answer(None), cx);
    assert_eq!(fx.tab(&key, cx, |tab| tab.variables.len()), 1);
}

#[gpui::test]
fn a_saved_layout_reopens_the_tab_and_its_file(
    cx: &mut TestAppContext,
    later: &mut TestAppContext,
) {
    let first = Fixture::open(cx);
    let file = first.with_login(cx);
    let source_id = file.source;
    first.act(cx, |state, _, cx| state.set_rail_mode(RailMode::IDE, cx));
    let blob = first
        .said()
        .into_iter()
        .filter_map(|message| match message {
            Message::SetPreferences {
                scope: Scope::Project(_),
                value,
            } => Some(value),
            _ => None,
        })
        .next_back()
        .expect("the window saves its view");
    let mut view: prefs::ViewPrefs = prefs::decode(&blob).unwrap();
    view.rail_mode = RailMode::API;
    view.opted_in_modes.push(RailMode::API);

    let cx = later;
    let second = Fixture::open(cx);
    second.host.send(
        bus::To::Everyone,
        Message::Preferences {
            scope: Scope::Project(second.project),
            value: Some(prefs::encode(&view)),
        },
    );
    cx.run_until_parked();
    assert!(second.asked().contains(&ApiRequest::Sources));
    let mut held = source("shop");
    held.id = source_id;
    second.event(ApiEvent::Sources(vec![held]), cx);
    let key = api_key(&file);
    assert!(second.asked().contains(&ApiRequest::Open(file.clone())));
    assert_eq!(
        second.tab(&key, cx, |tab| tab.load.clone()),
        FileLoad::Loading
    );
    second.state.read_with(cx, |state, cx| {
        assert!(state.kind_on_screen(&PanelKind::ApiRequest(key), cx));
    });
}

#[gpui::test]
fn the_keys_send_and_stop_with_the_caret_in_a_field_and_out_of_it(cx: &mut TestAppContext) {
    let fx = Fixture::open(cx);
    let key = api_key(&fx.with_login(cx));
    fx.with_keys(&key, cx);
    let running = |cx: &mut TestAppContext| fx.tab(&key, cx, |tab| tab.running.is_some());
    let url = fx.tab(&key, cx, |tab| tab.widgets.as_ref().unwrap().url.clone());
    for in_field in [false, true] {
        if in_field {
            let url = url.clone();
            fx.act(cx, move |_, window, cx| {
                url.update(cx, |url, cx| url.focus(window, cx))
            });
        }
        fx.asked();
        fx.keys("cmd-enter", cx);
        assert!(running(cx), "in a field: {in_field}");
        fx.keys("cmd-.", cx);
        assert!(!running(cx), "in a field: {in_field}");
        let asked = fx.asked();
        let sent = asked.iter().find_map(|request| match request {
            ApiRequest::Send { id, .. } => Some(*id),
            _ => None,
        });
        let stopped = asked.iter().find_map(|request| match request {
            ApiRequest::Cancel(id) => Some(*id),
            _ => None,
        });
        assert!(sent.is_some() && sent == stopped);
    }
    // The window's own ⌘⏎ is the Send of the tab in front.
    fx.act(cx, |state, window, cx| {
        assert!(state.send_active_api(window, cx))
    });
    assert!(running(cx));
}

#[gpui::test]
fn enter_and_the_arrows_move_in_a_table(cx: &mut TestAppContext) {
    use gpui::Focusable as _;
    let fx = Fixture::open(cx);
    let key = api_key(&fx.with_login(cx));
    fx.with_keys(&key, cx);
    let k = key.clone();
    fx.act(cx, move |state, _, cx| {
        state.show_api_pane(&k, kubiq::state::api::tab::Pane::Headers, cx)
    });
    // The row and the column that has the caret.
    let caret = |cx: &mut TestAppContext| {
        let cells = fx.tab(&key, cx, |tab| {
            tab.widgets
                .as_ref()
                .unwrap()
                .rows(Table::Headers)
                .iter()
                .map(|row| [row.name.clone(), row.value.clone()])
                .collect::<Vec<_>>()
        });
        fx.window
            .update(cx, |_, window, cx| {
                cells.iter().enumerate().find_map(|(at, row)| {
                    let column = row
                        .iter()
                        .position(|cell| cell.read(cx).focus_handle(cx).is_focused(window))?;
                    Some((at, column))
                })
            })
            .unwrap()
    };
    let name = fx.tab(&key, cx, |tab| {
        tab.widgets.as_ref().unwrap().rows(Table::Headers)[0]
            .name
            .clone()
    });
    fx.act(cx, move |_, window, cx| {
        name.update(cx, |name, cx| name.focus(window, cx))
    });
    assert_eq!(caret(cx), Some((0, 0)));
    for (keys, at) in [
        ("tab", (0, 1)),
        ("shift-tab", (0, 0)),
        ("enter", (0, 1)),
        // Past the last value, a new row.
        ("enter", (1, 0)),
        ("up", (0, 0)),
        ("down", (1, 0)),
        ("down", (1, 0)),
    ] {
        fx.keys(keys, cx);
        assert_eq!(caret(cx), Some(at), "{keys}");
    }
}

#[gpui::test]
fn a_picker_opens_and_picks_from_the_keyboard(cx: &mut TestAppContext) {
    let fx = Fixture::open(cx);
    let key = api_key(&fx.with_login(cx));
    fx.with_keys(&key, cx);
    let url = fx.tab(&key, cx, |tab| tab.widgets.as_ref().unwrap().url.clone());
    fx.act(cx, move |_, window, cx| {
        url.update(cx, |url, cx| url.focus(window, cx))
    });
    // The method picker is the stop before the URL.
    fx.keys("shift-tab", cx);
    let menu = |cx: &mut TestAppContext| {
        fx.state
            .read_with(cx, |state, cx| state.api(cx).unwrap().menu.is_some())
    };
    let enter = |cx: &mut TestAppContext| {
        fx.keys("enter", cx);
        fx.window
            .update(cx, |_, window, cx| {
                window.dispatch_event(
                    gpui::PlatformInput::KeyUp(gpui::KeyUpEvent {
                        keystroke: gpui::Keystroke::parse("enter").unwrap(),
                    }),
                    cx,
                );
            })
            .unwrap();
        cx.run_until_parked();
    };
    enter(cx);
    assert!(menu(cx), "Enter opens the picker");
    fx.keys("escape", cx);
    assert!(!menu(cx), "Escape closes it");
    enter(cx);
    fx.keys("down", cx);
    enter(cx);
    assert!(!menu(cx), "Enter picks and closes");
    assert_eq!(
        fx.tab(&key, cx, |tab| tab.request().unwrap().method.clone()),
        "GET"
    );
}

#[gpui::test]
fn a_clone_copies_the_open_text_or_reads_the_file(cx: &mut TestAppContext) {
    let fx = Fixture::open(cx);
    let file = fx.with_login(cx);
    let key = api_key(&file);
    fx.act(cx, {
        let (key, file) = (key.clone(), file.clone());
        move |state, _, cx| {
            let tab = state.api_mut(cx).unwrap().tab_mut(&key).unwrap();
            assert!(tab.edit(&tab.field(Field::Method("PUT".to_string()))));
            state.clone_api_request(file, cx);
        }
    });
    let create = |asked: Vec<ApiRequest>| {
        asked.into_iter().find_map(|request| match request {
            ApiRequest::Create {
                folder, name, text, ..
            } => Some((folder, name, text.unwrap())),
            _ => None,
        })
    };
    let (folder, name, text) = create(fx.asked()).expect("the copy is asked for");
    assert_eq!((folder.as_str(), name.as_str()), ("", "Login copy"));
    assert!(text.contains("method: PUT"), "with what is not saved");

    // A request with no tab is read first.
    let other = ApiFile {
        source: file.source,
        path: "users/list.yml".to_string(),
    };
    let asked = other.clone();
    fx.act(cx, move |state, _, cx| state.clone_api_request(asked, cx));
    let said = fx.asked();
    assert!(said.contains(&ApiRequest::Open(other.clone())));
    assert_eq!(create(said), None);
    let answer = ApiEvent::Opened {
        file: other,
        result: Ok(opened(LOGIN, "1")),
    };
    fx.event(answer.clone(), cx);
    let (folder, _, text) = create(fx.asked()).expect("the copy is asked for");
    assert_eq!((folder.as_str(), text.as_str()), ("users", LOGIN));
    fx.event(answer, cx);
    assert_eq!(create(fx.asked()), None, "one answer makes one copy");
}

#[test]
fn a_copy_takes_a_name_that_no_sibling_has() {
    let a = source("a");
    let mut api = ApiState::default();
    let mut tree = tree(a.id, Vec::new());
    let file = ApiFile {
        source: a.id,
        path: "login.yml".to_string(),
    };
    api.take_sources(vec![a.clone()]);
    api.trees.insert(a.id, tree.clone());
    assert_eq!(api.free_copy_name(&file, "Login"), "Login copy");
    tree.items
        .push(node("Login copy", ItemKind::Http, Vec::new()));
    api.trees.insert(a.id, tree);
    assert_eq!(api.free_copy_name(&file, "Login"), "Login copy 2");
}

#[test]
fn a_download_name_comes_from_the_server_the_url_or_the_type() {
    let named = |url: &str, headers: &[(&str, &str)]| {
        let headers: Vec<Pair> = headers
            .iter()
            .map(|(name, value)| Pair::new(*name, *value))
            .collect();
        body::download_name(url, &headers)
    };
    let json = ("Content-Type", "application/json; charset=utf-8");
    assert_eq!(
        named("https://a.test/v1/orders?x=1", &[json]),
        "orders.json"
    );
    assert_eq!(named("https://a.test/", &[json]), "response.json");
    assert_eq!(named("https://a.test/logo.png", &[]), "logo.png");
    assert_eq!(named("https://a.test/raw", &[]), "raw.bin");
    let given = ("Content-Disposition", "attachment; filename=\"r 1.csv\"");
    assert_eq!(named("https://a.test/x", &[given]), "r 1.csv");
    // A server cannot name a place.
    let hostile = (
        "Content-Disposition",
        "attachment; filename=\"../../.ssh/keys\"",
    );
    assert_eq!(named("https://a.test/x", &[hostile, json]), "keys.json");
}

#[gpui::test]
fn a_download_writes_the_bytes_of_the_answer(cx: &mut TestAppContext) {
    let fx = Fixture::open(cx);
    let key = api_key(&fx.with_login(cx));
    let send = |truncated: bool, cx: &mut TestAppContext| {
        let k = key.clone();
        fx.act(cx, move |state, _, cx| state.send_api(&k, cx));
        let id = fx
            .asked()
            .into_iter()
            .find_map(|request| match request {
                ApiRequest::Send { id, .. } => Some(id),
                _ => None,
            })
            .expect("the send leaves");
        let mut exchange = exchange(r#"{"a":1}"#);
        exchange.response.truncated = truncated;
        fx.event(
            ApiEvent::Done {
                id,
                result: Ok(exchange),
            },
            cx,
        );
        let k = key.clone();
        fx.act(cx, move |state, _, cx| state.download_api_body(&k, cx));
    };
    send(true, cx);
    assert!(!cx.did_prompt_for_new_path(), "a cut body is not a file");
    send(false, cx);
    cx.simulate_new_path_selection(|_| Some("/tmp/out.json".into()));
    cx.run_until_parked();
    let saved = fx.said().into_iter().find_map(|message| match message {
        Message::SaveHostFileAs { path, bytes, .. } => Some((path, bytes)),
        _ => None,
    });
    assert_eq!(
        saved,
        Some(("/tmp/out.json".to_string(), br#"{"a":1}"#.to_vec()))
    );
    let waits = |cx: &mut TestAppContext| {
        fx.state
            .read_with(cx, |state, cx| state.api(cx).unwrap().downloads.len())
    };
    assert_eq!(waits(cx), 1);
    fx.host.send(
        bus::To::Everyone,
        Message::HostFileExported {
            path: "/tmp/out.json".to_string(),
        },
    );
    cx.run_until_parked();
    assert_eq!(waits(cx), 0);
}
