//! The form of an environment file: its variables, and what this machine keeps for it. A secret's
//! value is never shown. The row says whether one is saved.

use super::request::field;
use super::tables::{add, cell, fixed, frame, head, remove, square, tick};
use super::{parts, quiet};
use crate::app::AppState;
use crate::state::api::tab::ApiTab;
use crate::state::api::widgets::{PairRow, Table};
use crate::theme::{self, Family, Role};
use crate::ui::kit::{check_box, check_box_if, check_label, section_label};
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Window, div, px,
};

/// The secret box's column at `ui_scale = 1.0`.
const SECRET_WIDTH: f32 = 56.0;
/// The column that says whether a secret is saved, at `ui_scale = 1.0`.
const STATE_WIDTH: f32 = 124.0;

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
    let heads = parts::bar()
        .child(square())
        .child(cell().child(head("Variable")))
        .child(cell().child(head("Value in the file")))
        .child(cell().child(head("Value on this machine")))
        .child(fixed(SECRET_WIDTH).child(head("Secret")))
        .child(fixed(STATE_WIDTH))
        .child(add(Table::Variables, key, "Add a variable", cx));
    let table = frame(Table::Variables, key, cx)
        .child(heads)
        .children(variables);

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

    crate::ui::kit::scroll_area(
        div()
            .id("api-environment-form")
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .child(table)
            .child(
                parts::bar()
                    .px_2p5()
                    .gap_2()
                    .child(section_label("On this machine"))
                    .child(quiet(
                        "These settings and the third column stay here. The file does not hold them.",
                    )),
            )
            .child(parts::line().px_2p5().child(protect))
            .child(parts::line().px_2p5().child(verify))
            .child(field(
                "api-ca-file",
                "CA file",
                &widgets.ca_file,
                window,
                cx,
            )),
    )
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
    let named = |prefix: &str| crate::ui::eid(prefix, id);
    let value = match held.secret {
        true => quiet("Never in the file").px_2p5().into_any_element(),
        false => parts::input(
            named("api-variable-value"),
            &held.value,
            window,
            cx,
            |input| input,
        )
        .into_any_element(),
    };
    let mut state = fixed(STATE_WIDTH);
    if held.secret {
        state = state.child(
            div()
                .flex_1()
                .px_2p5()
                .text_size(theme::font(Family::Chrome, Role::Meta))
                .text_color(match saved {
                    true => theme::success(),
                    false => theme::warning(),
                })
                .child(if saved { "Saved" } else { "Not saved" }),
        );
        if let Some(extra) = held.extra.clone() {
            let k = key.to_string();
            state = state.child(parts::text_action(
                named("api-secret-save"),
                None,
                "Save",
                true,
                "",
                cx.listener(move |this, _, window, cx| {
                    this.save_api_machine_value(&k, &extra, true, window, cx)
                }),
            ));
        }
    }
    let secret = key.to_string();
    parts::line()
        .child(tick(held, Table::Variables, key, cx))
        .child(cell().child(parts::input(
            named("api-variable-name"),
            &held.name,
            window,
            cx,
            |input| input,
        )))
        .child(cell().child(value))
        .child(cell().children(held.extra.as_ref().map(|extra| {
            parts::input(
                named("api-variable-machine"),
                extra,
                window,
                cx,
                |input| match held.secret {
                    true => input.mask_toggle(),
                    false => input,
                },
            )
        })))
        .child(
            fixed(SECRET_WIDTH).justify_center().child(
                check_box(
                    named("api-variable-secret"),
                    held.secret,
                    cx.listener(move |this, _, window, cx| {
                        this.toggle_api_secret(&secret, id, window, cx)
                    }),
                )
                .size(px(theme::scaled(14.0)))
                .tab_index(0)
                .focus_visible(|this| this.border_color(theme::border_focus())),
            ),
        )
        .child(state)
        .child(remove(held, Table::Variables, key, cx))
        .into_any_element()
}
