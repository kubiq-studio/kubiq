//! Query files (`inbox-unified-explorer` §7.2, §7.3): a file of the query store opens as an item
//! tab on the query facet, the connection picker updates the cache, a file with no cached
//! connection asks on its first Run, and the old `DbSql` drafts move into the store once.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::Duration;

use chrono::Utc;
use gpui::{AppContext as _, Entity, TestAppContext, WindowHandle};
use gpui_component::Root;
use kubiq::app::{AppState, BusHub};
use kubiq::state::WindowRegistry;
use kubiq::state::db::sql::Scope;
use kubiq::state::db::{DbSqlTab, db_sql_key};
use kubiq::state::prefs;
use kubiq_proto::bus::{self, FromClient, To};
use kubiq_proto::db::{ConnectionConfig, DbConnection, DbKeystore, DbKind, PasswordState};
use kubiq_proto::ids::{DbConnId, DbSessionId, ProjectId};
use kubiq_proto::messages::Message;
use kubiq_proto::projects::{ProjectHealth, ProjectRecord, ProjectSnapshot, Scope as PrefScope};

struct Fixture {
    state: Entity<AppState>,
    _window: WindowHandle<Root>,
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
        let fixture = Self {
            state,
            _window: window,
            host,
            project,
        };
        fixture.said();
        fixture
    }

    fn deliver(&self, message: Message, cx: &mut TestAppContext) {
        self.host.send(To::Everyone, message);
        cx.run_until_parked();
    }

    fn list(&self, connections: Vec<DbConnection>, cx: &mut TestAppContext) {
        self.deliver(
            Message::DbConnectionsListed {
                project_id: self.project,
                connections,
                keystore: DbKeystore::Ready,
            },
            cx,
        );
    }

    fn store(&self, files: &[&str], connections: &[(&str, DbConnId)], cx: &mut TestAppContext) {
        self.deliver(
            Message::QueryFilesListed {
                project_id: self.project,
                files: files.iter().map(|f| f.to_string()).collect(),
                connections: connections
                    .iter()
                    .map(|(k, v)| (k.to_string(), *v))
                    .collect::<BTreeMap<_, _>>(),
            },
            cx,
        );
    }

    /// Every message the window sent since the last call.
    fn said(&self) -> Vec<Message> {
        let mut said = Vec::new();
        while let Ok(event) = self.host.recv_timeout(Duration::from_millis(200)) {
            if let FromClient::Said { message, .. } = event {
                said.push(message);
            }
        }
        said
    }

    fn update(
        &self,
        cx: &mut TestAppContext,
        f: impl FnOnce(&mut AppState, &mut gpui::Context<AppState>),
    ) {
        self.state.update(cx, f);
        cx.run_until_parked();
    }

    /// `(session, text, conn, unpicked)` of the SQL tab behind a query file.
    fn tab(
        &self,
        address: &str,
        cx: &mut TestAppContext,
    ) -> Option<(DbSessionId, String, DbConnId, bool)> {
        self.state.read_with(cx, |state, cx| {
            let tab: &DbSqlTab = state.db(cx)?.query_tab(address)?;
            Some((tab.session, tab.text.clone(), tab.conn, tab.unpicked))
        })
    }

    fn leaves(&self, needle: &str, cx: &mut TestAppContext) -> usize {
        let blob = self.state.read_with(cx, |state, cx| {
            serde_json::to_string(&state.dock().read(cx).dump(cx)).unwrap_or_default()
        });
        blob.matches(needle).count()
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

fn pg(id: DbConnId, name: &str) -> DbConnection {
    let mut config = ConnectionConfig::new(DbKind::Postgres);
    config.name = name.to_string();
    DbConnection {
        id,
        config,
        password: PasswordState::default(),
        agent: Default::default(),
        ssh: None,
        advanced: false,
    }
}

/// The connection list asks for the store. A store file opens as an item tab whose SQL tab reads
/// the file's text and runs on the cached connection.
#[gpui::test]
fn a_store_file_opens_as_an_item_on_its_cached_connection(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let conn = DbConnId::generate();
    fixture.list(vec![pg(conn, "main")], cx);
    assert!(
        fixture
            .said()
            .iter()
            .any(|m| matches!(m, Message::QueryFiles { .. })),
        "the connection list asks for the query store"
    );
    fixture.store(&["top.sql"], &[("queries/top.sql", conn)], cx);

    fixture.update(cx, |state, cx| state.open_query_file("top.sql", cx));
    assert_eq!(fixture.leaves("queries:top.sql", cx), 1, "one item tab");
    let said = fixture.said();
    assert!(
        said.iter()
            .any(|m| matches!(m, Message::ReadQueryFile { path, .. } if path == "top.sql")),
        "the file's text is asked for: {said:?}"
    );
    let (_, _, tab_conn, unpicked) = fixture.tab("queries/top.sql", cx).expect("a SQL tab");
    assert_eq!(tab_conn, conn);
    assert!(!unpicked);

    fixture.deliver(
        Message::QueryFileText {
            project_id: fixture.project,
            path: "top.sql".into(),
            text: "select 1;".into(),
        },
        cx,
    );
    let (_, text, _, _) = fixture.tab("queries/top.sql", cx).expect("a SQL tab");
    assert_eq!(text, "select 1;");

    // Opening it again shows the same tab.
    fixture.update(cx, |state, cx| state.open_query_file("top.sql", cx));
    assert_eq!(fixture.leaves("queries:top.sql", cx), 1);
}

/// A file with no cache entry is unpicked: Run asks for a connection and sends nothing. The
/// picker's choice applies at once and updates the cache.
#[gpui::test]
fn the_picker_chooses_and_updates_the_cache(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let (a, b) = (DbConnId::generate(), DbConnId::generate());
    fixture.list(vec![pg(a, "main"), pg(b, "replica")], cx);
    fixture.store(&["new.sql"], &[], cx);
    fixture.update(cx, |state, cx| state.open_query_file("new.sql", cx));
    fixture.deliver(
        Message::QueryFileText {
            project_id: fixture.project,
            path: "new.sql".into(),
            text: "select 1;".into(),
        },
        cx,
    );
    fixture.said();
    let (session, _, _, unpicked) = fixture.tab("queries/new.sql", cx).expect("a SQL tab");
    assert!(unpicked, "no cache entry: no connection yet");

    fixture.update(cx, |state, cx| {
        state.db_sql_run(session, Scope::Statement, cx)
    });
    assert!(
        !fixture
            .said()
            .iter()
            .any(|m| matches!(m, Message::DbQuery { .. })),
        "an unpicked file runs nothing"
    );
    let notice = fixture.state.read_with(cx, |state, cx| {
        state
            .db(cx)
            .and_then(|db| db.query_tab("queries/new.sql"))
            .and_then(|tab| tab.notice.clone())
    });
    assert!(notice.is_some_and(|n| n.error), "Run asks for a connection");

    fixture.update(cx, |state, cx| state.pick_query_connection(session, b, cx));
    let (_, _, conn, unpicked) = fixture.tab("queries/new.sql", cx).expect("a SQL tab");
    assert_eq!(conn, b);
    assert!(!unpicked);
    let cached = fixture.state.read_with(cx, |state, cx| {
        state
            .db(cx)
            .and_then(|db| db.queries.connections.get("queries/new.sql").copied())
    });
    assert_eq!(cached, Some(b), "the window's cache is updated at once");
    let said = fixture.said();
    assert!(
        said.iter().any(|m| matches!(
            m,
            Message::SetQueryConnection { address, conn: Some(c), .. }
                if address == "queries/new.sql" && *c == b
        )),
        "the host's cache is told: {said:?}"
    );
}

/// A new query goes to the store, named after its connection, and opens as an item tab.
#[gpui::test]
fn a_new_query_is_a_store_file(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let conn = DbConnId::generate();
    fixture.list(vec![pg(conn, "main")], cx);
    fixture.store(&["main.sql"], &[], cx);
    fixture.said();

    fixture.update(cx, |state, cx| {
        state.open_db_sql_text(conn, None, "select 2;".into(), cx);
    });
    let said = fixture.said();
    assert!(
        said.iter().any(|m| matches!(
            m,
            Message::WriteQueryFile { path, text, create: true, .. }
                if path == "main 2.sql" && text == "select 2;"
        )),
        "a free name in the store: {said:?}"
    );
    assert_eq!(fixture.leaves("queries:main 2.sql", cx), 1);
    assert_eq!(fixture.leaves("kubiq.db.sql", cx), 0, "no old SQL tab");
    let (_, text, tab_conn, unpicked) = fixture.tab("queries/main 2.sql", cx).expect("a SQL tab");
    assert_eq!(
        (text.as_str(), tab_conn, unpicked),
        ("select 2;", conn, false)
    );
}

/// The `DbSql` drafts of an old view blob move into the store once: one file each, with the
/// draft's connection cached, and the blob forgets them.
#[gpui::test]
fn old_sql_drafts_move_into_the_store(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let conn = DbConnId::generate();
    let session = DbSessionId::generate();
    let view = prefs::ViewPrefs {
        db_sql_drafts: vec![prefs::DbSqlDraft {
            key: db_sql_key(session),
            conn: conn.to_string(),
            database: None,
            text: "select 3;".into(),
        }],
        ..prefs::ViewPrefs::default()
    };
    fixture.deliver(
        Message::Preferences {
            scope: PrefScope::Project(fixture.project),
            value: Some(prefs::encode(&view)),
        },
        cx,
    );
    fixture.list(vec![pg(conn, "main")], cx);
    fixture.store(&[], &[], cx);

    let said = fixture.said();
    assert!(
        said.iter().any(|m| matches!(
            m,
            Message::WriteQueryFile { path, text, create: true, .. }
                if path == "main.sql" && text == "select 3;"
        )),
        "the draft became a store file: {said:?}"
    );
    assert!(said.iter().any(|m| matches!(
        m,
        Message::SetQueryConnection { address, conn: Some(c), .. }
            if address == "queries/main.sql" && *c == conn
    )));
    let stored = said.iter().find_map(|m| match m {
        Message::SetPreferences {
            scope: PrefScope::Project(_),
            value,
        } => prefs::decode::<prefs::ViewPrefs>(value),
        _ => None,
    });
    assert!(
        stored.is_some_and(|view| view.db_sql_drafts.is_empty()),
        "the blob forgets the drafts"
    );

    // A second listing migrates nothing again.
    fixture.store(&["main.sql"], &[("queries/main.sql", conn)], cx);
    assert!(
        !fixture
            .said()
            .iter()
            .any(|m| matches!(m, Message::WriteQueryFile { .. }))
    );
}
