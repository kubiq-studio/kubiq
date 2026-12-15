//! The item tab's body (`inbox-unified-explorer` §6.2): the breadcrumb, the subtab row of the
//! facets that claim the item's node, and the active facet under it.
//!
//! The breadcrumb names the node's path from its root: "Files", the KB source or "Queries", then
//! each segment. A press on a crumb reveals that node in the explorer. A guest file (outside every
//! project) has no breadcrumb.
//!
//! The subtab row is hidden when one facet claims the node, which is every file and every document
//! while `Content` is the only facet registered.

use gpui::{
    AnyElement, ClickEvent, Context, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Window, div, px,
};

use crate::app::AppState;
use crate::ext::facet;
use crate::state::item::ItemKey;
use crate::theme::{self, Family, Role};
use crate::ui::kit::{Tab, tab_strip};

/// The whole body of one item tab.
pub fn render(
    app: &AppState,
    item: &ItemKey,
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let crumbs = breadcrumb(app, item, cx);
    let body = render_facets(app, item, window, cx);
    match crumbs {
        None => body,
        Some(crumbs) => div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.))
            .child(crumbs)
            .child(body)
            .into_any_element(),
    }
}

/// The breadcrumb row, or `None` for a tab with no address: a guest file, or no project.
fn breadcrumb(app: &AppState, item: &ItemKey, cx: &mut Context<AppState>) -> Option<AnyElement> {
    app.project(cx)?;
    let project_file = !item.is_doc() && !item.is_store_query();
    if project_file && app.item_file(item, cx).is_some_and(|file| file.guest) {
        return None;
    }
    let mut crumbs = item.crumbs(|source| {
        app.kb(cx)?
            .sources
            .iter()
            .find(|view| view.id() == source)
            .map(|view| view.name().to_string())
    });
    // A project file's root names the workspace it reads from, where that is a linked workspace
    // or not the one on screen (§11).
    if project_file
        && let Some(root) = app.item_root(item, cx)
        && (item.is_foreign() || app.is_workspace(root, cx))
        && let Some(first) = crumbs.first_mut()
    {
        first.label = format!("{} \u{2387} {}", first.label, app.root_label(root, cx));
    }
    let last = crumbs.len().saturating_sub(1);
    let mut row = div()
        .id("item-breadcrumb")
        .flex_none()
        .h(px(theme::scaled(theme::BREADCRUMB_HEIGHT)))
        .px_2()
        .flex()
        .items_center()
        .overflow_hidden()
        .bg(theme::pane_bg())
        .border_b_1()
        .border_color(theme::border())
        .text_size(theme::font(Family::Chrome, Role::Micro))
        .text_color(theme::text_muted());
    for (ix, crumb) in crumbs.into_iter().enumerate() {
        if ix > 0 {
            row = row.child(
                div()
                    .flex_none()
                    .px_1()
                    .text_color(theme::text_faint())
                    .child("/"),
            );
        }
        let target = crumb.target;
        let workspace = item.workspace;
        let colour = match ix == last {
            true => theme::text(),
            false => theme::text_muted(),
        };
        row = row.child(
            div()
                .id(("item-crumb", ix))
                .flex_none()
                .px_1()
                .h_full()
                .flex()
                .items_center()
                .cursor_pointer()
                .text_color(colour)
                .hover(|this| this.bg(theme::hover()))
                .tooltip(|window, cx| {
                    gpui_component::tooltip::Tooltip::new("Reveal in Explorer").build(window, cx)
                })
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.reveal_crumb(target.clone(), workspace, cx);
                }))
                .child(crumb.label),
        );
    }
    Some(row.into_any_element())
}

/// The facets' subtab row and the active facet, or the active facet alone.
fn render_facets(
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
    match (item.is_doc(), item.is_foreign()) {
        (true, _) => super::kb::render_doc(app, &item.tab, window, cx),
        // A tab of another workspace draws the buffer that workspace's editor holds (§11).
        (false, true) => match app.item_file(item, cx) {
            Some(file) => super::viewer::render(app, file, window, cx),
            // The frame's settle opens the tab's root before this draws. A root that is still
            // not open cannot be opened by this window, so the tab says so.
            None if app.item_root_unavailable(item) => {
                super::viewer::note(app.item_unavailable_text(item, cx), theme::danger())
            }
            None => super::kit::loading("item-foreign", Some("Loading …")).into_any_element(),
        },
        (false, false) => super::editor::render_file(app, &item.tab, window, cx),
    }
}
