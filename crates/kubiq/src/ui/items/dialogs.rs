//! The dialogs of the work items and the pull requests. One is up at a time.
//!
//! A dialog that writes shows every write with a tick, and says which ones go to the project
//! provider and which ones stay on this machine.

use gpui::{AnyElement, Context, Entity, IntoElement, ParentElement, Styled, Window, div, px};
use gpui_component::{Icon, Sizable as _, Size};
use kubiq_proto::ids::{BindingId, TaskId};
use kubiq_proto::providers::{Action, Category, ItemRef, ItemView, PullRef, Strategy, Way};

use super::browser;
use super::compare::{changed, copy};
use super::parts::{click, faint, framed, muted, strong, text};
use super::properties::{right_note, whose};
use crate::app::AppState;
use crate::state::Layer;
use crate::state::items::WorkMenu;
use crate::state::items_dialogs::{
    FinishDialog, ItemsDialog, NewDialog, PullDialog, StateTick, WorkDialog,
};
use crate::state::providers::Ask;
use crate::state::settings::Status as Tone;
use crate::theme::{self, Family, Role};
use crate::ui::kit::{
    KubiqIcon, Picker, PickerStyle, Width, check_label, choice_pill, ghost_button, modal,
    modal_note, primary_button_if, section_label, status_line, text_area, text_field,
};
use crate::ui::{dismiss, eid, handler, indexed};

pub fn render(
    app: &AppState,
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> Option<AnyElement> {
    let dialog = app.items.dialog.as_ref()?;
    Some(match dialog {
        ItemsDialog::Confirm { item, who, .. } => {
            let key = key_of(app, item);
            shell(
                app,
                &format!("Change {who}?"),
                modal_note(&format!(
                    "{key} is not assigned to you. The change goes to {} at once.",
                    app.provider_label(item.provider)
                ))
                .into_any_element(),
                "Change it",
                None,
                window,
                cx,
            )
        }
        ItemsDialog::ConfirmPull { pull, who, .. } => shell(
            app,
            &format!("Change {who}?"),
            modal_note(&format!(
                "The change goes to {} at once.",
                app.provider_label(pull.provider)
            ))
            .into_any_element(),
            "Change it",
            None,
            window,
            cx,
        ),
        ItemsDialog::PickState {
            item,
            category,
            options,
            picked,
        } => {
            let names: Vec<&str> = options.iter().map(|one| one.name.as_str()).collect();
            pick_state(
                app,
                &key_of(app, item),
                *category,
                &names,
                *picked,
                window,
                cx,
            )
        }
        ItemsDialog::Work(held) => work(app, held, window, cx),
        ItemsDialog::OpenPull(held) => open_pull(app, held, window, cx),
        ItemsDialog::Finish(held) => finish(app, held, window, cx),
        ItemsDialog::Link { item, branch } => shell(
            app,
            &format!("Link {} to its branch?", key_of(app, item)),
            modal_note(&format!(
                "Kubiq matched {branch} by its name. With the link, the branch and its workspace \
                 belong to this item. Nothing changes at the project provider."
            ))
            .into_any_element(),
            "Confirm link",
            None,
            window,
            cx,
        ),
        ItemsDialog::Merge {
            pull,
            strategy,
            who,
            ..
        } => merge(app, pull, *strategy, who.as_deref(), window, cx),
        ItemsDialog::New(held) => new_item(app, held, window, cx),
        ItemsDialog::Browse(held) => browser::render(app, held, window, cx),
        ItemsDialog::Changed { task, fields } => changed(app, *task, fields.as_deref(), window, cx),
        ItemsDialog::Copy(held) => copy(app, held, window, cx),
        ItemsDialog::Publish { task, provider } => publish(app, *task, *provider, window, cx),
    })
}

pub fn key_of(app: &AppState, at: &ItemRef) -> String {
    app.items
        .known
        .get(at)
        .map_or_else(|| at.item.to_string(), |view| app.item_key(view))
}

fn item<'a>(app: &'a AppState, at: &ItemRef) -> Option<&'a ItemView> {
    app.items.known.get(at)
}

// ── the frame ───────────────────────────────────────────────────────

/// A dialog with *Cancel* and one button. `off` says why the button is off. A refusal, or what was
/// not done, is under the body, where a long text has room.
fn shell(
    app: &AppState,
    title: &str,
    body: AnyElement,
    confirm: &str,
    off: Option<&str>,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let view = cx.entity();
    let refused = app.items.dialog_refused.as_deref();
    modal(
        "items-dialog",
        theme::accent(),
        title,
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(body)
            .children(refused.map(|why| status_line(Tone::Error, why)))
            .into_any_element(),
        buttons(app, confirm, off, &view),
        dismiss(&view, Layer::Items, |this, _, cx| {
            this.close_items_dialog(cx)
        }),
        window,
    )
}

/// *Cancel*, and the button that does it. A dialog whose verb is on its way waits.
pub fn buttons(
    app: &AppState,
    confirm: &str,
    off: Option<&str>,
    view: &Entity<AppState>,
) -> AnyElement {
    let busy = app.items.dialog_ask.is_some();
    let confirm = if busy { "Sending\u{2026}" } else { confirm };
    let off = if busy { Some("It is on its way") } else { off };
    div()
        .flex()
        .flex_1()
        .items_center()
        .justify_end()
        .gap_2()
        .child(ghost_button(
            "items-dialog-cancel",
            None,
            "Cancel",
            click(view, |this, _, cx| this.close_items_dialog(cx)),
        ))
        .child(primary_button_if(
            "items-dialog-confirm",
            None,
            confirm.to_string(),
            off.is_none(),
            off.unwrap_or_default().to_string(),
            click(view, |this, window, cx| {
                this.submit_items_dialog(window, cx)
            }),
        ))
        .into_any_element()
}

fn group(title: &str, rows: Vec<AnyElement>) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(section_label(title))
        .children(rows)
        .into_any_element()
}

const AT_PROVIDER: &str = "Written to the project provider \u{b7} ticked writes run together";
const HERE: &str = "In Kubiq, on this machine";

/// Whose item it is, for a write that needs a confirm.
fn asks(view: &ItemView, action: Action) -> Option<String> {
    right_note(view.rights.of(action))
}

/// One write with its tick.
fn tick(
    id: &'static str,
    label: String,
    on: bool,
    note: Option<String>,
    view: &Entity<AppState>,
    change: impl Fn(&mut ItemsDialog) + 'static,
) -> AnyElement {
    use gpui::InteractiveElement as _;
    framed()
        .child(check_label(
            id,
            label,
            on,
            true,
            click(view, move |this, _, cx| {
                this.change_items_dialog(|dialog| change(dialog), cx)
            }),
        ))
        .children(note.map(|note| faint(note).debug_selector(move || format!("whose-{id}"))))
        .into_any_element()
}

/// Something that Kubiq does on this machine. It has no tick, and a dashed frame.
fn local_line(icon: impl Into<Icon>, words: String) -> AnyElement {
    framed()
        .border_dashed()
        .bg(theme::transparent())
        .child(
            Icon::new(icon.into())
                .with_size(Size::Small)
                .text_color(theme::text_muted()),
        )
        .child(
            text(
                words,
                theme::text_muted(),
                theme::font(Family::Chrome, Role::Label),
            )
            .min_w(px(0.))
            .truncate(),
        )
        .into_any_element()
}

/// The state write: its tick, and the state it sets.
fn state_tick(
    app: &AppState,
    held: &StateTick,
    one: &ItemView,
    view: &Entity<AppState>,
) -> Option<AnyElement> {
    if held.options.is_empty() {
        return None;
    }
    let menu = WorkMenu::Dialog(0);
    let label = held
        .options
        .get(held.picked)
        .map(|one| one.name.clone())
        .unwrap_or_default();
    Some(
        framed()
            .child(check_label(
                "items-dialog-state",
                format!("Change the state from {} to", one.state.name),
                held.on,
                true,
                click(view, |this, _, cx| {
                    this.change_dialog_state(|state| state.on = !state.on, cx)
                }),
            ))
            .children(whose("items-dialog-state", one.rights.of(Action::State)))
            .child(div().flex_1())
            .child(
                Picker::new("items-dialog-state-pick", label)
                    .items(held.options.iter().map(|one| one.name.clone()))
                    .selected(held.picked)
                    .style(PickerStyle::Chip)
                    .above_modal()
                    .open(app.work_menu_open(menu))
                    .on_toggle(handler(view, move |this, _, cx| {
                        this.open_work_menu(menu, cx)
                    }))
                    .on_dismiss(handler(view, |this, _, cx| this.close_menu(cx)))
                    .on_pick(indexed(view, |this, at, _, cx| {
                        this.change_dialog_state(
                            |state| {
                                state.picked = at;
                                state.on = true;
                            },
                            cx,
                        )
                    })),
            )
            .into_any_element(),
    )
}

// ── a move ──────────────────────────────────────────────────────────

fn pick_state(
    app: &AppState,
    key: &str,
    category: Category,
    names: &[&str],
    picked: usize,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let view = cx.entity();
    let body = div()
        .flex()
        .flex_col()
        .gap_2()
        .child(modal_note(&format!(
            "{} has several states that {key} can reach.",
            category.label()
        )))
        .children(names.iter().enumerate().map(|(at, name)| {
            choice_pill(
                eid("items-pick-state", at),
                name.to_string(),
                at == picked,
                click(&view, move |this, _, cx| {
                    this.change_items_dialog(
                        |dialog| {
                            if let ItemsDialog::PickState { picked, .. } = dialog {
                                *picked = at;
                            }
                        },
                        cx,
                    )
                }),
            )
        }))
        .into_any_element();
    shell(
        app,
        &format!("Which {} state?", category.label().to_lowercase()),
        body,
        "Move",
        None,
        window,
        cx,
    )
}

// ── work on this ────────────────────────────────────────────────────

fn work(
    app: &AppState,
    held: &WorkDialog,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let view = cx.entity();
    let key = key_of(app, &held.item);
    let Some(one) = item(app, &held.item) else {
        return shell(
            app,
            &key,
            modal_note("The item is gone.").into_any_element(),
            "Start",
            Some("The item is gone"),
            window,
            cx,
        );
    };
    if held.way == Way::Copy {
        return shell(
            app,
            &format!("Copy {key} to Kubiq"),
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(modal_note(
                    "A task of your own goes to the backlog, with a link to the original.",
                ))
                .child(modal_note(
                    "Nothing changes at the project provider. You push and pull each field \
                     yourself.",
                ))
                .into_any_element(),
            "Copy",
            None,
            window,
            cx,
        );
    }
    let mut writes = Vec::new();
    if let Some(on) = held.assign {
        let from = one.item.facts.people.iter().find(|person| !person.me);
        let label = match from {
            Some(person) => format!("Assign to me \u{b7} takes it from {}", person.name),
            None => "Assign to me".to_string(),
        };
        writes.push(tick(
            "items-dialog-assign",
            label,
            on,
            asks(one, Action::Assign),
            &view,
            |dialog| {
                if let ItemsDialog::Work(held) = dialog {
                    held.assign = held.assign.map(|on| !on);
                }
            },
        ));
    }
    writes.extend(state_tick(app, &held.state, one, &view));
    if writes.is_empty() {
        writes.push(faint("Nothing changes there.").into_any_element());
    }
    let branch = match (&one.activity.branch, app.binding(held.item.provider)) {
        (Some(branch), _) => branch.clone(),
        (None, Some(binding)) => binding.setup.branch(
            one.item.key.as_deref().unwrap_or(one.item.id.as_str()),
            &one.item.title,
        ),
        _ => String::new(),
    };
    let mut local = vec![
        local_line(KubiqIcon::GitBranch, format!("Branch {branch}")),
        local_line(
            KubiqIcon::Workspace,
            "A workspace of its own (a worktree), bound to this item".into(),
        ),
    ];
    if held.way == Way::LocalSteps {
        let steps = one.item.facts.steps_total;
        local.push(local_line(
            KubiqIcon::ModeTasks,
            match steps {
                0 => format!("A mission for {key}"),
                1 => format!("A mission for {key}, with its step as the first draft of the plan"),
                n => format!(
                    "A mission for {key}, with its {n} steps as the first draft of the plan"
                ),
            },
        ));
        local.push(
            check_label(
                "items-dialog-skip",
                "Skip the plan: the agent works on the mission itself, with no steps",
                held.skip_plan,
                true,
                click(&view, |this, _, cx| {
                    this.change_items_dialog(
                        |dialog| {
                            if let ItemsDialog::Work(held) = dialog {
                                held.skip_plan = !held.skip_plan;
                            }
                        },
                        cx,
                    )
                }),
            )
            .into_any_element(),
        );
    } else {
        local.push(local_line(
            KubiqIcon::ModeTasks,
            "No mission: you, or one agent, work on the item itself".into(),
        ));
    }
    shell(
        app,
        &format!("Work on {key}"),
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(modal_note(&format!(
                "{}. Untick a write to skip it. The local part still happens.",
                if held.way == app.providers.work.way {
                    format!("{} \u{b7} the project default", held.way.label())
                } else {
                    held.way.label().to_string()
                }
            )))
            .child(group(AT_PROVIDER, writes))
            .child(group(HERE, local))
            .into_any_element(),
        "Start",
        None,
        window,
        cx,
    )
}

fn open_pull(
    app: &AppState,
    held: &PullDialog,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let view = cx.entity();
    let key = key_of(app, &held.item);
    let one = item(app, &held.item);
    let branch = one
        .and_then(|one| one.activity.branch.clone())
        .unwrap_or_default();
    let mut writes = vec![
        local_line(KubiqIcon::GitBranch, format!("Push {branch}")),
        tick(
            "items-dialog-draft",
            format!("Open it as a draft, linked to {key}"),
            held.draft,
            None,
            &view,
            |dialog| {
                if let ItemsDialog::OpenPull(held) = dialog {
                    held.draft = !held.draft;
                }
            },
        ),
    ];
    writes.extend(one.and_then(|one| state_tick(app, &held.state, one, &view)));
    let fields = app.items.inputs.as_ref().map(|inputs| {
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(strong("Title"))
            .child(
                text_field("items-dialog-title", &inputs.title, Width::Fill, window, cx)
                    .max_w_full(),
            )
            .child(strong("Text"))
            .child(text_area("items-dialog-text", &inputs.text, window, cx))
    });
    let empty = app
        .items
        .inputs
        .as_ref()
        .is_some_and(|inputs| inputs.title.read(cx).value().trim().is_empty());
    shell(
        app,
        &format!("Open a pull request for {key}"),
        div()
            .flex()
            .flex_col()
            .gap_4()
            .children(fields)
            .child(group(AT_PROVIDER, writes))
            .into_any_element(),
        "Open pull request",
        empty.then_some("A pull request needs a title"),
        window,
        cx,
    )
}

fn finish(
    app: &AppState,
    held: &FinishDialog,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let view = cx.entity();
    let key = key_of(app, &held.item);
    let one = item(app, &held.item);
    let mut writes: Vec<AnyElement> = one
        .and_then(|one| state_tick(app, &held.state, one, &view))
        .into_iter()
        .collect();
    if let Some(on) = held.comment {
        writes.push(tick(
            "items-dialog-comment",
            "Post a summary as a comment".into(),
            on,
            one.and_then(|one| asks(one, Action::Comment)),
            &view,
            |dialog| {
                if let ItemsDialog::Finish(held) = dialog {
                    held.comment = held.comment.map(|on| !on);
                }
            },
        ));
        if on && let Some(inputs) = &app.items.inputs {
            writes
                .push(text_area("items-dialog-text", &inputs.text, window, cx).into_any_element());
        }
    }
    if writes.is_empty() {
        writes.push(faint("Nothing changes there.").into_any_element());
    }
    let mut local = Vec::new();
    if let Some(on) = held.workspace {
        local.push(tick(
            "items-dialog-workspace",
            "Remove the workspace".into(),
            on,
            None,
            &view,
            |dialog| {
                if let ItemsDialog::Finish(held) = dialog {
                    held.workspace = held.workspace.map(|on| !on);
                }
            },
        ));
    }
    if let (Some(on), Some(true)) = (held.branch, held.workspace) {
        let branch = one
            .and_then(|one| one.activity.branch.clone())
            .unwrap_or_default();
        local.push(tick(
            "items-dialog-branch",
            format!("Delete the branch {branch} here"),
            on,
            None,
            &view,
            |dialog| {
                if let ItemsDialog::Finish(held) = dialog {
                    held.branch = held.branch.map(|on| !on);
                }
            },
        ));
    }
    if let Some(on) = held.archive {
        local.push(tick(
            "items-dialog-archive",
            "Archive the mission and discard its local steps".into(),
            on,
            None,
            &view,
            |dialog| {
                if let ItemsDialog::Finish(held) = dialog {
                    held.archive = held.archive.map(|on| !on);
                }
            },
        ));
    }
    if local.is_empty() {
        local.push(faint("Nothing to clean up here.").into_any_element());
    }
    shell(
        app,
        &format!("Finish {key}"),
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(modal_note(
                "After the merge. The provider may already have moved the item.",
            ))
            .child(group(AT_PROVIDER, writes))
            .child(group(HERE, local))
            .into_any_element(),
        "Finish",
        None,
        window,
        cx,
    )
}

fn merge(
    app: &AppState,
    pull: &PullRef,
    strategy: Strategy,
    who: Option<&str>,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let Some(row) = app.pulls.row(pull) else {
        return shell(
            app,
            "Merge",
            modal_note("The pull request is gone.").into_any_element(),
            "Merge",
            Some("The pull request is gone"),
            window,
            cx,
        );
    };
    shell(
        app,
        &format!("Merge {}", row.key),
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(modal_note(&row.title))
            .child(modal_note(&format!(
                "{} {} into {}",
                strategy.label(),
                row.source,
                row.target
            )))
            .children(who.map(|who| status_line(Tone::Warning, &format!("This is {who}."))))
            .into_any_element(),
        "Merge",
        None,
        window,
        cx,
    )
}

// ── a new item ──────────────────────────────────────────────────────

/// A picker of a dialog. `at` tells the pickers of one dialog apart.
fn pick(
    app: &AppState,
    at: usize,
    label: String,
    items: Vec<String>,
    selected: Option<usize>,
    view: &Entity<AppState>,
    on_pick: impl Fn(&mut AppState, usize, &mut Context<AppState>) + 'static,
) -> AnyElement {
    let menu = WorkMenu::Dialog(at);
    let mut picker = Picker::new(eid("items-dialog-pick", at), label)
        .items(items)
        .style(PickerStyle::Field)
        .above_modal()
        .open(app.dialog_menu_open(at))
        .on_toggle(handler(view, move |this, _, cx| {
            this.open_work_menu(menu, cx)
        }))
        .on_dismiss(handler(view, |this, _, cx| this.close_menu(cx)))
        .on_pick(indexed(view, move |this, picked, _, cx| {
            this.close_menu(cx);
            on_pick(this, picked, cx);
        }));
    if let Some(selected) = selected {
        picker = picker.selected(selected);
    }
    picker.into_any_element()
}

fn providers(
    app: &AppState,
    at: usize,
    picked: BindingId,
    view: &Entity<AppState>,
    on_pick: impl Fn(&mut ItemsDialog, BindingId) + 'static,
) -> AnyElement {
    let ids = app.trackers();
    let name = |id: &BindingId| {
        app.binding(*id)
            .map_or_else(String::new, |held| match app.providers.info(held) {
                Some(info) if info.label != held.title() => {
                    format!("{} \u{b7} {}", held.title(), info.label)
                }
                _ => held.title().to_string(),
            })
    };
    pick(
        app,
        at,
        name(&picked),
        ids.iter().map(name).collect(),
        ids.iter().position(|id| *id == picked),
        view,
        move |this, picked, cx| {
            if let Some(id) = ids.get(picked).copied() {
                this.change_items_dialog(|dialog| on_pick(dialog, id), cx);
            }
        },
    )
}

fn new_item(
    app: &AppState,
    held: &NewDialog,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let view = cx.entity();
    let types = app.new_item_types(held.provider);
    let usual = app
        .binding(held.provider)
        .and_then(|binding| binding.setup.new_type.clone());
    let kind = held.kind.clone().or(usual).or(types.first().cloned());
    let creating = app.providers.asking.values().any(
        |ask| matches!(ask, Ask::Items(crate::state::items::ItemsAsk::Create(at)) if *at == held.provider),
    );
    let row = |label: &'static str, control: AnyElement| {
        div()
            .flex()
            .items_center()
            .gap_3()
            .child(
                text(
                    label,
                    theme::text(),
                    theme::font(Family::Chrome, Role::Label),
                )
                .w(px(180.))
                .flex_none(),
            )
            .child(div().flex_1().min_w(px(0.)).child(control))
    };
    let mut body = div().flex().flex_col().gap_3().child(group(
        AT_PROVIDER,
        vec![tick(
            "items-dialog-mine",
            "Assign to me".into(),
            held.assign,
            None,
            &view,
            |dialog| {
                if let ItemsDialog::New(held) = dialog {
                    held.assign = !held.assign;
                }
            },
        )],
    ));
    body = body.child(row(
        "Project provider",
        providers(app, 1, held.provider, &view, |dialog, id| {
            if let ItemsDialog::New(held) = dialog {
                held.provider = id;
                held.kind = None;
            }
        }),
    ));
    if types.len() > 1 {
        let offered = types.clone();
        body = body.child(row(
            "Type",
            pick(
                app,
                2,
                kind.clone().unwrap_or_default(),
                types.clone(),
                types.iter().position(|one| Some(one) == kind.as_ref()),
                &view,
                move |this, picked, cx| {
                    let kind = offered.get(picked).cloned();
                    this.change_items_dialog(
                        |dialog| {
                            if let ItemsDialog::New(held) = dialog {
                                held.kind = kind;
                            }
                        },
                        cx,
                    );
                },
            ),
        ));
    }
    if let Some(inputs) = &app.items.inputs {
        let missing = held.untitled && inputs.title.read(cx).value().trim().is_empty();
        body = body
            .child(strong("Title"))
            .child(
                text_field("items-dialog-title", &inputs.title, Width::Fill, window, cx)
                    .max_w_full(),
            )
            .children(missing.then(|| status_line(Tone::Error, "A new item needs a title")))
            .child(strong("Text"))
            .child(text_area("items-dialog-text", &inputs.text, window, cx));
    }
    body = body.child(faint(
        "The other values come from the New item settings of the project provider and from the \
         current filters.",
    ));
    shell(
        app,
        "New item",
        body.into_any_element(),
        if creating {
            "Creating\u{2026}"
        } else {
            "Create"
        },
        creating.then_some("The item is on its way"),
        window,
        cx,
    )
}

// ── copies ──────────────────────────────────────────────────────────

pub fn task_title(app: &AppState, task: TaskId, cx: &gpui::App) -> String {
    match app
        .item_of_task(task)
        .and_then(|at| app.items.known.get(&at))
    {
        Some(view) => app.item_key(view),
        None => app
            .board_work(cx)
            .and_then(|work| work.task(task))
            .map(|task| task.title.clone())
            .unwrap_or_default(),
    }
}

fn publish(
    app: &AppState,
    task: TaskId,
    provider: BindingId,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let view = cx.entity();
    let title = app
        .board_work(cx)
        .and_then(|work| work.task(task))
        .map(|task| task.title.clone())
        .unwrap_or_default();
    shell(
        app,
        &title,
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(modal_note(
                "A local task. Publish makes an item of it at a project provider, and the task \
                 stays here as a copy of that item.",
            ))
            .child(strong("Publish to"))
            .child(providers(app, 1, provider, &view, |dialog, id| {
                if let ItemsDialog::Publish { provider, .. } = dialog {
                    *provider = id;
                }
            }))
            .into_any_element(),
        "Publish",
        None,
        window,
        cx,
    )
}

/// *Open* or *Any*, for the browser.
pub fn open_or_any(app: &AppState, closed: bool, view: &Entity<AppState>) -> gpui::Div {
    let menu = WorkMenu::BrowseState;
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap_1()
        .child(muted("State:"))
        .child(
            Picker::new("browse-state", if closed { "Any" } else { "Open" })
                .items(["Open", "Any"])
                .selected(usize::from(closed))
                .style(PickerStyle::Chip)
                .above_modal()
                .open(app.work_menu_open(menu))
                .on_toggle(handler(view, move |this, _, cx| {
                    this.open_work_menu(menu, cx)
                }))
                .on_dismiss(handler(view, |this, _, cx| this.close_menu(cx)))
                .on_pick(indexed(view, |this, at, _, cx| {
                    this.close_menu(cx);
                    this.set_browse_closed(at == 1, cx)
                })),
        )
}
