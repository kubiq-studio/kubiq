//! The work items of the project providers in a window: what each act asks the host, and which
//! answer counts.

#[path = "work_demo/desk.rs"]
mod desk;
#[path = "work_demo/mod.rs"]
mod work_demo;

use chrono::Utc;
use desk::Fixture;
use gpui::TestAppContext;
use kubiq::state::items::{ItemsAsk, Target, WorkTab};
use kubiq::state::items_dialogs::{BrowseFor, ItemsDialog, Jump};
use kubiq::state::providers::Ask;
use kubiq_proto::ids::TaskSrcQueryId;
use kubiq_proto::providers::{
    Action, Category, ItemView, ItemWrite, Note, ProvidersEvent, ProvidersRequest, Refusal, Right,
};
use work_demo::{Demo, SHOP, WEB};

/// The questions for a list, oldest first.
fn lists(said: &[ProvidersRequest]) -> Vec<TaskSrcQueryId> {
    said.iter()
        .filter_map(|one| match one {
            ProvidersRequest::Items { ask, .. } => Some(*ask),
            _ => None,
        })
        .collect()
}

fn writes(said: Vec<ProvidersRequest>) -> Vec<(TaskSrcQueryId, ItemWrite, bool)> {
    said.into_iter()
        .filter_map(|one| match one {
            ProvidersRequest::Write {
                ask,
                write,
                confirmed,
                ..
            } => Some((ask, write, confirmed)),
            _ => None,
        })
        .collect()
}

fn rows(ask: TaskSrcQueryId, demo: &Demo, keys: &[&str]) -> ProvidersEvent {
    ProvidersEvent::Items {
        ask,
        provider: demo.rows[SHOP].binding.id,
        rows: keys.iter().map(|key| demo.item(key).clone()).collect(),
        after: None,
        total: None,
        read_at: Utc::now(),
        stale: None,
    }
}

fn learn(fx: &Fixture, cx: &mut TestAppContext, view: ItemView) {
    fx.event(
        cx,
        ProvidersEvent::ItemChanged {
            item: Box::new(view),
        },
    );
}

#[gpui::test]
fn the_first_visit_has_the_tabs_of_the_providers(cx: &mut TestAppContext) {
    let demo = Demo::new();
    let fx = Fixture::at_work(cx, &demo);
    for tab in [WorkTab::Items, WorkTab::Pulls] {
        let kind = kubiq::state::dock::PanelKind::Work(tab.key().unwrap());
        assert!(fx.read(cx, |state| state.holds_panel(&kind)), "{kind:?}");
    }
}

#[gpui::test]
fn a_project_with_no_provider_asks_nothing(cx: &mut TestAppContext) {
    let demo = Demo {
        rows: Vec::new(),
        ..Demo::new()
    };
    let fx = Fixture::at_work(cx, &demo);
    let pulls = kubiq::state::dock::PanelKind::Work(WorkTab::Pulls.key().unwrap());
    assert!(!fx.read(cx, |state| state.holds_panel(&pulls)));
    fx.with(cx, |state, _, cx| state.show_work_tab(WorkTab::Items, cx));
    assert!(lists(&fx.requests()).is_empty());
}

#[gpui::test]
fn only_the_answer_to_the_last_question_counts(cx: &mut TestAppContext) {
    let demo = Demo::new();
    let fx = Fixture::at_work(cx, &demo);
    fx.with(cx, |state, _, cx| state.show_work_tab(WorkTab::Items, cx));
    let old = *lists(&fx.requests()).last().expect("the list is asked");
    let shop = demo.rows[SHOP].binding.id;
    fx.with(cx, |state, _, cx| {
        state.toggle_items_provider(false, Some(shop), cx)
    });
    let new = *lists(&fx.requests()).last().expect("the filter asks again");
    assert_ne!(old, new);

    fx.event(cx, rows(old, &demo, &["4720"]));
    let known = |key: &str, cx: &TestAppContext| {
        let at = demo.at(key);
        fx.read(cx, |state| state.items.known.contains_key(&at))
    };
    assert!(!known("4720", cx));
    fx.event(cx, rows(new, &demo, &["4711"]));
    assert!(known("4711", cx));
}

#[gpui::test]
fn a_write_to_the_item_of_somebody_else_goes_only_after_a_yes(cx: &mut TestAppContext) {
    let demo = Demo::new();
    let fx = Fixture::at_work(cx, &demo);
    let mut view = demo.item("4711").clone();
    view.rights
        .set(Action::Comment, Right::Ask("Bea Lindqvist".into()));
    view.rights.set(Action::Assign, Right::Denied("No.".into()));
    let at = view.re();
    learn(&fx, cx, view);
    fx.requests();

    let write = ItemWrite::Comment("Done.".into());
    fx.with(cx, |state, _, cx| {
        state.write_item(at.clone(), ItemWrite::AssignMe, cx);
        state.write_item(at.clone(), write.clone(), cx);
    });
    assert!(writes(fx.requests()).is_empty());
    fx.with(cx, |state, window, cx| {
        assert!(matches!(
            state.items.dialog,
            Some(ItemsDialog::Confirm { .. })
        ));
        state.submit_items_dialog(window, cx);
    });
    let sent = writes(fx.requests());
    assert_eq!(sent.len(), 1);
    assert_eq!((&sent[0].1, sent[0].2), (&write, true));

    // While it is on its way the item says so, and a refusal leaves its mark on the item.
    assert!(fx.read(cx, |state| state.item_saving(&at)));
    fx.event(
        cx,
        ProvidersEvent::Refused {
            ask: sent[0].0,
            provider: Some(at.provider),
            why: Refusal::Denied("Read only.".into()),
        },
    );
    fx.read(cx, |state| {
        assert!(!state.item_saving(&at));
        assert_eq!(state.items.refused[&at].action, Action::Comment);
    });
}

/// The item with these states in the active category, read in full.
fn with_active(demo: &Demo, ids: &[&str]) -> ItemView {
    let mut view = demo.item("4720").clone();
    view.item.facts.depth = kubiq_proto::providers::Depth::Full;
    view.rights.set(Action::State, Right::Allowed);
    view.states = ids
        .iter()
        .map(|id| kubiq_proto::providers::StateOption {
            id: id.to_string(),
            name: id.to_string(),
            category: Category::Active,
            reachable: true,
        })
        .collect();
    view
}

#[gpui::test]
fn a_drop_on_a_column_moves_or_asks_which_state(cx: &mut TestAppContext) {
    let demo = Demo::new();
    let fx = Fixture::at_work(cx, &demo);
    let at = demo.at("4720");
    let drop = |cx: &mut TestAppContext| {
        fx.requests();
        fx.with(cx, |state, _, cx| {
            state.move_item(at.clone(), Target::Category(Category::Active), cx)
        });
    };
    learn(&fx, cx, with_active(&demo, &["go"]));
    drop(cx);
    let sent = writes(fx.requests());
    assert_eq!(sent[0].1, ItemWrite::State("go".into()));

    learn(&fx, cx, with_active(&demo, &["go", "test"]));
    drop(cx);
    assert!(writes(fx.requests()).is_empty());
    fx.with(cx, |state, window, cx| {
        match &mut state.items.dialog {
            Some(ItemsDialog::PickState { picked, .. }) => *picked = 1,
            other => panic!("{other:?}"),
        }
        state.submit_items_dialog(window, cx);
    });
    let sent = writes(fx.requests());
    assert_eq!(sent[0].1, ItemWrite::State("test".into()));
}

#[gpui::test]
fn a_card_that_a_list_knows_is_read_before_it_moves(cx: &mut TestAppContext) {
    let demo = Demo::new();
    let fx = Fixture::at_work(cx, &demo);
    let mut view = with_active(&demo, &["go"]);
    view.item.facts.depth = kubiq_proto::providers::Depth::default();
    let at = view.re();
    learn(&fx, cx, view);
    fx.requests();
    fx.with(cx, |state, _, cx| {
        state.move_item(at.clone(), Target::Category(Category::Active), cx)
    });
    let said = fx.requests();
    let ask = said
        .iter()
        .find_map(|one| match one {
            ProvidersRequest::Item { ask, item } if *item == at => Some(*ask),
            _ => None,
        })
        .expect("the item is read");
    assert!(writes(said).is_empty());
    let item = Box::new(with_active(&demo, &["go"]));
    fx.event(cx, ProvidersEvent::Item { ask, item });
    assert_eq!(writes(fx.requests())[0].1, ItemWrite::State("go".into()));
}

#[gpui::test]
fn a_key_in_the_browser_finds_one_item(cx: &mut TestAppContext) {
    let demo = Demo::new();
    let fx = Fixture::at_work(cx, &demo);
    fx.with(cx, |state, window, cx| {
        state.browse_items(BrowseFor::Open, window, cx)
    });
    fx.with(cx, |state, window, cx| {
        let field = state.items.inputs.as_ref().unwrap().browse.clone();
        // Setting the value is quiet, so the test says what a key press says.
        field.update(cx, |field, cx| {
            field.set_value("#91", window, cx);
            cx.emit(gpui_component::input::InputEvent::Change);
        });
    });
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(2));
    cx.run_until_parked();
    let ask = fx
        .requests()
        .into_iter()
        .find_map(|one| match one {
            ProvidersRequest::Find { ask, text } => {
                assert_eq!(text, "#91");
                Some(ask)
            }
            _ => None,
        })
        .expect("the number is looked up");
    let item = Box::new(demo.item("91").clone());
    assert_eq!(item.provider, demo.rows[WEB].binding.id);
    fx.event(cx, ProvidersEvent::Item { ask, item });
    fx.read(cx, |state| match &state.items.dialog {
        Some(ItemsDialog::Browse(held)) => {
            assert_eq!(held.jump, Jump::Found(demo.at("91")));
            assert_eq!(held.picks(), vec![demo.at("91")]);
        }
        other => panic!("{other:?}"),
    });
}

#[gpui::test]
fn an_item_is_created_once(cx: &mut TestAppContext) {
    let demo = Demo::new();
    let fx = Fixture::at_work(cx, &demo);
    fx.with(cx, |state, window, cx| state.open_new_item(window, cx));
    let submit = |cx: &mut TestAppContext| {
        fx.with(cx, |state, window, cx| {
            state.submit_items_dialog(window, cx)
        })
    };
    let created = |fx: &Fixture| {
        fx.requests()
            .iter()
            .filter(|one| matches!(one, ProvidersRequest::Create { .. }))
            .count()
    };
    submit(cx);
    assert_eq!(created(&fx), 0, "an item needs a title");
    fx.with(cx, |state, window, cx| {
        let field = state.items.inputs.as_ref().unwrap().title.clone();
        field.update(cx, |field, cx| field.set_value("A title", window, cx));
    });
    submit(cx);
    submit(cx);
    assert_eq!(created(&fx), 1);
    let ask = fx.read(cx, |state| {
        let mut asks = state.providers.asking.iter();
        let one = asks.find(|(_, ask)| matches!(ask, Ask::Items(ItemsAsk::Create(_))));
        *one.expect("the answer is awaited").0
    });

    // The item is made, and then the host says that a part was not done.
    let item = Box::new(demo.item("4711").clone());
    fx.event(cx, ProvidersEvent::Item { ask, item });
    let toasts = |cx: &TestAppContext| fx.read(cx, |state| state.workbench.toasts.queue.len());
    let before = toasts(cx);
    fx.event(
        cx,
        ProvidersEvent::Done {
            ask,
            notes: vec![Note::failed("It was not added to its parent.")],
            workspace: None,
            task: None,
            pull: None,
        },
    );
    assert_eq!(toasts(cx), before + 1);
    assert_eq!(
        fx.read(cx, |state| state.items.picked.clone()),
        Some(demo.at("4711"))
    );
}

#[gpui::test]
fn the_summary_of_a_mission_is_the_comment_of_finish(cx: &mut TestAppContext) {
    let demo = Demo::new();
    let fx = Fixture::at_work(cx, &demo);
    let at = demo.at("4711");
    for summary in [None, Some("Done:\n\n- A step".to_string())] {
        let mut view = demo.item("4711").clone();
        view.rights.set(Action::Comment, Right::Allowed);
        view.activity.summary = summary.clone();
        learn(&fx, cx, view);
        fx.with(cx, |state, window, cx| {
            state.open_finish(at.clone(), window, cx);
            let text = state.items.inputs.as_ref().unwrap().text.clone();
            assert_eq!(
                text.read(cx).value().as_ref(),
                summary.as_deref().unwrap_or("")
            );
            match &state.items.dialog {
                Some(ItemsDialog::Finish(held)) => {
                    assert_eq!(held.comment, Some(summary.is_some()))
                }
                other => panic!("{other:?}"),
            }
        });
    }
}
