//! The raw plan on screen: selectable text and a **Copy** of the engine's exact output. A SQL
//! tab's plan result and the analyzer's Raw view both draw it.

use gpui::{
    AnyElement, ClickEvent, ClipboardItem, InteractiveElement as _, IntoElement,
    ListHorizontalSizingBehavior, ParentElement as _, StatefulInteractiveElement as _, Styled as _,
    div, px, uniform_list,
};
use gpui_component::IconName;
use gpui_component::text::TextView;

use crate::state::db::analyzer::raw_text::{RawText, Shown};
use crate::theme::{self, Family, Role};
use crate::ui::kit::ghost_button;

/// `scope` names the tab and the result, so two raw plans never share an element id.
pub fn view(scope: &str, text: &RawText) -> AnyElement {
    let copy = text.exact.clone();
    let size = theme::font(Family::Content, Role::Dense);
    let body = match &text.shown {
        Shown::Selectable(markdown) => crate::ui::kit::scroll_area(
            div()
                .id(crate::ui::eid("db-plan-raw", scope))
                .flex_1()
                .min_h(px(0.))
                .overflow_scroll()
                .p_2()
                .cursor_text()
                .child(
                    TextView::markdown(crate::ui::eid("db-plan-raw-text", scope), markdown.clone())
                        .selectable(true)
                        .text_size(size),
                ),
        )
        .into_any_element(),
        Shown::Lines(lines, longest) => {
            let lines = lines.clone();
            crate::ui::kit::scroll_area(
                uniform_list(
                    crate::ui::eid("db-plan-raw-lines", scope),
                    lines.len(),
                    move |range, _, _| {
                        range
                            .map(|i| {
                                div()
                                    .whitespace_nowrap()
                                    .font_family(theme::MONO_FONT)
                                    .text_size(size)
                                    .text_color(theme::text())
                                    .child(lines[i].clone())
                            })
                            .collect::<Vec<_>>()
                    },
                )
                .with_width_from_item(Some(*longest))
                .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
                .flex_1()
                .min_h(px(0.))
                .p_2(),
            )
            .into_any_element()
        }
    };
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.))
        .child(
            div()
                .flex()
                .flex_row()
                .flex_none()
                .px_2()
                .py_1()
                .child(ghost_button(
                    crate::ui::eid("db-plan-copy", scope),
                    Some(IconName::Copy),
                    "Copy",
                    move |_: &ClickEvent, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy.to_string()))
                    },
                )),
        )
        .child(body)
        .into_any_element()
}
