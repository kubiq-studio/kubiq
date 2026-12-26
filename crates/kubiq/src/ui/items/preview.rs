//! The item on the right: its properties, its text, its steps, its activity and its comments.
//!
//! Each control is drawn from a right. An absent one is not there, a denied one is off with its
//! reason under it, and one that asks says whom it is about. The browser draws the same page with
//! no control at all.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Context, Entity, InteractiveElement as _, IntoElement, ParentElement,
    StatefulInteractiveElement as _, Styled, Window, div, px,
};
use gpui_component::{Icon, IconName, Sizable as _, Size};
use kubiq_proto::providers::{
    Action, Depth, Evidence, ItemRef, ItemView, ItemWrite, Person, Steps, Way,
};

use super::body::body;
use super::parts::{self, click, faint, item_id, may, muted, tipped};
use super::properties::{properties, right_note, whose};
use super::scroll;
use crate::app::AppState;
use crate::state::items::WorkMenu;
use crate::state::items_dialogs::{Verb, verbs};
use crate::state::items_edit::{EditPart, editable};
use crate::state::settings::Status as Tone;
use crate::theme::{self, Family, Role};
use crate::ui::empty::empty_page;
use crate::ui::kit::{
    KubiqIcon, Width, check_box_if, ghost_button, ghost_button_if, icon_button_if, loading,
    popover, primary_button, primary_button_if, section_label, split_chevron, split_pair,
    status_line, text_area, text_field,
};
use crate::ui::providers::category_cue;
use crate::ui::{eid, eid2};

pub fn render(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    let Some(at) = app.items.picked.clone() else {
        return empty_page(
            "Pick an item",
            "Its detail, steps, activity and comments show here.",
            KubiqIcon::ModeTasks,
            None,
        )
        .into_any_element();
    };
    let Some(view) = app.items.known.get(&at) else {
        return match &app.items.trouble {
            Some(why) => empty_page(
                "The item was not read",
                &why.to_string(),
                IconName::TriangleAlert,
                None,
            )
            .into_any_element(),
            None => reading(),
        };
    };
    div()
        .size_full()
        .flex()
        .flex_col()
        .min_h(px(0.))
        .bg(theme::pane_bg())
        .child(page(app, view, false, window, cx))
        .child(footer(app, view, cx))
        .into_any_element()
}

fn reading() -> AnyElement {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .child(loading("item-loading", Some("Reading the item\u{2026}")))
        .into_any_element()
}

/// The page of an item. `still` draws it with no control, for the browser.
pub fn page(
    app: &AppState,
    view: &ItemView,
    still: bool,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let entity = cx.entity();
    let at = view.re();
    let facts = &view.item.facts;
    let full = facts.depth == Depth::Full;
    let refused = app.items.refused.get(&at).filter(|_| !still);
    let mut root = scroll(if still {
        "browse-preview"
    } else {
        "item-preview"
    })
    .gap_4()
    .p_3()
    .child(header(app, view, &entity))
    .child(title(app, view, still, window, cx))
    .children(refused.map(|one| {
        status_line(
            Tone::Error,
            &format!("The last change was refused: {}", one.why),
        )
    }))
    .children(
        app.items
            .trouble
            .as_ref()
            .filter(|_| !still)
            .map(|why| status_line(Tone::Warning, &format!("This can be old: {why}"))),
    )
    .child(properties(app, view, still, window, cx));

    root = root
        .children(description(app, view, still, window, cx))
        .children(steps(app, view, still, window, cx));
    if !still {
        root = root.child(activity(app, view, &entity, cx));
    }
    if !full && app.items.trouble.is_none() {
        return root
            .child(loading("item-more", Some("Reading the rest\u{2026}")))
            .into_any_element();
    }
    let comments = comments(app, view, still, &entity, window, cx);
    root.children(comments).into_any_element()
}

fn section(title: &str) -> gpui::Div {
    div().flex_none().pt_1().child(section_label(title))
}

/// The key, the type, the marks and the globe, under the group that the item belongs to.
fn header(app: &AppState, view: &ItemView, entity: &Entity<AppState>) -> AnyElement {
    let at = view.re();
    let parent = view.item.facts.parent.as_ref().map(|parent| {
        let up = ItemRef {
            provider: at.provider,
            item: parent.id.clone(),
        };
        let label = [
            parent.kind.as_str(),
            parent.key.as_deref().unwrap_or_default(),
            parent.title.as_str(),
        ]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
        ghost_button(
            item_id("item-parent", &at),
            None,
            format!("{label}  \u{203a}  {}", app.item_key(view)),
            click(entity, move |this, _, cx| this.pick_item(up.clone(), cx)),
        )
        .min_w(px(0.))
        .overflow_hidden()
        .ml(px(-8.))
    });
    div()
        .flex()
        .flex_col()
        .flex_none()
        .min_w(px(0.))
        .gap_1()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(parts::key(app, view))
                .children(parts::kind(view))
                .children(parts::marks(app, view))
                .child(div().flex_1())
                .children(parts::provider_link(
                    app,
                    "item",
                    &view.item.url,
                    at.provider,
                )),
        )
        .children(parent)
        .into_any_element()
}

// ── the title and the text ──────────────────────────────────────────

/// *Save* and *Cancel* under the field of an edit. When the item changed under it, its new value is
/// there first, because *Save* replaces that one.
fn edit_end(
    app: &AppState,
    view: &ItemView,
    part: EditPart,
    empty: bool,
    entity: &Entity<AppState>,
) -> AnyElement {
    let saving = app.item_saving(&view.re());
    let base = app.items.edit_base();
    let changed = base.as_ref().filter(|base| base.changed).map(|base| {
        let value = if base.value.trim().is_empty() {
            faint("Nothing").into_any_element()
        } else if part == EditPart::Title {
            muted(base.value.clone()).into_any_element()
        } else {
            let id = item_id("item-body-now", &view.re());
            body(id, &base.value, view.item.facts.format, entity)
        };
        div()
            .debug_selector(|| "item-edit-changed".into())
            .flex()
            .flex_col()
            .gap_1()
            .child(status_line(
                Tone::Warning,
                "The item changed since you started. Save replaces this new value:",
            ))
            .child(crate::ui::kit::scroll_area(
                div()
                    .id("item-edit-now")
                    .max_h(px(200.))
                    .overflow_y_scroll()
                    .px_2()
                    .py_1()
                    .border_l_2()
                    .border_color(theme::warning())
                    .child(value),
            ))
    });
    div()
        .flex()
        .flex_col()
        .gap_1()
        .children(changed)
        .child(
            div()
                .flex()
                .justify_end()
                .gap_1()
                .child(ghost_button(
                    "item-edit-cancel",
                    None,
                    "Cancel",
                    click(entity, |this, _, cx| this.stop_item_edit(cx)),
                ))
                .child(primary_button_if(
                    "item-edit-save",
                    None,
                    if saving { "Saving\u{2026}" } else { "Save" },
                    !saving && !empty,
                    if saving {
                        "The last change is on its way"
                    } else {
                        "The title is empty"
                    },
                    click(entity, move |this, _, cx| {
                        if let Some(base) = base.clone() {
                            this.save_item_edit(base, cx)
                        }
                    }),
                )),
        )
        .into_any_element()
}

fn editing(app: &AppState, view: &ItemView, part: EditPart, still: bool) -> bool {
    !still
        && app
            .items
            .editing
            .as_ref()
            .is_some_and(|held| held.part == part && held.item == view.re())
}

/// The pencil of the title or of the text. `why` is the reason when it is off.
fn pencil(
    app: &AppState,
    view: &ItemView,
    part: EditPart,
    why: Option<String>,
    entity: &Entity<AppState>,
) -> AnyElement {
    let (id, tip) = match part {
        EditPart::Title => ("item-edit-title", "Edit the title"),
        EditPart::Body => ("item-edit-body", "Edit the description"),
    };
    let at = view.re();
    // One edit at a time, so the pencil of the title does not drop a typed text.
    let other = app
        .items
        .editing
        .as_ref()
        .is_some_and(|held| held.item == at);
    let why = why.or(other.then(|| "Save or cancel the other edit first".to_string()));
    icon_button_if(
        id,
        KubiqIcon::ActionEdit,
        why.clone().unwrap_or_else(|| tip.into()),
        why.is_none(),
        click(entity, move |this, window, cx| {
            this.edit_item(at.clone(), part, window, cx)
        }),
    )
    .into_any_element()
}

fn title(
    app: &AppState,
    view: &ItemView,
    still: bool,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let entity = cx.entity();
    if let Some(inputs) = &app.items.inputs
        && editing(app, view, EditPart::Title, still)
    {
        let empty = inputs.edit_title.read(cx).value().trim().is_empty();
        return div()
            .flex()
            .flex_col()
            .flex_none()
            .gap_1p5()
            .child(text_field(
                "item-title-field",
                &inputs.edit_title,
                Width::Fill,
                window,
                cx,
            ))
            .child(edit_end(app, view, EditPart::Title, empty, &entity))
            .into_any_element();
    }
    let (drawn, on, why) = may(view, Action::Title);
    div()
        .flex()
        .flex_none()
        .items_start()
        .gap_2()
        .child(
            parts::text(
                view.item.title.clone(),
                theme::text(),
                theme::font(Family::Chrome, Role::Title),
            )
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .flex_1()
            .min_w(px(0.))
            .pt(px(4.)),
        )
        .children(
            (drawn && !still)
                .then(|| pencil(app, view, EditPart::Title, (!on).then_some(why), &entity)),
        )
        .into_any_element()
}

/// The text of the item. An HTML text that the field cannot keep says so, and has no pencil that
/// works.
fn description(
    app: &AppState,
    view: &ItemView,
    still: bool,
    window: &Window,
    cx: &mut Context<AppState>,
) -> Option<AnyElement> {
    let entity = cx.entity();
    let (source, format) = (&view.item.body, view.item.facts.format);
    if let Some(inputs) = &app.items.inputs
        && editing(app, view, EditPart::Body, still)
    {
        return Some(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .gap_1p5()
                .child(section("Description"))
                .child(text_area("item-body-field", &inputs.edit_body, window, cx))
                .child(edit_end(app, view, EditPart::Body, false, &entity))
                .into_any_element(),
        );
    }
    let text = (!source.trim().is_empty())
        .then(|| body(item_id("item-body", &view.re()), source, format, &entity));
    let (drawn, on, why) = may(view, Action::Body);
    // A list can have a part of the text, so only the whole item is edited.
    if still || !drawn || view.item.facts.depth != Depth::Full {
        return text;
    }
    let kept = editable(source, format).is_some();
    let off = if !on {
        Some(why)
    } else {
        (!kept).then(|| "This text has formatting that the editor cannot keep".to_string())
    };
    Some(
        div()
            .flex()
            .flex_col()
            .flex_none()
            .min_w(px(0.))
            .gap_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(section_label("Description"))
                    .child(div().flex_1())
                    .child(pencil(app, view, EditPart::Body, off, &entity)),
            )
            .children(text.is_none().then(|| faint("No description yet.")))
            .children(text)
            .children((on && !kept).then(|| {
                faint(format!(
                    "This text has formatting that Kubiq cannot keep. Edit it in {}.",
                    app.provider_label(view.provider)
                ))
            }))
            .into_any_element(),
    )
}

// ── steps ───────────────────────────────────────────────────────────

/// Said at a text that was on its way when its project left the screen.
fn sent_before() -> AnyElement {
    status_line(
        Tone::Warning,
        "This was sent before. Check first if it arrived.",
    )
}

/// The field for one more step, by its right.
fn new_step(
    app: &AppState,
    view: &ItemView,
    window: &Window,
    cx: &mut Context<AppState>,
) -> Option<AnyElement> {
    let (drawn, on, why) = may(view, Action::CreateStep);
    let inputs = app.items.inputs.as_ref().filter(|_| drawn)?;
    let at = view.re();
    if !on {
        return Some(faint(format!("No new step: {why}")).into_any_element());
    }
    let sending = app.item_saving(&at);
    let text = inputs.step.read(cx).value();
    let empty = text.trim().is_empty();
    let again = !sending && app.items.was_sent(&at, Action::CreateStep, &text);
    let entity = cx.entity();
    Some(
        div()
            .flex()
            .flex_col()
            .gap_0p5()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(div().flex_1().min_w(px(0.)).child(text_field(
                        "item-step-field",
                        &inputs.step,
                        Width::Fill,
                        window,
                        cx,
                    )))
                    .child(ghost_button_if(
                        "item-step-add",
                        None,
                        if again { "Add again" } else { "Add step" },
                        !sending && !empty,
                        if sending {
                            "The last change is on its way"
                        } else {
                            "Write what the step is"
                        },
                        click(&entity, move |this, _, cx| this.add_step(at.clone(), cx)),
                    )),
            )
            .children(whose("step", view.rights.of(Action::CreateStep)))
            .children(again.then(sent_before))
            .into_any_element(),
    )
}

fn steps(
    app: &AppState,
    view: &ItemView,
    still: bool,
    window: &Window,
    cx: &mut Context<AppState>,
) -> Option<AnyElement> {
    let entity = &cx.entity();
    let facts = &view.item.facts;
    let has = app
        .binding(view.provider)
        .and_then(|held| app.providers.info(held))
        .is_some_and(|info| info.traits.steps != Steps::None);
    if !has && facts.steps_total == 0 {
        return None;
    }
    let title = if facts.steps_total == 0 {
        "Steps".to_string()
    } else {
        format!(
            "Steps \u{b7} {} of {} done",
            facts.steps_done, facts.steps_total
        )
    };
    let (_, may_tick, why) = may(view, Action::Step);
    let at = view.re();
    let busy = app.item_saving(&at);
    let rows = facts.steps.iter().enumerate().map(|(ix, step)| {
        let done = step.category.closed();
        let mut row = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .min_w(px(0.));
        if step.check.is_some() {
            let (at, step) = (at.clone(), step.clone());
            let reason = if still {
                "Open the item to tick it".into()
            } else if busy {
                "The last change is on its way".into()
            } else {
                why.clone()
            };
            row = row.child(check_box_if(
                eid2("item-step", &at.item, ix),
                done,
                may_tick && !still && !busy,
                reason,
                click(entity, move |this, _, cx| {
                    let write = ItemWrite::Step {
                        step: step.clone(),
                        done: !done,
                    };
                    this.write_item(at.clone(), write, cx)
                }),
            ));
        } else {
            row = row.child(parts::named_key(
                app.binding(at.provider),
                None,
                step.key.clone().unwrap_or_default(),
            ));
        }
        row = row.child(
            parts::text(
                step.title.clone(),
                if done {
                    theme::text_muted()
                } else {
                    theme::text()
                },
                theme::font(Family::Chrome, Role::Label),
            )
            .flex_1()
            .min_w(px(0.))
            .truncate()
            .when(done, |this| this.line_through()),
        );
        if step.check.is_none() {
            row = row
                .child(category_cue(step.category, &step.state).flex_none())
                .children(parts::globe(
                    app,
                    "step",
                    step.key.as_deref().unwrap_or("the step"),
                    &step.url,
                    at.provider,
                ));
        }
        row.into_any_element()
    });
    Some(
        div()
            .flex()
            .flex_col()
            .flex_none()
            .gap_1p5()
            .child(section(&title))
            .children((facts.steps_total == 0).then(|| faint("No steps in the project provider.")))
            .children(rows)
            .children(
                right_note(view.rights.of(Action::Step))
                    .filter(|_| {
                        !still && may_tick && facts.steps.iter().any(|one| one.check.is_some())
                    })
                    .map(faint),
            )
            .children((!still).then(|| new_step(app, view, window, cx)).flatten())
            .into_any_element(),
    )
}

// ── activity ────────────────────────────────────────────────────────

fn activity(app: &AppState, view: &ItemView, entity: &Entity<AppState>, cx: &App) -> AnyElement {
    let held = &view.activity;
    let at = view.re();
    let line = |icon: KubiqIcon, words: gpui::Div, action: Option<AnyElement>| {
        parts::framed()
            .child(
                Icon::new(icon)
                    .with_size(Size::Small)
                    .text_color(theme::text_muted()),
            )
            .child(words.flex_1().min_w(px(0.)).truncate())
            .children(action)
    };
    let words = |value: String| {
        parts::text(
            value,
            theme::text(),
            theme::font(Family::Chrome, Role::Label),
        )
    };
    let mut root = div()
        .flex()
        .flex_col()
        .flex_none()
        .gap_1()
        .child(section("Activity"));
    if held.is_empty() {
        return root
            .child(faint(
                "No branch, workspace or pull request yet. Work on this creates them and binds \
                 them to this item.",
            ))
            .into_any_element();
    }
    if held.workspace.is_some() {
        let up = at.clone();
        root = root.child(line(
            KubiqIcon::Workspace,
            words(match &held.branch {
                Some(branch) => format!("Workspace {branch} on this machine"),
                None => "Workspace on this machine".into(),
            }),
            Some(tipped(
                eid("item-update-tip", "x"),
                ghost_button(
                    "item-update",
                    None,
                    "Update",
                    click(entity, move |this, _, cx| {
                        this.update_item_workspace(up.clone(), cx)
                    }),
                ),
                "Merge the base branch into this workspace".into(),
            )),
        ));
    }
    let guess = held.evidence == Some(Evidence::Guess);
    // A workspace has said its branch already, unless the user has to confirm it.
    if let Some(branch) = held
        .branch
        .as_ref()
        .filter(|_| guess || held.workspace.is_none())
    {
        let (link, name) = (at.clone(), branch.clone());
        root = root
            .child(line(
                KubiqIcon::GitBranch,
                words(branch.clone()),
                guess.then(|| {
                    ghost_button(
                        "item-link",
                        None,
                        "Confirm link",
                        click(entity, move |this, _, cx| {
                            this.open_link_branch(link.clone(), name.clone(), cx)
                        }),
                    )
                    .into_any_element()
                }),
            ))
            .children(guess.then(|| faint("Matched by the branch pattern, a guess").italic()));
    }
    let forges = app.binding(at.provider).is_some_and(|held| held.forges());
    match &held.pull {
        Some(pull) => {
            let to = kubiq_proto::providers::PullRef {
                provider: at.provider,
                repo: pull.repo.clone(),
                number: pull.number,
            };
            root = root.child(line(
                KubiqIcon::GitBranch,
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(words(format!("{} {}", pull.key, pull.title)).truncate())
                    .children(pull.checks.map(parts::checks)),
                Some(
                    ghost_button(
                        "item-pull",
                        None,
                        "Open",
                        click(entity, move |this, _, cx| {
                            this.open_pull_tab(to.clone(), cx)
                        }),
                    )
                    .into_any_element(),
                ),
            ));
        }
        None => {
            let verb = verbs(view, forges)
                .into_iter()
                .find(|(verb, _)| *verb == Verb::OpenPull);
            if let Some((verb, off)) = verb {
                let new = at.clone();
                root = root.child(line(
                    KubiqIcon::GitBranch,
                    muted("No pull request yet"),
                    Some(
                        ghost_button_if(
                            "item-open-pull",
                            None,
                            "Open pull request",
                            off.is_none(),
                            off.unwrap_or_default(),
                            click(entity, move |this, window, cx| {
                                this.run_item_verb(new.clone(), verb, window, cx)
                            }),
                        )
                        .into_any_element(),
                    ),
                ));
            }
        }
    }
    if let Some((agent, drawn)) = parts::agent_state(app, view, cx) {
        root = root.child(line(
            KubiqIcon::ModeAgents,
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(words("Agent".into()))
                .child(drawn),
            Some(
                ghost_button(
                    "item-agent",
                    None,
                    "Show",
                    click(entity, move |this, _, cx| this.open_task_chat(agent, cx)),
                )
                .into_any_element(),
            ),
        ));
    }
    root.into_any_element()
}

// ── comments ────────────────────────────────────────────────────────

fn comments(
    app: &AppState,
    view: &ItemView,
    still: bool,
    entity: &Entity<AppState>,
    window: &Window,
    cx: &App,
) -> Vec<AnyElement> {
    let at = view.re();
    let item = &view.item;
    let (drawn, on, why) = may(view, Action::Comment);
    let mut out = Vec::new();
    if item.comments.is_empty() && (still || !drawn) {
        return out;
    }
    out.push(section(&format!("Comments \u{b7} {}", item.comments.len())).into_any_element());
    let now = chrono::Utc::now();
    out.extend(item.comments.iter().map(|one| {
        div()
            .flex()
            .flex_col()
            .flex_none()
            .gap_1()
            .pb_2()
            .border_b_1()
            .border_color(theme::fade(theme::border(), 0.6))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(parts::avatar(&Person {
                        name: one.author.clone(),
                        ..Person::default()
                    }))
                    .child(parts::strong(one.author.clone()))
                    .child(faint(crate::state::items::age(one.created_at, now))),
            )
            .child(body(
                eid2("item-comment", &at.item, &one.id),
                &one.text,
                item.facts.format,
                entity,
            ))
            .into_any_element()
    }));
    if still || !drawn {
        return out;
    }
    let sending = app.item_saving(&at);
    if on && let Some(inputs) = &app.items.inputs {
        let text = inputs.comment.read(cx).value();
        let again = !sending && app.items.was_sent(&at, Action::Comment, &text);
        out.push(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .gap_1p5()
                .child(text_area("item-comment-text", &inputs.comment, window, cx))
                .children(whose("comment", view.rights.of(Action::Comment)))
                .children(again.then(sent_before))
                .child(div().flex().justify_end().child(primary_button_if(
                    "item-comment-send",
                    None,
                    if sending {
                        "Sending\u{2026}"
                    } else if again {
                        "Send again"
                    } else {
                        "Comment"
                    },
                    !sending,
                    "The last change is on its way",
                    click(entity, move |this, _, cx| this.comment_item(at.clone(), cx)),
                )))
                .into_any_element(),
        );
    } else {
        out.push(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .gap_1()
                .child(ghost_button_if(
                    "item-comment-send",
                    None,
                    "Comment",
                    false,
                    why.clone(),
                    |_, _, _| {},
                ))
                .child(faint(why))
                .into_any_element(),
        );
    }
    out
}

// ── the footer ──────────────────────────────────────────────────────

fn footer(app: &AppState, view: &ItemView, cx: &mut Context<AppState>) -> AnyElement {
    let entity = cx.entity();
    let at = view.re();
    let held = &view.activity;
    let started = held.workspace.is_some() || held.task.is_some();
    let status = match (held.way, held.workspace, held.task) {
        (Some(Way::LocalSteps), _, Some(task)) => {
            app.mission(task, cx).map_or("Mission".to_string(), |one| {
                format!("Mission {}", one.phase.label().to_lowercase())
            })
        }
        (Some(Way::Copy), None, _) => "A copy is on the board".into(),
        (_, Some(_), _) => "Workspace on this machine".into(),
        _ => format!("{} \u{b7} project default", app.providers.work.way.label()),
    };
    let open = app.work_menu_open(WorkMenu::Verbs);
    let main = at.clone();
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap_3()
        .px_3()
        .py_2()
        .bg(theme::pane_bg())
        .border_t_1()
        .border_color(theme::border())
        .child(
            split_pair()
                .h(px(26.))
                .child(primary_button(
                    "item-work",
                    Some(IconName::Bot),
                    if started { "Resume" } else { "Work on this" },
                    click(&entity, move |this, _, cx| {
                        this.work_or_resume(main.clone(), cx)
                    }),
                ))
                .child(
                    div()
                        .h_full()
                        .relative()
                        .bg(theme::accent_soft())
                        .child(split_chevron(
                            "item-work-more",
                            open,
                            "Other ways to work on this",
                            click(&entity, |this, _, cx| {
                                this.open_work_menu(WorkMenu::Verbs, cx)
                            }),
                        ))
                        .children(open.then(|| menu(app, view, &entity))),
                ),
        )
        .child(faint(status).truncate())
        .into_any_element()
}

fn menu(app: &AppState, view: &ItemView, entity: &Entity<AppState>) -> AnyElement {
    let at = view.re();
    let forges = app.binding(at.provider).is_some_and(|held| held.forges());
    let default = app.providers.work.way;
    let rows = verbs(view, forges)
        .into_iter()
        .enumerate()
        .map(|(ix, (verb, off))| {
            let label = match verb {
                Verb::Work(Way::LocalSteps) => "Work with local steps",
                Verb::Work(Way::Live) => "Work live, no mission",
                Verb::Work(Way::Copy) => "Copy to Kubiq\u{2026}",
                Verb::BreakDown => "Break down",
                Verb::OpenPull => "Open pull request\u{2026}",
                Verb::Finish => "Finish\u{2026}",
            };
            let at = at.clone();
            let first = verb == Verb::BreakDown;
            div()
                .when(first, |this| {
                    this.border_t_1().border_color(theme::border()).pt_1()
                })
                .child(
                    ghost_button_if(
                        eid("item-verb", ix),
                        None,
                        label,
                        off.is_none(),
                        off.unwrap_or_default(),
                        click(entity, move |this, window, cx| {
                            this.run_item_verb(at.clone(), verb, window, cx)
                        }),
                    )
                    .w_full()
                    .children((verb == Verb::Work(default)).then(|| {
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                Icon::new(IconName::Check)
                                    .with_size(Size::XSmall)
                                    .text_color(theme::accent()),
                            )
                            .child(faint("Default"))
                    })),
                )
                .into_any_element()
        });
    popover(
        "item-verbs".into(),
        px(220.),
        Some("item-verbs"),
        Some(parts::boxed(entity, |this, _, cx| this.close_menu(cx))),
        rows,
    )
}
