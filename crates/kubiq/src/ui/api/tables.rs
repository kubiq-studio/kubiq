//! The name and value tables of the request form.

use gpui::{AnyElement, Context, IntoElement, ParentElement, Styled, Window, div, px};
use gpui_component::IconName;
use kubiq_http::model::ParamKind;

use super::quiet;
use crate::app::AppState;
use crate::state::api::tab::ApiTab;
use crate::state::api::widgets::{PairRow, Table};
use crate::ui::kit::{Width, check_box, ghost_button, icon_button_if, text_field, type_tag};

/// A row of controls at the height every table row has.
pub(super) fn row() -> gpui::Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .px_3()
        .py_1()
}

/// The table, and the buttons that add a row to it.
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
    let mut body = div().flex().flex_col();
    if rows.is_empty() {
        body = body.child(row().child(quiet(match table {
            Table::Params => "No parameters.",
            Table::Headers => "No headers. Those of the folder and the collection are still sent.",
            _ => "No fields.",
        })));
    }
    for held in rows {
        body = body.child(line(held, key, table, window, cx));
    }
    let add = |id: &'static str, label: &'static str, kind, files| {
        let k = key.to_string();
        ghost_button(
            id,
            Some(IconName::Plus),
            label,
            cx.listener(move |this, _, window, cx| {
                this.add_api_row(&k, table, kind, files, window, cx)
            }),
        )
    };
    let foot = match table {
        Table::Params => row()
            .child(add(
                "api-add-query",
                "Query parameter",
                ParamKind::Query,
                false,
            ))
            .child(add(
                "api-add-path",
                "Path parameter",
                ParamKind::Path,
                false,
            )),
        Table::Headers => row().child(add("api-add-header", "Header", ParamKind::Query, false)),
        Table::Parts => row()
            .child(add("api-add-part", "Text part", ParamKind::Query, false))
            .child(add("api-add-file", "File part", ParamKind::Query, true)),
        Table::Form | Table::Variables => {
            row().child(add("api-add-field", "Field", ParamKind::Query, false))
        }
    };
    body.child(foot).into_any_element()
}

fn line(
    held: &PairRow,
    key: &str,
    table: Table,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let id = held.id;
    let (toggled, removed) = (key.to_string(), key.to_string());
    let mut out = row()
        .child(check_box(
            crate::ui::eid2("api-row-on", table as u8, id),
            !held.disabled,
            cx.listener(move |this, _, _, cx| this.toggle_api_row(&toggled, table, id, cx)),
        ))
        .child(div().flex().flex_1().min_w(px(0.)).child(text_field(
            crate::ui::eid2("api-row-name", table as u8, id),
            &held.name,
            Width::Grow,
            window,
            cx,
        )))
        .child(div().flex().flex_1().min_w(px(0.)).child(text_field(
            crate::ui::eid2("api-row-value", table as u8, id),
            &held.value,
            Width::Grow,
            window,
            cx,
        )));
    if held.kind == ParamKind::Path {
        out = out.child(type_tag("path"));
    }
    if held.files {
        out = out.child(type_tag("file"));
    }
    out.child(icon_button_if(
        crate::ui::eid2("api-row-remove", table as u8, id),
        IconName::Close,
        "Remove",
        true,
        cx.listener(move |this, _, _, cx| this.remove_api_row(&removed, table, id, cx)),
    ))
    .into_any_element()
}
