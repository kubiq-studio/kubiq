//! The two dialogs that put two texts beside each other: an item that changed under its mission, and
//! a copy whose fields the user pushes and pulls.

use gpui::{
    AnyElement, Context, Entity, IntoElement, ParentElement, SharedString, Styled, Window, div, px,
};
use kubiq_proto::ids::TaskId;
use kubiq_proto::providers::CopyField;

use super::dialogs::{buttons, task_title};
use super::parts::{click, faint, muted, strong, text};
use super::properties::whose;
use crate::app::AppState;
use crate::state::Layer;
use crate::state::items_dialogs::{CopyDialog, ItemsDialog, Pick, side_of};
use crate::theme::{self, Family, Role};
use crate::ui::kit::{check_box_if, loading, modal_note, modal_sized, section_label};
use crate::ui::{dismiss, eid, eid2};

/// One value of a field, cut when it is long.
fn value(text_of: &str) -> gpui::Div {
    let shown: String = if text_of.trim().is_empty() {
        "\u{2014}".into()
    } else if text_of.chars().count() > 400 {
        text_of.chars().take(400).chain(['\u{2026}']).collect()
    } else {
        text_of.into()
    };
    text(
        SharedString::from(shown),
        theme::text(),
        theme::font(Family::Chrome, Role::Body),
    )
}

fn field_name(field: &str) -> String {
    if field == "body" {
        return "Description".into();
    }
    let mut letters = field.chars();
    letters
        .next()
        .map(|first| first.to_uppercase().chain(letters).collect())
        .unwrap_or_default()
}

/// A cell of the comparison. A value that is new has the colour of an edited row.
fn cell(content: AnyElement, new: bool) -> gpui::Div {
    div()
        .flex_1()
        .min_w(px(0.))
        .p_2()
        .bg(if new {
            theme::db_row_edited()
        } else {
            theme::transparent()
        })
        .child(content)
}

fn compared() -> gpui::Div {
    div()
        .flex()
        .flex_none()
        .w_full()
        .border_b_1()
        .border_color(theme::border())
}

fn caption(word: &str) -> AnyElement {
    section_label(word).into_any_element()
}

fn wide(
    app: &AppState,
    title: &str,
    body: AnyElement,
    confirm: &str,
    off: Option<&str>,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let view = cx.entity();
    modal_sized(
        "items-dialog",
        theme::accent(),
        720.,
        None,
        title,
        None,
        body,
        buttons(app, confirm, off, &view),
        dismiss(&view, Layer::Items, |this, _, cx| {
            this.close_items_dialog(cx)
        }),
        window,
    )
}

pub fn changed(
    app: &AppState,
    task: TaskId,
    fields: Option<&[CopyField]>,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let title = format!("The item changed \u{b7} {}", task_title(app, task, cx));
    let mut body = div().flex().flex_col().gap_3().child(modal_note(
        "The mission was planned from an older text. Keep the plan, or change the mission first.",
    ));
    body = match fields {
        None => body.child(loading(
            "items-dialog-loading",
            Some("Reading both sides\u{2026}"),
        )),
        Some([]) => body.child(faint(
            "The title and the text are the same on both sides now.",
        )),
        Some(fields) => body.children(fields.iter().map(|field| {
            div()
                .flex()
                .flex_col()
                .child(strong(field_name(&field.field)).pb_1())
                .child(
                    compared()
                        .child(cell(caption("When the mission started"), false))
                        .child(cell(caption("Now, in the project provider"), false)),
                )
                .child(
                    compared()
                        .child(cell(value(&field.local).into_any_element(), false))
                        .child(cell(value(&field.remote).into_any_element(), true)),
                )
        })),
    };
    wide(
        app,
        &title,
        body.into_any_element(),
        "Keep the plan",
        None,
        window,
        cx,
    )
}

pub fn copy(
    app: &AppState,
    held: &CopyDialog,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let view = cx.entity();
    let title = format!(
        "Copy of {} \u{b7} Pull or push",
        task_title(app, held.task, cx)
    );
    let mut body = div().flex().flex_col().gap_3().child(modal_note(
        "Tick the fields to move. A field changed on both sides shows both values: pick the one \
         to keep.",
    ));
    if let Some(whose) = &held.whose {
        body = body.child(modal_note(&format!(
            "{whose}. Push a field only when you want to change it there."
        )));
    }
    body = match &held.fields {
        None => body.child(loading(
            "items-dialog-loading",
            Some("Reading both sides\u{2026}"),
        )),
        Some(fields) if fields.is_empty() => {
            body.child(faint("Both sides are the same. There is nothing to move."))
        }
        Some(fields) => body.child(
            div()
                .flex()
                .flex_col()
                .child(
                    compared()
                        .child(div().w(px(32.)).flex_none())
                        .child(cell(caption("Field"), false).flex_none().w(px(150.)))
                        .child(cell(caption("Kubiq"), false))
                        .child(cell(caption("Project provider"), false)),
                )
                .children(fields.iter().map(|field| copy_field(held, field, &view))),
        ),
    };
    let on = app.providers.keeps_in_step();
    body = body.child(faint(format!(
        "Keep in step automatically: {}. The project settings change it.",
        if on { "on" } else { "off" }
    )));
    wide(
        app,
        &title,
        body.into_any_element(),
        "Move the ticked fields",
        held.picks.is_empty().then_some("No field is ticked"),
        window,
        cx,
    )
}

/// One field of a copy: its tick, what changed, and the two values. A field that changed on both
/// sides is a choice between them.
fn copy_field(held: &CopyDialog, field: &CopyField, view: &Entity<AppState>) -> AnyElement {
    let name = field.field.clone();
    let picked = held.picks.get(&name).copied();
    let side = side_of(field);
    let word = match side {
        None => "Changed on both sides",
        Some(Pick::Pull) => "Changed in the project provider",
        Some(Pick::Push) => "Changed in Kubiq \u{b7} Push only",
    };
    let toggle = |pick: Pick| {
        let name = name.clone();
        click(view, move |this, _, cx| {
            let name = name.clone();
            this.change_items_dialog(
                |dialog| {
                    if let ItemsDialog::Copy(held) = dialog {
                        held.toggle(&name, pick);
                    }
                },
                cx,
            )
        })
    };
    let why = match &field.push {
        kubiq_proto::providers::Right::Denied(why) => Some(why.clone()),
        _ => None,
    };
    let pushes = field.push.usable();
    let either = picked.or(side).unwrap_or(Pick::Pull);
    let shown = |pick: Pick, of: &str| {
        let drawn = value(of).min_w(px(0.)).flex_1();
        if side.is_some() {
            return drawn.into_any_element();
        }
        let open = pick == Pick::Pull || pushes;
        div()
            .flex()
            .flex_1()
            .min_w(px(0.))
            .gap_2()
            .child(check_box_if(
                eid2("items-copy-keep", &field.field, pick == Pick::Pull),
                picked == Some(pick),
                open,
                why.clone().unwrap_or_default(),
                toggle(pick),
            ))
            .child(drawn)
            .into_any_element()
    };
    compared()
        .child(div().w(px(32.)).flex_none().p_2().child(check_box_if(
            eid("items-copy-field", &field.field),
            picked.is_some(),
            either == Pick::Pull || pushes,
            why.clone().unwrap_or_default(),
            toggle(either),
        )))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .w(px(150.))
                .p_2()
                .child(strong(field_name(&field.field)))
                .child(muted(word))
                .children(whose(&field.field, &field.push)),
        )
        .child(cell(
            shown(Pick::Push, &field.local),
            side != Some(Pick::Pull),
        ))
        .child(cell(
            shown(Pick::Pull, &field.remote),
            side != Some(Pick::Push),
        ))
        .into_any_element()
}
