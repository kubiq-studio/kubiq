//! The breadcrumb over an item tab and cross-source ⌘P (`inbox-unified-explorer` §6.2, §8.3).
//!
//! A crumb press reveals its node in the explorer, in a lens that shows it. The explorer's filter
//! searches the sources the lens on screen draws, a prefix widens or narrows that, and a pick
//! opens the hit in a lens that shows it.

#[cfg(feature = "gpui-fast")]
extern crate gpui_fast as gpui;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use chrono::Utc;
use gpui::{AppContext as _, Entity, TestAppContext, WindowHandle};
use gpui_component::Root;
use kubiq::app::{AppState, BusHub};
use kubiq::state::item::CrumbTarget;
use kubiq::state::kb::KbDocKey;
use kubiq::state::node::RootKind;
use kubiq::state::quick_open::Target;
use kubiq::state::{RailMode, WindowRegistry};
use kubiq_proto::bus::{self, FromClient, To};
use kubiq_proto::db::{
    ConnectionConfig, DbConnection, DbKeystore, DbKind, DbListing, DbNode, DbObject, ObjectKind,
    PasswordState,
};
use kubiq_proto::files::{DirEntry, DirListing, EntryKind};
use kubiq_proto::ids::{DbConnId, KbSourceId, ProjectId};
use kubiq_proto::kb::{KbOrigin, KbSource, KbSourceState, KbSourceStatus};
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

    fn said(&self) -> Vec<Message> {
        let mut said = Vec::new();
        while let Ok(event) = self.host.recv_timeout(Duration::from_millis(300)) {
            if let FromClient::Said { message, .. } = event {
                said.push(message);
            }
        }
        said
    }

    fn deliver(&self, message: Message, cx: &mut TestAppContext) {
        self.host.send(To::Everyone, message);
        cx.run_until_parked();
    }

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

    fn mode(&self, cx: &mut TestAppContext) -> RailMode {
        self.state
            .read_with(cx, |state, _| state.workbench.rail_mode)
    }

    /// Whether the lens on screen draws a section for `root`.
    fn shows(&self, root: RootKind, cx: &mut TestAppContext) -> bool {
        self.state.read_with(cx, |state, _| {
            state
                .workbench
                .rail_mode
                .spec()
                .and_then(|spec| spec.lens.as_ref())
                .is_some_and(|lens| lens.roots.contains(&root))
        })
    }

    /// Type into the explorer's filter field. The field holds the keyboard, as it does after ⌘P,
    /// so the frame does not write the applied filter back into it.
    fn type_filter(&self, text: &str, cx: &mut TestAppContext) {
        let text = text.to_string();
        self.with(cx, |state, window, cx| {
            state.focus_explorer_filter(window, cx);
            state
                .file_filter
                .clone()
                .update(cx, |field, cx| field.set_value(text, window, cx));
        });
    }

    fn hit_targets(&self, cx: &mut TestAppContext) -> Option<Vec<Target>> {
        self.state.read_with(cx, |state, cx| {
            state
                .quick_hits(cx)
                .map(|hits| hits.into_iter().map(|hit| hit.target).collect())
        })
    }

    /// One ready KB source named `handbook` with `guide/orders.md` listed.
    fn kb_source(&self, cx: &mut TestAppContext) -> KbSourceId {
        let id = KbSourceId::generate();
        self.deliver(
            Message::KbSourcesListed {
                project_id: self.project,
                sources: vec![KbSourceStatus {
                    source: KbSource {
                        id,
                        name: "handbook".to_string(),
                        origin: KbOrigin::Folder {
                            path: "/elsewhere/handbook".to_string(),
                        },
                        filter: String::new(),
                        access: Default::default(),
                        protected: false,
                    },
                    state: KbSourceState::Ready,
                }],
            },
            cx,
        );
        self.deliver(
            Message::KbTreeListing {
                project_id: self.project,
                source: id,
                rel_path: String::new(),
                listings: vec![
                    listing("", vec![entry("", "guide", EntryKind::Dir)]),
                    listing("guide", vec![entry("guide", "orders.md", EntryKind::File)]),
                ],
            },
            cx,
        );
        id
    }

    /// The DB mode on, one connection, and its tree listed down to `shop.public.orders`.
    fn db_table(&self, cx: &mut TestAppContext) -> DbConnId {
        let conn = DbConnId::generate();
        self.with(cx, |state, _, cx| state.show_mode(RailMode::DB, cx));
        let mut config = ConnectionConfig::new(DbKind::Postgres);
        config.name = "main".to_string();
        self.deliver(
            Message::DbConnectionsListed {
                project_id: self.project,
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
        self.with(cx, |state, _, cx| {
            let tree = &mut state.db_mut(cx).expect("a project").tree;
            let kind = DbKind::Postgres;
            tree.connect(conn, kind);
            let names = |names: &[&str]| {
                Ok(DbListing::Names(
                    names.iter().map(|n| n.to_string()).collect(),
                ))
            };
            tree.apply(conn, kind, &DbNode::Databases, names(&["shop"]), None);
            let db = tree.root(conn).expect("a root").children[0].id.clone();
            tree.toggle(conn, &db, kind);
            let schemas = DbNode::Schemas {
                database: "shop".into(),
            };
            tree.apply(conn, kind, &schemas, names(&["public"]), None);
            let schema = tree.node(conn, &db).expect("the database").children[0]
                .id
                .clone();
            tree.toggle(conn, &schema, kind);
            let objects = DbNode::Objects {
                database: "shop".into(),
                schema: Some("public".into()),
            };
            let orders = DbObject {
                kind: ObjectKind::Table,
                name: "orders".into(),
                schema: Some("public".into()),
                database: Some("shop".into()),
                target: None,
                comment: None,
                approx_rows: None,
                args: None,
            };
            tree.apply(
                conn,
                kind,
                &objects,
                Ok(DbListing::Objects(vec![orders])),
                None,
            );
        });
        conn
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

fn entry(parent: &str, name: &str, kind: EntryKind) -> DirEntry {
    DirEntry {
        name: name.to_string(),
        rel_path: match parent.is_empty() {
            true => name.to_string(),
            false => format!("{parent}/{name}"),
        },
        kind,
        size: None,
        symlink: false,
    }
}

fn listing(rel_path: &str, entries: Vec<DirEntry>) -> DirListing {
    DirListing {
        rel_path: rel_path.to_string(),
        entries,
        truncated: false,
        unwatched: Vec::new(),
    }
}

/// A file crumb reveals its folder: the project files section unfolds and the row is selected.
#[gpui::test]
fn a_file_crumb_reveals_its_folder(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    fixture.with(cx, |state, _, cx| {
        state.toggle_root_fold(RootKind::Files, cx)
    });
    fixture.with(cx, |state, _, cx| {
        state.reveal_crumb(CrumbTarget::File("src".into()), None, cx)
    });
    fixture.state.read_with(cx, |state, cx| {
        assert!(!state.workbench.explorer_sections.is_folded(
            kubiq::state::explorer::sections::lens_key(state.workbench.rail_mode),
            RootKind::Files,
        ));
        assert_eq!(
            state.explorer(cx).and_then(|e| e.selected.clone()),
            Some("src".to_string())
        );
    });
    assert!(fixture.shows(RootKind::Files, cx));
}

/// A KB crumb, pressed from a lens with no KB section, moves to a lens that shows the knowledge
/// base and puts the cursor on the crumb's folder.
#[gpui::test]
fn a_kb_crumb_reveals_its_folder_in_a_lens_that_shows_it(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let source = fixture.kb_source(cx);
    fixture.with(cx, |state, _, cx| state.set_rail_mode(RailMode::IDE, cx));
    let folder = KbDocKey::new(source, "guide");
    fixture.with(cx, |state, _, cx| {
        state.reveal_crumb(CrumbTarget::Kb(folder.clone()), None, cx)
    });
    assert!(fixture.shows(RootKind::Kb, cx));
    fixture.state.read_with(cx, |state, cx| {
        assert_eq!(
            state.kb(cx).and_then(|kb| kb.view.cursor.clone()),
            Some(folder)
        );
    });
}

/// A query crumb moves to a lens that draws the Queries section, and unfolds it.
#[gpui::test]
fn a_query_crumb_reveals_the_store(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    fixture.with(cx, |state, _, cx| state.show_mode(RailMode::DB, cx));
    fixture.with(cx, |state, _, cx| state.set_rail_mode(RailMode::IDE, cx));
    fixture.with(cx, |state, _, cx| {
        state.toggle_root_fold(RootKind::Queries, cx)
    });
    fixture.with(cx, |state, _, cx| {
        state.reveal_crumb(CrumbTarget::Query("top.sql".into()), None, cx)
    });
    assert!(fixture.shows(RootKind::Queries, cx));
    fixture.state.read_with(cx, |state, _| {
        assert!(!state.workbench.explorer_sections.is_folded(
            kubiq::state::explorer::sections::lens_key(state.workbench.rail_mode),
            RootKind::Queries,
        ));
    });
}

/// With no prefix the filter searches what the lens draws: the IDE lens keeps its tree filter,
/// the KB lens finds documents. `k:` finds documents from any lens.
#[gpui::test]
fn the_filter_searches_the_lens_s_sources_and_a_prefix_overrides_it(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let source = fixture.kb_source(cx);
    let doc = Target::Doc(KbDocKey::new(source, "guide/orders.md"));

    fixture.with(cx, |state, _, cx| state.set_rail_mode(RailMode::IDE, cx));
    fixture.type_filter("orders", cx);
    assert_eq!(
        fixture.hit_targets(cx),
        None,
        "the IDE lens keeps the tree filter"
    );
    fixture.type_filter("k:orders", cx);
    assert_eq!(fixture.hit_targets(cx), Some(vec![doc.clone()]));
    fixture.type_filter("t:orders", cx);
    assert_eq!(
        fixture.hit_targets(cx),
        Some(Vec::new()),
        "no table is listed"
    );

    fixture.type_filter("", cx);
    fixture.with(cx, |state, _, cx| state.set_rail_mode(RailMode::KB, cx));
    fixture.type_filter("orders", cx);
    assert_eq!(fixture.hit_targets(cx), Some(vec![doc]));
}

/// The Explorer lens draws every source, but a text with no prefix stays the tree filter on the
/// project files, as in the IDE lens. A prefix brings the flat hit list.
#[gpui::test]
fn the_all_lens_filters_the_tree_without_a_prefix(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let source = fixture.kb_source(cx);
    let doc = Target::Doc(KbDocKey::new(source, "guide/orders.md"));

    fixture.with(cx, |state, _, cx| {
        state.set_rail_mode(RailMode::EXPLORER, cx)
    });
    assert!(fixture.shows(RootKind::Kb, cx));
    fixture.type_filter("orders", cx);
    assert_eq!(
        fixture.hit_targets(cx),
        None,
        "the Explorer lens keeps the tree filter"
    );
    fixture.state.read_with(cx, |state, cx| {
        assert_eq!(state.quick_scope(cx).roots, vec![RootKind::Files]);
    });
    fixture.type_filter("k:orders", cx);
    assert_eq!(fixture.hit_targets(cx), Some(vec![doc.clone()]));
    fixture.type_filter("*orders", cx);
    assert_eq!(fixture.hit_targets(cx), Some(vec![doc]));
}

/// Picking a document from the IDE lens opens it in a lens that shows it, and reads it.
#[gpui::test]
fn picking_a_document_opens_it_where_it_shows(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    fixture.kb_source(cx);
    fixture.with(cx, |state, _, cx| state.set_rail_mode(RailMode::IDE, cx));
    fixture.type_filter("k:orders", cx);
    let _ = fixture.said();
    fixture.with(cx, |state, window, cx| state.pick_quick_hit(0, window, cx));
    assert!(fixture.shows(RootKind::Kb, cx));
    let read = fixture.said().into_iter().any(|message| {
        matches!(message, Message::ReadKbFile { rel_path, .. } if rel_path == "guide/orders.md")
    });
    assert!(read, "the document is read");
    assert_eq!(fixture.hit_targets(cx), None, "the field is cleared");
}

/// `t:` finds a table the tree has listed, and picking it opens its object tab in a lens that
/// shows the databases.
#[gpui::test]
fn picking_a_table_opens_its_object_tab(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let conn = fixture.db_table(cx);
    fixture.with(cx, |state, _, cx| state.set_rail_mode(RailMode::KB, cx));
    fixture.type_filter("t:orders", cx);
    let targets = fixture.hit_targets(cx).expect("a hit list");
    assert!(
        matches!(targets.as_slice(), [Target::Table { conn: c, .. }] if *c == conn),
        "{targets:?}"
    );
    fixture.with(cx, |state, window, cx| state.pick_quick_hit(0, window, cx));
    assert!(fixture.shows(RootKind::Data, cx));
    assert_ne!(fixture.mode(cx), RailMode::KB);
    fixture.state.read_with(cx, |state, cx| {
        assert_eq!(state.db(cx).expect("a project").tables.len(), 1);
    });
}
