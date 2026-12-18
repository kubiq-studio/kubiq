//! The explorer's Queries section (`inbox-unified-explorer` §7.2): the project's query store, one
//! row per file. A press opens the file as an item tab, on the query facet. A right-click offers
//! Open and Rename. The bar's `+` makes a new query in the store.

use gpui::{
    AnyElement, ClickEvent, Context, InteractiveElement, IntoElement, MouseButton, MouseDownEvent,
    ParentElement, StatefulInteractiveElement, Styled, div, point, px,
};
use gpui_component::{Icon, IconName, Sizable as _, Size};

use crate::app::AppState;
use crate::state::MenuId;
use crate::state::db::queries::QueryMenu;
use crate::state::dock::PanelKind;
use crate::state::item::query_tab_key;
use crate::theme::{self, Family, Role};
use crate::ui::kit::tree::{Disclosure, tree_line};
use crate::ui::kit::{ContextItem, context_menu, elided_with, icon_button_if, loading};

/// The section's body.
pub fn render(app: &AppState, cx: &mut Context<AppState>) -> AnyElement {
    let Some(db) = app.db(cx) else {
        return div().into_any_element();
    };
    let font = f32::from(theme::font(Family::Content, Role::Dense));
    let bar = div()
        .flex_none()
        .h(px(theme::scaled(24.0)))
        .pl_2()
        .flex()
        .items_center()
        .text_size(theme::font(Family::Chrome, Role::Micro))
        .text_color(theme::text_faint())
        .child(div().flex_1().child("Private to you"))
        // The host names a new file from the store it holds, so `+` waits for the listing.
        .child(icon_button_if(
            "db-queries-new",
            IconName::Plus,
            "New query",
            db.queries.loaded,
            cx.listener(|this, _: &ClickEvent, _, cx| {
                this.new_query_file(None, None, String::new(), cx);
            }),
        ));
    let mut column = div()
        .id("db-queries")
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.))
        .overflow_y_scroll()
        .child(bar);
    if !db.queries.loaded {
        return column
            .child(loading("db-queries-loading", Some("Loading queries")))
            .into_any_element();
    }
    if db.queries.files.is_empty() {
        return column
            .child(
                div()
                    .px_3()
                    .py_2()
                    .text_size(theme::font(Family::Chrome, Role::Label))
                    .text_color(theme::text_faint())
                    .child("No queries"),
            )
            .into_any_element();
    }
    let active = app
        .workbench
        .active_panel
        .as_ref()
        .and_then(PanelKind::item_key)
        .and_then(|item| item.store_query().map(str::to_string));
    for (ix, path) in db.queries.files.iter().enumerate() {
        let name = path.rsplit('/').next().unwrap_or(path).to_string();
        let open = path.clone();
        let menu_path = path.clone();
        let line = tree_line(
            ("db-query-row", ix),
            0,
            active.as_deref() == Some(path.as_str()),
            font,
            Disclosure::Leaf,
            Icon::new(IconName::File)
                .with_size(Size::XSmall)
                .text_color(theme::text_muted()),
            elided_with(
                ("db-query-name", ix),
                name,
                query_tab_key(path),
                theme::text(),
                px(font),
            ),
        )
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            this.open_query_file(&open, cx);
        }))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                this.open_query_menu(
                    menu_path.clone(),
                    (f32::from(event.position.x), f32::from(event.position.y)),
                    cx,
                );
            }),
        );
        column = column.child(line);
    }
    // The right-click menu, on the database explorer's pattern: an index into the entries, and a
    // dismiss that carries the menu it was drawn for.
    if app.workbench.open_menu == Some(MenuId::DbQuery)
        && let Some(menu) = db.queries.menu.clone()
    {
        let epoch = menu.epoch;
        let items = QueryMenu::ENTRIES
            .iter()
            .map(|label| ContextItem::new(*label))
            .collect();
        column = column.child(context_menu(
            "db-query-menu",
            point(px(menu.x), px(menu.y)),
            items,
            crate::ui::indexed(&cx.entity(), |this, index, window, cx| {
                this.pick_query_action(index, window, cx);
            }),
            crate::ui::handler(&cx.entity(), move |this, _, cx| {
                this.dismiss_query_menu(epoch, cx)
            }),
        ));
    }
    column.into_any_element()
}
