//! Query files (`inbox-unified-explorer` §7.2, §7.3): a file of the query store opens as an item
//! tab on the query facet, the connection picker updates the cache, a file with no cached
//! connection asks on its first Run, and the old `DbSql` drafts move into the store once.

#[cfg(feature = "gpui-fast")]
extern crate gpui_fast as gpui;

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
        self.store_with(files, &[], connections, cx);
    }

    fn store_with(
        &self,
        files: &[&str],
        folders: &[&str],
        connections: &[(&str, DbConnId)],
        cx: &mut TestAppContext,
    ) {
        self.deliver(
            Message::QueryFilesListed {
                project_id: self.project,
                files: files.iter().map(|f| f.to_string()).collect(),
                folders: folders.iter().map(|f| f.to_string()).collect(),
                connections: connections
                    .iter()
                    .map(|(k, v)| (k.to_string(), *v))
                    .collect::<BTreeMap<_, _>>(),
                databases: BTreeMap::new(),
            },
            cx,
        );
    }

    fn created(&self, request: &str, result: Result<&str, &str>, cx: &mut TestAppContext) {
        self.deliver(
            Message::QueryFileCreated {
                project_id: self.project,
                request: request.to_string(),
                result: result.map(str::to_string).map_err(str::to_string),
            },
            cx,
        );
    }

    fn text(&self, path: &str, text: &str, cx: &mut TestAppContext) {
        self.deliver(
            Message::QueryFileText {
                project_id: self.project,
                path: path.into(),
                text: text.into(),
            },
            cx,
        );
    }

    fn prefs(&self, view: &prefs::ViewPrefs, cx: &mut TestAppContext) {
        self.deliver(
            Message::Preferences {
                scope: PrefScope::Project(self.project),
                value: Some(prefs::encode(view)),
            },
            cx,
        );
    }

    /// `(loaded, notice is an error)` of the SQL tab behind a query file.
    fn load_state(&self, address: &str, cx: &mut TestAppContext) -> Option<(bool, bool)> {
        self.state.read_with(cx, |state, cx| {
            let tab = state.db(cx)?.query_tab(address)?;
            Some((tab.loaded, tab.notice.as_ref().is_some_and(|n| n.error)))
        })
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
    assert_eq!(fixture.leaves("queries://top.sql", cx), 1, "one item tab");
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
    assert_eq!(fixture.leaves("queries://top.sql", cx), 1);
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

/// A new query asks the host for a file named after its connection. Its tab opens only on the
/// host's answer, on the name the host chose. A refused create opens nothing.
#[gpui::test]
fn a_new_query_is_a_store_file_the_host_names(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let conn = DbConnId::generate();
    fixture.list(vec![pg(conn, "main")], cx);
    fixture.store(&["main.sql"], &[], cx);
    fixture.said();

    let mut session = None;
    fixture.update(cx, |state, cx| {
        session = state.open_db_sql_text(conn, Some("shop".into()), "select 2;".into(), cx);
    });
    let session = session.expect("a session for the tab to come");
    let said = fixture.said();
    let request = said
        .iter()
        .find_map(|m| match m {
            Message::CreateQueryFile {
                request,
                stem,
                text,
                conn: Some(c),
                database: Some(db),
                ..
            } if stem == "main" && text == "select 2;" && *c == conn && db == "shop" => {
                Some(request.clone())
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("the host is asked to create the file: {said:?}"));
    assert!(
        !said
            .iter()
            .any(|m| matches!(m, Message::WriteQueryFile { .. })),
        "the window names no file itself"
    );
    assert!(
        fixture.tab("queries/main 2.sql", cx).is_none(),
        "no tab before the answer"
    );

    fixture.created(&request, Ok("main 2.sql"), cx);
    assert_eq!(fixture.leaves("queries://main 2.sql", cx), 1);
    assert_eq!(fixture.leaves("kubiq.db.sql", cx), 0, "no old SQL tab");
    let (tab_session, text, tab_conn, unpicked) =
        fixture.tab("queries/main 2.sql", cx).expect("a SQL tab");
    assert_eq!(
        (tab_session, text.as_str(), tab_conn, unpicked),
        (session, "select 2;", conn, false)
    );

    // A refused create opens no tab, so no save can follow it.
    fixture.update(cx, |state, cx| {
        state.open_db_sql_text(conn, None, "select 4;".into(), cx);
    });
    let request = fixture
        .said()
        .into_iter()
        .find_map(|m| match m {
            Message::CreateQueryFile { request, .. } => Some(request),
            _ => None,
        })
        .expect("a create");
    fixture.created(&request, Err("Query file not created: disk full"), cx);
    let tabs = fixture
        .state
        .read_with(cx, |state, cx| state.db(cx).map_or(0, |db| db.sqls.len()));
    assert_eq!(tabs, 1, "only the first query has a tab");
}

/// A store file whose read fails stays read-only, with an error, so typing is never dropped.
#[gpui::test]
fn a_store_file_that_fails_to_read_is_read_only(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let conn = DbConnId::generate();
    fixture.list(vec![pg(conn, "main")], cx);
    fixture.store(&["top.sql"], &[], cx);
    fixture.update(cx, |state, cx| state.open_query_file("top.sql", cx));
    fixture.deliver(
        Message::QueryFileFailed {
            project_id: fixture.project,
            path: "top.sql".into(),
            message: "Query file not read: denied".into(),
        },
        cx,
    );
    assert_eq!(
        fixture.load_state("queries/top.sql", cx),
        Some((false, true)),
        "not loaded, with an error"
    );
    // A later text, a save from another window, loads it.
    fixture.text("top.sql", "select 1;", cx);
    assert_eq!(
        fixture.load_state("queries/top.sql", cx),
        Some((true, false))
    );
}

/// A save from another window replaces the text of a clean tab, and never a dirty one.
#[gpui::test]
fn a_save_elsewhere_reloads_only_a_clean_tab(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let conn = DbConnId::generate();
    fixture.list(vec![pg(conn, "main")], cx);
    fixture.store(&["top.sql"], &[], cx);
    fixture.update(cx, |state, cx| state.open_query_file("top.sql", cx));
    fixture.text("top.sql", "select 1;", cx);

    fixture.text("top.sql", "select 2;", cx);
    let (_, text, _, _) = fixture.tab("queries/top.sql", cx).expect("a SQL tab");
    assert_eq!(text, "select 2;", "a clean tab takes the new text");

    fixture.update(cx, |state, cx| {
        if let Some(tab) = state
            .db_mut(cx)
            .and_then(|db| db.query_tab_mut("queries/top.sql"))
        {
            tab.text = "select 2; -- mine".into();
        }
    });
    fixture.text("top.sql", "select 3;", cx);
    let (_, text, _, _) = fixture.tab("queries/top.sql", cx).expect("a SQL tab");
    assert_eq!(text, "select 2; -- mine", "a dirty tab keeps its text");
}

/// A rename changes nothing in the window until the host confirms it. Then the tab follows.
#[gpui::test]
fn a_rename_applies_on_the_hosts_answer(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let conn = DbConnId::generate();
    fixture.list(vec![pg(conn, "main")], cx);
    fixture.store(&["old.sql"], &[("queries/old.sql", conn)], cx);
    fixture.update(cx, |state, cx| state.open_query_file("old.sql", cx));
    fixture.text("old.sql", "select 1;", cx);
    fixture.said();

    fixture.update(cx, |state, cx| {
        state.rename_query_file("old.sql", "new.sql", cx)
    });
    assert!(fixture.said().iter().any(|m| matches!(
        m,
        Message::EditQueryFile { path, to: Some(to), .. } if path == "old.sql" && to == "new.sql"
    )));
    assert!(
        fixture.tab("queries/old.sql", cx).is_some(),
        "not yet renamed"
    );
    assert_eq!(fixture.leaves("queries://old.sql", cx), 1);

    fixture.deliver(
        Message::QueryFileEdited {
            project_id: fixture.project,
            path: "old.sql".into(),
            to: Some("new.sql".into()),
        },
        cx,
    );
    assert!(fixture.tab("queries/old.sql", cx).is_none());
    let (_, text, tab_conn, _) = fixture
        .tab("queries/new.sql", cx)
        .expect("the tab followed");
    assert_eq!((text.as_str(), tab_conn), ("select 1;", conn));
    assert_eq!(fixture.leaves("queries://new.sql", cx), 1);
    assert_eq!(fixture.leaves("queries://old.sql", cx), 0);
}

/// The rename question keeps the old extension when the typed name has none, and keeps the file
/// in its folder of the store. A name with a slash, or the same name, sends nothing.
#[gpui::test]
fn the_rename_question_keeps_extension_and_folder(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    fixture.store(&["old.sql", "dir/a.sql"], &[], cx);
    fixture.said();

    let renamed = |from: &str, typed: &str, cx: &mut TestAppContext| {
        fixture.update(cx, |state, cx| state.confirm_query_rename(from, typed, cx));
        fixture.said().into_iter().find_map(|m| match m {
            Message::EditQueryFile { to: Some(to), .. } => Some(to),
            _ => None,
        })
    };
    assert_eq!(renamed("old.sql", "new", cx).as_deref(), Some("new.sql"));
    assert_eq!(
        renamed("old.sql", "new.txt", cx).as_deref(),
        Some("new.txt")
    );
    assert_eq!(renamed("dir/a.sql", "b", cx).as_deref(), Some("dir/b.sql"));
    assert_eq!(renamed("old.sql", "old.sql", cx), None);
    assert_eq!(renamed("old.sql", "x/y", cx), None);
    assert_eq!(
        renamed("old.sql", ".draft", cx),
        None,
        "the listing hides it"
    );
    assert_eq!(
        renamed("old.sql", "x.tmp", cx),
        None,
        "the listing hides it"
    );
}

/// The listing's folders draw as a tree, empty ones included, and a folder opens on a press.
#[gpui::test]
fn the_store_draws_as_a_tree_of_folders(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    fixture.store_with(
        &["top.sql", "reports/a.sql"],
        &["empty", "reports"],
        &[],
        cx,
    );
    let rows = |cx: &mut TestAppContext| {
        fixture.state.read_with(cx, |state, cx| {
            state
                .db(cx)
                .map(|db| {
                    db.queries
                        .rows()
                        .into_iter()
                        .map(|row| (row.path, row.depth, row.dir))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        })
    };
    assert_eq!(
        rows(cx),
        [
            ("empty".to_string(), 0, true),
            ("reports".to_string(), 0, true),
            ("top.sql".to_string(), 0, false),
        ]
    );
    fixture.update(cx, |state, cx| state.toggle_query_folder("reports", cx));
    assert_eq!(rows(cx)[2], ("reports/a.sql".to_string(), 1, false));

    // A new folder goes to the host, which answers with the listing.
    fixture.said();
    fixture.update(cx, |state, cx| {
        state.confirm_query_folder("reports", "daily", cx)
    });
    assert!(fixture.said().iter().any(|m| matches!(
        m,
        Message::CreateQueryFolder { path, .. } if path == "reports/daily"
    )));
    fixture.update(cx, |state, cx| state.confirm_query_folder("", "empty", cx));
    assert!(
        fixture.said().is_empty(),
        "a folder that exists sends nothing"
    );
}

/// A dropped row moves into the folder under it. A drop where it is, or into itself, does nothing.
#[gpui::test]
fn a_drop_moves_a_query_row(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    fixture.store_with(&["top.sql", "a/x.sql"], &["a", "a/b"], &[], cx);
    fixture.said();
    let moved = |path: &str, into: &str, cx: &mut TestAppContext| {
        fixture.update(cx, |state, cx| state.drop_query_on(path, into, cx));
        fixture.said().into_iter().find_map(|m| match m {
            Message::EditQueryFile {
                path, to: Some(to), ..
            } => Some((path, to)),
            _ => None,
        })
    };
    assert_eq!(
        moved("top.sql", "a/b", cx),
        Some(("top.sql".into(), "a/b/top.sql".into()))
    );
    assert_eq!(
        moved("a/x.sql", "", cx),
        Some(("a/x.sql".into(), "x.sql".into()))
    );
    assert_eq!(moved("a/x.sql", "a", cx), None, "already there");
    assert_eq!(moved("a", "a/b", cx), None, "into itself");
}

/// A folder rename moves every tab under it on the host's answer, and the cache follows.
#[gpui::test]
fn a_folder_rename_moves_the_tabs_under_it(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let conn = DbConnId::generate();
    fixture.list(vec![pg(conn, "main")], cx);
    fixture.store_with(
        &["old/a.sql", "old/deep/b.sql", "older.sql"],
        &["old", "old/deep"],
        &[("queries/old/a.sql", conn)],
        cx,
    );
    fixture.update(cx, |state, cx| {
        state.open_query_file("old/a.sql", cx);
        state.open_query_file("old/deep/b.sql", cx);
        state.open_query_file("older.sql", cx);
    });
    fixture.text("old/a.sql", "select 1;", cx);
    fixture.text("old/deep/b.sql", "select 2;", cx);
    fixture.text("older.sql", "select 3;", cx);
    fixture.said();

    // Rename keeps a folder's dots: no extension is added.
    fixture.update(cx, |state, cx| state.confirm_query_rename("old", "new", cx));
    assert!(fixture.said().iter().any(|m| matches!(
        m,
        Message::EditQueryFile { path, to: Some(to), .. } if path == "old" && to == "new"
    )));
    fixture.deliver(
        Message::QueryFileEdited {
            project_id: fixture.project,
            path: "old".into(),
            to: Some("new".into()),
        },
        cx,
    );
    assert!(fixture.tab("queries/old/a.sql", cx).is_none());
    let (_, text, tab_conn, _) = fixture.tab("queries/new/a.sql", cx).expect("a followed");
    assert_eq!((text.as_str(), tab_conn), ("select 1;", conn));
    assert!(
        fixture.tab("queries/new/deep/b.sql", cx).is_some(),
        "b followed"
    );
    assert!(
        fixture.tab("queries/older.sql", cx).is_some(),
        "a sibling stays"
    );
    assert_eq!(fixture.leaves("queries://new/a.sql", cx), 1);
    assert_eq!(fixture.leaves("queries://new/deep/b.sql", cx), 1);
    assert_eq!(fixture.leaves("queries://old/", cx), 0);
    assert_eq!(fixture.leaves("queries://older.sql", cx), 1);
}

/// Hide closes a store file's tab and keeps its SQL tab. Close drops it.
#[gpui::test]
fn hide_keeps_the_sql_tab_and_close_drops_it(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let conn = DbConnId::generate();
    fixture.list(vec![pg(conn, "main")], cx);
    fixture.store(&["top.sql"], &[("queries/top.sql", conn)], cx);
    fixture.update(cx, |state, cx| state.open_query_file("top.sql", cx));
    fixture.text("top.sql", "select 1;", cx);
    let (session, _, _, _) = fixture.tab("queries/top.sql", cx).expect("a SQL tab");

    let item = kubiq::state::item::ItemKey::new(kubiq::state::item::query_tab_key("top.sql"));
    fixture.update(cx, |state, cx| state.hide_query_item(&item, cx));
    assert_eq!(
        fixture.leaves("queries://top.sql", cx),
        0,
        "the tab is gone"
    );
    let (kept, _, _, _) = fixture
        .tab("queries/top.sql", cx)
        .expect("the SQL tab stays");
    assert_eq!(kept, session);

    fixture.update(cx, |state, cx| state.open_query_file("top.sql", cx));
    let (again, _, _, _) = fixture.tab("queries/top.sql", cx).expect("the SQL tab");
    assert_eq!(again, session, "the file reopens on the same SQL tab");
    assert_eq!(fixture.leaves("queries://top.sql", cx), 1);

    fixture.update(cx, |state, cx| state.close_query_item(&item, cx));
    assert_eq!(fixture.leaves("queries://top.sql", cx), 0);
    assert!(
        fixture.tab("queries/top.sql", cx).is_none(),
        "Close drops it"
    );
}

fn a_draft(conn: DbConnId) -> prefs::ViewPrefs {
    prefs::ViewPrefs {
        db_sql_drafts: vec![prefs::DbSqlDraft {
            key: db_sql_key(DbSessionId::generate()),
            conn: conn.to_string(),
            database: Some("shop".into()),
            text: "select 3;".into(),
        }],
        ..prefs::ViewPrefs::default()
    }
}

fn stored_drafts(said: &[Message]) -> Option<usize> {
    said.iter().find_map(|m| match m {
        Message::SetPreferences {
            scope: PrefScope::Project(_),
            value,
        } => prefs::decode::<prefs::ViewPrefs>(value).map(|view| view.db_sql_drafts.len()),
        _ => None,
    })
}

/// The `DbSql` drafts of an old view blob move into the store once. Each asks the host for a file
/// with the draft's connection and database. The blob forgets a draft only when its file exists.
#[gpui::test]
fn old_sql_drafts_move_into_the_store(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let conn = DbConnId::generate();
    fixture.prefs(&a_draft(conn), cx);
    fixture.list(vec![pg(conn, "main")], cx);
    fixture.store(&[], &[], cx);

    let said = fixture.said();
    let request = said
        .iter()
        .find_map(|m| match m {
            Message::CreateQueryFile {
                request,
                stem,
                text,
                conn: Some(c),
                database: Some(db),
                ..
            } if stem == "main" && text == "select 3;" && *c == conn && db == "shop" => {
                Some(request.clone())
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("the draft asks for a store file: {said:?}"));
    assert_eq!(
        stored_drafts(&said),
        None,
        "the blob keeps the draft for now"
    );

    fixture.created(&request, Ok("main.sql"), cx);
    assert_eq!(
        stored_drafts(&fixture.said()),
        Some(0),
        "the blob forgets the draft once its file exists"
    );

    // A second listing migrates nothing again.
    fixture.store(&["main.sql"], &[("queries/main.sql", conn)], cx);
    assert!(
        !fixture
            .said()
            .iter()
            .any(|m| matches!(m, Message::CreateQueryFile { .. }))
    );
}

/// A refused create keeps the draft in the blob. The move waits for the blob, too.
#[gpui::test]
fn a_draft_waits_for_the_blob_and_survives_a_failed_create(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let conn = DbConnId::generate();
    fixture.list(vec![pg(conn, "main")], cx);
    fixture.store(&[], &[], cx);
    assert!(
        !fixture
            .said()
            .iter()
            .any(|m| matches!(m, Message::CreateQueryFile { .. })),
        "nothing moves before the blob"
    );

    fixture.prefs(&a_draft(conn), cx);
    let request = fixture
        .said()
        .into_iter()
        .find_map(|m| match m {
            Message::CreateQueryFile { request, .. } => Some(request),
            _ => None,
        })
        .expect("the blob's arrival moves the draft");
    fixture.created(&request, Err("Query file not created: disk full"), cx);
    assert_eq!(stored_drafts(&fixture.said()), None, "the draft stays");
    let kept = fixture.state.read_with(cx, |state, cx| {
        state
            .db(cx)
            .map(|db| db.queries.creating.is_empty())
            .unwrap_or_default()
    });
    assert!(kept, "the request is answered");
}
