//! The Tasks mode over the project providers: the lists, the preview, the dialogs, the browser, the
//! cards of the board, and the pull requests.

use kubiq::state::items::{ItemsAsk, ItemsLayout, Target, WorkMenu, WorkTab};
use kubiq::state::items_dialogs::{BrowseFor, ItemsDialog};
use kubiq::state::items_edit::EditPart;
use kubiq::state::providers::Ask;
use kubiq::state::pulls::{PullPage, PullsAsk};
use kubiq_proto::providers::{
    Action, Category, CopyField, CycleFilter, ItemWrite, ProvidersEvent, PullWrite, Right,
    Strategy, Way, Whose, Work,
};
use kubiq_proto::work::Level;

use super::provider_shots::tell;
use super::work_demo::{Demo, LAUNCH, PAY, SHOP};
use super::*;

/// Answer what the window asked, as a host with these items would, until it asks nothing more.
fn pump(fx: &mut Fx, demo: &Demo) {
    let mut seen = std::collections::HashSet::new();
    loop {
        let state = fx.state.clone();
        let open: Vec<_> = state.read_with(&fx.cx, |state, _| {
            let asking = state.providers.asking.iter();
            asking
                .map(|(id, ask)| (*id, ask.clone()))
                .filter(|(id, _)| !seen.contains(id))
                .collect()
        });
        if open.is_empty() {
            return;
        }
        for (ask, what) in open {
            seen.insert(ask);
            match what {
                Ask::Items(ItemsAsk::List | ItemsAsk::Browse) => {
                    let gone = &demo.rows[PAY];
                    tell(
                        fx,
                        ProvidersEvent::Refused {
                            ask,
                            provider: Some(gone.binding.id),
                            why: gone.refused.clone().unwrap(),
                        },
                    );
                    for row in demo.rows.iter().take(PAY) {
                        let provider = row.binding.id;
                        let held = demo.items.iter().filter(|one| one.provider == provider);
                        tell(
                            fx,
                            ProvidersEvent::Items {
                                ask,
                                provider,
                                rows: held.cloned().collect(),
                                after: Some("2".into()),
                                total: Some(20),
                                read_at: Utc::now(),
                                stale: None,
                            },
                        );
                    }
                }
                Ask::Items(ItemsAsk::People(_)) => tell(
                    fx,
                    ProvidersEvent::People {
                        ask,
                        rows: demo.description(SHOP).people,
                    },
                ),
                Ask::Items(ItemsAsk::Open(at) | ItemsAsk::Card(at)) => {
                    let item = Box::new(demo.item(at.item.as_str()).clone());
                    tell(fx, ProvidersEvent::Item { ask, item });
                }
                Ask::Items(ItemsAsk::Describe(id)) => {
                    let at = demo.rows.iter().position(|row| row.binding.id == id);
                    let description = Box::new(demo.description(at.unwrap()));
                    tell(fx, ProvidersEvent::Described { ask, description });
                }
                Ask::Items(ItemsAsk::CopyDiff(task)) => {
                    let fields = differences(task == demo.mission);
                    tell(
                        fx,
                        ProvidersEvent::CopyDiff {
                            ask,
                            task,
                            fields,
                            owners: None,
                            revision: None,
                            whose: Some("Chen's item".into()),
                        },
                    );
                }
                Ask::Pulls(PullsAsk::List) => {
                    for (at, row) in demo.rows.iter().enumerate().take(LAUNCH) {
                        let held = demo.pulls.iter().filter(|one| demo.forge_of(one) == at);
                        tell(
                            fx,
                            ProvidersEvent::Pulls {
                                ask,
                                provider: row.binding.id,
                                rows: held.map(|one| one.row.clone()).collect(),
                            },
                        );
                    }
                }
                Ask::Pulls(PullsAsk::Open(at)) => tell(
                    fx,
                    ProvidersEvent::Pull {
                        ask,
                        provider: at.provider,
                        detail: Box::new(demo.pull(at.number).clone()),
                        rights: Demo::pull_rights(),
                    },
                ),
                _ => {}
            }
        }
    }
}

fn differences(mission: bool) -> Vec<CopyField> {
    let field = |field: &str, local: &str, remote: &str, here, there| CopyField {
        field: field.into(),
        local: local.into(),
        remote: remote.into(),
        local_changed: here,
        remote_changed: there,
        push: Right::Allowed,
    };
    if mission {
        return vec![field(
            "body",
            "When the payment provider answers 503, the order fails at once. Retry up to three \
             times with backoff.",
            "When the payment provider answers 503, the order fails at once. Retry up to three \
             times with backoff, and keep the order in Pending payment meanwhile.",
            false,
            true,
        )];
    }
    vec![
        field(
            "body",
            "Translate the order and shipping emails into FR, DE and IT. Keep the subjects under \
             60 characters.",
            "Translate the order, shipping and refund emails into FR, DE, IT and ES.",
            true,
            true,
        ),
        field("labels", "i18n", "i18n, emails", false, true),
        field(
            "title",
            "Localise the emails",
            "Localise emails",
            true,
            false,
        ),
    ]
}

fn enter(fx: &mut Fx, demo: &Demo) {
    tell(
        fx,
        ProvidersEvent::Config {
            rows: demo.rows.clone(),
            work: Work::default(),
            infos: demo.infos.clone(),
        },
    );
    fx.mode(RailMode::TASKS);
}

fn agents(fx: &mut Fx, demo: &Demo) {
    let mut project = snapshot();
    project.record.id = fx.project;
    for message in demo.agents(project) {
        fx.send(message);
    }
}

/// A mission that stands for an item, a copy that differs, and two tasks of the project alone.
fn board(fx: &mut Fx, demo: &Demo) -> TaskId {
    let project_id = fx.project;
    let mut mission = a_task("KUBIQ-40", "Retry failed payments", Status::InProgress);
    mission.id = demo.mission;
    mission.level = Some(Level::Mission);
    let copy = a_task("#88", "Crash on empty search input", Status::Backlog);
    let copied = copy.id;
    let plain = a_task("KUBIQ-41", "Rewrite the onboarding copy", Status::Ready);
    let done = a_task("KUBIQ-42", "Bump the sandbox image", Status::Done);
    for task in [mission, copy, plain, done] {
        fx.send(Message::TaskCreated { project_id, task });
    }
    fx.send(Message::MissionChanged {
        project_id,
        mission: Box::new(kubiq_proto::mission::MissionSnapshot {
            project_id,
            task_id: demo.mission,
            phase: kubiq_proto::mission::Phase::Running,
            settings: Default::default(),
            documents: Vec::new(),
            open_threads: 0,
            needs_you: Vec::new(),
            running: Vec::new(),
            next: Vec::new(),
            agents: Vec::new(),
            replan_at: None,
        }),
    });
    let mut copy = demo.link(copied, "88", Way::Copy, false);
    copy.drift = vec![kubiq_proto::tasksrc::FieldDrift {
        field: "body".into(),
        local: "a".into(),
        remote: "b".into(),
        settles: Some(kubiq_proto::tasksrc::DriftSide::Push),
        note: String::new(),
    }];
    let links = [demo.link(demo.mission, "4711", Way::LocalSteps, true), copy];
    for link in links {
        fx.send(Message::TaskLinkChanged {
            project_id,
            task_id: link.task,
            link: Some(Box::new(link)),
        });
    }
    copied
}

fn scenes(fx: &mut Fx, demo: &Demo, copied: TaskId, tag: &str) {
    let name = |what: &str| format!("work-{tag}-{what}");
    let tab = |fx: &mut Fx, tab: WorkTab| {
        update(fx, |s, _, cx| s.show_work_tab(tab, cx));
        pump(fx, demo);
    };
    // The items: three layouts, then one item, its dialogs and the browser.
    tab(fx, WorkTab::Items);
    let first = demo.at("4711");
    update(fx, |s, _, cx| s.pick_item(first.clone(), cx));
    pump(fx, demo);
    fx.shot(&name("my"));
    for (layout, what) in [(ItemsLayout::List, "list"), (ItemsLayout::Board, "board")] {
        update(fx, |s, _, cx| {
            s.change_items(
                false,
                |choice, _| choice.whose = Some(vec![Whose::Everyone]),
                cx,
            );
            s.set_items_layout(layout, cx);
        });
        pump(fx, demo);
        fx.shot(&name(what));
    }
    update(fx, |s, _, cx| s.set_items_layout(ItemsLayout::My, cx));
    let gift = demo.at("4733");
    update(fx, |s, _, cx| s.pick_item(gift.clone(), cx));
    pump(fx, demo);
    fx.shot(&name("item"));
    update(fx, |s, _, cx| {
        s.open_work_on(gift.clone(), Way::LocalSteps, cx)
    });
    fx.shot(&name("work"));
    update(fx, |s, window, cx| {
        s.close_items_dialog(cx);
        s.open_finish(first.clone(), window, cx);
    });
    fx.shot(&name("finish"));
    update(fx, |s, _, cx| {
        s.items.dialog_refused = Some(
            "Changed the state. The comment was not posted: the project provider refused it. \
             The workspace stays: an agent still runs in it."
                .into(),
        );
        cx.notify();
    });
    fx.shot(&name("finish-rest"));
    update(fx, |s, _, cx| {
        s.close_items_dialog(cx);
        s.pick_item(gift.clone(), cx);
        s.items.typed.insert(
            gift.clone(),
            kubiq::state::items_edit::Typed {
                comment: "A comment".into(),
                step: "Check the refund".into(),
                edit: None,
            },
        );
        for (action, text) in [
            (Action::Comment, "A comment"),
            (Action::CreateStep, "Check the refund"),
        ] {
            s.items.unsure.insert((gift.clone(), action), text.into());
        }
        s.items.refill = true;
    });
    pump(fx, demo);
    fx.shot(&name("sent-before"));
    update(fx, |s, _, _| {
        s.items.typed.clear();
        s.items.unsure.clear();
        s.items.refill = true;
    });
    // The item of another person: its confirm, and a column with two states.
    let theirs = demo.at("4702");
    update(fx, |s, _, cx| {
        s.close_items_dialog(cx);
        s.pick_item(theirs.clone(), cx);
    });
    pump(fx, demo);
    update(fx, |s, _, cx| {
        s.write_item(theirs.clone(), ItemWrite::State("Closed".into()), cx)
    });
    fx.shot(&name("confirm"));
    update(fx, |s, _, cx| {
        s.close_items_dialog(cx);
        s.move_item(first.clone(), Target::Category(Category::Proposed), cx);
    });
    fx.shot(&name("state"));
    update(fx, |s, window, cx| {
        s.close_items_dialog(cx);
        s.edit_item(theirs.clone(), EditPart::Body, window, cx);
    });
    fx.shot(&name("edit"));
    let mut changed = demo.item("4702").clone();
    changed.item.body.push_str("\n\nOne more line from Chen.");
    changed.item.revision = kubiq_proto::tasksrc::Revision::new("2");
    tell(
        fx,
        ProvidersEvent::ItemChanged {
            item: Box::new(changed),
        },
    );
    fx.shot(&name("edit-changed"));
    update(fx, |s, window, cx| {
        s.stop_item_edit(cx);
        let shown = s.trackers();
        s.open_people_menu(WorkMenu::Assignee, shown, window, cx);
    });
    pump(fx, demo);
    fx.shot(&name("whose"));
    update(fx, |s, window, cx| {
        s.close_menu(cx);
        s.open_new_item(window, cx);
    });
    pump(fx, demo);
    fx.shot(&name("new"));
    update(fx, |s, window, cx| {
        s.close_items_dialog(cx);
        s.browse_items(BrowseFor::Open, window, cx);
        s.set_items_cycle(true, CycleFilter::Any, cx);
    });
    pump(fx, demo);
    let web = demo.at("91");
    update(fx, |s, _, cx| s.browse_pick(web, cx));
    pump(fx, demo);
    fx.shot(&name("browse"));
    update(fx, |s, _, cx| s.close_items_dialog(cx));

    // The board of the project, with the two dialogs of its marks.
    tab(fx, WorkTab::Tasks);
    fx.shot(&name("tasks"));
    update(fx, |s, _, cx| s.open_copy_dialog(copied, cx));
    pump(fx, demo);
    fx.shot(&name("copy"));
    let mission = demo.mission;
    update(fx, |s, _, cx| {
        s.close_items_dialog(cx);
        s.open_item_changed(mission, cx);
    });
    pump(fx, demo);
    fx.shot(&name("changed"));
    update(fx, |s, _, cx| s.close_items_dialog(cx));

    // The pull requests.
    tab(fx, WorkTab::Pulls);
    let at = demo.pull_ref(95);
    update(fx, |s, _, cx| s.pick_pull(at.clone(), cx));
    pump(fx, demo);
    fx.shot(&name("pulls"));
    update(fx, |s, _, cx| s.open_pull_tab(at.clone(), cx));
    pump(fx, demo);
    for (page, what) in [
        (PullPage::Overview, "pull"),
        (PullPage::Files, "files"),
        (PullPage::Threads, "threads"),
        (PullPage::Checks, "checks"),
    ] {
        update(fx, |s, _, cx| s.show_pull_page(&at, page, cx));
        fx.shot(&name(what));
    }
    update(fx, |s, _, cx| {
        s.open_merge(at.clone(), Strategy::Squash, cx)
    });
    fx.shot(&name("merge"));
    update(fx, |s, _, cx| {
        s.close_items_dialog(cx);
        s.items.dialog = Some(ItemsDialog::ConfirmPull {
            pull: at.clone(),
            who: "Dario\u{2019}s thread".into(),
            write: PullWrite::Resolve {
                thread: "t1".into(),
                resolved: true,
            },
            head: "9f3c1e".into(),
        });
        cx.notify();
    });
    fx.shot(&name("confirm-pull"));
    update(fx, |s, _, cx| s.close_items_dialog(cx));
    tell(
        fx,
        ProvidersEvent::Draft {
            pull: at.clone(),
            draft: Some(Box::new(demo.draft())),
        },
    );
    update(fx, |s, _, cx| {
        s.pulls.reviewing.insert(at.clone());
        s.show_pull_page(&at, PullPage::Files, cx);
    });
    fx.shot(&name("review"));
    // Somebody pushed, and the user discards the draft.
    update(fx, |s, _, cx| {
        s.pulls.views.get_mut(&at).unwrap().moved = true;
        s.pulls.discarding = Some(at.clone());
        s.show_pull_page(&at, PullPage::Overview, cx);
    });
    fx.shot(&name("moved"));
    update(fx, |s, _, cx| {
        s.pulls.views.get_mut(&at).unwrap().moved = false;
        s.pulls.discarding = None;
        cx.notify();
    });
    update(fx, |s, _, cx| {
        s.leave_review(&at, cx);
        s.show_work_tab(WorkTab::Items, cx);
    });
}

#[test]
#[ignore]
fn work_capture() {
    let demo = Demo::new();
    let mut fx = open();
    enter(&mut fx, &demo);
    let copied = board(&mut fx, &demo);
    agents(&mut fx, &demo);
    for (theme, tag) in [(ThemeId::DARK, "dark"), (ThemeId::LIGHT, "light")] {
        fx.theme(theme);
        scenes(&mut fx, &demo, copied, tag);
    }

    // A thousand items: the lists and the columns draw the ones on screen.
    let mut many = Demo::new();
    let one = many.item("4702").clone();
    many.items = (0..1000)
        .map(|n| {
            let mut one = one.clone();
            one.item.id = kubiq_proto::tasksrc::RemoteItemId::new(n.to_string());
            one.item.key = Some(format!("#{n}"));
            one.item.updated_at -= chrono::Duration::minutes(n);
            one
        })
        .collect();
    let mut fx = open();
    enter(&mut fx, &many);
    for (layout, what) in [
        (ItemsLayout::List, "many-list"),
        (ItemsLayout::Board, "many-board"),
    ] {
        update(&mut fx, |s, _, cx| {
            s.show_work_tab(WorkTab::Items, cx);
            s.set_items_layout(layout, cx);
        });
        pump(&mut fx, &many);
        fx.shot(&format!("work-{what}"));
    }

    // A narrow window, and a project with no project provider.
    fx.theme(ThemeId::DARK);
    let mut fx = open_sized(900., 700.);
    enter(&mut fx, &demo);
    update(&mut fx, |s, _, cx| s.show_work_tab(WorkTab::Items, cx));
    pump(&mut fx, &demo);
    let at = demo.at("4711");
    update(&mut fx, |s, _, cx| s.pick_item(at, cx));
    pump(&mut fx, &demo);
    fx.shot("work-narrow");
    let mut fx = open();
    let none = Demo {
        rows: Vec::new(),
        ..Demo::new()
    };
    enter(&mut fx, &none);
    fx.shot("work-none-tasks");
    update(&mut fx, |s, _, cx| s.show_work_tab(WorkTab::Items, cx));
    fx.shot("work-none-items");
    assert_eq!(demo.rows[SHOP].binding.title(), "Shop");
}
