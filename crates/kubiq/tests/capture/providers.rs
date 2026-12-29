//! The connectors and the project providers: the fixture, and the scenes of the settings.
//!
//! [`seed`] fills a window with connections, provider kinds and project providers, as the host
//! sends them. A screen that shows project providers starts from it: add a function like
//! [`connect_scenes`] here for each surface, and call it from [`providers_capture`]. A question
//! that the screen asks is answered with [`answer`].

use kubiq::state::providers::Ask;
use kubiq::state::providers_page::{ExploreTab, Group, ProvidersMenu, SettingsAsk};
use kubiq_proto::connectors::{AuthKind, ConnectError, Connection, ProviderId};
use kubiq_proto::ids::{ConnectionId, TaskSrcQueryId};
use kubiq_proto::messages::{ConnectionInfo, LoginStatus};
use kubiq_proto::providers::{
    Category, Description, FieldInfo, FieldKind, Person, ProviderRow, ProvidersEvent, Reach,
    Refusal, Role, StandardField, StateInfo, States, Steps, TestReport, Traits, TypeInfo, Words,
    Work,
};
use kubiq_proto::tasksrc::{
    Binding, FacetValue, ProviderCaps, ProviderInfo, RemoteContainer, RemoteContainerId,
};

use super::*;

/// What [`seed`] put in the window, for a scene that needs to name one.
pub struct Seeded {
    pub github: ConnectionId,
    pub infos: Vec<ProviderInfo>,
    pub rows: Vec<ProviderRow>,
}

impl Seeded {
    fn config(&self) -> ProvidersEvent {
        ProvidersEvent::Config {
            rows: self.rows.clone(),
            work: Work::default(),
            infos: self.infos.clone(),
        }
    }
}

/// Send one event of the family for the project on screen.
pub fn tell(fx: &mut Fx, event: ProvidersEvent) {
    let project_id = fx.project;
    fx.send(Message::ProvidersEvent {
        project_id,
        event: Box::new(event),
    });
}

/// Answer every open question that `ask` picks.
pub fn answer(
    fx: &mut Fx,
    ask: impl Fn(&Ask) -> bool,
    event: impl Fn(TaskSrcQueryId) -> ProvidersEvent,
) {
    let state = fx.state.clone();
    let open: Vec<TaskSrcQueryId> = state.read_with(&fx.cx, |state, _| {
        let asking = state.providers.asking.iter();
        asking
            .filter(|(_, one)| ask(one))
            .map(|(id, _)| *id)
            .collect()
    });
    for id in open {
        tell(fx, event(id));
    }
}

fn connection(provider: ProviderId, label: &str, instance: Option<&str>) -> ConnectionInfo {
    ConnectionInfo {
        connection: Connection {
            id: ConnectionId::generate(),
            provider,
            label: label.into(),
            instance: instance.map(str::to_string),
            auth: AuthKind::Token,
            scopes: Vec::new(),
            account: "sam@contoso.example".into(),
            client_id: None,
            oauth_app: None,
            via: None,
            own_cli: false,
        },
        status: LoginStatus::Unknown,
        pinned: false,
    }
}

fn kind(
    id: &'static str,
    label: &'static str,
    connector: ProviderId,
    words: [&str; 3],
    traits: Traits,
) -> ProviderInfo {
    ProviderInfo {
        id,
        label,
        caps: ProviderCaps::default(),
        config_schema: Vec::new(),
        connector: Some(connector),
        traits: Traits {
            words: Words {
                container: words[0].into(),
                items: words[1].into(),
                cycle: words[2].into(),
                query: traits.words.query.clone(),
            },
            tracker: true,
            ..traits
        },
    }
}

fn reach(label: &str, ok: bool, note: &str) -> Reach {
    Reach {
        label: label.into(),
        ok,
        note: note.into(),
        link: None,
    }
}

/// Three connections, three kinds of provider and four project providers: two in use, one refused
/// and one draft.
pub fn seed(fx: &mut Fx) -> Seeded {
    let ado = connection(
        ProviderId::AzureDevops,
        "contoso \u{b7} Azure DevOps",
        Some("https://dev.azure.com/contoso"),
    );
    let github = connection(ProviderId::Github, "GitHub", None);
    let trello = connection(ProviderId::Trello, "Boards", None);
    let ids = [&ado, &github, &trello].map(|one| one.connection.id);
    fx.send(Message::Connections {
        connections: vec![ado, github, trello],
        bundled: Vec::new(),
    });

    let mut query = Traits {
        forge: true,
        repos: true,
        teams: true,
        steps: Steps::Items,
        states: States::Workflow,
        ..Traits::default()
    };
    query.words.query = Some("WIQL".into());
    let infos = vec![
        kind(
            "azure-devops",
            "Azure DevOps",
            ProviderId::AzureDevops,
            ["Project", "Work items", "Sprint"],
            query,
        ),
        kind(
            "github",
            "GitHub",
            ProviderId::Github,
            ["Repository", "Issues", "Milestone"],
            Traits {
                forge: true,
                states: States::OpenClosed,
                ..Traits::default()
            },
        ),
        kind(
            "trello",
            "Trello",
            ProviderId::Trello,
            ["Board", "Cards", "Due date"],
            Traits {
                states: States::Columns,
                steps: Steps::Checks,
                ..Traits::default()
            },
        ),
    ];
    let make = |at: usize, name: &str, container: &str, draft: bool| {
        let mut binding = Binding::draft(&infos[at], ids[at]);
        binding.container = RemoteContainerId::new(container);
        binding.setup.container_name = container.into();
        if !name.is_empty() {
            binding.setup.name = name.into();
        }
        binding.setup.draft = draft;
        binding
    };
    let mut shop = make(0, "Shop", "Shop", false);
    shop.setup.colour = 0;
    shop.setup.teams = vec![facet("Web"), facet("Mobile")];
    shop.setup.repos = vec![facet("shop-web"), facet("shop-api")];
    shop.setup.areas = vec!["Shop\\Web".into()];
    let mut web = make(1, "Website", "contoso/website", false);
    web.setup.colour = 3;
    let mut plans = make(2, "Plans", "Plans", false);
    plans.setup.colour = 5;
    let draft = make(1, "", "", true);
    let row = |binding, refused| ProviderRow { binding, refused };
    let seeded = Seeded {
        github: ids[1],
        rows: vec![
            row(shop, None),
            row(web, None),
            row(plans, Some(Refusal::Auth("The token expired.".into()))),
            row(draft, None),
        ],
        infos,
    };
    // The questions of an earlier project are gone by now, so the configuration is the first word.
    tell(fx, seeded.config());
    seeded
}

fn facet(name: &str) -> FacetValue {
    FacetValue {
        id: name.into(),
        label: name.into(),
    }
}

fn description() -> Description {
    let of = |name: &str, role, custom, required: &[&str]| TypeInfo {
        name: name.into(),
        role,
        custom,
        required: required.iter().map(|key| key.to_string()).collect(),
    };
    let state = |name: &str, category| StateInfo {
        id: name.into(),
        name: name.into(),
        category,
    };
    let field = |label: &str, kind, values: &[&str]| FieldInfo {
        key: label.to_lowercase(),
        label: label.into(),
        kind,
        values: values.iter().map(|value| value.to_string()).collect(),
        writable: true,
    };
    let person = |name: &str, me| Person {
        id: name.into(),
        name: name.into(),
        me,
    };
    Description {
        // Enough of them to need the search.
        teams: ["Web", "Mobile", "Platform"]
            .into_iter()
            .map(facet)
            .chain((1..30).map(|at| facet(&format!("Shop regional storefront {at}"))))
            .collect(),
        repos: vec![facet("shop-web"), facet("shop-api"), facet("infra")],
        types: vec![
            of("Epic", Role::Group, false, &[]),
            of("User Story", Role::Task, false, &["customer", "severity"]),
            of("Bug", Role::Task, false, &["severity"]),
            of("Task", Role::Step, false, &[]),
            of("Risk", Role::Hidden, true, &[]),
        ],
        states: vec![
            state("New", Category::Proposed),
            state("Active", Category::Active),
            state("In Review", Category::Review),
            state("Closed", Category::Done),
            state("Removed", Category::Dropped),
        ],
        fields: vec![
            field(
                "Severity",
                FieldKind::Choice,
                &["1 - Critical", "2 - High", "3 - Medium"],
            ),
            field("Customer", FieldKind::Text, &[]),
            field("Points", FieldKind::Number, &[]),
            field("Ledger", FieldKind::Unknown, &[]),
        ],
        people: vec![person("Sam Rivera", true), person("Alex Moreau", false)],
        cycles: Vec::new(),
        areas: vec!["Shop\\Web".into(), "Shop\\Mobile".into()],
        labels: Vec::new(),
    }
}

fn report() -> TestReport {
    TestReport {
        who: "sam@contoso.example".into(),
        lines: vec![
            reach("Work items", true, "42 match"),
            reach("Code", true, "2 repositories"),
            reach("Builds", false, "The token has no Build permission"),
        ],
        matches: Some(42),
        mine: Some(6),
    }
}

fn is(which: SettingsAsk) -> impl Fn(&Ask) -> bool {
    move |ask| *ask == Ask::Settings(which)
}

/// *Access token* in the summary of the connect form.
const CONNECT_GO_TO_TOKEN: (f32, f32) = (760., 350.);

/// Settings › Connectors, and every step of the connect page.
pub fn connect_scenes(fx: &mut Fx, tag: &str, seeded: &Seeded) {
    update(fx, |s, _, cx| {
        s.open_connectors_settings(cx);
        let all: Vec<ConnectionId> = s
            .workbench
            .settings
            .host
            .connections
            .iter()
            .map(|one| one.id)
            .collect();
        for id in all {
            s.check_reach(id, cx);
        }
    });
    let ids: Vec<ConnectionId> = fx.state.read_with(&fx.cx, |s, _| {
        let held = s.workbench.settings.host.connections.iter();
        held.map(|one| one.id).collect()
    });
    let signed = reach("Signed in", true, "");
    let full = vec![
        signed.clone(),
        reach("Work items", true, ""),
        reach("Code", true, ""),
        reach("Builds", false, "The token has no Build permission"),
    ];
    let refused = vec![reach("Signed in", false, "The token expired.")];
    for (id, reach) in [(ids[0], full.clone()), (ids[2], refused)] {
        fx.send(Message::ConnectionReach {
            connection: id,
            reach,
        });
    }
    fx.shot(&format!("{tag}-connect-list"));

    update(fx, |s, window, cx| s.open_connect(window, cx));
    fx.shot(&format!("{tag}-connect-cards"));
    update(fx, |s, _, cx| {
        s.pick_connect_provider(ProviderId::AzureDevops, cx);
        s.pick_connect_auth(AuthKind::Token, cx);
    });
    // The first frame fills in the suggested name.
    fx.shot(&format!("{tag}-connect-empty"));
    update(fx, |s, _, cx| s.start_connect(cx));
    fx.shot(&format!("{tag}-connect-errors"));
    // A name in the summary goes to its row.
    fx.click(CONNECT_GO_TO_TOKEN.0, CONNECT_GO_TO_TOKEN.1);
    // The scroll runs on the next frame, and a headless window asks for none.
    fx.cx
        .update_window(fx.window, |_, window, cx| window.simulate_next_frame(cx))
        .unwrap();
    fx.shot(&format!("{tag}-connect-errors-token"));
    update(fx, |s, window, cx| {
        s.cancel_connect(window, cx);
        s.open_connect(window, cx);
        s.pick_connect_provider(ProviderId::Github, cx);
        s.pick_connect_auth(AuthKind::Token, cx);
        s.set_connect_own_server(true, cx);
    });
    fx.shot(&format!("{tag}-connect-own-server"));
    update(fx, |s, window, cx| {
        s.set_connect_own_server(false, cx);
        s.connect_secret_input
            .update(cx, |field, cx| field.set_value("sample", window, cx));
    });
    // A frame, so that the suggested name is in its field.
    fx.shot(&format!("{tag}-connect-form"));
    update(fx, |s, _, cx| s.start_connect(cx));
    fx.shot(&format!("{tag}-connect-checking"));
    let flow = |fx: &Fx| {
        fx.state.read_with(&fx.cx, |s, _| {
            let connect = s.workbench.settings.connect.as_ref();
            connect.expect("the connect page is up").connect_id
        })
    };
    let connect_id = flow(fx);
    fx.send(Message::ConnectFailed {
        connect_id,
        error: ConnectError::Http("401 Unauthorized".into()),
    });
    fx.shot(&format!("{tag}-connect-refused"));
    update(fx, |s, _, cx| s.start_connect(cx));
    let connect_id = flow(fx);
    let mut made = connection(ProviderId::Github, "GitHub", None);
    made.connection.id = seeded.github;
    fx.send(Message::ConnectCaptured {
        connect_id,
        connection: made,
    });
    fx.send(Message::ConnectionReach {
        connection: seeded.github,
        reach: full,
    });
    fx.shot(&format!("{tag}-connect-connected"));
    update(fx, |s, window, cx| {
        s.cancel_connect(window, cx);
        s.reconnect(ids[2], window, cx);
    });
    fx.shot(&format!("{tag}-connect-reconnect"));
    update(fx, |s, window, cx| {
        s.cancel_connect(window, cx);
        s.close_settings(cx);
    });
}

/// Project settings › Project providers: the list, the dialogs, a draft and one in use.
pub fn provider_scenes(fx: &mut Fx, tag: &str, seeded: &Seeded) {
    let [shop, _, plans, draft] = [0, 1, 2, 3].map(|at| seeded.rows[at].binding.id);
    update(fx, |s, _, cx| s.open_providers_settings(cx));
    answer(
        fx,
        |ask| matches!(ask, Ask::Settings(SettingsAsk::Row(_))),
        |ask| ProvidersEvent::Tested {
            ask,
            report: report(),
        },
    );
    fx.shot(&format!("{tag}-providers-list"));
    update(fx, |s, _, cx| s.open_add_provider(cx));
    fx.shot(&format!("{tag}-providers-add"));

    update(fx, |s, _, cx| {
        s.close_add_provider(cx);
        s.open_provider(draft, cx);
    });
    answer(fx, is(SettingsAsk::Containers), |ask| {
        ProvidersEvent::Containers {
            ask,
            rows: vec![RemoteContainer {
                id: RemoteContainerId::new("contoso/shop"),
                name: "contoso/shop".into(),
                url: String::new(),
            }],
        }
    });
    fx.shot(&format!("{tag}-providers-draft"));

    update(fx, |s, _, cx| {
        s.close_provider_page(cx);
        s.open_provider(shop, cx);
        s.test_provider(cx);
    });
    answer(fx, is(SettingsAsk::Containers), |ask| {
        ProvidersEvent::Containers {
            ask,
            rows: vec![RemoteContainer {
                id: RemoteContainerId::new("Shop"),
                name: "Shop".into(),
                url: String::new(),
            }],
        }
    });
    answer(fx, is(SettingsAsk::Describe), |ask| {
        ProvidersEvent::Described {
            ask,
            description: Box::new(description()),
        }
    });
    answer(fx, is(SettingsAsk::Test), |ask| {
        let mut report = report();
        report.lines.retain(|line| line.ok);
        ProvidersEvent::Tested { ask, report }
    });
    update(fx, |s, _, cx| {
        s.edit_provider(
            |page| page.set_fills("points", Some(StandardField::Estimate)),
            cx,
        )
    });
    fx.shot(&format!("{tag}-providers-active"));
    update(fx, |s, _, cx| {
        s.open_providers_menu(ProvidersMenu::Teams, cx)
    });
    fx.shot(&format!("{tag}-providers-teams"));
    update(fx, |s, _, cx| s.close_providers_menu(cx));
    for _ in 0..6 {
        scroll(fx, -400.);
    }
    fx.shot(&format!("{tag}-providers-active-groups"));
    // One group at a time, with its row near the top of the page. The closed page is at its end,
    // where the second group is the first row.
    for (at, group) in Group::ALL.into_iter().enumerate() {
        for _ in 0..6 {
            scroll(fx, -400.);
        }
        scroll(fx, GROUP_ROW);
        update(fx, |s, _, cx| s.toggle_provider_group(group, cx));
        // A frame at the new height, so that the page can scroll further.
        scroll(fx, 0.);
        scroll(fx, -GROUP_ROW * at as f32);
        fx.shot(&format!("{tag}-providers-group-{group:?}").to_lowercase());
        update(fx, |s, _, cx| s.toggle_provider_group(group, cx));
    }

    update(fx, |s, _, cx| s.open_explore(cx));
    answer(fx, is(SettingsAsk::Explore), |ask| {
        ProvidersEvent::Explored {
            ask,
            items: Vec::new(),
            pulls: Vec::new(),
            description: Box::new(description()),
        }
    });
    update(fx, |s, _, cx| s.set_explore_tab(ExploreTab::Types, cx));
    fx.shot(&format!("{tag}-providers-explore"));
    update(fx, |s, _, cx| {
        s.close_explore(cx);
        s.provider_back(cx);
    });
    fx.shot(&format!("{tag}-providers-discard"));
    update(fx, |s, _, cx| {
        s.close_provider_page(cx);
        s.open_provider(plans, cx);
    });
    for _ in 0..6 {
        scroll(fx, 400.);
    }
    fx.shot(&format!("{tag}-providers-refused"));
    update(fx, |s, _, cx| s.detail_ask_delete(cx));
    fx.shot(&format!("{tag}-providers-remove"));
    update(fx, |s, _, cx| {
        s.close_provider_page(cx);
        s.close_project_settings(cx);
    });
}

/// The height of a closed group's row.
const GROUP_ROW: f32 = 47.;

/// Project settings › Ways to work, with the copies off and on, and the copy settings.
pub fn ways_scenes(fx: &mut Fx, tag: &str, seeded: &Seeded) {
    let shop = seeded.rows[0].binding.id;
    let show = |s: &mut AppState, cx: &mut gpui::Context<AppState>| {
        s.open_edit_project(cx);
        s.set_sink_project_nav(
            kubiq::state::sink::ProjectNav(kubiq::ext::ids::PROJECT_WAYS),
            cx,
        );
    };
    update(fx, |s, _, cx| show(s, cx));
    fx.shot(&format!("{tag}-ways"));
    update(fx, |s, _, cx| s.set_keep_in_step(true, cx));
    // A frame with the copies, so that the page can scroll to them.
    scroll(fx, 0.);
    scroll(fx, -900.);
    fx.shot(&format!("{tag}-ways-copies"));
    update(fx, |s, _, cx| s.open_copy_settings(shop, cx));
    fx.shot(&format!("{tag}-ways-copy-settings"));
    scroll(fx, -1200.);
    fx.shot(&format!("{tag}-ways-copy-settings-end"));
    update(fx, |s, _, cx| {
        s.close_copy_settings(cx);
        s.set_keep_in_step(false, cx);
        s.close_project_settings(cx);
    });
}

#[test]
#[ignore]
fn providers_capture() {
    let mut fx = open();
    let seeded = seed(&mut fx);
    for (theme, tag) in [(ThemeId::DARK, "dark"), (ThemeId::LIGHT, "light")] {
        fx.theme(theme);
        connect_scenes(&mut fx, tag, &seeded);
        provider_scenes(&mut fx, tag, &seeded);
        ways_scenes(&mut fx, tag, &seeded);
    }
}
