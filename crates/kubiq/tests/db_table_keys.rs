//! The table tab's keys and its row menu: ⌘R reads the page again, ⌘⏎ applies, ⌘D duplicates the
//! selected row, and a right-click raises the row menu. ⌘R on the Git screen refreshes it.

#[cfg(feature = "gpui-fast")]
extern crate gpui_fast as gpui;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use chrono::Utc;
use gpui::{
    AppContext as _, Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext,
    WindowHandle, point, px,
};
use gpui_component::Root;
use kubiq::app::{AppState, BusHub};
use kubiq::state::db::db_table_key;
use kubiq::state::db::table::{DbTableTab, RowAction, RowMenu};
use kubiq::state::{MenuId, RailMode, WindowRegistry};
use kubiq_proto::bus::{self, FromClient, To};
use kubiq_proto::db::{
    ColumnMeta, ConnectionConfig, DbConnection, DbKeystore, DbKind, DbPage, PasswordState,
    ResultSet, RowEdit, TableRef, Value,
};
use kubiq_proto::ids::{DbConnId, ProjectId};
use kubiq_proto::messages::Message;
use kubiq_proto::projects::{ProjectHealth, ProjectRecord, ProjectSnapshot};

struct Fixture {
    state: Entity<AppState>,
    window: WindowHandle<Root>,
    host: bus::HostEnd,
    project: ProjectId,
    key: String,
}

impl Fixture {
    /// A window on the DB screen with one table tab in front, its first page loaded.
    fn open(cx: &mut TestAppContext) -> Self {
        let snapshot = a_project();
        let project = snapshot.record.id;
        let (hub, host) = bus::hub();
        cx.update(|cx| {
            gpui_component::init(cx);
            kubiq::theme::set_mode(kubiq::app::boot_theme(), cx);
            BusHub::install(hub, cx);
            WindowRegistry::install(cx);
            kubiq::app::install_key_bindings(cx);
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
        let state = held.borrow_mut().take().expect("the window built it");
        let conn = DbConnId::generate();
        let table = TableRef::new(Some("shop"), Some("public"), "person");
        let fixture = Self {
            state,
            window,
            host,
            project,
            key: db_table_key(conn, &table),
        };
        let mut config = ConnectionConfig::new(DbKind::Postgres);
        config.name = "main".to_string();
        fixture.send(
            Message::DbConnectionsListed {
                project_id: project,
                connections: vec![DbConnection {
                    id: conn,
                    config,
                    password: PasswordState::default(),
                    agent: Default::default(),
                    ssh: None,
                    advanced: false,
                }],
                keystore: DbKeystore::Ready,
            },
            cx,
        );
        fixture.state.update(cx, |state, cx| {
            state.set_rail_mode(RailMode::DB, cx);
            state.open_db_table(conn, table, cx);
        });
        cx.run_until_parked();
        fixture.answer(cx);
        fixture.said();
        fixture
    }

    fn send(&self, message: Message, cx: &mut TestAppContext) {
        self.host.send(To::Everyone, message);
        cx.run_until_parked();
    }

    /// Answer the page the tab is waiting for: two rows, an auto-increment key and a name.
    fn answer(&self, cx: &mut TestAppContext) {
        let (session, query) = self.tab(cx, |tab| (tab.session, tab.query.expect("a load")));
        let mut id = ColumnMeta::new(DbKind::Postgres, "id", "integer");
        id.is_pk = true;
        id.auto_increment = true;
        let columns = vec![id, ColumnMeta::new(DbKind::Postgres, "name", "text")];
        self.send(
            Message::DbTablePageResult {
                project_id: self.project,
                session,
                query,
                result: Ok(Box::new(DbPage {
                    columns: columns.clone(),
                    rows: ResultSet {
                        columns,
                        rows: vec![
                            vec![Value::Int(1), Value::Text("Ada".into())],
                            vec![Value::Int(2), Value::Text("Ada".into())],
                        ],
                        truncated: false,
                    },
                    exact_count: Some(2),
                })),
                elapsed_ms: 1,
            },
            cx,
        );
        assert!(!self.tab(cx, |tab| tab.loading), "the page arrived");
    }

    fn tab<R>(&self, cx: &mut TestAppContext, read: impl FnOnce(&DbTableTab) -> R) -> R {
        self.state.read_with(cx, |state, cx| {
            read(state.db(cx).unwrap().table_tab(&self.key).expect("open"))
        })
    }

    /// What the window has said since the last call.
    fn said(&self) -> Vec<Message> {
        let mut out = Vec::new();
        while let Ok(event) = self.host.recv_timeout(Duration::from_millis(20)) {
            if let FromClient::Said { message, .. } = event {
                out.push(message);
            }
        }
        out
    }

    fn keys(&self, keys: &str, cx: &mut TestAppContext) {
        cx.simulate_keystrokes(self.window.into(), keys);
        cx.run_until_parked();
    }

    /// Right-click down the middle of the window until a row answers with its menu.
    fn right_click_a_row(&self, cx: &mut TestAppContext) {
        let mut vcx = VisualTestContext::from_window(self.window.into(), cx);
        let size = vcx.update(|window, _| window.viewport_size());
        // From the grid's header down: a field above it has a menu of its own, which would cover rows.
        let mut y = px(170.);
        while y < size.height {
            let at = point(size.width / 2., y);
            vcx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
            vcx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
            vcx.run_until_parked();
            if self
                .state
                .read_with(&vcx, |state, _| state.workbench.open_menu)
                == Some(MenuId::DbRow)
            {
                return;
            }
            y += px(6.);
        }
        panic!("no row raised its menu");
    }

    /// Press the entry of the row menu that is up.
    fn pick(&self, action: RowAction, cx: &mut TestAppContext) {
        let index = RowMenu::ENTRIES.iter().position(|a| *a == action).unwrap();
        self.window
            .update(cx, |_, window, cx| {
                self.state.update(cx, |state, cx| {
                    state.pick_db_row_action(index, window, cx);
                })
            })
            .expect("the window is open");
        cx.run_until_parked();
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
fn the_keys_duplicate_apply_and_reload(cx: &mut TestAppContext) {
    let fx = Fixture::open(cx);
    fx.right_click_a_row(cx);
    fx.keys("escape", cx);
    assert_eq!(
        fx.state.read_with(cx, |state, _| state.workbench.open_menu),
        None
    );
    assert!(fx.tab(cx, |tab| tab.selected).is_some());

    fx.keys("secondary-d", cx);
    assert_eq!(
        fx.tab(cx, |tab| (tab.pending_rows, tab.selected)),
        (1, Some(2))
    );

    // A reload would drop the new row, so it is refused.
    fx.said();
    fx.keys("secondary-r", cx);
    assert!(fx.said().is_empty());
    assert!(fx.tab(cx, |tab| tab.note.as_ref().is_some_and(|note| note.error)));

    fx.keys("secondary-enter", cx);
    let edits: Vec<RowEdit> = fx
        .said()
        .into_iter()
        .find_map(|message| match message {
            Message::DbApplyEdits { edits, .. } => Some(edits),
            _ => None,
        })
        .expect("the batch was sent");
    let [RowEdit::Insert { values }] = edits.as_slice() else {
        panic!("{edits:?}");
    };
    assert_eq!(values.len(), 1, "the key is the database's");
    assert_eq!(values[0].1, Value::Text("Ada".into()));

    // The host applied it: the page loads again, and ⌘R then asks once more.
    let (session, query) = fx.tab(cx, |tab| (tab.session, tab.query.unwrap()));
    fx.send(
        Message::DbEditsApplied {
            project_id: fx.project,
            session,
            query,
            result: Ok(1),
        },
        cx,
    );
    fx.answer(cx);
    fx.said();
    fx.keys("secondary-r", cx);
    assert!(
        fx.said()
            .iter()
            .any(|message| matches!(message, Message::DbTablePage { .. }))
    );
}

#[gpui::test]
fn the_row_menu_deletes_and_undoes(cx: &mut TestAppContext) {
    let fx = Fixture::open(cx);
    fx.right_click_a_row(cx);
    fx.pick(RowAction::Delete, cx);
    assert_eq!(fx.tab(cx, |tab| tab.pending_rows), 1);
    fx.right_click_a_row(cx);
    fx.pick(RowAction::UndoRow, cx);
    assert_eq!(fx.tab(cx, |tab| tab.pending_rows), 0);

    fx.right_click_a_row(cx);
    fx.pick(RowAction::Duplicate, cx);
    fx.right_click_a_row(cx);
    fx.pick(RowAction::Delete, cx);
    assert_eq!(fx.tab(cx, |tab| tab.pending_rows), 2);
    fx.right_click_a_row(cx);
    fx.pick(RowAction::UndoAll, cx);
    assert_eq!(fx.tab(cx, |tab| tab.pending_rows), 0);
}

#[gpui::test]
fn a_read_only_tab_has_no_row_menu_and_no_duplicate(cx: &mut TestAppContext) {
    let fx = Fixture::open(cx);
    fx.right_click_a_row(cx);
    fx.keys("escape", cx);
    fx.keys("secondary-d", cx);
    assert_eq!(fx.tab(cx, |tab| tab.pending_rows), 1, "the key arrives");
    let key = fx.key.clone();
    fx.state.update(cx, |state, cx| {
        let db = state.db_mut(cx).unwrap();
        db.table_tab_mut(&key).unwrap().locked = true;
        cx.notify();
    });
    fx.keys("secondary-d", cx);
    assert_eq!(fx.tab(cx, |tab| tab.pending_rows), 1);
}

#[gpui::test]
fn the_reload_key_refreshes_the_git_screen(cx: &mut TestAppContext) {
    let fx = Fixture::open(cx);
    fx.state
        .update(cx, |state, cx| state.set_rail_mode(RailMode::GIT, cx));
    fx.window
        .update(cx, |_, window, cx| {
            let focus = fx.state.read(cx).workbench_focus.clone();
            window.focus(&focus, cx);
        })
        .unwrap();
    cx.run_until_parked();
    fx.said();
    fx.keys("secondary-r", cx);
    assert!(
        fx.said()
            .iter()
            .any(|message| matches!(message, Message::RefreshProjectGit { full: true, .. }))
    );
}
