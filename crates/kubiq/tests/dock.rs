//! Where a panel may sit, and what a saved arrangement is keyed by.
//!
//! The tree, the drag and the serialisation are the component library's and are its own tests'
//! business. What is Kubiq's is the policy over them: which regions each kind of panel is allowed
//! in, where one dropped somewhere else goes back to, and the names a saved layout is rebuilt
//! from — which may never change, because they are the keys.

use kubiq::state::RailMode;
use kubiq::state::dock::{ChatId, PanelKind, Region, Visibility};
use kubiq::ui::dock::{
    chat_from_payload, chat_payload, file_payload, key_from_payload, pane_from_payload,
    pane_payload,
};
use kubiq_proto::ids::PaneId;

const REGIONS: [Region; 4] = [Region::Centre, Region::Left, Region::Right, Region::Bottom];

fn every_kind() -> Vec<PanelKind> {
    vec![
        PanelKind::Terminal(PaneId::generate()),
        PanelKind::Logs,
        PanelKind::Explorer,
        PanelKind::Chat(ChatId::generate()),
        PanelKind::Centre,
        PanelKind::item("crates/kubiq/src/app.rs".to_string()),
        PanelKind::GitRefs,
        PanelKind::GitChanges,
        PanelKind::GitHistory,
        PanelKind::GitDiff,
        PanelKind::item("kb:01J0:notes.md".to_string()),
        PanelKind::DbItem("db:01J0::main:person".to_string()),
        PanelKind::DbSql("dbsql:01J0".to_string()),
        PanelKind::StoreListing("store:01J0:bucket:logs/".to_string()),
        PanelKind::StorePreview("storeobj:01J0:bucket:logs/a.log".to_string()),
        PanelKind::DbDocs("dbdoc:01J0:shop:orders".to_string()),
        PanelKind::ApiRequest("api:01J0:users/list.yml".to_string()),
        PanelKind::Task,
        PanelKind::AgentsExplorer,
        PanelKind::KubiqAgent,
    ]
}

/// The window doing nothing in particular: no project, no IDE, nothing open. Every test says only
/// the fields its rule turns on, so a rule that starts reading a new one shows up as a failure
/// rather than as a silent pass.
fn nothing() -> Visibility {
    Visibility::default()
}

/// The rule that keeps the explorer on a border: one home, not four. An Edge panel dragged over
/// the centre or the bottom is refused and returns.
#[test]
fn an_edge_panel_lives_on_a_border_and_nowhere_else() {
    for kind in [
        PanelKind::Explorer,
        PanelKind::Task,
        PanelKind::AgentsExplorer,
        PanelKind::KubiqAgent,
    ] {
        assert!(kind.class().allows(Region::Left), "{kind:?} in the left");
        assert!(kind.class().allows(Region::Right), "{kind:?} in the right");
        assert!(
            !kind.class().allows(Region::Centre),
            "{kind:?} in the centre"
        );
        assert!(
            !kind.class().allows(Region::Bottom),
            "{kind:?} in the bottom"
        );
    }
}

/// A terminal, the console and a chat tab go wherever the user puts them: nothing about any of
/// the three is tied to a border or to the centre, so every region is fair game.
#[test]
fn a_free_panel_takes_any_region() {
    for kind in [
        PanelKind::Terminal(PaneId::generate()),
        PanelKind::Logs,
        PanelKind::Search,
        PanelKind::Chat(ChatId::generate()),
        PanelKind::GitRefs,
        PanelKind::GitChanges,
        PanelKind::GitHistory,
        PanelKind::GitDiff,
    ] {
        for region in REGIONS {
            assert!(kind.class().allows(region), "{kind:?} in {region:?}");
        }
    }
}

#[test]
fn a_centre_panel_takes_only_the_centre() {
    for kind in [
        PanelKind::Centre,
        PanelKind::item("justfile".to_string()),
        PanelKind::item("kb:01J0:notes.md".to_string()),
        PanelKind::DbItem("db:01J0::main:person".to_string()),
        PanelKind::DbSql("dbsql:01J0".to_string()),
        PanelKind::StoreListing("store:01J0:bucket:".to_string()),
        PanelKind::DbDocs("dbdoc:01J0:shop:orders".to_string()),
        PanelKind::ApiRequest("api:01J0:users/list.yml".to_string()),
    ] {
        assert!(kind.class().allows(Region::Centre), "{kind:?}");
        for region in [Region::Left, Region::Right, Region::Bottom] {
            assert!(!kind.class().allows(region), "{kind:?} in {region:?}");
        }
    }
}

/// A file panel is one open tab, and the tab is what it is keyed by: a file and its diff are two
/// tabs on one path, so a bare path could not tell them apart. Nothing else answers a key.
#[test]
fn a_file_panel_names_the_tab_it_draws() {
    let file = PanelKind::item("crates/kubiq/src/app.rs".to_string());
    let diff = PanelKind::item("diff:head:crates/kubiq/src/app.rs".to_string());

    assert_eq!(file.tab_key(), Some("crates/kubiq/src/app.rs"));
    assert_eq!(diff.tab_key(), Some("diff:head:crates/kubiq/src/app.rs"));
    assert_ne!(file, diff);
    assert_eq!(file.home(), Region::Centre);

    for kind in every_kind() {
        assert_eq!(
            kind.tab_key().is_some(),
            matches!(kind, PanelKind::Item(_)),
            "{kind:?}"
        );
    }
}

/// Where a panel opens, and where one put back goes, has to satisfy its own policy — otherwise a
/// refused drop would be moved somewhere that refuses it again.
#[test]
fn every_kind_is_allowed_in_its_own_home() {
    for kind in every_kind() {
        assert!(
            kind.class().allows(kind.home()),
            "{kind:?} opens in {:?}, which its class forbids",
            kind.home()
        );
    }
}

/// Every kind has somewhere to go. A class that allowed nothing would be a panel that could be
/// dragged out of the window.
#[test]
fn every_kind_has_at_least_one_region() {
    for kind in every_kind() {
        assert!(
            REGIONS.iter().any(|region| kind.class().allows(*region)),
            "{kind:?} is allowed nowhere"
        );
    }
}

/// **A panel's name is permanent**: it is the key a saved layout is rebuilt from, so changing one
/// is losing every arrangement written before the change. This test is what makes that cost
/// visible at the moment somebody edits the string.
#[test]
fn the_names_a_saved_layout_is_keyed_by_are_fixed() {
    assert_eq!(
        PanelKind::Terminal(PaneId::generate()).name(),
        "kubiq.terminal"
    );
    assert_eq!(PanelKind::Logs.name(), "kubiq.logs");
    assert_eq!(PanelKind::Explorer.name(), "kubiq.explorer");
    assert_eq!(PanelKind::Chat(ChatId::generate()).name(), "kubiq.chat");
    assert_eq!(PanelKind::Centre.name(), "kubiq.centre");
    assert_eq!(PanelKind::item("justfile".to_string()).name(), "kubiq.item");
    assert_eq!(PanelKind::GitRefs.name(), "kubiq.git.refs");
    assert_eq!(PanelKind::GitChanges.name(), "kubiq.git.changes");
    assert_eq!(PanelKind::GitHistory.name(), "kubiq.git.history");
    assert_eq!(PanelKind::GitDiff.name(), "kubiq.git.diff");
    assert_eq!(PanelKind::GitRefs.home(), Region::Left);
    assert_eq!(PanelKind::GitChanges.home(), Region::Right);
    assert_eq!(PanelKind::GitHistory.home(), Region::Centre);
    assert_eq!(PanelKind::GitDiff.home(), Region::Centre);
    // The knowledge base's and the databases' explorers are sections of the one explorer now, so
    // a layout that names either restores as it.
    assert_eq!(
        PanelKind::from_name("kubiq.kb.explorer"),
        Some(PanelKind::Explorer)
    );
    assert_eq!(
        PanelKind::from_name("kubiq.db.explorer"),
        Some(PanelKind::Explorer)
    );
    assert_eq!(
        PanelKind::item("kb:01J0:notes.md".to_string()).name(),
        "kubiq.item"
    );
    assert_eq!(
        PanelKind::item("kb:01J0:notes.md".to_string()).home(),
        Region::Centre
    );
    assert_eq!(PanelKind::DbItem(String::new()).name(), "kubiq.db.item");
    assert_eq!(PanelKind::DbItem(String::new()).home(), Region::Centre);
    assert_eq!(PanelKind::DbSql(String::new()).name(), "kubiq.db.sql");
    assert_eq!(PanelKind::DbSql(String::new()).home(), Region::Centre);
    assert_eq!(PanelKind::DbDocs(String::new()).name(), "kubiq.db.docs");
    assert_eq!(PanelKind::DbDocs(String::new()).home(), Region::Centre);
    assert_eq!(PanelKind::Task.name(), "kubiq.task");
    assert_eq!(PanelKind::Task.home(), Region::Right);
    assert_eq!(PanelKind::AgentsExplorer.name(), "kubiq.agents.explorer");
    assert_eq!(PanelKind::AgentsExplorer.home(), Region::Left);
}

/// **The mode is part of the placement policy**, even though a chat answers it the same way in
/// every mode: a chat tab is the agents' side of the conversation and holds the right dock whatever
/// the mode, Teams included, where the graph and its own inspector take the centre and stay inline
/// rather than in the dock. Every other kind answers its one home whatever the mode.
#[test]
fn a_chat_homes_right_in_every_mode() {
    let chat = PanelKind::Chat(ChatId::generate());
    for mode in [
        RailMode::IDE,
        RailMode::TASKS,
        RailMode::GIT,
        RailMode::KB,
        RailMode::TEAMS,
        RailMode::TEAMS_ALL,
    ] {
        assert_eq!(chat.home_in(mode), Region::Right, "{mode:?}");
        assert_eq!(PanelKind::chat_home(mode), Region::Right, "{mode:?}");
    }
    for kind in every_kind() {
        if kind.chat_id().is_some() {
            continue;
        }
        for mode in [RailMode::IDE, RailMode::TEAMS, RailMode::TASKS] {
            assert_eq!(kind.home_in(mode), kind.home(), "{kind:?} in {mode:?}");
        }
    }
}

/// The board's task and the agents list are their own mode's furniture, the way the knowledge
/// base's explorer is KB's: a project, and that mode, and nothing else draws either.
#[test]
fn the_board_s_task_and_the_agents_list_belong_to_their_modes() {
    let tasks = Visibility {
        has_project: true,
        rail_mode: Some(RailMode::TASKS),
        ..nothing()
    };
    let agents = Visibility {
        rail_mode: Some(RailMode::AGENTS),
        ..tasks
    };

    assert!(PanelKind::Task.is_drawn(tasks));
    assert!(!PanelKind::Task.is_drawn(agents));
    assert!(!PanelKind::Task.is_drawn(Visibility {
        rail_mode: Some(RailMode::TASKS),
        ..nothing()
    }));

    assert!(PanelKind::AgentsExplorer.is_drawn(agents));
    assert!(!PanelKind::AgentsExplorer.is_drawn(tasks));
    assert!(!PanelKind::AgentsExplorer.is_drawn(Visibility {
        rail_mode: Some(RailMode::AGENTS),
        ..nothing()
    }));

    // A conversation is furniture in three modes now, not one, and wants a project in each.
    let chat = PanelKind::Chat(ChatId::generate());
    assert!(chat.is_drawn(tasks));
    assert!(chat.is_drawn(Visibility {
        rail_mode: Some(RailMode::TEAMS),
        ..tasks
    }));
    assert!(!chat.is_drawn(agents));
}

/// **Every file panel answers the same name**, whichever tab it is. A name is a `&'static str` and
/// a tab key is not, so what tells one file panel from another is the payload beside it — which is
/// also why a saved layout cannot rebuild one from its name.
#[test]
fn a_file_panel_s_name_is_the_same_for_every_file() {
    let one = PanelKind::item("justfile".to_string());
    let two = PanelKind::item("diff:index:crates/kubiq/src/app.rs".to_string());
    assert_eq!(one.name(), two.name());
    assert_eq!(PanelKind::from_name("kubiq.file"), None);
}

/// Every panel a saved layout can carry is rebuilt from its name — except a terminal, a file and
/// a chat tab, each rebuilt from the payload beside it instead: a terminal because a saved one
/// names no pane this build can trust, a file and a chat tab because their name is the same for
/// every one of them.
#[test]
fn every_name_but_a_terminal_a_file_and_a_chat_rebuilds() {
    for kind in every_kind() {
        match kind {
            PanelKind::Terminal(_)
            | PanelKind::Item(_)
            | PanelKind::DbItem(_)
            | PanelKind::DbSql(_)
            | PanelKind::StoreListing(_)
            | PanelKind::StorePreview(_)
            | PanelKind::DbDocs(_)
            | PanelKind::ApiRequest(_)
            | PanelKind::Chat(_) => {
                assert_eq!(PanelKind::from_name(kind.name()), None, "{kind:?}")
            }
            kind => assert_eq!(PanelKind::from_name(kind.name()), Some(kind)),
        }
    }
    assert_eq!(
        PanelKind::from_name("kubiq.something-a-later-build-added"),
        None
    );
}

/// Closing a tab means killing a harness, closing a file, closing a chat tab, putting the
/// console away, or dismissing a git panel. The explorer and the centre are the window's own
/// furniture: they are hidden and brought back, never closed.
#[test]
fn a_pane_a_file_a_chat_tab_and_the_console_close_and_nothing_else_does() {
    for kind in every_kind() {
        let closes = matches!(
            kind,
            PanelKind::Logs
                | PanelKind::GitRefs
                | PanelKind::GitChanges
                | PanelKind::GitHistory
                | PanelKind::GitDiff
                | PanelKind::KubiqAgent
        ) || kind.pane().is_some()
            || kind.tab_key().is_some()
            || kind.kb_key().is_some()
            || kind.db_key().is_some()
            || kind.store_key().is_some()
            || kind.api_key().is_some()
            || kind.chat_id().is_some();
        assert_eq!(kind.closable(), closes, "{kind:?}");
    }
}

/// Closing a chat tab is never refused for being the last one — there is no last-tab guard
/// anywhere in this tree, and a chat tab is no exception.
#[test]
fn a_chat_tab_is_closable_even_as_the_last_one() {
    assert!(PanelKind::Chat(ChatId::generate()).closable());
}

/// A terminal panel writes down which pane it draws, which is what lets a rebuilt arrangement put
/// a pane back where the user left it. It is still not rebuilt from its name — a pane exists
/// because the coordinator says so — so the payload is the whole of the claim.
#[test]
fn a_terminal_panel_writes_down_the_pane_it_draws() {
    let pane_id = PaneId::generate();
    let payload = pane_payload(pane_id);
    assert_eq!(
        pane_from_payload(&payload),
        Some(PanelKind::Terminal(pane_id))
    );

    // A payload from a build that wrote none, or one naming something that is not an id, names no
    // pane — and a leaf that names no pane is dropped rather than drawn empty.
    assert_eq!(pane_from_payload(&serde_json::json!({})), None);
    assert_eq!(
        pane_from_payload(&serde_json::json!({ "pane": "not-an-id" })),
        None
    );

    // The name is a constant because a saved leaf has to be recognised before there is an id to
    // build the kind with. It never changes: it is the key the rebuild reads.
    assert_eq!(PanelKind::TERMINAL, "kubiq.terminal");
    assert_eq!(PanelKind::Terminal(pane_id).name(), PanelKind::TERMINAL);
}

/// A chat tab's id round-trips through the dock's payload exactly the way a terminal's pane does
/// — carried in the payload rather than the name, because the name below is the same for every
/// chat tab there is.
#[test]
fn a_chat_tab_s_id_round_trips_through_the_payload() {
    let id = ChatId::generate();
    let payload = chat_payload(id);
    assert_eq!(chat_from_payload(&payload), Some(PanelKind::Chat(id)));

    // A payload from a build that wrote none, or one naming something that is not an id, names no
    // tab — and a leaf that names no tab is dropped rather than drawn empty.
    assert_eq!(chat_from_payload(&serde_json::json!({})), None);
    assert_eq!(
        chat_from_payload(&serde_json::json!({ "chat": "not-an-id" })),
        None
    );

    assert_eq!(PanelKind::CHAT, "kubiq.chat");
    assert_eq!(PanelKind::Chat(id).name(), PanelKind::CHAT);
}

/// The explorer leaves with IDE mode. **A chat is furniture on every screen about a project** —
/// IDE, Git, Kb, Tasks and Teams — and leaves only where the screen already is the conversation
/// (Agents) or is about no project at all (Control, the sink); it always wants a project. A
/// terminal is hidden while its project is not the one on screen — hidden, so it keeps its place
/// and its harness keeps running. The console is always drawn.
#[test]
fn what_is_drawn_follows_the_mode_and_the_project() {
    let pane = PanelKind::Terminal(PaneId::generate());

    assert!(PanelKind::Explorer.is_drawn(Visibility {
        is_ide: true,
        ..nothing()
    }));
    assert!(!PanelKind::Explorer.is_drawn(Visibility {
        has_project: true,
        ..nothing()
    }));

    let chat = PanelKind::Chat(ChatId::generate());
    // IDE is the one screen `settle_visibility` names with no mode at all — `rail_mode` is `None`
    // exactly when `is_ide` is set — so it is said that way here rather than as a mode.
    assert!(chat.is_drawn(Visibility {
        is_ide: true,
        has_project: true,
        ..nothing()
    }));
    assert!(!chat.is_drawn(Visibility {
        is_ide: true,
        ..nothing()
    }));
    for mode in [
        RailMode::GIT,
        RailMode::KB,
        RailMode::TASKS,
        RailMode::TEAMS,
    ] {
        assert!(
            chat.is_drawn(Visibility {
                has_project: true,
                rail_mode: Some(mode),
                ..nothing()
            }),
            "a chat is furniture in {mode:?}"
        );
    }
    for mode in [RailMode::AGENTS, RailMode::CONTROL, RailMode::SINK] {
        assert!(
            !chat.is_drawn(Visibility {
                has_project: true,
                rail_mode: Some(mode),
                ..nothing()
            }),
            "a chat is not drawn in {mode:?}: the columns are the conversation there, and Control \
             and the sink are about no project"
        );
    }
    // A conversation about nothing is a fiction, in every mode that would otherwise draw one.
    for mode in [
        RailMode::GIT,
        RailMode::KB,
        RailMode::TASKS,
        RailMode::TEAMS,
    ] {
        assert!(
            !chat.is_drawn(Visibility {
                rail_mode: Some(mode),
                ..nothing()
            }),
            "a chat wants a project in {mode:?}"
        );
    }

    assert!(pane.is_drawn(Visibility {
        pane_on_screen: true,
        ..nothing()
    }));
    assert!(!pane.is_drawn(Visibility {
        is_ide: true,
        has_project: true,
        ..nothing()
    }));

    for is_ide in [true, false] {
        for has_project in [true, false] {
            assert!(PanelKind::Logs.is_drawn(Visibility {
                is_ide,
                has_project,
                ..nothing()
            }));
        }
    }

    let git = Visibility {
        has_project: true,
        rail_mode: Some(RailMode::GIT),
        ..nothing()
    };
    for kind in [
        PanelKind::GitRefs,
        PanelKind::GitChanges,
        PanelKind::GitHistory,
        PanelKind::GitDiff,
    ] {
        assert!(kind.is_drawn(git), "{kind:?} in Git");
        assert!(
            !kind.is_drawn(Visibility {
                is_ide: true,
                has_project: true,
                ..nothing()
            }),
            "{kind:?} in IDE"
        );
    }
    assert!(!PanelKind::Centre.is_drawn(git));
    assert!(PanelKind::Centre.is_drawn(Visibility {
        rail_mode: Some(RailMode::GIT),
        ..nothing()
    }));

    // The one explorer is every lens's, and no full mode's.
    let kb = Visibility {
        has_project: true,
        rail_mode: Some(RailMode::KB),
        ..nothing()
    };
    assert!(PanelKind::Explorer.is_drawn(kb));
    assert!(!PanelKind::Explorer.is_drawn(git));
    // The centre stays in KB mode: it is the document the explorer selects.
    assert!(PanelKind::Centre.is_drawn(kb));

    // The database explorer is DB's, and its tabs are drawn only while their tab is open there.
    let db = Visibility {
        has_project: true,
        rail_mode: Some(RailMode::DB),
        ..nothing()
    };
    let table = PanelKind::DbItem("db:01J0::main:person".to_string());
    let sql = PanelKind::DbSql("dbsql:01J0".to_string());
    assert!(PanelKind::Explorer.is_drawn(db));
    assert!(!table.is_drawn(db) && !sql.is_drawn(db), "no tab open");
    let open = Visibility {
        file_open: true,
        any_file_open: true,
        ..db
    };
    assert!(table.is_drawn(open) && sql.is_drawn(open));
    assert!(!table.is_drawn(Visibility {
        rail_mode: Some(RailMode::KB),
        ..open
    }));
    // The centre page is the "no table open" page: it steps aside once a table is.
    assert!(PanelKind::Centre.is_drawn(db));
    assert!(!PanelKind::Centre.is_drawn(open));
}

/// A panel that belongs to a rail mode rather than to the window is never put back into another
/// mode's tree by the leftover restore — it would open that mode's edges for a panel it hides.
/// The IDE's file explorer is one of them: it is that mode's left-hand furniture, drawn nowhere
/// else, so it travels in IDE's own blob and in nothing else's.
#[test]
fn a_mode_s_own_panels_say_so() {
    for kind in every_kind() {
        let owned = matches!(
            kind,
            PanelKind::Explorer
                | PanelKind::GitRefs
                | PanelKind::GitChanges
                | PanelKind::GitHistory
                | PanelKind::GitDiff
                | PanelKind::DbItem(_)
                | PanelKind::DbSql(_)
                | PanelKind::StoreListing(_)
                | PanelKind::StorePreview(_)
                | PanelKind::DbDocs(_)
                | PanelKind::ApiRequest(_)
                | PanelKind::Task
                | PanelKind::AgentsExplorer
                | PanelKind::KubiqAgent
        );
        assert_eq!(kind.is_mode_owned(), owned, "{kind:?}");
    }
}

/// The Kubiq agent has a side panel in every mode, and it needs no project (`D345`). The panel
/// belongs to the mode it was opened in, so a restore does not carry it to another one.
#[test]
fn the_kubiq_agent_is_a_side_panel_of_every_mode() {
    let kind = PanelKind::KubiqAgent;
    assert_eq!(kind.home(), Region::Right);
    assert!(kind.closable());
    assert_eq!(PanelKind::from_name(kind.name()), Some(kind.clone()));
    let at = |mode| Visibility {
        rail_mode: Some(mode),
        ..nothing()
    };
    for spec in kubiq::ext::rail::modes() {
        assert!(kind.is_drawn(at(RailMode(spec.id))), "{}", spec.label);
    }
    assert!(kind.is_mode_owned());
}

/// **In IDE mode the open files are the centre.** A file panel is drawn while its tab is open, and
/// the centre panel — which in that mode is only the page saying no file is open — steps aside for
/// as long as one is.
///
/// It steps aside rather than leaving, which is the whole point of saying it this way: the
/// hidden-not-removed machinery is what brings it back where it was left when the last tab closes.
#[test]
fn the_centre_steps_aside_for_the_open_files_and_comes_back() {
    let ide = Visibility {
        is_ide: true,
        has_project: true,
        ..nothing()
    };

    // No file open: the centre is the page that says so, and there is no file panel to draw.
    assert!(PanelKind::Centre.is_drawn(ide));

    // One open: the file is the centre, and the centre panel is hidden behind it.
    let with_file = Visibility {
        file_open: true,
        any_file_open: true,
        ..ide
    };
    assert!(!PanelKind::Centre.is_drawn(with_file));
    assert!(PanelKind::item("justfile".to_string()).is_drawn(with_file));

    // The last tab closes and the centre is back, without having been rebuilt.
    assert!(PanelKind::Centre.is_drawn(ide));

    // Another mode's screen is the centre whatever the IDE's files are doing.
    let agents = Visibility {
        is_ide: false,
        has_project: true,
        file_open: true,
        any_file_open: true,
        ..nothing()
    };
    assert!(PanelKind::Centre.is_drawn(agents));
    assert!(!PanelKind::item("justfile".to_string()).is_drawn(agents));
}

/// A file panel whose tab has been closed is hidden rather than drawn — and one belonging to a
/// project this window has switched away from is too, which is the same fact: the tab is not among
/// the ones the project on screen holds.
#[test]
fn a_file_panel_is_drawn_only_while_its_tab_is_open() {
    let other_tabs_open = Visibility {
        is_ide: true,
        has_project: true,
        file_open: false,
        any_file_open: true,
        ..nothing()
    };
    assert!(!PanelKind::item("justfile".to_string()).is_drawn(other_tabs_open));
    // And the centre stays aside, because the project on screen still has files open.
    assert!(!PanelKind::Centre.is_drawn(other_tabs_open));
}

/// **A viewer's payload is what it is looking at, not what it drew.** The tab key and nothing
/// else: a parsed scene, a computed diff and a rendered diagram are all functions of bytes the
/// host will send again, and none of them belongs in a saved arrangement.
///
/// **The view mode is not in it either, since T-202.** The default view mode persists — that is
/// the `markdown_open` setting — and a per-document override is remembered in memory only, on
/// `OpenFile::layout`, for as long as the tab is open. A saved arrangement is on disk, so a mode
/// written here would be an override outliving the tab that chose it.
///
/// The shape is pinned here as well as the round trip, because it is on disk in every user's
/// preferences: changing a field name is losing every arrangement written before the change, the
/// same cost a panel's name carries.
#[test]
fn a_file_panel_s_payload_is_the_tab_and_nothing_else() {
    let payload = file_payload("diff:head:crates/kubiq/src/app.rs");
    assert_eq!(
        payload,
        serde_json::json!({ "key": "diff:head:crates/kubiq/src/app.rs" })
    );

    let key = key_from_payload(&payload).expect("rebuilds");
    assert_eq!(key, "diff:head:crates/kubiq/src/app.rs");
}

/// A payload from a build that wrote something else. A key is the whole payload, so a payload
/// with one rebuilds and a payload without one names no tab at all.
///
/// A `layout` left over from a build before T-202 is read straight past rather than honoured —
/// that is the upgrade path, and it is what makes an old arrangement open its documents in the
/// default instead of in whichever mode they were abandoned in.
#[test]
fn a_payload_this_build_cannot_read_whole_is_not_half_read() {
    assert_eq!(
        key_from_payload(&serde_json::json!({ "key": "justfile" })).expect("rebuilds"),
        "justfile"
    );

    assert_eq!(
        key_from_payload(&serde_json::json!({ "key": "justfile", "layout": "source" }))
            .expect("rebuilds"),
        "justfile",
        "a pre-T-202 layout field is ignored, not a reason to drop the tab"
    );

    assert_eq!(key_from_payload(&serde_json::json!({})), None);
    assert_eq!(
        key_from_payload(&serde_json::json!({ "layout": "source" })),
        None
    );
}

/// The lenses share one arrangement and filter it (`inbox-unified-explorer` §5). A tab the lens
/// refuses is hidden, never closed, and a full mode draws no explorer and no item tab.
#[test]
fn a_lens_draws_only_what_it_admits() {
    let source = kubiq_proto::ids::KbSourceId::generate();
    let doc = PanelKind::item(kubiq::state::kb::kb_tab_key(source, "notes.md"));
    let code = PanelKind::item("src/main.rs");
    let query = PanelKind::item("q/report.sql");
    let table = PanelKind::DbItem("t1".into());
    let at = |mode: RailMode| Visibility {
        is_ide: mode == RailMode::IDE,
        has_project: true,
        rail_mode: (mode != RailMode::IDE).then_some(mode),
        file_open: true,
        any_file_open: true,
        ..nothing()
    };
    let (ide, kb, db, git) = (
        at(RailMode::IDE),
        at(RailMode::KB),
        at(RailMode::DB),
        at(RailMode::GIT),
    );

    // The IDE lens draws every item and database tab.
    for kind in [&doc, &code, &query, &table] {
        assert!(kind.is_drawn(ide), "{kind:?} in IDE");
        assert!(!kind.is_drawn(git), "{kind:?} in Git");
    }
    // KB draws documents only, DB its own tabs and query files.
    assert!(doc.is_drawn(kb));
    assert!(!code.is_drawn(kb) && !query.is_drawn(kb) && !table.is_drawn(kb));
    assert!(query.is_drawn(db) && table.is_drawn(db));
    assert!(!doc.is_drawn(db) && !code.is_drawn(db));
    // Every lens draws the one explorer; the sections it draws are the lens's roots.
    for at in [ide, kb, db] {
        assert!(PanelKind::Explorer.is_drawn(at));
    }
    assert!(!PanelKind::Explorer.is_drawn(git));
}

/// Every lens writes its arrangement under the IDE's entry; a full mode keeps its own.
#[test]
fn the_lenses_share_one_saved_arrangement() {
    for mode in [RailMode::IDE, RailMode::KB, RailMode::DB] {
        assert!(mode.is_lens(), "{mode:?}");
        assert_eq!(mode.layout_slot(), RailMode::IDE);
    }
    for mode in [RailMode::GIT, RailMode::TASKS, RailMode::AGENTS] {
        assert!(!mode.is_lens(), "{mode:?}");
        assert_eq!(mode.layout_slot(), mode);
    }
}
