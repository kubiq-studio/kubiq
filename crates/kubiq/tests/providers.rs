//! The connect page and the settings of the project providers, against a host end that the test
//! holds: what each press sends, and where each answer lands.

#[cfg(feature = "gpui-fast")]
extern crate gpui_fast as gpui;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use chrono::Utc;
use gpui::{AppContext as _, Entity, TestAppContext, WindowHandle};
use kubiq::app::{AppState, BusHub, WorkEnd};
use kubiq::state::WindowRegistry;
use kubiq::state::connect::{ConnectField, short_list_row, sign_in_refused};
use kubiq::state::providers_page::{Group, Need, Test, count_line, to_do};
use kubiq::state::settings::{ConnectReturn, ConnectStep};
use kubiq_proto::bus::{self, FromClient, To};
use kubiq_proto::connectors::{AuthKind, ConnectError, ConnectStage, Connection, ProviderId};
use kubiq_proto::ids::{ConnectId, ConnectionId, ProjectId, TaskSrcQueryId};
use kubiq_proto::messages::{ConnectionInfo, LoginStatus, Message};
use kubiq_proto::projects::{ProjectHealth, ProjectRecord, ProjectSnapshot};
use kubiq_proto::providers::{
    AgentRight, Category, Description, FieldInfo, FieldKind, ProviderRow, ProvidersEvent,
    ProvidersRequest, Reach, Refusal, Role, StandardField, StateInfo, States, StepsPolicy,
    TestReport, Traits, TypeInfo, Way, Whose, Work,
};
use kubiq_proto::tasksrc::{
    Binding, FacetValue, ProviderCaps, ProviderInfo, RemoteContainer, RemoteContainerId,
};

/// Long enough for a message to cross a channel in the same process.
const PATIENCE: Duration = Duration::from_millis(500);

/// A window on one project, with the host end kept so a test can both answer it and read what the
/// window said. Mirrors `new_pane`'s fixture.
struct Fixture {
    state: Entity<AppState>,
    window: WindowHandle<gpui_component::Root>,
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
            gpui_component::Root::new(state, window, cx)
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
        }
    }

    /// Run `f` against the window's own state, with a `Window` in hand.
    fn with<R>(
        &self,
        cx: &mut TestAppContext,
        f: impl FnOnce(&mut AppState, &mut gpui::Window, &mut gpui::Context<AppState>) -> R,
    ) -> R {
        let out = self
            .window
            .update(cx, |_, window, cx| {
                self.state.update(cx, |state, cx| f(state, window, cx))
            })
            .expect("the window is open");
        cx.run_until_parked();
        out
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

impl Fixture {
    fn hear(&self, cx: &mut TestAppContext, message: Message) {
        self.host.send(To::Everyone, message);
        cx.executor().advance_clock(Duration::from_millis(50));
        cx.run_until_parked();
    }

    fn project(&self, cx: &TestAppContext) -> ProjectId {
        self.state
            .read_with(cx, |state, _| state.providers.project)
            .expect("the window follows its project")
    }

    /// An event of the project on screen.
    fn event(&self, cx: &mut TestAppContext, event: ProvidersEvent) {
        let project_id = self.project(cx);
        self.hear(
            cx,
            Message::ProvidersEvent {
                project_id,
                event: Box::new(event),
            },
        );
    }

    /// The provider requests said since the last look.
    fn requests(&self) -> Vec<ProvidersRequest> {
        self.said()
            .into_iter()
            .filter_map(|message| match message {
                Message::Providers { request, .. } => Some(*request),
                _ => None,
            })
            .collect()
    }

    fn connect(&self, cx: &TestAppContext) -> kubiq::state::settings::ConnectState {
        self.state
            .read_with(cx, |state, _| state.workbench.settings.connect.clone())
            .expect("the connect page is up")
    }

    fn type_in(
        &self,
        cx: &mut TestAppContext,
        input: impl FnOnce(&AppState) -> Entity<gpui_component::input::InputState>,
        text: &'static str,
    ) {
        self.with(cx, |state, window, cx| {
            input(state).update(cx, |field, cx| field.set_value(text, window, cx));
        });
    }
}

// ── Connectors ───────────────────────────────────────────────────────

fn begun(said: Vec<Message>) -> Option<(ConnectId, Option<String>, AuthKind, String)> {
    said.into_iter().find_map(|message| match message {
        Message::BeginConnect {
            connect_id,
            instance,
            auth,
            label,
            ..
        } => Some((connect_id, instance, auth, label)),
        _ => None,
    })
}

/// A press on an empty form sends nothing and marks each row that needs an answer.
#[gpui::test]
fn connect_marks_every_row_that_needs_an_answer(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    fixture.with(cx, |state, window, cx| {
        state.open_connect(window, cx);
        state.pick_connect_provider(ProviderId::AzureDevops, cx);
        state.pick_connect_auth(AuthKind::Token, cx);
    });
    let _ = fixture.said();
    fixture.with(cx, |state, _, cx| state.start_connect(cx));

    assert!(begun(fixture.said()).is_none(), "nothing is sent");
    let faults = fixture.connect(cx).faults;
    assert!(faults.contains_key(&ConnectField::Address));
    assert!(faults.contains_key(&ConnectField::Token));
}

/// What was typed for one provider, or one server, never goes to another one.
#[gpui::test]
fn a_typed_token_does_not_follow_to_another_place(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let typed = |cx: &TestAppContext| {
        fixture.state.read_with(cx, |state, cx| {
            [
                &state.connect_secret_input,
                &state.connect_instance_input,
                &state.connect_client_id_input,
            ]
            .map(|input| input.read(cx).value().to_string())
        })
    };
    let fill = |cx: &mut TestAppContext| {
        fixture.type_in(cx, |state| state.connect_secret_input.clone(), "not-real");
        fixture.type_in(
            cx,
            |state| state.connect_instance_input.clone(),
            "a.example",
        );
        fixture.type_in(cx, |state| state.connect_client_id_input.clone(), "client");
    };
    fixture.with(cx, |state, window, cx| {
        state.open_connect(window, cx);
        state.pick_connect_provider(ProviderId::Github, cx);
    });
    fill(cx);
    fixture.with(cx, |state, _, cx| state.set_connect_own_server(true, cx));
    assert_eq!(typed(cx), ["", "a.example", "client"]);
    fill(cx);
    fixture.with(cx, |state, _, cx| {
        state.pick_connect_provider(ProviderId::Github, cx)
    });
    fixture.with(cx, |state, _, cx| {
        state.pick_connect_provider(ProviderId::AzureDevops, cx)
    });
    assert_eq!(typed(cx), ["", "", ""]);

    // The same provider again starts at its cloud, so a token for an own server goes.
    let own = |cx: &mut TestAppContext, address: &'static str| {
        fixture.with(cx, |state, _, cx| {
            state.pick_connect_provider(ProviderId::Gitlab, cx);
            state.set_connect_own_server(true, cx);
        });
        let pick = |state: &AppState| state.connect_instance_input.clone();
        fixture.type_in(cx, pick, address);
        fixture.type_in(cx, |state| state.connect_secret_input.clone(), "not-real");
    };
    own(cx, "https://a.example");
    fixture.with(cx, |state, _, cx| state.connect_other_provider(cx));
    fixture.with(cx, |state, _, cx| {
        state.pick_connect_provider(ProviderId::Gitlab, cx)
    });
    assert_eq!(typed(cx), ["", "https://a.example", ""]);

    // Nobody said yet which server the token is for.
    own(cx, "");
    fixture.with(cx, |state, _, cx| {
        state.pick_connect_provider(ProviderId::Gitlab, cx)
    });
    assert_eq!(typed(cx)[0], "");

    // Another path is the same server. Another host is not.
    own(cx, "https://a.example");
    let pick = |state: &AppState| state.connect_instance_input.clone();
    fixture.type_in(cx, pick, "https://a.example/git");
    assert_eq!(typed(cx)[0], "not-real");
    fixture.type_in(cx, pick, "https://b.example/git");
    assert_eq!(typed(cx)[0], "");
}

/// The token in the form answers the flow's question by itself, and only once. A refusal comes back
/// to the form, beside the token, and the token is still in its field.
#[gpui::test]
fn the_typed_token_answers_the_flow_and_survives_a_refusal(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    fixture.with(cx, |state, window, cx| {
        state.open_connect(window, cx);
        state.pick_connect_provider(ProviderId::Github, cx);
        state.pick_connect_auth(AuthKind::Token, cx);
    });
    fixture.type_in(
        cx,
        |state| state.connect_secret_input.clone(),
        "not-a-real-token",
    );
    let _ = fixture.said();
    fixture.with(cx, |state, _, cx| state.start_connect(cx));
    let (connect_id, instance, auth, label) = begun(fixture.said()).expect("the flow begins");
    assert_eq!((instance, auth), (None, AuthKind::Token));
    assert!(!label.is_empty(), "the name is suggested");

    let ask = Message::ConnectPending {
        connect_id,
        stage: ConnectStage::NeedSecret {
            prompt: "Paste a token".into(),
        },
    };
    fixture.hear(cx, ask);
    let sent = fixture.said().into_iter().any(|message| {
        matches!(message, Message::SubmitConnectSecret { connect_id: id, .. } if id == connect_id)
    });
    assert!(sent, "the token goes without another press");

    fixture.hear(
        cx,
        Message::ConnectFailed {
            connect_id,
            error: ConnectError::Http("401 Unauthorized".into()),
        },
    );
    let connect = fixture.connect(cx);
    assert!(matches!(connect.step, ConnectStep::Choosing { .. }));
    assert!(connect.faults.contains_key(&ConnectField::Token));
    fixture.state.read_with(cx, |state, cx| {
        assert_eq!(
            state.connect_secret_input.read(cx).value().as_ref(),
            "not-a-real-token"
        );
    });

    // The next press is a flow of its own, so a late answer to the first cannot reach it.
    fixture.with(cx, |state, _, cx| state.start_connect(cx));
    let (next, ..) = begun(fixture.said()).expect("the flow begins again");
    assert_ne!(next, connect_id);
}

/// The close button leaves a form where only a provider is picked. Typed text still asks.
#[gpui::test]
fn close_leaves_a_form_with_nothing_typed(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let open = |cx: &mut TestAppContext| {
        fixture.with(cx, |state, window, cx| {
            state.open_connect(window, cx);
            state.pick_connect_provider(ProviderId::Github, cx);
        });
        fixture.with(cx, |_, window, _| window.refresh());
    };
    open(cx);
    fixture.with(cx, |state, window, cx| state.connect_back(window, cx));
    fixture.state.read_with(cx, |state, _| {
        assert!(state.workbench.settings.connect.is_none());
    });

    open(cx);
    fixture.type_in(cx, |state| state.connect_secret_input.clone(), "not-real");
    fixture.with(cx, |state, window, cx| state.connect_back(window, cx));
    fixture.state.read_with(cx, |state, _| {
        assert!(state.workbench.settings.connect.is_some());
        assert!(state.workbench.settings.detail.confirm_back);
    });
}

/// GitHub exchanges a code only with a client secret, so the press stops without one. With one the
/// flow begins, and the window opens the browser at the address the host sends.
#[gpui::test]
fn github_browser_login_needs_a_secret_and_opens_the_browser(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let mut app = kubiq_proto::connectors::OauthApp {
        id: kubiq_proto::ids::OauthAppId::generate(),
        provider: ProviderId::Github,
        name: "kubiq-gh".into(),
        origin: None,
        client_id: "client".into(),
        has_secret: false,
    };
    let start = |cx: &mut TestAppContext, app: &kubiq_proto::connectors::OauthApp| {
        fixture.with(cx, |state, window, cx| {
            state.workbench.settings.host.oauth_apps = vec![app.clone()];
            state.open_connect(window, cx);
            state.pick_connect_provider(ProviderId::Github, cx);
            state.pick_connect_auth(AuthKind::Oauth, cx);
        });
        fixture.with(cx, |state, _, cx| state.start_connect(cx));
        begun(fixture.said())
    };
    assert!(start(cx, &app).is_none());
    assert!(fixture.connect(cx).faults.contains_key(&ConnectField::Way));

    app.has_secret = true;
    let (connect_id, _, auth, _) = start(cx, &app).expect("the flow begins");
    assert_eq!(auth, AuthKind::Oauth);
    let url = "https://github.com/login/oauth/authorize?client_id=client";
    fixture.hear(
        cx,
        Message::ConnectPending {
            connect_id,
            stage: ConnectStage::AwaitingCallback {
                port: 47821,
                url: url.into(),
            },
        },
    );
    assert_eq!(cx.opened_url().as_deref(), Some(url));
}

/// An empty secret field keeps the stored secret. Only **Clear secret** deletes it. A check is
/// about the values it was asked with.
#[gpui::test]
fn a_registration_edit_keeps_its_secret(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let id = kubiq_proto::ids::OauthAppId::generate();
    let open = |cx: &mut TestAppContext| {
        fixture.with(cx, |state, window, cx| {
            state.workbench.settings.host.oauth_apps = vec![kubiq_proto::connectors::OauthApp {
                id,
                provider: ProviderId::Github,
                name: "kubiq-gh".into(),
                origin: None,
                client_id: "client".into(),
                has_secret: true,
            }];
            state.open_app_registration(Some(id), window, cx);
        });
    };
    open(cx);
    fixture.type_in(cx, |state| state.login_account_input.clone(), "renamed");
    let _ = fixture.said();
    fixture.with(cx, |state, window, cx| state.save_app_form(window, cx));
    let said = fixture.said();
    let touches = |m: &Message| {
        matches!(
            m,
            Message::ClearAppSecret { .. } | Message::SetAppSecret { .. }
        )
    };
    assert!(
        said.iter()
            .any(|m| matches!(m, Message::SaveOauthApp { .. }))
    );
    assert!(!said.iter().any(touches), "the stored secret is left alone");

    open(cx);
    fixture.with(cx, |state, _, cx| state.check_app_form(cx));
    let check = fixture
        .said()
        .into_iter()
        .find_map(|message| match message {
            Message::CheckOauthApp { check, secret, .. } => Some((check, secret)),
            _ => None,
        });
    let (check, secret) = check.expect("the check is asked");
    assert!(secret.is_none(), "the host uses the stored one");
    let rows = vec![Reach {
        label: "Browser login".into(),
        ok: true,
        note: String::new(),
        link: None,
    }];
    fixture.hear(cx, Message::OauthAppChecked { check, rows });
    let shown = |cx: &TestAppContext| {
        fixture.state.read_with(cx, |state, cx| {
            state
                .app_check(cx)
                .is_some_and(|found| found.rows.is_some())
        })
    };
    assert!(shown(cx));
    fixture.type_in(cx, |state| state.connect_client_id_input.clone(), "other");
    assert!(!shown(cx), "the answer was about another client id");

    fixture.with(cx, |state, _, cx| state.clear_app_registration_secret(cx));
    let said = fixture.said();
    assert!(
        said.iter()
            .any(|m| matches!(m, Message::ClearAppSecret { app } if *app == id))
    );
}

/// The corner grip resizes the settings dialog. It is centred, so it grows by twice the drag. The
/// size is kept, and a double click puts the design size back.
#[gpui::test]
fn the_settings_dialog_is_resized_by_its_corner(cx: &mut TestAppContext) {
    use gpui::{MouseButton, MouseDownEvent, MouseMoveEvent, point, px};
    let fixture = Fixture::open(cx);
    let down = |clicks: usize| MouseDownEvent {
        position: point(px(500.), px(500.)),
        click_count: clicks,
        ..Default::default()
    };
    let size = |cx: &TestAppContext| {
        fixture
            .state
            .read_with(cx, |state, _| state.workbench.settings.ui.settings_size)
    };
    fixture.with(cx, |state, window, cx| {
        state.start_settings_resize(&down(1), window, cx);
        let to = MouseMoveEvent {
            position: point(px(480.), px(490.)),
            pressed_button: Some(MouseButton::Left),
            ..Default::default()
        };
        state.drag_settings_resize(&to, window, cx);
        state.end_settings_resize(cx);
    });
    assert_eq!(size(cx), Some((780., 540.)));
    let kept = |m: &Message| matches!(m, Message::SetSettings { value, .. } if value.contains("settings_size"));
    assert!(fixture.said().iter().any(kept), "the size is remembered");
    fixture.with(cx, |state, window, cx| {
        state.start_settings_resize(&down(2), window, cx)
    });
    assert_eq!(size(cx), None);
}

fn held(id: ConnectionId, provider: ProviderId) -> ConnectionInfo {
    ConnectionInfo {
        connection: Connection {
            id,
            provider,
            label: "Contoso".into(),
            instance: None,
            auth: AuthKind::Token,
            scopes: Vec::new(),
            account: "someone".into(),
            client_id: None,
            oauth_app: None,
            via: None,
            own_cli: false,
        },
        status: LoginStatus::Unknown,
        pinned: false,
    }
}

/// *Reconnect* renews the connection. It keeps its id, so no provider of the project is saved again,
/// and what it can reach is checked at once.
#[gpui::test]
fn a_reconnect_renews_the_connection_and_checks_its_reach(cx: &mut TestAppContext) {
    let (fixture, id) = with_providers(cx);
    fixture.event(cx, config(vec![row(&active(id))]));
    fixture.with(cx, |state, window, cx| {
        state.open_connectors_settings(cx);
        state.reconnect(id, window, cx);
    });
    fixture.type_in(
        cx,
        |state| state.connect_secret_input.clone(),
        "not-a-real-token",
    );
    let _ = fixture.said();
    fixture.with(cx, |state, _, cx| state.start_connect(cx));
    let begun = fixture
        .said()
        .into_iter()
        .find_map(|message| match message {
            Message::BeginConnect {
                connect_id,
                replaces,
                ..
            } => Some((connect_id, replaces)),
            _ => None,
        });
    let (connect_id, replaces) = begun.expect("the flow begins");
    assert_eq!(replaces, Some(id));

    fixture.hear(
        cx,
        Message::ConnectCaptured {
            connect_id,
            connection: held(id, ProviderId::Github),
        },
    );
    let said = fixture.said();
    assert!(
        said.iter()
            .any(|m| matches!(m, Message::CheckReach { connection } if *connection == id))
    );
    assert!(!said.iter().any(|m| matches!(
        m,
        Message::Providers { request, .. } if matches!(&**request, ProvidersRequest::Save { .. })
    )));

    let reach = vec![
        Reach {
            label: "Signed in".into(),
            ok: true,
            note: String::new(),
            link: None,
        },
        Reach {
            label: "Code".into(),
            ok: false,
            note: "No permission".into(),
            link: None,
        },
    ];
    fixture.hear(
        cx,
        Message::ConnectionReach {
            connection: id,
            reach: reach.clone(),
        },
    );
    fixture.state.read_with(cx, |state, _| {
        assert_eq!(state.workbench.settings.reach.get(&id), Some(&Some(reach)));
    });
}

/// A row with a page where a person gives the right has a button that opens it, on the last step of
/// the connect page and on the row of the connection. A link that is no web address has none.
#[gpui::test]
fn a_right_that_is_missing_has_a_button_to_the_provider(cx: &mut TestAppContext) {
    const PAGE: &str = "https://github.com/settings/apps";
    let fixture = Fixture::open(cx);
    let id = ConnectionId::generate();
    fixture.hear(
        cx,
        Message::Connections {
            connections: vec![held(id, ProviderId::Github)],
            bundled: Vec::new(),
        },
    );
    let row = |label: &str, ok, link: Option<&str>| Reach {
        label: label.into(),
        ok,
        note: "A note.".into(),
        link: link.map(str::to_string),
    };
    let reach = vec![
        row("Signed in", true, None),
        row("Contents", true, Some("file:///etc/passwd")),
        row("Private repositories", false, Some(PAGE)),
    ];
    assert!(!sign_in_refused(&reach));
    assert_eq!(short_list_row(&reach), Some(&reach[2]));
    assert_eq!(short_list_row(&reach[..1]), None);

    fixture.with(cx, |state, _, cx| {
        state.workbench.settings.ui.experimental = true;
        state.open_connectors_settings(cx);
    });
    fixture.hear(
        cx,
        Message::ConnectionReach {
            connection: id,
            reach,
        },
    );
    let mut cx = gpui::VisualTestContext::from_window(fixture.window.into(), cx);
    let button = |at: usize| -> &'static str {
        Box::leak(format!("app-settings-connection-{id}-reach-{at}").into_boxed_str())
    };
    assert!(cx.debug_bounds(button(0)).is_none());
    assert!(cx.debug_bounds(button(1)).is_none());
    let at = cx.debug_bounds(button(2)).expect("the button is drawn");
    cx.simulate_click(at.center(), gpui::Modifiers::none());
    assert_eq!(cx.opened_url().as_deref(), Some(PAGE));
}

// ── Project providers ────────────────────────────────────────────────

fn info() -> ProviderInfo {
    ProviderInfo {
        id: "demo",
        label: "Demo",
        caps: ProviderCaps::default(),
        config_schema: Vec::new(),
        connector: Some(ProviderId::Github),
        traits: Traits {
            tracker: true,
            forge: true,
            repos: true,
            states: States::OpenClosed,
            ..Traits::default()
        },
    }
}

fn row(binding: &Binding) -> ProviderRow {
    ProviderRow {
        binding: binding.clone(),
        refused: None,
    }
}

fn config(rows: Vec<ProviderRow>) -> ProvidersEvent {
    ProvidersEvent::Config {
        rows,
        work: Work::default(),
        infos: vec![info()],
    }
}

fn container() -> RemoteContainer {
    RemoteContainer {
        id: RemoteContainerId::new("shop"),
        name: "Shop".into(),
        url: String::new(),
    }
}

/// A provider in use, on the container "Shop".
fn active(connection: ConnectionId) -> Binding {
    let mut binding = Binding::draft(&info(), connection);
    binding.container = container().id;
    binding.setup.container_name = "Shop".into();
    binding.setup.name = "Shop".into();
    binding.setup.draft = false;
    binding
}

fn described() -> Description {
    let kind = |name: &str, role, required: &[&str]| TypeInfo {
        name: name.into(),
        role,
        custom: false,
        required: required.iter().map(|key| key.to_string()).collect(),
    };
    let state = |name: &str, category| StateInfo {
        id: name.to_lowercase(),
        name: name.into(),
        category,
    };
    let field = |key: &str, kind| FieldInfo {
        key: key.into(),
        label: key.into(),
        kind,
        values: Vec::new(),
        writable: true,
    };
    Description {
        types: vec![
            kind("Bug", Role::Task, &["severity"]),
            kind("Chore", Role::Step, &[]),
        ],
        states: vec![
            state("New", Category::Proposed),
            state("Doing", Category::Active),
            state("Closed", Category::Done),
        ],
        fields: vec![
            field("severity", FieldKind::Text),
            field("points", FieldKind::Number),
        ],
        ..Description::default()
    }
}

fn passed() -> TestReport {
    TestReport {
        who: "someone".into(),
        lines: vec![Reach {
            label: "Issues".into(),
            ok: true,
            note: String::new(),
            link: None,
        }],
        matches: Some(42),
        mine: Some(6),
    }
}

/// A window with one connection and one provider kind, and nothing left to read on the bus.
fn with_providers(cx: &mut TestAppContext) -> (Fixture, ConnectionId) {
    let fixture = Fixture::open(cx);
    let connection = ConnectionId::generate();
    fixture.hear(
        cx,
        Message::Connections {
            connections: vec![held(connection, ProviderId::Github)],
            bundled: Vec::new(),
        },
    );
    fixture.event(cx, config(Vec::new()));
    let _ = fixture.said();
    (fixture, connection)
}

fn ask_of(
    requests: &[ProvidersRequest],
    pick: impl Fn(&ProvidersRequest) -> Option<TaskSrcQueryId>,
) -> TaskSrcQueryId {
    requests
        .iter()
        .find_map(pick)
        .expect("the question was asked")
}

/// The whole way of a new provider: the draft, the container that names it, the test, Activate.
#[gpui::test]
fn a_draft_is_activated_after_a_container_and_a_passed_test(cx: &mut TestAppContext) {
    let (fixture, connection) = with_providers(cx);
    fixture.with(cx, |state, _, cx| {
        state.open_providers_settings(cx);
        state.open_add_provider(cx);
    });
    fixture.state.read_with(cx, |state, _| {
        assert_eq!(
            state.providers.adding,
            Some(Some(connection)),
            "the only one is picked"
        );
    });
    fixture.with(cx, |state, _, cx| {
        state.create_provider_draft(connection, cx)
    });
    let said = fixture.requests();
    assert!(
        said.iter()
            .any(|one| matches!(one, ProvidersRequest::Save { provider } if provider.setup.draft))
    );
    let ask = ask_of(&said, |one| match one {
        ProvidersRequest::Containers { ask, .. } => Some(*ask),
        _ => None,
    });

    // Activate does nothing while something is missing.
    fixture.with(cx, |state, _, cx| state.save_provider(true, cx));
    assert!(fixture.requests().is_empty());

    fixture.event(
        cx,
        ProvidersEvent::Containers {
            ask,
            rows: vec![container()],
        },
    );
    fixture.with(cx, |state, _, cx| state.pick_provider_container(0, cx));
    let ask = ask_of(&fixture.requests(), |one| match one {
        ProvidersRequest::Describe { ask, .. } => Some(*ask),
        _ => None,
    });
    fixture.event(
        cx,
        ProvidersEvent::Described {
            ask,
            description: Box::new(described()),
        },
    );
    let traits = info().traits;
    fixture.state.read_with(cx, |state, _| {
        let page = state.providers.page.as_ref().expect("the page is open");
        assert_eq!(
            page.binding.setup.name, "Shop",
            "the container names the draft"
        );
        assert_eq!(page.missing(&traits), ["test"]);
    });

    fixture.with(cx, |state, _, cx| state.test_provider(cx));
    let ask = ask_of(&fixture.requests(), |one| match one {
        ProvidersRequest::Test { ask, .. } => Some(*ask),
        _ => None,
    });
    fixture.event(
        cx,
        ProvidersEvent::Tested {
            ask,
            report: passed(),
        },
    );
    fixture.state.read_with(cx, |state, _| {
        let page = state.providers.page.as_ref().expect("the page is open");
        assert!(page.missing(&traits).is_empty());
        assert_eq!(page.count, Some((Some(42), Some(6))));
    });

    fixture.with(cx, |state, _, cx| state.save_provider(true, cx));
    let saved = fixture.requests().into_iter().find_map(|one| match one {
        ProvidersRequest::Save { provider } => Some(*provider),
        _ => None,
    });
    assert!(!saved.expect("it is saved").setup.draft);
    fixture
        .state
        .read_with(cx, |state, _| assert!(state.providers.page.is_none()));
}

/// A test that fails does not let the draft through, and neither does an answer to a question that
/// nobody asked.
#[gpui::test]
fn a_refused_test_and_a_stale_answer_activate_nothing(cx: &mut TestAppContext) {
    let (fixture, connection) = with_providers(cx);
    let mut draft = active(connection);
    draft.setup.draft = true;
    fixture.event(cx, config(vec![row(&draft)]));
    fixture.with(cx, |state, _, cx| {
        state.open_provider(draft.id, cx);
        state.test_provider(cx);
    });
    let ask = ask_of(&fixture.requests(), |one| match one {
        ProvidersRequest::Test { ask, .. } => Some(*ask),
        _ => None,
    });
    let stale = TaskSrcQueryId::generate();
    fixture.event(
        cx,
        ProvidersEvent::Tested {
            ask: stale,
            report: passed(),
        },
    );
    fixture.state.read_with(cx, |state, _| {
        assert_eq!(
            state.providers.page.as_ref().map(|p| p.test.clone()),
            Some(Test::Running)
        );
    });
    fixture.event(
        cx,
        ProvidersEvent::Refused {
            ask,
            provider: Some(draft.id),
            why: Refusal::Absent,
        },
    );
    fixture.with(cx, |state, _, cx| state.save_provider(true, cx));
    assert!(
        !fixture
            .requests()
            .iter()
            .any(|one| matches!(one, ProvidersRequest::Save { .. }))
    );
}

/// An event of another project changes nothing here.
#[gpui::test]
fn another_projects_event_is_dropped(cx: &mut TestAppContext) {
    let (fixture, connection) = with_providers(cx);
    fixture.hear(
        cx,
        Message::ProvidersEvent {
            project_id: ProjectId::generate(),
            event: Box::new(config(vec![row(&active(connection))])),
        },
    );
    fixture
        .state
        .read_with(cx, |state, _| assert!(state.providers.rows.is_empty()));
}

/// Back on a changed page asks first, and an untouched page just closes.
#[gpui::test]
fn a_changed_page_asks_before_it_closes(cx: &mut TestAppContext) {
    let (fixture, connection) = with_providers(cx);
    let binding = active(connection);
    fixture.event(cx, config(vec![row(&binding)]));
    fixture.with(cx, |state, _, cx| {
        state.open_provider(binding.id, cx);
        state.toggle_provider_whose(Whose::Everyone, cx);
        state.provider_back(cx);
    });
    fixture.state.read_with(cx, |state, _| {
        assert!(state.providers.page.is_some());
        assert!(state.workbench.settings.detail.confirm_back);
    });
    fixture.with(cx, |state, _, cx| {
        state.close_provider_page(cx);
        state.open_provider(binding.id, cx);
        state.provider_back(cx);
    });
    fixture
        .state
        .read_with(cx, |state, _| assert!(state.providers.page.is_none()));
}

/// The switch for copies is one for the project and is kept on each provider.
#[gpui::test]
fn ways_to_work_are_sent_when_they_change(cx: &mut TestAppContext) {
    let (fixture, connection) = with_providers(cx);
    let rows = [active(connection), active(connection)];
    fixture.event(cx, config(rows.iter().map(row).collect()));
    fixture.with(cx, |state, _, cx| {
        state.set_default_way(Way::Live, cx);
        state.set_steps_policy(StepsPolicy::Upstream, cx);
        state.set_keep_in_step(true, cx);
    });
    let said = fixture.requests();
    assert!(said.iter().any(|one| matches!(
        one,
        ProvidersRequest::SetWork { work } if work.way == Way::Live && work.steps == StepsPolicy::Upstream
    )));
    let kept = said
        .iter()
        .filter(
            |one| matches!(one, ProvidersRequest::Save { provider } if provider.setup.keep_in_step),
        )
        .count();
    assert_eq!(kept, 2);
}

// ── The rules of the page ────────────────────────────────────────────

fn page() -> kubiq::state::providers_page::ProviderPage {
    let mut page =
        kubiq::state::providers_page::ProviderPage::new(active(ConnectionId::generate()));
    page.description = Some(described());
    page
}

/// Another container has other types, states and people, so nothing that names one of them stays.
/// A name that the user typed does.
#[test]
fn another_container_drops_what_named_the_old_one() {
    let mut page = page();
    page.binding.setup.name = "Mine".into();
    page.binding.setup.types.insert("Bug".into(), Role::Hidden);
    page.binding.setup.start_state = Some("doing".into());
    page.binding.setup.teams.push(FacetValue {
        id: "1".into(),
        label: "Web".into(),
    });
    page.test = Test::Done(passed());
    page.set_container(&RemoteContainer {
        id: RemoteContainerId::new("other"),
        name: "Other".into(),
        url: String::new(),
    });
    let setup = &page.binding.setup;
    assert_eq!(setup.name, "Mine");
    assert!(setup.types.is_empty() && setup.teams.is_empty() && setup.start_state.is_none());
    assert_eq!(
        page.test,
        Test::None,
        "the test was about the old container"
    );
}

/// A draft says what it has and what it needs, in the order of the page.
#[test]
fn a_draft_lists_what_it_needs() {
    let traits = info().traits;
    let binding = Binding::draft(&info(), ConnectionId::generate());
    let mut page = kubiq::state::providers_page::ProviderPage::new(binding);
    assert_eq!(page.missing(&traits), ["choose the project", "test"]);
    page.set_container(&container());
    let open = |page: &kubiq::state::providers_page::ProviderPage| -> Vec<Need> {
        let needs = page.needs().into_iter().filter(|(_, done)| !done);
        needs.map(|(need, _)| need).collect()
    };
    assert_eq!(open(&page), [Need::Test]);
    page.binding.setup.branch_pattern = "feature".into();
    assert_eq!(open(&page), [Need::Pattern, Need::Test]);
}

/// *Do not change it* turns the state off at the start and at the end. Another choice turns it on.
#[gpui::test]
fn a_point_of_the_work_can_leave_the_state_alone(cx: &mut TestAppContext) {
    let (fixture, connection) = with_providers(cx);
    let binding = active(connection);
    fixture.event(cx, config(vec![row(&binding)]));
    fixture.with(cx, |state, _, cx| {
        state.open_provider(binding.id, cx);
        state.set_provider_end(WorkEnd::Start, false, None, cx);
        state.set_provider_end(WorkEnd::End, false, None, cx);
        state.toggle_provider_area("Shop\\Web".into(), cx);
        state.toggle_provider_area("Shop\\Mobile".into(), cx);
        state.toggle_provider_area("Shop\\Web".into(), cx);
    });
    let setup = |fixture: &Fixture, cx: &mut TestAppContext| {
        fixture.state.read_with(cx, |state, _| {
            let page = state.providers.page.as_ref().expect("the page is open");
            page.binding.setup.clone()
        })
    };
    let held = setup(&fixture, cx);
    assert!(!held.work_state && !held.finish_state);
    assert_eq!(held.areas, ["Shop\\Mobile"]);
    fixture.with(cx, |state, _, cx| {
        state.set_provider_end(WorkEnd::Start, true, Some("doing".into()), cx);
        state.set_provider_view_only(true, cx);
    });
    let held = setup(&fixture, cx);
    assert!(held.work_state && held.view_only);
    assert_eq!(held.start_state.as_deref(), Some("doing"));
    assert!(!Group::NewItem.shown(&held), "nothing new is made");
}

/// A sign-in that was made for the form of another provider opens that form again, with the
/// address that was typed and the connection that was made.
#[gpui::test]
fn a_sign_in_goes_back_to_the_form_that_asked(cx: &mut TestAppContext) {
    let (fixture, _) = with_providers(cx);
    let via = ConnectionId::generate();
    let address = "https://dev.azure.com/contoso";
    fixture.with(cx, |state, window, cx| {
        state.open_connect(window, cx);
        let stale = &state.login_account_input;
        stale.update(cx, |input, cx| input.set_value("My CLI", window, cx));
        state.connect_with(
            ConnectReturn {
                provider: ProviderId::AzureDevops,
                address: address.into(),
            },
            via,
            cx,
        );
    });
    cx.run_until_parked();
    fixture.state.read_with(cx, |state, cx| {
        let form = state.connect_form(cx).expect("the form is open");
        assert_eq!(form.provider, ProviderId::AzureDevops);
        assert_eq!(form.way(), Some(AuthKind::Entra));
        assert_eq!((form.via, form.address.as_str()), (Some(via), address));
        assert!(form.check().is_empty(), "{:?}", form.check());
        assert_ne!(form.name, "My CLI");
    });
}

/// A standard field has one source.
#[test]
fn one_custom_field_fills_a_standard_field() {
    let mut page = page();
    page.set_fills("severity", Some(StandardField::Estimate));
    page.set_fills("points", Some(StandardField::Estimate));
    let fills = |key: &str| {
        page.binding
            .setup
            .fields
            .get(key)
            .and_then(|held| held.fills)
    };
    assert_eq!(fills("points"), Some(StandardField::Estimate));
    assert_eq!(fills("severity"), None);
}

/// A provider in use is saved without a test, until it points at something else.
#[test]
fn a_moved_provider_needs_a_new_test() {
    let traits = info().traits;
    let mut page = page();
    assert!(page.cannot_save(&traits).is_some(), "nothing changed");
    page.binding.setup.colour = 3;
    assert_eq!(page.cannot_save(&traits), None);
    page.binding.connection = ConnectionId::generate();
    assert!(page.cannot_save(&traits).is_some());
    page.test = Test::Done(passed());
    assert_eq!(page.cannot_save(&traits), None);
    page.binding.setup.tracker = false;
    page.binding.setup.forge = false;
    assert!(
        page.cannot_save(&traits).is_some(),
        "it is used for nothing"
    );
}

/// A closed group says its value.
#[test]
fn a_closed_group_says_its_value() {
    let traits = info().traits;
    let mut page = page();
    page.binding.setup.agents.comment = AgentRight::Allowed;
    let says = |group: Group, part: &str| {
        let line = page.summary(group, &traits);
        assert!(line.contains(part), "{group:?} says {line:?}, not {part:?}");
    };
    says(Group::Scope, "Shop");
    says(Group::Assignee, "Me, Unassigned");
    says(Group::Types, "bug is a task");
    says(Group::Types, "chore is a step");
    says(Group::States, "3 states mapped");
    says(Group::States, "start Doing, end Closed");
    says(Group::NewItem, "1 required field");
    says(Group::Agents, "comment freely");

    let mut empty = kubiq::state::providers_page::ProviderPage::new(Binding::draft(
        &info(),
        ConnectionId::generate(),
    ));
    assert_eq!(empty.summary(Group::Types, &traits), "After the project");
    assert!(to_do(&empty.binding, &traits).contains("choose the project"));
    empty.binding.setup.tracker = false;
    let shown = Group::ALL
        .iter()
        .filter(|group| group.shown(&empty.binding.setup));
    assert_eq!(shown.count(), 3, "the item groups leave with the tracker");
}

#[test]
fn a_count_reads_as_a_sentence() {
    assert_eq!(count_line(None), None);
    assert_eq!(count_line(Some((None, None))), None);
    let line = |matches, mine| count_line(Some((Some(matches), Some(mine)))).expect("counted");
    assert!(line(42, 6).starts_with("42 items match "));
    assert!(line(1, 1).starts_with("1 item matches "));
}
