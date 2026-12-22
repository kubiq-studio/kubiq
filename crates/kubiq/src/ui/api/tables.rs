//! The tables of names and values, drawn as the SQL grid is: a head, one line for each row, and a
//! hairline between cells. Each cell is its own input. The arrows and Enter move between rows.

use gpui::{
    AnyElement, Context, Div, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_component::IconName;
use kubiq_http::model::ParamKind;

use super::{ApiRowDown, ApiRowNext, ApiRowUp, TABLE_CONTEXT, parts, quiet};
use crate::app::AppState;
use crate::state::api::tab::ApiTab;
use crate::state::api::widgets::{PairRow, Table};
use crate::theme::{self, Family, Role};
use crate::ui::kit::check_box;

/// The column of the parameter's or the part's kind, at `ui_scale = 1.0`.
const KIND_WIDTH: f32 = 56.0;

/// A cell that shares the room of the row.
pub(super) fn cell() -> Div {
    div()
        .h_full()
        .flex()
        .flex_1()
        .min_w(px(0.))
        .items_center()
        .border_r(px(theme::hairline()))
        .border_color(theme::border())
}

/// A cell of a set width, at `ui_scale = 1.0`.
pub(super) fn fixed(width: f32) -> Div {
    cell().flex_none().w(px(theme::scaled(width)))
}

/// A square cell.
pub(super) fn square() -> Div {
    cell().flex_none().w(parts::height()).justify_center()
}

/// The name of a column.
pub(super) fn head(text: &str) -> Div {
    quiet(text.to_string()).px_2p5()
}

/// The frame of a table, with its keys.
pub(super) fn frame(table: Table, key: &str, cx: &mut Context<AppState>) -> Div {
    let (up, down, next) = (key.to_string(), key.to_string(), key.to_string());
    div()
        .key_context(TABLE_CONTEXT)
        .on_action(cx.listener(move |this, _: &ApiRowUp, window, cx| {
            this.step_api_row(&up, table, false, false, window, cx);
        }))
        .on_action(cx.listener(move |this, _: &ApiRowDown, window, cx| {
            this.step_api_row(&down, table, true, false, window, cx);
        }))
        .on_action(cx.listener(move |this, _: &ApiRowNext, window, cx| {
            if !this.step_api_row(&next, table, true, true, window, cx) {
                cx.propagate();
            }
        }))
        .flex()
        .flex_col()
        .w_full()
}

/// The head's button that adds a row.
pub(super) fn add(table: Table, key: &str, tip: &'static str, cx: &mut Context<AppState>) -> Div {
    let k = key.to_string();
    square().border_r_0().child(parts::icon_action(
        crate::ui::eid("api-add-row", table as u8),
        IconName::Plus,
        tip,
        true,
        cx.listener(move |this, _, window, cx| {
            this.add_api_row(&k, table, ParamKind::Query, false, window, cx)
        }),
    ))
}

/// The box that switches a row on and off.
pub(super) fn tick(
    held: &PairRow,
    table: Table,
    key: &str,
    cx: &mut Context<AppState>,
) -> impl IntoElement + use<> {
    let (id, k) = (held.id, key.to_string());
    square().child(
        check_box(
            crate::ui::eid2("api-row-on", table as u8, id),
            !held.disabled,
            cx.listener(move |this, _, _, cx| this.toggle_api_row(&k, table, id, cx)),
        )
        .size(px(theme::scaled(14.0)))
        .tab_index(0)
        .focus_visible(|this| this.border_color(theme::border_focus())),
    )
}

/// The button that removes a row.
pub(super) fn remove(
    held: &PairRow,
    table: Table,
    key: &str,
    cx: &mut Context<AppState>,
) -> impl IntoElement + use<> {
    let (id, k) = (held.id, key.to_string());
    square().border_r_0().child(parts::icon_action(
        crate::ui::eid2("api-row-remove", table as u8, id),
        IconName::Close,
        "Remove",
        true,
        cx.listener(move |this, _, _, cx| this.remove_api_row(&k, table, id, cx)),
    ))
}

/// The table of one of the request form's subtabs.
pub(super) fn table(
    tab: &ApiTab,
    key: &str,
    table: Table,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let rows = tab
        .widgets
        .as_ref()
        .map_or(&[][..], |widgets| widgets.rows(table));
    let kinds = matches!(table, Table::Params | Table::Parts);
    let mut heads = parts::bar()
        .child(square())
        .child(cell().child(head("Name")))
        .child(cell().child(head("Value")));
    if kinds {
        heads = heads.child(fixed(KIND_WIDTH).child(head("Type")));
    }
    let mut body = frame(table, key, cx).child(heads.child(add(
        table,
        key,
        match table {
            Table::Params => "Add a parameter",
            Table::Headers => "Add a header",
            Table::Parts => "Add a part",
            _ => "Add a field",
        },
        cx,
    )));
    if rows.is_empty() {
        body = body.child(parts::line().child(head(match table {
            Table::Params => "No parameters.",
            Table::Headers => "No headers. Those of the folder and the collection are still sent.",
            Table::Parts => "No parts.",
            _ => "No fields.",
        })));
    }
    for held in rows {
        body = body.child(line(held, key, table, kinds, window, cx));
    }
    body.into_any_element()
}

fn line(
    held: &PairRow,
    key: &str,
    table: Table,
    kinds: bool,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let id = held.id;
    let mut out = parts::line()
        .child(tick(held, table, key, cx))
        .child(cell().child(parts::input(
            crate::ui::eid2("api-row-name", table as u8, id),
            &held.name,
            window,
            cx,
            |input| input,
        )))
        .child(cell().child(parts::input(
            crate::ui::eid2("api-row-value", table as u8, id),
            &held.value,
            window,
            cx,
            |input| input,
        )));
    if kinds {
        let k = key.to_string();
        let (label, tip) = match (table, held.kind, held.files) {
            (Table::Parts, _, true) => ("File", "Click for a text part"),
            (Table::Parts, _, false) => ("Text", "Click for a file part"),
            (_, ParamKind::Path, _) => ("Path", "Click for a query parameter"),
            (_, ParamKind::Query, _) => ("Query", "Click for a path parameter"),
        };
        out = out.child(
            fixed(KIND_WIDTH).child(
                parts::stop(div().id(crate::ui::eid2("api-row-kind", table as u8, id)))
                    .size_full()
                    .flex()
                    .items_center()
                    .px_2p5()
                    .cursor_pointer()
                    .hover(|this| this.bg(theme::hover()))
                    .text_size(theme::font(Family::Chrome, Role::Meta))
                    .text_color(theme::text_muted())
                    .child(label)
                    .tooltip(move |window, cx| {
                        gpui_component::tooltip::Tooltip::new(tip).build(window, cx)
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.toggle_api_row_kind(&k, table, id, window, cx)
                    })),
            ),
        );
    }
    out.child(remove(held, table, key, cx)).into_any_element()
}
