//! The object tab (`inbox-unified-explorer` §7.1): one tab per database object, with the subtabs
//! Data, Structure and DDL the object serves. Opening an object that is open reuses its tab. The
//! subtab is a view of the tab's state, so it never re-keys the panel.

#[cfg(feature = "gpui-fast")]
extern crate gpui_fast as gpui;

use std::cell::RefCell;
use std::rc::Rc;

use chrono::Utc;
use gpui::{AppContext as _, Entity, TestAppContext};
use gpui_component::Root;
use kubiq::app::{AppState, BusHub};
use kubiq::state::WindowRegistry;
use kubiq::state::db::db_table_key;
use kubiq::state::db::item::{ObjectFacet, active, facets};
use kubiq::state::db::object::db_object_key;
use kubiq::state::db::table::TableView;
use kubiq_db::pg::objects::PgObjectRef;
use kubiq_proto::bus::{self, To};
use kubiq_proto::db::{
    ConnectionConfig, DbConnection, DbKeystore, DbKind, PasswordState, TableRef,
};
use kubiq_proto::ids::{DbConnId, ProjectId};
use kubiq_proto::messages::Message;
use kubiq_proto::projects::{ProjectHealth, ProjectRecord, ProjectSnapshot};

struct Fixture {
    state: Entity<AppState>,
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
        cx.add_window(move |window, cx| {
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

    fn update(
        &self,
        cx: &mut TestAppContext,
        act: impl FnOnce(&mut AppState, &mut gpui::Context<AppState>),
    ) {
        self.state.update(cx, act);
        cx.run_until_parked();
    }

    /// The subtabs of the object tab `key`, and the one on screen.
    fn facets(
        &self,
        key: &str,
        cx: &mut TestAppContext,
    ) -> (Vec<ObjectFacet>, Option<ObjectFacet>) {
        self.state.read_with(cx, |state, cx| {
            let db = state.db(cx).expect("a project");
            (facets(db, key), active(db, key))
        })
    }

    /// How many leaves of the window's arrangement are object tabs.
    fn item_leaves(&self, cx: &mut TestAppContext) -> usize {
        let blob = self.state.read_with(cx, |state, cx| {
            serde_json::to_string(&state.dock().read(cx).dump(cx)).unwrap_or_default()
        });
        blob.matches("\"kubiq.db.item\"").count()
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

fn pg(id: DbConnId, advanced: bool) -> DbConnection {
    let mut config = ConnectionConfig::new(DbKind::Postgres);
    config.name = "main".to_string();
    DbConnection {
        id,
        config,
        password: PasswordState::default(),
        agent: Default::default(),
        ssh: None,
        advanced,
    }
}

fn person() -> TableRef {
    TableRef::new(Some("shop"), Some("public"), "person")
}

/// Opening a table opens one object tab on Data. Opening it again reuses that tab. A facet press
/// moves the tab to Structure and DDL.
#[gpui::test]
fn a_table_opens_one_object_tab_and_its_facets_switch(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let conn = DbConnId::generate();
    fixture.list(vec![pg(conn, true)], cx);
    let key = db_table_key(conn, &person());

    fixture.update(cx, |state, cx| state.open_db_table(conn, person(), cx));
    assert_eq!(fixture.item_leaves(cx), 1);
    assert_eq!(
        fixture.facets(&key, cx),
        (
            vec![ObjectFacet::Data, ObjectFacet::Structure, ObjectFacet::Ddl],
            Some(ObjectFacet::Data)
        )
    );

    fixture.update(cx, |state, cx| {
        state.db_item_set_facet(&key, ObjectFacet::Structure, cx)
    });
    assert_eq!(fixture.facets(&key, cx).1, Some(ObjectFacet::Structure));
    fixture.update(cx, |state, cx| {
        state.db_item_set_facet(&key, ObjectFacet::Ddl, cx)
    });
    let view = |fixture: &Fixture, cx: &mut TestAppContext| {
        fixture.state.read_with(cx, |state, cx| {
            state
                .db(cx)
                .and_then(|db| db.table_tab(&key))
                .map(|tab| tab.view)
        })
    };
    assert_eq!(view(&fixture, cx), Some(TableView::Sql));
    fixture.update(cx, |state, cx| {
        state.db_item_set_facet(&key, ObjectFacet::Structure, cx)
    });
    assert_eq!(view(&fixture, cx), Some(TableView::General));

    fixture.update(cx, |state, cx| state.open_db_table(conn, person(), cx));
    assert_eq!(fixture.item_leaves(cx), 1, "the open tab is reused");
    fixture.state.read_with(cx, |state, cx| {
        assert_eq!(state.db(cx).expect("a project").tables.len(), 1);
    });
}

/// A table on a plain connection serves Data only: the subtab row has one facet.
#[gpui::test]
fn a_plain_table_has_data_only(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let conn = DbConnId::generate();
    fixture.list(vec![pg(conn, false)], cx);
    let key = db_table_key(conn, &person());
    fixture.update(cx, |state, cx| state.open_db_table(conn, person(), cx));
    assert_eq!(
        fixture.facets(&key, cx),
        (vec![ObjectFacet::Data], Some(ObjectFacet::Data))
    );
}

/// A function has no Data: its tab opens on Structure, offers DDL, and opening it again reuses it.
#[gpui::test]
fn a_function_opens_on_structure(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let conn = DbConnId::generate();
    fixture.list(vec![pg(conn, true)], cx);
    let total = PgObjectRef::Function {
        database: Some("shop".to_string()),
        schema: "public".to_string(),
        name: "total".to_string(),
        args: Some("integer".to_string()),
    };
    let key = db_object_key(conn, &total);

    fixture.update(cx, |state, cx| {
        state.open_db_object(conn, total.clone(), cx)
    });
    assert_eq!(
        fixture.facets(&key, cx),
        (
            vec![ObjectFacet::Structure, ObjectFacet::Ddl],
            Some(ObjectFacet::Structure)
        )
    );
    fixture.update(cx, |state, cx| {
        state.db_item_set_facet(&key, ObjectFacet::Ddl, cx)
    });
    assert_eq!(fixture.facets(&key, cx).1, Some(ObjectFacet::Ddl));

    fixture.update(cx, |state, cx| state.open_db_object(conn, total, cx));
    assert_eq!(fixture.item_leaves(cx), 1, "the open tab is reused");
}

/// A table tab the window holds with no state, as a restored layout leaves it, gets its state
/// back on Data, whatever subtab it was on.
#[gpui::test]
fn a_restored_table_tab_opens_on_data(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let conn = DbConnId::generate();
    fixture.list(vec![pg(conn, true)], cx);
    let key = db_table_key(conn, &person());
    fixture.update(cx, |state, cx| state.open_db_table(conn, person(), cx));
    fixture.update(cx, |state, cx| {
        state.db_item_set_facet(&key, ObjectFacet::Ddl, cx)
    });

    // The panel stays and its state goes: what a restart leaves.
    fixture.update(cx, |state, cx| {
        state.db_mut(cx).expect("a project").tables.clear();
        cx.notify();
    });

    assert_eq!(fixture.item_leaves(cx), 1);
    assert_eq!(fixture.facets(&key, cx).1, Some(ObjectFacet::Data));
}
