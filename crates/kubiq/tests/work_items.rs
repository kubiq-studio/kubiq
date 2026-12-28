//! The work items of the project providers in a window: what each act asks the host, and which
//! answer counts.

#[cfg(feature = "gpui-fast")]
extern crate gpui_fast as gpui;

#[path = "work_demo/desk.rs"]
mod desk;
#[path = "work_demo/mod.rs"]
mod work_demo;

use chrono::Utc;
use desk::Fixture;
use gpui::TestAppContext;
use kubiq::state::items::{
    ItemInputs, ItemsAsk, ItemsState, Listing, Part, Target, WorkMenu, WorkTab,
};
use kubiq::state::items_dialogs::{BrowseFor, ItemsDialog, Jump};
use kubiq::state::items_edit::EditPart;
use kubiq::state::providers::Ask;
use kubiq_proto::ids::TaskSrcQueryId;
use kubiq_proto::providers::{
    Action, Category, ItemRef, ItemView, ItemWrite, Note, NotePart, ProvidersEvent,
    ProvidersRequest, Refusal, Right, Way,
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

    let item = Box::new(with_active(&demo, &["go", "test"]));
    let ask = sent[0].0;
    fx.event(cx, ProvidersEvent::Item { ask, item });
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
            assert!(matches!(&held.jump, Jump::Found(at, _) if *at == demo.at("91")));
            assert_eq!(held.picks(), vec![demo.at("91")]);
        }
        other => panic!("{other:?}"),
    });
}

#[gpui::test]
fn a_view_only_provider_is_no_place_for_a_new_item(cx: &mut TestAppContext) {
    let demo = Demo::new();
    let fx = Fixture::at_work(cx, &demo);
    let only = |cx: &mut TestAppContext, at: usize| {
        let id = demo.rows[at].binding.id;
        fx.with(cx, |state, _, _| {
            let mut rows = state.providers.rows.iter_mut();
            let row = rows.find(|row| row.binding.id == id).unwrap();
            row.binding.setup.view_only = true;
        });
    };
    let picked = |cx: &mut TestAppContext| {
        fx.with(cx, |state, window, cx| {
            state.close_items_dialog(cx);
            state.open_new_item(window, cx);
            match &state.items.dialog {
                Some(ItemsDialog::New(held)) => Some(held.provider),
                _ => None,
            }
        })
    };
    let first = picked(cx).expect("the dialog opens");
    let at = (0..demo.rows.len())
        .find(|at| demo.rows[*at].binding.id == first)
        .unwrap();
    only(cx, at);
    let next = picked(cx).expect("another provider takes the item");
    assert_ne!(next, first);
    for at in 0..demo.rows.len() {
        only(cx, at);
    }
    assert_eq!(picked(cx), None);
    fx.read(cx, |state| {
        assert!(!state.trackers().is_empty(), "the items still show");
        assert!(state.makers().is_empty());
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

fn done(ask: TaskSrcQueryId) -> ProvidersEvent {
    ProvidersEvent::Done {
        ask,
        notes: Vec::new(),
        workspace: None,
        task: None,
        pull: None,
    }
}

/// *Save* under an edit, for what the preview shows.
fn save_edit(state: &mut kubiq::app::AppState, cx: &mut gpui::Context<kubiq::app::AppState>) {
    let base = state.items.edit_base().expect("an edit is open");
    state.save_item_edit(base, cx);
}

/// A key press in one of the fields of the work items.
fn type_in(
    fx: &Fixture,
    cx: &mut TestAppContext,
    pick: impl Fn(&ItemInputs) -> gpui::AnyEntity,
    text: &str,
) {
    use gpui_component::input::{InputEvent, InputState, TextareaState};
    fx.with(cx, |state, window, cx| {
        let field = pick(state.items.inputs.as_ref().unwrap());
        match field.downcast::<InputState>() {
            Ok(field) => field.update(cx, |field, cx| {
                field.set_value(text, window, cx);
                cx.emit(InputEvent::Change);
            }),
            Err(field) => {
                let field = field.downcast::<TextareaState>().expect("a text field");
                field.update(cx, |field, cx| {
                    field.set_value(text, window, cx);
                    cx.emit(InputEvent::Change);
                })
            }
        }
    });
}

fn comment(fx: &Fixture, cx: &TestAppContext) -> String {
    fx.state.read_with(cx, |state, cx| {
        let inputs = state.items.inputs.as_ref().unwrap();
        inputs.comment.read(cx).value().to_string()
    })
}

/// An item on screen, with both sides of the window settled.
fn shown(fx: &Fixture, cx: &mut TestAppContext, at: &ItemRef) {
    fx.with(cx, |state, _, cx| {
        state.show_work_tab(WorkTab::Items, cx);
        state.pick_item(at.clone(), cx)
    });
    fx.with(cx, |_, _, cx| cx.notify());
}

#[gpui::test]
fn a_refusal_that_comes_and_goes_asks_nothing_again(cx: &mut TestAppContext) {
    let demo = Demo::new();
    let fx = Fixture::at_work(cx, &demo);
    fx.with(cx, |state, _, cx| state.show_work_tab(WorkTab::Items, cx));
    assert!(!lists(&fx.requests()).is_empty());
    let config = |rows| ProvidersEvent::Config {
        rows,
        work: Default::default(),
        infos: demo.infos.clone(),
    };
    let mut rows = demo.rows.clone();
    rows[SHOP].refused = Some(Refusal::Other("Too many requests.".into()));
    fx.event(cx, config(rows.clone()));
    assert!(lists(&fx.requests()).is_empty());
    assert!(fx.read(cx, |state| state.providers.rows[SHOP].refused.is_some()));
    rows[SHOP].binding.setup.container_name = "Another shop".into();
    fx.event(cx, config(rows));
    assert!(!lists(&fx.requests()).is_empty());
}

#[gpui::test]
fn the_field_editor_belongs_to_one_item(cx: &mut TestAppContext) {
    let demo = Demo::new();
    let fx = Fixture::at_work(cx, &demo);
    let (one, other) = (demo.at("4711"), demo.at("4733"));
    for key in ["4711", "4733"] {
        learn(&fx, cx, demo.item(key).clone());
    }
    shown(&fx, cx, &one);
    fx.with(cx, |state, _, cx| {
        state.open_work_menu(WorkMenu::Field(0), cx);
        state.items.field = Some((one.clone(), "Squad".into()));
        state.pick_item(other, cx);
    });
    fx.read(cx, |state| {
        assert!(!state.work_menu_open(WorkMenu::Field(0)));
        assert!(state.items.field.is_none());
    });
}

#[gpui::test]
fn more_waits_for_every_provider(cx: &mut TestAppContext) {
    let demo = Demo::new();
    let fx = Fixture::at_work(cx, &demo);
    fx.with(cx, |state, _, cx| state.show_work_tab(WorkTab::Items, cx));
    let first = *lists(&fx.requests()).last().unwrap();
    let page = |ask, at: usize, key: &str, more: bool| ProvidersEvent::Items {
        ask,
        provider: demo.rows[at].binding.id,
        rows: vec![demo.item(key).clone()],
        after: more.then(|| "2".into()),
        total: None,
        read_at: Utc::now(),
        stale: None,
    };
    fx.event(cx, page(first, SHOP, "4711", true));
    fx.event(cx, page(first, WEB, "91", true));
    fx.with(cx, |state, _, cx| state.more_items(false, cx));
    let next = *lists(&fx.requests()).last().unwrap();
    assert_ne!(first, next);
    fx.event(cx, page(next, SHOP, "4733", false));
    assert!(fx.read(cx, |state| state.items.list.more.is_some()));
    fx.event(cx, page(next, WEB, "88", false));
    fx.read(cx, |state| {
        assert!(state.items.list.more.is_none());
        let rows = state.items.order(&state.items.list);
        for key in ["4711", "91", "4733", "88"] {
            assert!(rows.contains(&demo.at(key)), "{key}");
        }
    });
}

#[gpui::test]
fn a_refused_verb_keeps_its_dialog(cx: &mut TestAppContext) {
    let demo = Demo::new();
    let fx = Fixture::at_work(cx, &demo);
    let at = demo.at("4711");
    learn(&fx, cx, demo.item("4711").clone());
    fx.with(cx, |state, _, cx| {
        state.open_work_on(at.clone(), Way::LocalSteps, cx)
    });
    let submit = |cx: &mut TestAppContext| -> Vec<TaskSrcQueryId> {
        fx.with(cx, |state, window, cx| {
            state.submit_items_dialog(window, cx);
            state.submit_items_dialog(window, cx);
        });
        let said = fx.requests().into_iter();
        said.filter_map(|one| match one {
            ProvidersRequest::WorkOn { ask, .. } => Some(ask),
            _ => None,
        })
        .collect()
    };
    let sent = submit(cx);
    assert_eq!(sent.len(), 1);
    fx.event(
        cx,
        ProvidersEvent::Refused {
            ask: sent[0],
            provider: Some(at.provider),
            why: Refusal::Other("No worktree.".into()),
        },
    );
    fx.read(cx, |state| {
        assert!(matches!(state.items.dialog, Some(ItemsDialog::Work(_))));
        assert!(state.items.dialog_refused.is_some());
    });
    let sent = submit(cx);
    assert_eq!(sent.len(), 1);
    fx.event(cx, done(sent[0]));
    assert!(fx.read(cx, |state| state.items.dialog.is_none()));
}

#[gpui::test]
fn a_typed_comment_stays_with_its_item(cx: &mut TestAppContext) {
    let demo = Demo::new();
    let fx = Fixture::at_work(cx, &demo);
    let (one, other) = (demo.at("4711"), demo.at("4733"));
    for key in ["4711", "4733"] {
        learn(&fx, cx, demo.item(key).clone());
    }
    shown(&fx, cx, &one);
    type_in(&fx, cx, |inputs| inputs.comment.clone().into(), "Half a");
    shown(&fx, cx, &other);
    assert_eq!(comment(&fx, cx), "");
    shown(&fx, cx, &one);
    assert_eq!(comment(&fx, cx), "Half a");

    // The answer takes the sent text alone.
    fx.requests();
    let send = |cx: &mut TestAppContext| {
        let write = ItemWrite::Comment(comment(&fx, cx));
        fx.with(cx, |state, _, cx| state.write_item(one.clone(), write, cx));
        writes(fx.requests())[0].0
    };
    let ask = send(cx);
    type_in(&fx, cx, |inputs| inputs.comment.clone().into(), "The next");
    let item = Box::new(demo.item("4711").clone());
    fx.event(
        cx,
        ProvidersEvent::Item {
            ask,
            item: item.clone(),
        },
    );
    fx.with(cx, |_, _, cx| cx.notify());
    assert_eq!(comment(&fx, cx), "The next");
    let ask = send(cx);
    fx.event(cx, ProvidersEvent::Item { ask, item });
    fx.with(cx, |_, _, cx| cx.notify());
    assert_eq!(comment(&fx, cx), "");
}

#[gpui::test]
fn a_refused_edit_keeps_its_text(cx: &mut TestAppContext) {
    let demo = Demo::new();
    let fx = Fixture::at_work(cx, &demo);
    let at = demo.at("4711");
    learn(&fx, cx, demo.item("4711").clone());
    shown(&fx, cx, &at);
    fx.with(cx, |state, window, cx| {
        state.edit_item(at.clone(), EditPart::Title, window, cx)
    });
    type_in(&fx, cx, |inputs| inputs.edit_title.clone().into(), "Better");
    fx.requests();
    let save = |cx: &mut TestAppContext| {
        fx.with(cx, |state, _, cx| save_edit(state, cx));
        let sent = writes(fx.requests());
        assert_eq!(sent[0].1, ItemWrite::Title("Better".into()));
        sent[0].0
    };
    let ask = save(cx);
    fx.event(
        cx,
        ProvidersEvent::Refused {
            ask,
            provider: Some(at.provider),
            why: Refusal::Other("No.".into()),
        },
    );
    assert!(fx.read(cx, |state| state.items.editing.is_some()));
    let ask = save(cx);
    let mut view = demo.item("4711").clone();
    view.item.title = "Better".into();
    let item = Box::new(view);
    fx.event(cx, ProvidersEvent::Item { ask, item });
    assert!(fx.read(cx, |state| state.items.editing.is_none()));
}

/// The item changes while its title is in the field. *Save* is about the value that the preview
/// shows, so a change that nobody saw is a conflict. The conflict shows the new value.
#[gpui::test]
fn an_edit_replaces_only_what_was_shown(cx: &mut TestAppContext) {
    let demo = Demo::new();
    let fx = Fixture::at_work(cx, &demo);
    let at = demo.at("4711");
    learn(&fx, cx, demo.item("4711").clone());
    shown(&fx, cx, &at);
    fx.with(cx, |state, window, cx| {
        state.edit_item(at.clone(), EditPart::Title, window, cx)
    });
    type_in(&fx, cx, |inputs| inputs.edit_title.clone().into(), "Better");
    assert!(!fx.drawn(cx, "item-edit-changed"));
    let theirs = |title: &str, revision: &str| {
        let mut view = demo.item("4711").clone();
        view.item.title = title.into();
        view.item.revision = kubiq_proto::tasksrc::Revision::new(revision);
        Box::new(view)
    };
    let sent = || {
        let mut asks = fx.requests().into_iter();
        asks.find_map(|one| match one {
            ProvidersRequest::Write {
                ask,
                revision,
                write: ItemWrite::Title(title),
                ..
            } if title == "Better" => Some((ask, revision.unwrap().as_str().to_string())),
            _ => None,
        })
        .expect("a write")
    };
    // The change comes during the edit. The warning has it, and Save is about it.
    fx.event(
        cx,
        ProvidersEvent::ItemChanged {
            item: theirs("Theirs", "2"),
        },
    );
    assert!(fx.drawn(cx, "item-edit-changed"));
    // One more change is on its way, and the click is for what was on screen.
    let seen = fx.read(cx, |state| state.items.edit_base()).unwrap();
    assert_eq!(seen.value, "Theirs");
    fx.requests();
    fx.with(cx, |state, _, cx| {
        state.items.learn(*theirs("Again", "3"));
        state.save_item_edit(seen, cx);
    });
    let (ask, revision) = sent();
    assert_eq!(revision, "2");
    // The host refuses it. The item is read again, and the next Save can go.
    fx.event(
        cx,
        ProvidersEvent::Refused {
            ask,
            provider: Some(at.provider),
            why: Refusal::Conflict("It changed.".into()),
        },
    );
    let ask = fx.requests().into_iter().find_map(|one| match one {
        ProvidersRequest::Item { ask, item } if item == at => Some(ask),
        _ => None,
    });
    let item = theirs("Once more", "4");
    fx.event(
        cx,
        ProvidersEvent::Item {
            ask: ask.expect("the conflict reads the item"),
            item,
        },
    );
    assert!(fx.drawn(cx, "item-edit-changed"));
    let base = fx.read(cx, |state| state.items.edit_base()).unwrap();
    assert_eq!((base.value.as_str(), base.changed), ("Once more", true));
    fx.with(cx, |state, _, cx| save_edit(state, cx));
    assert_eq!(sent().1, "4");
}

/// A row of a list can have a part of the text. It is not shown as the new text, and a save after
/// it is still about the text that was shown.
#[gpui::test]
fn a_row_of_a_list_is_not_the_new_text(cx: &mut TestAppContext) {
    let demo = Demo::new();
    let fx = Fixture::at_work(cx, &demo);
    let at = demo.at("4711");
    learn(&fx, cx, demo.item("4711").clone());
    shown(&fx, cx, &at);
    fx.with(cx, |state, window, cx| {
        state.edit_item(at.clone(), EditPart::Body, window, cx)
    });
    let mut row = demo.item("4711").clone();
    row.item.body = String::new();
    row.item.facts.depth = kubiq_proto::providers::Depth::Short;
    row.item.revision = kubiq_proto::tasksrc::Revision::new("2");
    row.item.updated_at += chrono::Duration::seconds(1);
    learn(&fx, cx, row);
    let base = fx.read(cx, |state| state.items.edit_base()).unwrap();
    assert!(!base.changed);
    assert_eq!(base.revision, demo.item("4711").item.revision);
}

#[gpui::test]
fn a_step_that_is_an_item_is_created_under_its_parent(cx: &mut TestAppContext) {
    let demo = Demo::new();
    let fx = Fixture::at_work(cx, &demo);
    let mut view = demo.item("4711").clone();
    view.rights
        .set(Action::CreateStep, Right::Ask("Bea Lindqvist".into()));
    let at = view.re();
    learn(&fx, cx, view);
    shown(&fx, cx, &at);
    type_in(&fx, cx, |inputs| inputs.step.clone().into(), "Write it");
    fx.requests();
    fx.with(cx, |state, _, cx| state.add_step(at.clone(), cx));
    assert!(fx.requests().is_empty());
    fx.with(cx, |state, window, cx| {
        state.submit_items_dialog(window, cx)
    });
    let sent = fx.requests();
    let created = sent.iter().find_map(|one| match one {
        ProvidersRequest::Create { new, confirmed, .. } => Some((new.clone(), *confirmed)),
        _ => None,
    });
    let (item, confirmed) = created.expect("the step is created");
    assert_eq!(item.title, "Write it");
    assert_eq!(item.parent, Some(at.item.clone()));
    assert!(confirmed);
}

#[gpui::test]
fn a_second_write_waits_for_the_first(cx: &mut TestAppContext) {
    let demo = Demo::new();
    let fx = Fixture::at_work(cx, &demo);
    let at = demo.at("4711");
    learn(&fx, cx, demo.item("4711").clone());
    fx.requests();
    let who = |name: &str| ItemWrite::Assign(vec![work_demo::person(name).id]);
    fx.with(cx, |state, _, cx| {
        state.write_item(at.clone(), who("Bea Lindqvist"), cx);
        state.write_item(at.clone(), who("Chen Wei"), cx);
    });
    let sent = writes(fx.requests());
    assert_eq!(sent.len(), 1);
    let item = Box::new(demo.item("4711").clone());
    fx.event(
        cx,
        ProvidersEvent::Item {
            ask: sent[0].0,
            item,
        },
    );
    fx.with(cx, |state, _, cx| {
        state.write_item(at.clone(), who("Chen Wei"), cx)
    });
    assert_eq!(writes(fx.requests()).len(), 1);
}

#[gpui::test]
fn a_refresh_reads_the_linked_items_of_the_board_again(cx: &mut TestAppContext) {
    use kubiq_proto::messages::Message;
    use kubiq_proto::work::{Status, TaskRecord};
    let demo = Demo::new();
    let fx = Fixture::at_work(cx, &demo);
    let project_id = fx.project(cx);
    let mut task = TaskRecord::new("A mission".into(), None, Utc::now());
    task.status = Status::InProgress;
    task.id = demo.mission;
    fx.hear(cx, Message::TaskCreated { project_id, task });
    let link = demo.link(demo.mission, "4711", Way::LocalSteps, false);
    fx.hear(
        cx,
        Message::TaskLinkChanged {
            project_id,
            task_id: link.task,
            link: Some(Box::new(link)),
        },
    );
    let read = |cx: &mut TestAppContext| {
        fx.with(cx, |_, _, cx| cx.notify());
        let said = fx.requests();
        said.iter()
            .filter(|one| matches!(one, ProvidersRequest::Item { item, .. } if *item == demo.at("4711")))
            .count()
    };
    assert_eq!(read(cx), 1);
    learn(&fx, cx, demo.item("4711").clone());
    assert_eq!(read(cx), 0);
    fx.with(cx, |state, _, cx| state.refresh_work(cx));
    assert_eq!(read(cx), 1);
}

#[gpui::test]
fn a_field_filter_stays_with_its_provider(cx: &mut TestAppContext) {
    let demo = Demo::new();
    let fx = Fixture::at_work(cx, &demo);
    let (shop, web) = (demo.rows[SHOP].binding.id, demo.rows[WEB].binding.id);
    fx.with(cx, |state, _, cx| state.show_work_tab(WorkTab::Items, cx));
    fx.with(cx, |state, _, cx| {
        state.toggle_items_provider(false, Some(shop), cx)
    });
    fx.with(cx, |state, window, cx| {
        state.items.fields.insert("Squad".into(), "Payments".into());
        state.browse_items(BrowseFor::Open, window, cx);
        state.toggle_items_provider(true, Some(web), cx);
        assert_eq!(state.items.fields.len(), 1, "the browser has no fields");
        state.close_items_dialog(cx);
    });
    let values = |cx: &mut TestAppContext, provider| {
        fx.with(cx, |state, window, cx| state.open_new_item(window, cx));
        type_in(&fx, cx, |inputs| inputs.title.clone().into(), "A title");
        fx.requests();
        fx.with(cx, |state, window, cx| {
            if let Some(ItemsDialog::New(held)) = &mut state.items.dialog {
                held.provider = provider;
            }
            state.submit_items_dialog(window, cx);
            state.close_items_dialog(cx);
        });
        let said = fx.requests();
        let sent = said.into_iter().find_map(|one| match one {
            ProvidersRequest::Create { new, .. } => Some(new),
            _ => None,
        });
        sent.expect("the item is created").values
    };
    assert!(!values(cx, web).contains_key("Squad"));
    assert!(values(cx, shop).contains_key("Squad"));
}

#[gpui::test]
fn a_provider_that_is_gone_has_no_count(cx: &mut TestAppContext) {
    let demo = Demo::new();
    let fx = Fixture::at_work(cx, &demo);
    fx.with(cx, |state, _, _| {
        let mut row = demo.pull(95).row.clone();
        row.reviewers = vec![kubiq_proto::providers::Reviewer {
            person: work_demo::person("Ada Novak"),
            verdict: None,
            required: true,
        }];
        state
            .pulls
            .rows
            .insert(demo.rows[WEB].binding.id, vec![row]);
        assert_eq!(state.pulls.needs_me(), 1);
    });
    let mut rows = demo.rows.clone();
    rows.remove(WEB);
    fx.event(
        cx,
        ProvidersEvent::Config {
            rows,
            work: Default::default(),
            infos: demo.infos.clone(),
        },
    );
    assert_eq!(fx.read(cx, |state| state.pulls.needs_me()), 0);
}

/// The agents of two linked workspaces, whose conversations the root of the project holds.
#[gpui::test]
fn an_item_has_the_agent_of_its_workspace(cx: &mut TestAppContext) {
    use kubiq::state::status::{agent_word, conversation_status};
    let demo = Demo::new();
    let fx = Fixture::at_work(cx, &demo);
    let project = fx.read(cx, |state| state.providers.project).unwrap();
    let snapshot = cx.update(|cx| {
        let registry = kubiq::state::WindowRegistry::read(cx);
        registry.project(project).expect("the project").clone()
    });
    for message in demo.agents(snapshot) {
        fx.hear(cx, message);
    }
    let word = |key: &str, cx: &TestAppContext| {
        let root = demo.item(key).activity.workspace.expect("a workspace");
        fx.state.read_with(cx, |state, cx| {
            let (holder, _, held) = state.workspace_agent(root, cx)?;
            assert_eq!(holder, project);
            Some(agent_word(conversation_status(held)))
        })
    };
    assert_eq!(word("4711", cx), Some("Running"));
    assert_eq!(word("91", cx), Some("Waiting for you"));
    assert_eq!(word("94", cx), None, "nobody works there");
}

fn config(demo: &Demo, rows: Vec<kubiq_proto::providers::ProviderRow>) -> ProvidersEvent {
    ProvidersEvent::Config {
        rows,
        work: Default::default(),
        infos: demo.infos.clone(),
    }
}

fn refused(ask: TaskSrcQueryId, at: &ItemRef) -> ProvidersEvent {
    ProvidersEvent::Refused {
        ask,
        provider: Some(at.provider),
        why: Refusal::Other("No.".into()),
    }
}

#[gpui::test]
fn the_fields_of_a_provider_that_is_gone_filter_nothing(cx: &mut TestAppContext) {
    let demo = Demo::new();
    let fx = Fixture::at_work(cx, &demo);
    let shop = demo.rows[SHOP].binding.id;
    fx.with(cx, |state, _, cx| state.show_work_tab(WorkTab::Items, cx));
    fx.with(cx, |state, _, cx| {
        state.toggle_items_provider(false, Some(shop), cx)
    });
    fx.with(cx, |state, _, _| {
        state.items.fields.insert("Squad".into(), "Payments".into());
        state.items.filtering = Some("Squad".into());
    });
    fx.event(cx, config(&demo, vec![demo.rows[WEB].clone()]));
    fx.with(cx, |_, _, cx| cx.notify());
    fx.read(cx, |state| {
        assert!(state.items.fields.is_empty());
        assert!(state.items.filtering.is_none());
    });
}

#[gpui::test]
fn a_provider_with_another_place_keeps_no_old_item(cx: &mut TestAppContext) {
    let demo = Demo::new();
    let fx = Fixture::at_work(cx, &demo);
    let (at, other) = (demo.at("4711"), demo.at("91"));
    for key in ["4711", "91"] {
        learn(&fx, cx, demo.item(key).clone());
    }
    shown(&fx, cx, &at);
    let late = fx.requests().into_iter().find_map(|one| match one {
        ProvidersRequest::Item { ask, item } if item == at => Some(ask),
        _ => None,
    });
    type_in(&fx, cx, |inputs| inputs.comment.clone().into(), "Half a");
    fx.with(cx, |state, window, cx| {
        state.edit_item(at.clone(), EditPart::Title, window, cx)
    });
    let toasts = |cx: &TestAppContext| fx.read(cx, |state| state.workbench.toasts.queue.len());
    let before = toasts(cx);
    // Another name is no other place.
    let mut rows = demo.rows.clone();
    rows[SHOP].binding.setup.name = "Our shop".into();
    fx.event(cx, config(&demo, rows.clone()));
    assert!(fx.read(cx, |state| state.items.known.contains_key(&at)));
    rows[SHOP].binding.container = kubiq_proto::tasksrc::RemoteContainerId::new("elsewhere");
    fx.event(cx, config(&demo, rows));
    // The answer about the old place is late.
    let item = Box::new(demo.item("4711").clone());
    fx.event(
        cx,
        ProvidersEvent::Item {
            ask: late.expect("the item was asked"),
            item,
        },
    );
    fx.with(cx, |_, _, cx| cx.notify());
    fx.read(cx, |state| {
        assert!(!state.items.known.contains_key(&at));
        assert!(state.items.known.contains_key(&other));
        assert!(state.items.picked.is_none() && state.items.editing.is_none());
        assert!(!state.items.typed.contains_key(&at));
    });
    assert_eq!(comment(&fx, cx), "");
    assert_eq!(toasts(cx), before + 1, "the lost text is said once");
}

#[gpui::test]
fn a_comment_on_its_way_at_a_project_switch_comes_back_marked(cx: &mut TestAppContext) {
    let demo = Demo::new();
    let fx = Fixture::at_work(cx, &demo);
    let at = demo.at("4711");
    let mut view = demo.item("4711").clone();
    view.rights.set(Action::Comment, Right::Allowed);
    learn(&fx, cx, view.clone());
    shown(&fx, cx, &at);
    let send = |cx: &mut TestAppContext| {
        fx.requests();
        fx.with(cx, |state, _, cx| state.comment_item(at.clone(), cx));
        writes(fx.requests())[0].0
    };
    let home = fx.project(cx);
    let trip = |cx: &mut TestAppContext| {
        for project in [kubiq_proto::ids::ProjectId::generate(), home] {
            fx.with(cx, |state, _, cx| {
                state.providers.project = Some(project);
                cx.notify();
            });
            fx.event(cx, config(&demo, demo.rows.clone()));
        }
        learn(&fx, cx, view.clone());
        shown(&fx, cx, &at);
    };
    let marked = |cx: &TestAppContext| {
        assert_eq!(comment(&fx, cx), "A comment");
        fx.read(cx, |state| {
            state.items.was_sent(&at, Action::Comment, "A comment")
        })
    };
    type_in(&fx, cx, |inputs| inputs.comment.clone().into(), "A comment");
    // A refused comment did not arrive, so it has no mark.
    let ask = send(cx);
    fx.event(cx, refused(ask, &at));
    trip(cx);
    assert!(!marked(cx));
    send(cx);
    trip(cx);
    assert!(marked(cx));
    // The user looked, and sends it again.
    send(cx);
    assert!(!marked(cx));
}

#[gpui::test]
fn finish_keeps_what_was_not_done(cx: &mut TestAppContext) {
    let demo = Demo::new();
    let fx = Fixture::at_work(cx, &demo);
    let at = demo.at("4711");
    let mut view = demo.item("4711").clone();
    for action in [Action::Comment, Action::State] {
        view.rights.set(action, Right::Allowed);
    }
    view.activity.summary = Some("Done:\n\n- A step".into());
    view.activity.task = None;
    learn(&fx, cx, view.clone());
    fx.with(cx, |state, window, cx| {
        state.open_finish(at.clone(), window, cx)
    });
    let submit = |cx: &mut TestAppContext| {
        fx.requests();
        fx.with(cx, |state, window, cx| {
            state.submit_items_dialog(window, cx)
        });
        let sent = fx.requests().into_iter().find_map(|one| match one {
            ProvidersRequest::Finish { ask, plan, .. } => Some((ask, plan)),
            _ => None,
        });
        sent.expect("the plan goes")
    };
    let answer = |cx: &mut TestAppContext, ask, view: &ItemView, notes| {
        let item = Box::new(view.clone());
        fx.event(cx, ProvidersEvent::Item { ask, item });
        fx.event(
            cx,
            ProvidersEvent::Done {
                ask,
                notes,
                workspace: None,
                task: None,
                pull: None,
            },
        );
    };
    let (ask, plan) = submit(cx);
    let (state, text) = (plan.state.expect("a state"), plan.comment.expect("a text"));
    // The state changed, and the comment did not go.
    view.state.id = state.clone();
    view.activity.workspace = None;
    let failed = "The comment was not posted: No.";
    let notes = vec![
        Note::ok("Removed the workspace.").about(NotePart::Workspace),
        Note::failed(failed).about(NotePart::Comment),
        Note::ok("Changed the state.").about(NotePart::State),
    ];
    answer(cx, ask, &view, notes);
    fx.read(cx, |state| {
        let said = state.items.dialog_refused.as_deref();
        assert!(said.is_some_and(|said| said.contains(failed)));
    });
    let (ask, plan) = submit(cx);
    assert_eq!((plan.state, plan.comment.as_ref()), (None, Some(&text)));
    assert!(!plan.remove_workspace);
    // Now the comment is there, and a part that has no second try fails.
    let notes = vec![
        Note::ok("Posted the comment.").about(NotePart::Comment),
        Note::failed("The branch stays.").about(NotePart::Branch),
    ];
    answer(cx, ask, &view, notes);
    fx.read(cx, |state| match &state.items.dialog {
        None => {}
        other => panic!("everything was done: {other:?}"),
    });
}

/// A provider can change the text of a comment. The note says that it arrived, and the text does not.
#[gpui::test]
fn finish_does_not_post_a_comment_two_times(cx: &mut TestAppContext) {
    let demo = Demo::new();
    let fx = Fixture::at_work(cx, &demo);
    let at = demo.at("4711");
    let mut view = demo.item("4711").clone();
    view.rights.set(Action::Comment, Right::Allowed);
    view.activity.summary = Some("Done:\n\n- A step".into());
    learn(&fx, cx, view.clone());
    fx.with(cx, |state, window, cx| {
        state.open_finish(at.clone(), window, cx)
    });
    let submit = |cx: &mut TestAppContext| {
        fx.requests();
        fx.with(cx, |state, window, cx| {
            state.submit_items_dialog(window, cx)
        });
        let sent = fx.requests().into_iter().find_map(|one| match one {
            ProvidersRequest::Finish { ask, plan, .. } => Some((ask, plan)),
            _ => None,
        });
        sent.expect("the plan goes")
    };
    let (ask, plan) = submit(cx);
    assert!(plan.comment.is_some() && plan.remove_workspace);
    view.item.comments = vec![kubiq_proto::tasksrc::RemoteComment {
        id: kubiq_proto::tasksrc::RemoteItemId::new("9"),
        author: "Ada Novak".into(),
        text: "Finished one step, see the report.".into(),
        created_at: Utc::now(),
    }];
    let item = Box::new(view.clone());
    fx.event(cx, ProvidersEvent::Item { ask, item });
    fx.event(
        cx,
        ProvidersEvent::Done {
            ask,
            notes: vec![
                Note::failed("The workspace stays: No.").about(NotePart::Workspace),
                Note::ok("Posted the comment.").about(NotePart::Comment),
            ],
            workspace: None,
            task: None,
            pull: None,
        },
    );
    fx.read(cx, |state| match &state.items.dialog {
        Some(ItemsDialog::Finish(held)) => assert_eq!(held.comment, Some(false)),
        other => panic!("the workspace is left: {other:?}"),
    });
    let (_, plan) = submit(cx);
    assert!(plan.comment.is_none() && plan.remove_workspace);
}

#[gpui::test]
fn an_edit_is_saved_when_the_item_got_another_format(cx: &mut TestAppContext) {
    use kubiq_proto::providers::BodyFormat;
    let demo = Demo::new();
    let fx = Fixture::at_work(cx, &demo);
    let mut view = demo.item("4711").clone();
    view.item.body = "Fix <b>it</b> & that".into();
    let at = view.re();
    learn(&fx, cx, view.clone());
    shown(&fx, cx, &at);
    fx.with(cx, |state, window, cx| {
        state.edit_item(at.clone(), EditPart::Body, window, cx)
    });
    type_in(
        &fx,
        cx,
        |inputs| inputs.edit_body.clone().into(),
        "Fix **all** & <b>",
    );
    view.item.facts.format = BodyFormat::Html;
    view.item.body = "Fix <b>it</b>".into();
    learn(&fx, cx, view);
    fx.requests();
    fx.with(cx, |state, _, cx| save_edit(state, cx));
    assert_eq!(
        writes(fx.requests())[0].1,
        ItemWrite::Body("Fix **all** & <b>".into())
    );
    assert!(fx.read(cx, |state| state.items.editing.is_some()));
}

#[gpui::test]
fn a_verb_waits_for_the_last_change_of_its_item(cx: &mut TestAppContext) {
    let demo = Demo::new();
    let fx = Fixture::at_work(cx, &demo);
    let at = demo.at("4711");
    learn(&fx, cx, demo.item("4711").clone());
    fx.with(cx, |state, window, cx| {
        state.open_work_on(at.clone(), Way::LocalSteps, cx);
        let write = ItemWrite::Assign(vec![work_demo::person("Bea Lindqvist").id]);
        state.write_item(at.clone(), write, cx);
        state.items.known.get(&at).expect("the item is known");
        state.submit_items_dialog(window, cx);
        state.update_item_workspace(at.clone(), cx);
        state.run_item_verb(
            at.clone(),
            kubiq::state::items_dialogs::Verb::BreakDown,
            window,
            cx,
        );
    });
    let said = fx.requests();
    assert!(!said.iter().any(|one| matches!(
        one,
        ProvidersRequest::WorkOn { .. }
            | ProvidersRequest::Update { .. }
            | ProvidersRequest::BreakDown { .. }
    )));
    assert_eq!(writes(said).len(), 1);
    fx.read(cx, |state| {
        assert!(matches!(state.items.dialog, Some(ItemsDialog::Work(_))));
        assert!(state.items.dialog_ask.is_none());
    });
}

#[gpui::test]
fn each_found_item_has_its_own_row(cx: &mut TestAppContext) {
    let demo = Demo::new();
    let fx = Fixture::at_work(cx, &demo);
    let mut found = |key: &str| {
        fx.with(cx, |state, window, cx| {
            state.browse_items(BrowseFor::Open, window, cx)
        });
        type_in(
            &fx,
            cx,
            |inputs| inputs.browse.clone().into(),
            &format!("#{key}"),
        );
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(2));
        cx.run_until_parked();
        let ask = fx.requests().into_iter().find_map(|one| match one {
            ProvidersRequest::Find { ask, .. } => Some(ask),
            _ => None,
        });
        let (ask, item) = (ask.unwrap(), Box::new(demo.item(key).clone()));
        fx.event(cx, ProvidersEvent::Item { ask, item });
        fx.read(cx, |state| match &state.items.dialog {
            Some(ItemsDialog::Browse(held)) => match &held.jump {
                Jump::Found(at, row) => (at.clone(), *row, state.items.revision),
                other => panic!("{other:?}"),
            },
            other => panic!("{other:?}"),
        })
    };
    // The items are known after the first round, so nothing else changes with the second.
    found("91");
    found("88");
    let (one, other) = (found("91"), found("88"));
    assert_eq!(one.2, other.2);
    assert_ne!(one.1, other.1);
}

#[gpui::test]
fn a_late_move_does_not_replace_a_dialog(cx: &mut TestAppContext) {
    let demo = Demo::new();
    let fx = Fixture::at_work(cx, &demo);
    let states: Vec<String> = with_active(&demo, &["go", "test"])
        .states
        .iter()
        .map(|one| one.id.clone())
        .collect();
    assert!(states.len() > 1);
    for right in [Right::Allowed, Right::Ask("Bea Lindqvist".into())] {
        let ids: &[&str] = if right == Right::Allowed {
            &["go", "test"]
        } else {
            &["go"]
        };
        let mut view = with_active(&demo, ids);
        view.rights.set(Action::State, right);
        let at = view.re();
        let mut short = view.clone();
        short.item.facts.depth = kubiq_proto::providers::Depth::default();
        short.item.updated_at += chrono::Duration::seconds(1);
        learn(&fx, cx, short);
        fx.requests();
        fx.with(cx, |state, window, cx| {
            state.move_item(at.clone(), Target::Category(Category::Active), cx);
            state.open_new_item(window, cx);
        });
        let ask = fx.requests().into_iter().find_map(|one| match one {
            ProvidersRequest::Item { ask, item } if item == at => Some(ask),
            _ => None,
        });
        view.item.updated_at += chrono::Duration::seconds(2);
        let ask = ask.expect("the item is read");
        let item = Box::new(view);
        fx.event(cx, ProvidersEvent::Item { ask, item });
        fx.read(cx, |state| {
            assert!(matches!(state.items.dialog, Some(ItemsDialog::New(_))));
        });
        fx.with(cx, |state, _, cx| state.close_items_dialog(cx));
    }
}

#[gpui::test]
fn a_refused_field_keeps_its_value(cx: &mut TestAppContext) {
    let demo = Demo::new();
    let fx = Fixture::at_work(cx, &demo);
    let mut view = demo.item("4711").clone();
    // The question about somebody else's item must not close the editor either.
    view.rights.set(Action::Field, Right::Ask("Bea".into()));
    let at = view.re();
    learn(&fx, cx, view);
    shown(&fx, cx, &at);
    fx.with(cx, |state, _, cx| {
        state.open_work_menu(WorkMenu::Field(0), cx);
        state.items.field = Some((at.clone(), "Squad".into()));
    });
    type_in(&fx, cx, |inputs| inputs.value.clone().into(), "Payments");
    fx.with(cx, |state, _, cx| {
        state.save_item_field(cx);
        state.close_items_dialog(cx);
    });
    let save = |cx: &mut TestAppContext| {
        fx.requests();
        fx.with(cx, |state, window, cx| {
            state.save_item_field(cx);
            state.submit_items_dialog(window, cx);
        });
        let sent = writes(fx.requests());
        let value = ItemWrite::Field {
            key: "Squad".into(),
            value: "Payments".into(),
        };
        assert_eq!(sent[0].1, value);
        sent[0].0
    };
    let open = |cx: &TestAppContext| {
        fx.read(cx, |state| {
            state.items.field.is_some() && state.work_menu_open(WorkMenu::Field(0))
        })
    };
    let ask = save(cx);
    fx.event(cx, refused(ask, &at));
    assert!(open(cx));
    let ask = save(cx);
    let item = Box::new(demo.item("4711").clone());
    fx.event(cx, ProvidersEvent::Item { ask, item });
    assert!(!open(cx));
}

#[gpui::test]
fn a_refused_next_page_is_said(cx: &mut TestAppContext) {
    let demo = Demo::new();
    let fx = Fixture::at_work(cx, &demo);
    fx.with(cx, |state, _, cx| state.show_work_tab(WorkTab::Items, cx));
    let ask = *lists(&fx.requests()).last().unwrap();
    let mut page = rows(ask, &demo, &["4711"]);
    if let ProvidersEvent::Items { after, .. } = &mut page {
        *after = Some("2".into());
    }
    fx.event(cx, page);
    fx.with(cx, |state, _, cx| state.more_items(false, cx));
    let ask = *lists(&fx.requests()).last().unwrap();
    fx.event(
        cx,
        ProvidersEvent::Refused {
            ask,
            provider: None,
            why: Refusal::Other("No.".into()),
        },
    );
    fx.read(cx, |state| {
        let list = &state.items.list;
        assert!(list.more.is_none());
        assert!(list.parts[&demo.rows[SHOP].binding.id].trouble.is_some());
    });
}

#[gpui::test]
fn many_cards_take_turns(cx: &mut TestAppContext) {
    use kubiq_proto::messages::Message;
    use kubiq_proto::work::{Status, TaskRecord};
    let demo = Demo::new();
    let fx = Fixture::at_work(cx, &demo);
    let project_id = fx.project(cx);
    for n in 0..60 {
        let mut task = TaskRecord::new(format!("Mission {n}"), None, Utc::now());
        task.status = Status::InProgress;
        let mut link = demo.link(task.id, "4711", Way::LocalSteps, false);
        link.item = kubiq_proto::tasksrc::RemoteItemId::new(format!("9{n}"));
        fx.hear(cx, Message::TaskCreated { project_id, task });
        fx.hear(
            cx,
            Message::TaskLinkChanged {
                project_id,
                task_id: link.task,
                link: Some(Box::new(link)),
            },
        );
    }
    let read = |cx: &mut TestAppContext| -> std::collections::BTreeSet<ItemRef> {
        fx.with(cx, |_, _, cx| cx.notify());
        let said = fx.requests().into_iter();
        said.filter_map(|one| match one {
            ProvidersRequest::Item { item, .. } => Some(item),
            _ => None,
        })
        .collect()
    };
    let mut seen = read(cx);
    assert_eq!(seen.len(), 40);
    for _ in 0..2 {
        fx.with(cx, |state, _, cx| state.refresh_work(cx));
        seen = read(cx);
        assert_eq!(seen.len(), 40);
        fx.with(cx, |state, _, cx| state.refresh_work(cx));
        seen.extend(read(cx));
        assert_eq!(seen.len(), 60, "two turns read every card");
    }
}

#[gpui::test]
fn a_write_that_asks_says_whose_item_it_is(cx: &mut TestAppContext) {
    use kubiq_proto::providers::CopyField;
    let demo = Demo::new();
    let fx = Fixture::at_work(cx, &demo);
    let at = demo.at("4711");
    for (right, says) in [
        (Right::Ask("Bea\u{2019}s item".into()), true),
        (Right::Allowed, false),
    ] {
        let mut view = demo.item("4711").clone();
        for action in [Action::Comment, Action::State] {
            view.rights.set(action, right.clone());
        }
        view.activity.summary = Some("Done".into());
        learn(&fx, cx, view);
        shown(&fx, cx, &at);
        assert_eq!(fx.drawn(cx, "whose-comment"), says);
        fx.with(cx, |state, window, cx| {
            state.open_finish(at.clone(), window, cx)
        });
        assert_eq!(fx.drawn(cx, "whose-items-dialog-comment"), says);
        assert_eq!(fx.drawn(cx, "whose-items-dialog-state"), says);
        fx.with(cx, |state, _, cx| state.close_items_dialog(cx));
        fx.requests();
        fx.with(cx, |state, _, cx| state.open_copy_dialog(demo.mission, cx));
        let ask = fx.requests().into_iter().find_map(|one| match one {
            ProvidersRequest::CopyDiff { ask, .. } => Some(ask),
            _ => None,
        });
        let field = CopyField {
            field: "title".into(),
            local: "a".into(),
            remote: "b".into(),
            local_changed: true,
            remote_changed: false,
            push: right,
        };
        fx.event(
            cx,
            ProvidersEvent::CopyDiff {
                ask: ask.unwrap(),
                task: demo.mission,
                fields: vec![field],
                owners: None,
                revision: None,
                whose: None,
            },
        );
        assert_eq!(fx.drawn(cx, "whose-title"), says);
        fx.with(cx, |state, _, cx| state.close_items_dialog(cx));
    }
}

#[test]
fn the_order_follows_the_items_and_the_rows() {
    use std::rc::Rc;
    let demo = Demo::new();
    let (mut items, mut list) = (ItemsState::default(), Listing::default());
    let learn = |items: &mut ItemsState, key: &str, minute: i64| {
        let mut view = demo.item(key).clone();
        view.item.updated_at = Utc::now() + chrono::Duration::minutes(minute);
        items.learn(view);
    };
    let part = |keys: &[&str]| Part {
        rows: keys.iter().map(|key| demo.at(key)).collect(),
        ..Part::default()
    };
    let order = |keys: &[&str]| -> Vec<ItemRef> { keys.iter().map(|key| demo.at(key)).collect() };
    let provider = demo.rows[SHOP].binding.id;
    learn(&mut items, "4711", 1);
    learn(&mut items, "4733", 2);
    list.answer(provider, part(&["4711", "4733"]), &items.known);
    assert_eq!(*items.order(&list), order(&["4733", "4711"]));
    // The same rows are not made again.
    assert!(Rc::ptr_eq(&items.order(&list), &items.order(&list)));
    learn(&mut items, "4711", 3);
    assert_eq!(*items.order(&list), order(&["4711", "4733"]));
    learn(&mut items, "4720", 4);
    list.answer_more(provider, part(&["4720"]));
    assert_eq!(*items.order(&list), order(&["4720", "4711", "4733"]));
}

#[gpui::test]
fn a_draft_provider_is_not_counted(cx: &mut TestAppContext) {
    let demo = Demo::new();
    let fx = Fixture::at_work(cx, &demo);
    let mut rows = vec![demo.rows[SHOP].clone(), demo.rows[WEB].clone()];
    rows[1].binding.setup.draft = true;
    rows[1].refused = Some(Refusal::Other("No.".into()));
    fx.event(cx, config(&demo, rows));
    let line = fx.read(cx, |state| state.providers.count_line());
    assert_eq!(line, Some(("1 of 1 project provider".into(), false)));
}
