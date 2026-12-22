//! The form of an environment file: its variables, and what this machine keeps for it. A secret's
//! value is never shown. The row says whether one is saved.

use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_component::IconName;
use kubiq_http::model::ParamKind;

use super::quiet;
use super::request::labelled;
use super::tables::row;
use crate::app::AppState;
use crate::state::api::tab::ApiTab;
use crate::state::api::widgets::{PairRow, Table};
use crate::theme::{self, Family, Role};
use crate::ui::kit::{
    Width, check_box, check_box_if, check_label, ghost_button, icon_button_if, section_label,
    text_field, text_field_with,
};

/// The enable box's column at `ui_scale = 1.0`.
const TICK_WIDTH: f32 = 18.0;
/// The secret box's column at `ui_scale = 1.0`.
const SECRET_WIDTH: f32 = 48.0;
/// The column of the row's last buttons at `ui_scale = 1.0`.
const ACTIONS_WIDTH: f32 = 150.0;

pub(super) fn form(
    app: &AppState,
    tab: &ApiTab,
    key: &str,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let Some(widgets) = &tab.widgets else {
        return div().flex_1().into_any_element();
    };
    let kept = app.api(cx).and_then(|api| api.environment_at(&tab.file));
    let secrets = kept.map_or(&[][..], |environment| environment.secrets.as_slice());
    let (protected, verify_off) =
        kept.map_or((false, false), |kept| (kept.protected, kept.verify_off));
    let variables: Vec<AnyElement> = widgets
        .rows(Table::Variables)
        .iter()
        .map(|held| {
            let name = held.name.read(cx).value();
            let saved = secrets
                .iter()
                .any(|(secret, saved)| *saved && *secret == *name);
            line(held, saved, key, window, cx)
        })
        .collect();

    let k = key.to_string();
    let add = ghost_button(
        "api-add-variable",
        Some(IconName::Plus),
        "Variable",
        cx.listener(move |this, _, window, cx| {
            this.add_api_row(&k, Table::Variables, ParamKind::Query, false, window, cx)
        }),
    );
    let k = key.to_string();
    let protect = check_label(
        "api-protected",
        "Protected. A request that changes data asks first.",
        protected,
        kept.is_some(),
        cx.listener(move |this, _, _, cx| this.set_api_protected(&k, !protected, cx)),
    );
    let k = key.to_string();
    let verify = div()
        .flex()
        .items_center()
        .gap_1p5()
        .child(check_box_if(
            "api-verify-off",
            verify_off,
            kept.is_some() && (verify_off || !protected),
            "Not available on a protected environment.",
            cx.listener(move |this, _, _, cx| this.set_api_tls(&k, Some(!verify_off), None, cx)),
        ))
        .child(
            div()
                .text_size(theme::font(Family::Chrome, Role::Meta))
                .text_color(theme::text_muted())
                .child("Do not verify the server's certificate."),
        );

    div()
        .id("api-environment-form")
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.))
        .overflow_y_scroll()
        .py_2()
        .child(row().child(section_label("Variables")))
        .child(heads())
        .children(variables)
        .child(row().child(add))
        .child(row().pt_3().child(section_label("On this machine")))
        .child(row().child(quiet(
            "These settings and the values in the third column stay on this machine. The file \
             does not hold them.",
        )))
        .child(row().child(protect))
        .child(row().child(verify))
        .child(labelled(
            "CA file",
            text_field("api-ca-file", &widgets.ca_file, Width::Fill, window, cx).into_any_element(),
        ))
        .into_any_element()
}

/// A column that shares the row's room.
fn cell() -> gpui::Div {
    div().flex().flex_1().min_w(px(0.)).items_center()
}

fn fixed(width: f32) -> gpui::Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .w(px(theme::scaled(width)))
}

fn heads() -> AnyElement {
    row()
        .child(fixed(TICK_WIDTH))
        .child(cell().child(quiet("Name")))
        .child(cell().child(quiet("Value in the file")))
        .child(cell().child(quiet("Value on this machine")))
        .child(fixed(SECRET_WIDTH).child(quiet("Secret")))
        .child(fixed(ACTIONS_WIDTH))
        .into_any_element()
}

fn line(
    held: &PairRow,
    saved: bool,
    key: &str,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let id = held.id;
    let field = |prefix: &str| crate::ui::eid(prefix, id);
    let (toggled, secret, removed) = (key.to_string(), key.to_string(), key.to_string());
    let value = match held.secret {
        true => quiet("Never in the file").into_any_element(),
        false => text_field(
            field("api-variable-value"),
            &held.value,
            Width::Grow,
            window,
            cx,
        )
        .into_any_element(),
    };
    let mut actions = fixed(ACTIONS_WIDTH).gap_1();
    if held.secret {
        actions = actions.child(
            div()
                .flex_1()
                .text_size(theme::font(Family::Chrome, Role::Meta))
                .text_color(match saved {
                    true => theme::success(),
                    false => theme::warning(),
                })
                .child(if saved { "Saved" } else { "Not saved" }),
        );
        if let Some(extra) = held.extra.clone() {
            let k = key.to_string();
            actions = actions.child(ghost_button(
                field("api-secret-save"),
                None,
                "Save",
                cx.listener(move |this, _, window, cx| {
                    this.save_api_machine_value(&k, &extra, true, window, cx)
                }),
            ));
        }
    } else {
        actions = actions.child(div().flex_1());
    }
    let actions = actions.child(icon_button_if(
        field("api-variable-remove"),
        IconName::Close,
        "Remove",
        true,
        cx.listener(move |this, _, _, cx| this.remove_api_row(&removed, Table::Variables, id, cx)),
    ));
    row()
        .child(fixed(TICK_WIDTH).child(check_box(
            field("api-variable-on"),
            !held.disabled,
            cx.listener(move |this, _, _, cx| {
                this.toggle_api_row(&toggled, Table::Variables, id, cx)
            }),
        )))
        .child(cell().child(text_field(
            field("api-variable-name"),
            &held.name,
            Width::Grow,
            window,
            cx,
        )))
        .child(cell().child(value))
        .child(cell().children(held.extra.as_ref().map(|extra| {
            text_field_with(
                field("api-variable-machine"),
                extra,
                Width::Grow,
                window,
                cx,
                |input| match held.secret {
                    true => input.mask_toggle(),
                    false => input,
                },
            )
        })))
        .child(fixed(SECRET_WIDTH).child(check_box(
            field("api-variable-secret"),
            held.secret,
            cx.listener(move |this, _, window, cx| this.toggle_api_secret(&secret, id, window, cx)),
        )))
        .child(actions)
        .into_any_element()
}
