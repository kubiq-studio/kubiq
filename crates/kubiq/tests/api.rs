//! API mode's interface state: the tab's key, the environments merged over the sources, the form and
//! the text over `edit`, a late answer, and the wire of one tab in a real window.

#[cfg(feature = "gpui-fast")]
extern crate gpui_fast as gpui;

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
    ApiDialog, ApiState, MenuOwner, Node, api_key, file_from_key, moved_path, source_from,
};
use kubiq::state::dock::{PanelKind, Region};
use kubiq::state::{RailMode, WindowRegistry, prefs};
use kubiq_http::edit::{Edit, Field};
use kubiq_http::model::{Auth, Body, Pair, ParamKind, Part, PartValue};
use kubiq_proto::api::{
    ApiEnvironment, ApiEvent, ApiFile, ApiNode, ApiRequest, ApiSource, ApiTree, CollectionPlace,
    Exchange, ItemKind, Layer, NewItem, OpenedFile, ResponseView, SaveRefusal, SendFailure,
    SentView, VariableView,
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
    assert_eq!(api.refusal.as_deref(), Some("Not on a drone."));
}

#[test]
fn a_refusal_of_a_project_with_sources_ends_nothing() {
    let mut tab = login();
    let id = ApiSendId::generate();
    tab.running = Some(kubiq::state::api::tab::Running {
        id,
        spec: tab.spec(None),
        confirmed: false,
        started: std::time::Instant::now(),
    });
    tab.saving = Some(tab.text.clone());
    let mut api = ApiState {
        tabs: vec![tab],
        loaded: true,
        ..Default::default()
    };
    api.refused("That name is taken.".to_string());
    assert!(api.tab_sending(id).is_some());
    assert!(api.tabs[0].saving.is_some());
    assert_eq!(api.problem.as_deref(), Some("That name is taken."));
    assert_eq!(api.refusal, None);
}

#[test]
fn a_rename_reaches_a_tab_with_changes_and_is_no_conflict() {
    let renamed = LOGIN.replace("Login", "Sign in");
    let mut tab = login();
    tab.edit(&tab.field(Field::Method("PUT".to_string())));
    tab.opened(Ok(opened(&renamed, "2")));
    assert!(tab.conflict.is_none() && tab.dirty());
    assert_eq!(
        (tab.saved.as_str(), tab.revision.as_str()),
        (renamed.as_str(), "2")
    );
    assert_eq!(tab.title(), "Sign in");
    assert_eq!(tab.request().unwrap().method, "PUT");

    // The tab has a new name of its own.
    let mut tab = login();
    tab.set_text(LOGIN.replace("Login", "Mine"));
    tab.opened(Ok(opened(&renamed, "2")));
    assert!(tab.conflict.is_some());
    assert_eq!(tab.title(), "Mine");
}

#[test]
fn a_conflict_ends_when_the_file_goes_back() {
    let mut tab = login();
    tab.edit(&tab.field(Field::Method("PUT".to_string())));
    tab.opened(Ok(opened(&LOGIN.replace("POST", "PATCH"), "2")));
    assert!(tab.conflict.is_some());
    tab.opened(Ok(opened(LOGIN, "1")));
    assert!(tab.conflict.is_none() && tab.dirty());
}

#[test]
fn the_rows_of_a_json_answer_follow_what_is_shut() {
    let mut tab = login();
    let mut answer = |body: &[u8], mime: &str| {
        let mut exchange = exchange("");
        exchange.response.headers = vec![Pair::new("content-type", mime)];
        exchange.response.body = body.to_vec();
        let id = ApiSendId::generate();
        tab.running = Some(kubiq::state::api::tab::Running {
            id,
            spec: tab.spec(None),
            confirmed: false,
            started: std::time::Instant::now(),
        });
        let view = body::prepare(&exchange.response);
        assert!(tab.done(id, Ok((exchange, view))));
        let saves = tab.can_save_example();
        assert_eq!(saves, tab.example_response().is_some(), "{mime}");
        if mime == "application/json" {
            assert_eq!(*tab.json_rows, [0, 1, 2, 3]);
            tab.toggle_json(1);
            assert_eq!(*tab.json_rows, [0, 1, 3]);
            tab.toggle_json(1);
            assert_eq!(tab.json_rows.len(), 4);
        } else {
            assert!(tab.json_rows.is_empty());
        }
        saves
    };
    assert!(answer(br#"{"a":[1],"b":2}"#, "application/json"));
    assert!(answer(b"", "text/plain"));
    assert!(!answer(&[b'a', 0xff, b'b'], "text/plain"));
    assert!(!answer(&[0x89, 0x50], "image/png"));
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

    fn event_of(&self, project_id: ProjectId, event: ApiEvent, cx: &mut TestAppContext) {
        self.host.send(
            bus::To::Everyone,
            Message::ApiEvent {
                project_id,
                event: Box::new(event),
            },
        );
        cx.run_until_parked();
    }

    /// Change the open tab's method, and do not save it.
    fn make_dirty(&self, key: &str, cx: &mut TestAppContext) {
        let key = key.to_string();
        self.act(cx, move |state, _, cx| {
            state.set_api_field(&key, Field::Method("PUT".to_string()), cx)
        });
    }

    /// Whether the tab is open, with its panel on screen.
    fn shows(&self, key: &str, cx: &mut TestAppContext) -> bool {
        self.state.read_with(cx, |state, cx| {
            state.api(cx).unwrap().tab(key).is_some()
                && state.kind_on_screen(&PanelKind::ApiRequest(key.to_string()), cx)
        })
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

fn creates(asked: Vec<ApiRequest>) -> Vec<(String, String)> {
    asked
        .into_iter()
        .filter_map(|request| match request {
            ApiRequest::Create { folder, text, .. } => Some((folder, text.unwrap_or_default())),
            _ => None,
        })
        .collect()
}

#[gpui::test]
fn a_deleted_request_keeps_its_text_until_the_new_file_is_there(cx: &mut TestAppContext) {
    let fx = Fixture::open(cx);
    let source = fx.with_login(cx).source;
    let file = ApiFile {
        source,
        path: "old/order.yml".to_string(),
    };
    let key = api_key(&file);
    let open = file.clone();
    fx.act(cx, move |state, _, cx| state.open_api_file(open, cx));
    let answer = ApiEvent::Opened {
        file: file.clone(),
        result: Ok(opened(LOGIN, "1")),
    };
    fx.event(answer, cx);
    fx.make_dirty(&key, cx);
    fx.event(
        ApiEvent::Removed(ApiFile {
            source,
            path: "old".to_string(),
        }),
        cx,
    );
    assert!(fx.tab(&key, cx, |tab| tab.gone));
    fx.asked();
    let restore = |cx: &mut TestAppContext| {
        let key = key.clone();
        fx.act(cx, move |state, _, cx| {
            state.restore_api_file(&key, cx);
            state.restore_api_file(&key, cx);
        });
        let made = creates(fx.asked());
        assert_eq!(made.len(), 1, "one file for two presses");
        assert_eq!(made[0].0, "", "the folder is gone too");
        assert!(made[0].1.contains("method: PUT"));
    };
    let created = |result, cx: &mut TestAppContext| {
        fx.event(
            ApiEvent::Created {
                source,
                item: NewItem::Request,
                result,
            },
            cx,
        )
    };
    restore(cx);
    created(Err("The disk is full.".to_string()), cx);
    fx.tab(&key, cx, |tab| {
        assert!(tab.text.contains("method: PUT"));
        assert_eq!(tab.error.as_deref(), Some("The disk is full."));
    });
    restore(cx);
    let new = ApiFile {
        source,
        path: "order.yml".to_string(),
    };
    created(Ok(new.clone()), cx);
    assert!(!fx.shows(&key, cx));
    assert!(fx.shows(&api_key(&new), cx));
}

#[gpui::test]
fn a_restored_file_with_the_same_path_keeps_its_tab(cx: &mut TestAppContext) {
    let fx = Fixture::open(cx);
    let file = fx.with_login(cx);
    let key = api_key(&file);
    fx.make_dirty(&key, cx);
    fx.event(ApiEvent::Removed(file.clone()), cx);
    let k = key.clone();
    fx.act(cx, move |state, _, cx| state.restore_api_file(&k, cx));
    fx.asked();
    fx.event(
        ApiEvent::Created {
            source: file.source,
            item: NewItem::Request,
            result: Ok(file.clone()),
        },
        cx,
    );
    assert!(fx.shows(&key, cx));
    assert!(fx.asked().contains(&ApiRequest::Open(file)));
    assert!(!fx.tab(&key, cx, |tab| tab.gone));
}

#[gpui::test]
fn a_rename_that_keeps_the_path_keeps_the_tab(cx: &mut TestAppContext) {
    let fx = Fixture::open(cx);
    let file = fx.with_login(cx);
    let key = api_key(&file);
    fx.event(
        ApiEvent::Moved {
            from: file.clone(),
            to: file,
        },
        cx,
    );
    assert!(fx.shows(&key, cx));
}

#[gpui::test]
fn the_answers_of_a_background_project_leave_the_dock_alone(cx: &mut TestAppContext) {
    let fx = Fixture::open(cx);
    let file = fx.with_login(cx);
    let key = api_key(&file);
    // A second root holds the same source, as a linked workspace does.
    let snapshot = a_project();
    let other = snapshot.record.id;
    cx.update(|cx| cx.global_mut::<WindowRegistry>().apply(snapshot));
    fx.act(cx, move |state, _, cx| {
        state.take_project(other, cx);
        assert_eq!(state.project(cx), Some(other));
    });
    fx.act(cx, |state, _, cx| state.set_rail_mode(RailMode::API, cx));
    let mut held = source("shop");
    held.id = file.source;
    fx.event_of(other, ApiEvent::Sources(vec![held]), cx);
    let open = file.clone();
    fx.act(cx, move |state, _, cx| state.open_api_file(open, cx));
    fx.event_of(
        other,
        ApiEvent::Opened {
            file: file.clone(),
            result: Ok(opened(LOGIN, "1")),
        },
        cx,
    );
    assert!(fx.shows(&key, cx));

    let to = ApiFile {
        path: "sign-in.yml".to_string(),
        ..file.clone()
    };
    let moved = api_key(&to);
    fx.event(
        ApiEvent::Moved {
            from: file.clone(),
            to: to.clone(),
        },
        cx,
    );
    assert!(fx.shows(&key, cx), "the tab on screen stays");
    assert!(!fx.shows(&moved, cx), "and no other one opens");

    // The first project comes back with the tab under its new path alone.
    let first = fx.project;
    fx.act(cx, move |state, _, cx| state.activate_project(first, cx));
    cx.run_until_parked();
    fx.state.read_with(cx, |state, cx| {
        let keys: Vec<_> = state
            .api(cx)
            .unwrap()
            .tabs
            .iter()
            .map(|tab| &tab.key)
            .collect();
        assert_eq!(keys, [&moved]);
    });

    fx.act(cx, move |state, _, cx| state.activate_project(other, cx));
    fx.event(ApiEvent::Removed(to), cx);
    fx.act(cx, move |state, _, cx| state.activate_project(first, cx));
    cx.run_until_parked();
    fx.state.read_with(cx, |state, cx| {
        assert!(state.api(cx).unwrap().tabs.is_empty());
    });
}

#[gpui::test]
fn a_row_with_no_name_outlives_a_change_elsewhere(cx: &mut TestAppContext) {
    let fx = Fixture::open(cx);
    let key = api_key(&fx.with_login(cx));
    let k = key.clone();
    fx.act(cx, move |state, window, cx| {
        state.add_api_row(&k, Table::Headers, ParamKind::Query, false, window, cx)
    });
    let value = fx.tab(&key, cx, |tab| {
        tab.widgets.as_ref().unwrap().rows(Table::Headers)[1]
            .value
            .clone()
    });
    fx.act(cx, move |_, window, cx| {
        value.update(cx, |input, cx| input.insert("abc", window, cx))
    });
    fx.make_dirty(&key, cx);
    let values = fx.state.read_with(cx, |state, cx| {
        let tab = state.api(cx).unwrap().tab(&key).unwrap();
        tab.widgets
            .as_ref()
            .unwrap()
            .rows(Table::Headers)
            .iter()
            .map(|row| row.value.read(cx).value().to_string())
            .collect::<Vec<_>>()
    });
    assert_eq!(values, ["application/json", "abc"]);
}

#[gpui::test]
fn a_file_path_with_a_comma_stays_one_path(cx: &mut TestAppContext) {
    let fx = Fixture::open(cx);
    let key = api_key(&fx.with_login(cx));
    let part = |name: &str, value: PartValue| Part {
        name: name.to_string(),
        value,
        content_type: None,
        disabled: false,
    };
    let files = PartValue::Files(vec!["a,b.txt".to_string(), "c.txt".to_string()]);
    let body = Body::Multipart(vec![
        part("file", files.clone()),
        part("note", PartValue::Text("x".to_string())),
    ]);
    let k = key.clone();
    fx.act(cx, move |state, _, cx| {
        state.set_api_field(&k, Field::Body(body), cx)
    });
    let id = fx.tab(&key, cx, |tab| {
        tab.widgets.as_ref().unwrap().rows(Table::Parts)[1].id
    });
    let k = key.clone();
    fx.act(cx, move |state, _, cx| {
        state.toggle_api_row(&k, Table::Parts, id, cx)
    });
    let Body::Multipart(parts) = fx.tab(&key, cx, |tab| tab.request().unwrap().body.clone()) else {
        panic!("the body is multipart");
    };
    assert_eq!(parts[0].value, files);
    assert!(parts[1].disabled);
}

#[gpui::test]
fn the_arrows_live_through_a_menu_that_gets_shorter(cx: &mut TestAppContext) {
    let fx = Fixture::open(cx);
    let key = api_key(&fx.with_login(cx));
    let k = key.clone();
    fx.act(cx, move |state, window, cx| {
        state.add_api_example(&k, cx);
        state.open_api_menu(MenuOwner::Example(k.clone()), (0., 0.), cx);
        assert!(state.api_menu_key("up", window, cx));
        let tab = state.api_mut(cx).unwrap().tab_mut(&k).unwrap();
        tab.set_text(LOGIN.to_string());
        assert!(state.api_menu_key("up", window, cx));
    });
}

#[gpui::test]
fn save_and_close_with_the_caret_in_the_tab_are_for_the_tab(cx: &mut TestAppContext) {
    let fx = Fixture::open(cx);
    let file = fx.with_login(cx);
    let key = api_key(&file);
    cx.update(kubiq::app::install_key_bindings);
    fx.with_keys(&key, cx);
    fx.make_dirty(&key, cx);
    // A tab of another region came forward last.
    fx.act(cx, |state, _, _| {
        state.workbench.active_panel = Some(PanelKind::Logs)
    });
    fx.asked();
    fx.keys("cmd-s", cx);
    assert!(
        fx.asked()
            .iter()
            .any(|request| matches!(request, ApiRequest::Save { .. }))
    );
    fx.keys("cmd-w", cx);
    assert!(fx.shows(&key, cx), "a tab with changes asks first");
    fx.state.read_with(cx, |state, _| {
        assert!(state.workbench.file_dialog.is_some());
    });
    fx.act(cx, |state, _, _| state.workbench.file_dialog = None);
    fx.event(
        ApiEvent::Saved {
            file,
            result: Ok("2".to_string()),
        },
        cx,
    );
    fx.keys("cmd-w", cx);
    assert!(!fx.shows(&key, cx));
}

#[gpui::test]
fn the_window_sends_only_a_tab_that_is_in_view(cx: &mut TestAppContext) {
    let fx = Fixture::open(cx);
    let file = fx.with_login(cx);
    let key = api_key(&file);
    fx.with_keys(&key, cx);
    let running = |cx: &mut TestAppContext| fx.tab(&key, cx, |tab| tab.running.is_some());
    fx.act(cx, move |state, window, cx| {
        state.api_mut(cx).unwrap().dialog = Some(ApiDialog::Delete {
            file,
            label: "Login".to_string(),
            folder: false,
        });
        assert!(!state.send_active_api(window, cx), "a question is open");
    });
    fx.keys("cmd-enter", cx);
    assert!(!running(cx));
    fx.act(cx, |state, _, cx| state.close_api_dialog(cx));
    fx.act(cx, |state, _, cx| {
        state.set_rail_mode(RailMode::CONTROL, cx)
    });
    let kind = PanelKind::ApiRequest(key.clone());
    fx.act(cx, move |state, window, cx| {
        state.workbench.active_panel = Some(kind);
        assert!(!state.send_active_api(window, cx), "the tab is not in view");
    });
    assert!(!running(cx));
}

#[gpui::test]
fn a_send_from_the_yaml_does_not_read_the_url_field(cx: &mut TestAppContext) {
    let fx = Fixture::open(cx);
    let key = api_key(&fx.with_login(cx));
    let url = fx.tab(&key, cx, |tab| tab.widgets.as_ref().unwrap().url.clone());
    let k = key.clone();
    fx.act(cx, move |state, window, cx| {
        url.update(cx, |url, cx| {
            url.set_value("curl https://a.test", window, cx)
        });
        state.show_api_facet(&k, kubiq::state::api::tab::Facet::Yaml, cx);
        state.send_api(&k, cx);
    });
    fx.tab(&key, cx, |tab| {
        assert!(tab.running.is_some());
        assert_eq!(tab.text, LOGIN);
    });
}
