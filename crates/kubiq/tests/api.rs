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
