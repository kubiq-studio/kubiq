//! The admin tab of an advanced connection (`inbox-unified-explorer` §7.1): one tab per
//! connection, its pages as subtabs. An Admin row opens the tab on its page and reuses the tab
//! that is open. A tab restored without its state opens on the page a saved layout named.

#[cfg(feature = "gpui-fast")]
extern crate gpui_fast as gpui;

use std::cell::RefCell;
use std::rc::Rc;

use chrono::Utc;
use gpui::{AppContext as _, Entity, TestAppContext, WindowHandle};
use gpui_component::Root;
use kubiq::app::{AppState, BusHub};
use kubiq::ext::{db_admin, ids};
use kubiq::state::WindowRegistry;
use kubiq::state::db::{AdminPage, DbAdminTab, db_admin_key};
use kubiq_proto::bus::{self, To};
use kubiq_proto::db::{ConnectionConfig, DbConnection, DbKeystore, DbKind, PasswordState};
use kubiq_proto::ids::{DbConnId, ProjectId};
use kubiq_proto::messages::Message;
use kubiq_proto::projects::{ProjectHealth, ProjectRecord, ProjectSnapshot};

struct Fixture {
    state: Entity<AppState>,
    window: WindowHandle<Root>,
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
        Self {
            state,
            window,
            host,
            project,
        }
    }

    fn list(&self, connections: Vec<DbConnection>, cx: &mut TestAppContext) {
        self.host.send(
            To::Everyone,
            Message::DbConnectionsListed {
                project_id: self.project,
                connections,
                keystore: DbKeystore::Ready,
            },
        );
        cx.run_until_parked();
    }

    /// A press on the Admin row of `entry`: the row runs its `ext::db_admin` entry.
    fn press_admin_row(&self, conn: DbConnId, entry: kubiq::ext::SlotId, cx: &mut TestAppContext) {
        let spec = db_admin::entry(entry).expect("a seeded entry");
        let target = db_admin::DbAdminTarget {
            project: Some(self.project),
            conn,
            label: spec.label.to_string(),
            database: None,
            table: None,
        };
        self.window
            .update(cx, |_, window, cx| {
                self.state
                    .update(cx, |state, cx| (spec.open)(state, target, window, cx));
            })
            .expect("the window is open");
        cx.run_until_parked();
    }

    fn admins(&self, cx: &mut TestAppContext) -> Vec<DbAdminTab> {
        self.state.read_with(cx, |state, cx| {
            state.db(cx).map(|db| db.admins.clone()).unwrap_or_default()
        })
    }

    /// How many leaves of the window's arrangement are admin tabs.
    fn admin_leaves(&self, cx: &mut TestAppContext) -> usize {
        let blob = self.state.read_with(cx, |state, cx| {
            serde_json::to_string(&state.dock().read(cx).dump(cx)).unwrap_or_default()
        });
        blob.matches("\"kubiq.db.admin\"").count()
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

fn advanced_pg(id: DbConnId) -> DbConnection {
    let mut config = ConnectionConfig::new(DbKind::Postgres);
    config.name = "main".to_string();
    DbConnection {
        id,
        config,
        password: PasswordState::default(),
        agent: Default::default(),
        ssh: None,
        advanced: true,
    }
}

/// An Admin row opens the connection's admin tab on its page. A second row reuses the same tab
/// and moves it to its own page: one tab per connection, never one per page.
#[gpui::test]
fn an_admin_row_opens_the_one_admin_tab_on_its_page(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let conn = DbConnId::generate();
    fixture.list(vec![advanced_pg(conn)], cx);

    fixture.press_admin_row(conn, ids::DB_ADMIN_ROLES, cx);
    assert_eq!(
        fixture.admins(cx),
        vec![DbAdminTab::new(conn, AdminPage::Roles)]
    );
    assert_eq!(fixture.admin_leaves(cx), 1);

    fixture.press_admin_row(conn, ids::DB_ADMIN_ACTIVITY, cx);
    assert_eq!(
        fixture.admins(cx),
        vec![DbAdminTab::new(conn, AdminPage::Activity)],
        "the open tab is reused, on the new page"
    );
    assert_eq!(fixture.admin_leaves(cx), 1, "still one admin tab");
    fixture.state.read_with(cx, |state, cx| {
        let db = state.db(cx).expect("a project");
        assert!(db.has_admin_page(conn, AdminPage::Roles));
        assert!(db.has_admin_page(conn, AdminPage::Activity));
        assert!(!db.has_admin_page(conn, AdminPage::Settings));
    });
}

/// A connection that leaves the list takes its admin tab and every page state with it.
#[gpui::test]
fn a_gone_connection_closes_its_admin_tab(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let conn = DbConnId::generate();
    fixture.list(vec![advanced_pg(conn)], cx);
    fixture.press_admin_row(conn, ids::DB_ADMIN_SETTINGS, cx);
    assert_eq!(fixture.admin_leaves(cx), 1);

    fixture.list(Vec::new(), cx);
    assert!(fixture.admins(cx).is_empty());
    assert_eq!(fixture.admin_leaves(cx), 0);
}

/// An admin tab the window holds with no state, as a restored layout leaves it, gets its state
/// on the page the saved layout named (`AppState::db_admin_pages`).
#[gpui::test]
fn a_restored_admin_tab_opens_on_the_saved_page(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let conn = DbConnId::generate();
    fixture.list(vec![advanced_pg(conn)], cx);
    fixture.press_admin_row(conn, ids::DB_ADMIN_ACTIVITY, cx);

    // The panel stays and its state goes: what a restart leaves.
    fixture.state.update(cx, |state, cx| {
        state
            .db_admin_pages
            .insert(db_admin_key(conn), AdminPage::Tablespaces);
        let db = state.db_mut(cx).expect("a project");
        db.admins.clear();
        db.drop_admin_pages(conn);
        cx.notify();
    });
    cx.run_until_parked();

    assert_eq!(
        fixture.admins(cx),
        vec![DbAdminTab::new(conn, AdminPage::Tablespaces)]
    );
    fixture.state.read_with(cx, |state, cx| {
        assert!(state.db_admin_pages.is_empty(), "the hint is taken");
        let db = state.db(cx).expect("a project");
        assert!(db.has_admin_page(conn, AdminPage::Tablespaces));
    });
}
