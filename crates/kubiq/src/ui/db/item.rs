//! The object tab (`PanelKind::DbItem`, `inbox-unified-explorer` §7.1): one centre tab per
//! database object, opened from the explorer.
//!
//! A subtab row names the facets the object serves (`state::db::item::facets`): Data, Structure
//! and DDL for a table on an advanced connection, Structure and DDL for any other object. It has
//! the facet row look of the item tab (`ui::item`). The row is hidden when one facet applies, as
//! for a table on a plain connection. Under it the state draws through its own renderer,
//! unchanged: the table tab (`table.rs`) or the object panel (`object.rs`).

use gpui::{
    AnyElement, App, Context, IntoElement, ParentElement as _, Styled as _, Window, div, px,
};

use crate::app::AppState;
use crate::state::db::db_tab_label;
use crate::state::db::item::{ObjectFacet, active, facets};
use crate::theme;
use crate::ui::dock::TabInfo;
use crate::ui::kit::panel::{Tab, tab_strip};
use crate::ui::viewer::note;

/// The tab: the table's or the object's own label, with the dirty dot while changes are pending.
pub fn tab(app: &AppState, key: &str, cx: &App) -> TabInfo {
    match app.db(cx) {
        Some(db) if db.table_tab(key).is_some() => super::table::tab(app, key, cx),
        Some(db) if db.object_tab(key).is_some() => super::object::tab(app, key, cx),
        _ => TabInfo {
            label: db_tab_label(key).into(),
            ..TabInfo::default()
        },
    }
}

/// The tab body: the subtab row and the active facet.
pub fn render(
    app: &AppState,
    key: &str,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let Some(db) = app.db(cx) else {
        return note("No project", theme::text_faint());
    };
    let is_table = db.table_tab(key).is_some();
    if !is_table && db.object_tab(key).is_none() {
        return note(db_tab_label(key), theme::text_faint());
    }
    let shown = facets(db, key);
    let current = active(db, key).unwrap_or(ObjectFacet::Data);
    let body = match is_table {
        true => super::table::render(app, key, window, cx),
        false => super::object::render(app, key, window, cx),
    };
    if shown.len() < 2 {
        return body;
    }
    let trailing = match is_table {
        true => super::table::facet_trailing(app, key, cx),
        false => super::object::facet_trailing(app, key, cx),
    };
    let index = shown.iter().position(|f| *f == current).unwrap_or(0);
    let tabs = shown.iter().map(|f| Tab::new(f.label())).collect();
    let entity = cx.entity();
    let pick_key = key.to_string();
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.))
        .child(tab_strip(
            "db-item-facets",
            tabs,
            index,
            move |index, _, cx| {
                let Some(facet) = shown.get(index).copied() else {
                    return;
                };
                entity.update(cx, |this, cx| this.db_item_set_facet(&pick_key, facet, cx));
            },
            None,
            trailing,
        ))
        .child(body)
        .into_any_element()
}
