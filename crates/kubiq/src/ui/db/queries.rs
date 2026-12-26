//! The explorer's Queries section (`inbox-unified-explorer` §7.2): the project's query store, as a
//! tree of folders and files. A press on a file opens it as an item tab, on the query facet. A press
//! on a folder opens or closes it. A right-click on a file offers Open and Rename. A right-click on
//! a folder, or on the empty area, offers New query and New folder. A row dragged onto a folder,
//! or onto the empty area, moves there. The bar's `+` makes a new query in the store.

use gpui::{
    AnyElement, App, AppContext as _, ClickEvent, Context, DragMoveEvent, InteractiveElement,
    IntoElement, MouseButton, MouseDownEvent, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, point, prelude::FluentBuilder, px,
};
use gpui_component::{Icon, IconName, Sizable as _, Size};

use crate::app::AppState;
use crate::state::MenuId;
use crate::state::db::queries::QueryRow;
use crate::state::dock::PanelKind;
use crate::state::item::query_tab_key;
use crate::theme::{self, Family, Role};
use crate::ui::explorer::Ghost;
use crate::ui::kit::tree::{Disclosure, tree_line};
use crate::ui::kit::{ContextItem, context_menu, elided_with, icon_button_if, section_loading};

/// A query store row under the pointer during a drag: its store path. Its own payload type, so a
/// query row never drops on the project explorer, and a project file never drops here.
#[derive(Clone)]
pub(crate) struct DraggedQuery(pub(crate) String);

/// The section's body.
pub fn render(app: &AppState, cx: &mut Context<AppState>) -> AnyElement {
    let Some(db) = app.db(cx) else {
        return div().into_any_element();
    };
    let font = f32::from(theme::font(Family::Content, Role::Dense));
    let loaded = db.queries.loaded;
    let bar = div()
        .flex_none()
        .h(px(theme::scaled(24.0)))
        .pl_2()
        .flex()
        .items_center()
        .gap_1()
        .text_size(theme::font(Family::Chrome, Role::Micro))
        .text_color(theme::text_faint())
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .truncate()
                .child("Private to you"),
        )
        .child(icon_button_if(
            "db-queries-new-folder",
            IconName::Folder,
            "New folder",
            loaded,
            cx.listener(|this, _: &ClickEvent, window, cx| {
                this.ask_new_query_folder(String::new(), window, cx);
            }),
        ))
        // The host names a new file from the store it holds, so `+` waits for the listing.
        .child(icon_button_if(
            "db-queries-new",
            IconName::Plus,
            "New query",
            loaded,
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
    if !loaded {
        return crate::ui::kit::scroll_area(
            column.child(section_loading("db-queries-loading", "Loading queries")),
        )
        .into_any_element();
    }
    let drop_onto = db
        .queries
        .drop_onto
        .clone()
        .filter(|_| cx.has_active_drag());
    // The empty area is the store's top level: its menu makes things there, and a row dropped on
    // it moves there. A row claims both before this sees them.
    column = column
        .when(drop_onto.as_deref() == Some(""), |this| {
            this.bg(theme::accent_soft())
        })
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(|this, event: &MouseDownEvent, _, cx| {
                this.open_query_menu(
                    String::new(),
                    true,
                    (f32::from(event.position.x), f32::from(event.position.y)),
                    cx,
                );
            }),
        )
        .on_drag_move(
            cx.listener(|this, event: &DragMoveEvent<DraggedQuery>, _, cx| {
                let over = event.bounds.contains(&event.event.position);
                this.drag_query_over(over.then(String::new), cx);
            }),
        )
        .on_drop(cx.listener(|this, dragged: &DraggedQuery, _, cx| {
            this.drop_query_on(&dragged.0, "", cx);
        }));
    let rows = db.queries.rows();
    if rows.is_empty() {
        column = column.child(
            div()
                .px_3()
                .py_2()
                .text_size(theme::font(Family::Chrome, Role::Label))
                .text_color(theme::text_faint())
                .child("No queries"),
        );
    }
    let active = app
        .workbench
        .active_panel
        .as_ref()
        .and_then(PanelKind::item_key)
        .and_then(|item| item.store_query().map(str::to_string));
    for (ix, row) in rows.into_iter().enumerate() {
        let selected = !row.dir && active.as_deref() == Some(row.path.as_str());
        column = column.child(query_row(ix, row, selected, font, &drop_onto, cx));
    }
    // The right-click menu, on the database explorer's pattern: an index into the entries, and a
    // dismiss that carries the menu it was drawn for.
    if app.workbench.open_menu == Some(MenuId::DbQuery)
        && let Some(menu) = db.queries.menu.clone()
    {
        let epoch = menu.epoch;
        let items = menu
            .entries()
            .iter()
            .map(|action| ContextItem::new(action.label()))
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
    crate::ui::kit::scroll_area(column).into_any_element()
}

/// One line of the tree. A folder is a drop target. A file passes a drop to its folder.
fn query_row(
    ix: usize,
    row: QueryRow,
    selected: bool,
    font: f32,
    drop_onto: &Option<String>,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let into = match row.dir {
        true => row.path.clone(),
        false => row
            .path
            .rsplit_once('/')
            .map(|(parent, _)| parent.to_string())
            .unwrap_or_default(),
    };
    let lit = row.dir && drop_onto.as_deref() == Some(row.path.as_str());
    let disclosure = match row.dir {
        true => {
            let path = row.path.clone();
            let view = cx.entity();
            Disclosure::twisty(("db-query-twisty", ix), row.open, move |_, _, cx| {
                view.update(cx, |this, cx| this.toggle_query_folder(&path, cx));
            })
        }
        false => Disclosure::Leaf,
    };
    let mark = Icon::new(match row.dir {
        true => IconName::Folder,
        false => IconName::File,
    })
    .with_size(Size::XSmall)
    .text_color(theme::text_muted());
    let tooltip = match row.dir {
        true => row.path.clone(),
        false => query_tab_key(&row.path),
    };
    let name = elided_with(
        ("db-query-name", ix),
        row.name.clone(),
        tooltip,
        theme::text(),
        px(font),
    );
    let (press, menu_path, dragged, over) = (
        row.path.clone(),
        row.path.clone(),
        row.path.clone(),
        into.clone(),
    );
    let dir = row.dir;
    let ghost: SharedString = row.name.into();
    tree_line(
        ("db-query-row", ix),
        row.depth,
        selected,
        font,
        disclosure,
        mark,
        name,
    )
    .when(lit, |this| this.bg(theme::accent_soft()))
    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| match dir {
        true => this.toggle_query_folder(&press, cx),
        false => this.open_query_file(&press, cx),
    }))
    .on_mouse_down(
        MouseButton::Right,
        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
            cx.stop_propagation();
            this.open_query_menu(
                menu_path.clone(),
                dir,
                (f32::from(event.position.x), f32::from(event.position.y)),
                cx,
            );
        }),
    )
    .on_drag(DraggedQuery(dragged), move |_, _, _, cx: &mut App| {
        let ghost = ghost.clone();
        cx.new(|_| Ghost(ghost))
    })
    .on_drag_move(
        cx.listener(move |this, event: &DragMoveEvent<DraggedQuery>, _, cx| {
            if event.bounds.contains(&event.event.position) {
                cx.stop_propagation();
                this.drag_query_over(Some(over.clone()), cx);
            }
        }),
    )
    .on_drop(cx.listener(move |this, dragged: &DraggedQuery, _, cx| {
        cx.stop_propagation();
        this.drop_query_on(&dragged.0, &into, cx);
    }))
    .into_any_element()
}
