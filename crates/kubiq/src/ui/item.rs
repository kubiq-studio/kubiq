//! The item tab's body (`inbox-unified-explorer` §6.2): the subtab row of the facets that claim
//! the item's node, and the active facet under it.
//!
//! The row is hidden when one facet claims the node, which is every file and every document while
//! `Content` is the only facet registered: a file tab draws exactly what it drew before.

use gpui::{AnyElement, Context, IntoElement, ParentElement, Styled, Window, div, px};

use crate::app::AppState;
use crate::ext::facet;
use crate::state::item::ItemKey;
use crate::ui::kit::{Tab, tab_strip};

/// The whole body of one item tab.
pub fn render(
    app: &AppState,
    item: &ItemKey,
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let node = item.describe(app.project(cx));
    let facets = facet::for_node(&node);
    let shown = facet::shown(&node, app.item_facets.get(item).copied());
    let body = match facet::spec(shown) {
        Some(spec) => (spec.render)(app, item, window, cx),
        None => render_content(app, item, window, cx),
    };
    if facets.len() < 2 {
        return body;
    }
    let active = facets.iter().position(|spec| spec.id == shown).unwrap_or(0);
    let ids: Vec<_> = facets.iter().map(|spec| spec.id).collect();
    let tabs = facets.iter().map(|spec| Tab::new(spec.label)).collect();
    let picked = item.clone();
    let entity = cx.entity();
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.))
        .child(tab_strip(
            "item-facets",
            tabs,
            active,
            move |index, _, cx| {
                let Some(id) = ids.get(index).copied() else {
                    return;
                };
                let picked = picked.clone();
                entity.update(cx, |this, cx| this.set_item_facet(picked, id, cx));
            },
            None,
            None,
        ))
        .child(body)
        .into_any_element()
}

/// The `Content` facet: the item's buffer, drawn by its viewer. A document and a file are the
/// same `OpenFile` held by two stores, so the only branch is which store to read.
pub fn render_content(
    app: &AppState,
    item: &ItemKey,
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    match item.is_doc() {
        true => super::kb::render_doc(app, &item.tab, window, cx),
        false => super::editor::render_file(app, &item.tab, window, cx),
    }
}
