//! The Storage section of the explorer: connection → root (bucket, container, `/`) → folders,
//! drawn with the shared explorer row (`kit::tree`). A folder loads its children the first time it
//! opens. A connection row carries its driver's label and a Read-only tag. A double press on a root
//! or a folder opens its listing tab. The right-click menu: Open, New folder, Refresh, Copy path,
//! Connection settings.

use gpui::{
    AnyElement, ClickEvent, Context, InteractiveElement, IntoElement, MouseButton, MouseDownEvent,
    ParentElement, StatefulInteractiveElement, Styled, div, point, px,
};
use gpui_component::{Icon, IconName, Sizable as _, Size};

use crate::app::AppState;
use crate::state::MenuId;
use crate::state::store::{StoreState, TreeNode, TreeRow};
use crate::theme::{self, Family, Role};
use crate::ui::empty;
use crate::ui::kit::{
    ContextItem, Disclosure, KubiqIcon, RootStatus, context_menu, elided_with, icon_button_if,
    panel, panel_header, primary_button, root_status, section_loading, tree_line, type_tag,
};

/// The Storage section. Called by `ui::explorer::render_sections`.
pub fn render(app: &AppState, cx: &mut Context<AppState>) -> AnyElement {
    let header = panel_header(
        "Storage",
        div()
            .flex()
            .items_center()
            .gap_1()
            .child(icon_button_if(
                "store-add",
                IconName::Plus,
                "Add connection",
                true,
                cx.listener(|this, _, window, cx| {
                    this.open_store_settings(cx);
                    this.open_store_form(None, window, cx)
                }),
            ))
            .child(icon_button_if(
                "store-settings",
                IconName::Settings,
                "Storage settings",
                true,
                cx.listener(|this, _, _, cx| this.open_store_settings(cx)),
            )),
    );
    let body = panel().border_r_1().border_color(theme::border());
    let Some(store) = app.store(cx) else {
        return body.child(header).into_any_element();
    };
    if !store.loaded {
        return body
            .child(header)
            .child(section_loading("store-loading", "Loading\u{2026}"))
            .into_any_element();
    }
    if store.conns.is_empty() {
        return body.child(header).child(add_page(cx)).into_any_element();
    }

    let font = f32::from(theme::font(Family::Content, Role::Dense));
    let rows: Vec<AnyElement> = store
        .tree
        .rows(&store.conns)
        .iter()
        .enumerate()
        .map(|(ix, row)| line(ix, row, store, font, cx))
        .collect();
    let mut body = body.child(header).child(crate::ui::kit::scroll_area(
        div()
            .id("store-tree")
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .children(rows),
    ));

    if app.workbench.open_menu == Some(MenuId::Store)
        && let Some(menu) = store.menu.clone()
    {
        let epoch = menu.epoch;
        let items: Vec<ContextItem> = menu
            .entries(store.writes(menu.node.conn()))
            .into_iter()
            .map(|action| ContextItem::new(action.label()))
            .collect();
        body = body.child(context_menu(
            "store-menu",
            point(px(menu.x), px(menu.y)),
            items,
            crate::ui::indexed(&cx.entity(), |this, index, window, cx| {
                this.pick_store_action(index, window, cx);
            }),
            crate::ui::handler(&cx.entity(), move |this, _, cx| {
                this.dismiss_store_menu(epoch, cx)
            }),
        ));
    }
    body.into_any_element()
}

/// The first thing a project's storage says.
fn add_page(cx: &mut Context<AppState>) -> AnyElement {
    empty::empty_page(
        "No connections",
        "Add the S3 buckets, Azure Blob containers or SFTP servers this project works with, and \
         browse them here.",
        KubiqIcon::ModeStorage,
        Some(
            primary_button(
                "store-add-connection",
                Some(IconName::Plus),
                "Add connection",
                cx.listener(|this, _, window, cx| {
                    this.open_store_settings(cx);
                    this.open_store_form(None, window, cx)
                }),
            )
            .into_any_element(),
        ),
    )
    .into_any_element()
}

/// One row of the flattened tree.
fn line(
    ix: usize,
    row: &TreeRow,
    store: &StoreState,
    font: f32,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let node = row.node.clone();
    let selected = store.tree.selected.as_ref() == Some(&row.node);
    let toggled = node.clone();
    let disclosure = Disclosure::twisty(
        ("store-twisty", ix),
        row.open,
        cx.listener(move |this, _, _, cx| this.toggle_store_node(toggled.clone(), cx)),
    );
    let (icon, tint) = match &row.node {
        TreeNode::Conn(_) => (Icon::new(KubiqIcon::ModeStorage), theme::accent()),
        TreeNode::Root(..) => (Icon::new(IconName::HardDrive), theme::text_muted()),
        TreeNode::Dir(..) => match row.open {
            true => (Icon::new(IconName::FolderOpen), theme::text_muted()),
            false => (Icon::new(IconName::Folder), theme::text_muted()),
        },
    };
    let (colour, tooltip) = match &row.failed {
        Some(message) => (theme::danger(), message.clone()),
        None => (theme::text(), row.label.clone()),
    };
    let name = elided_with(
        ("store-name", ix),
        row.label.clone(),
        tooltip,
        colour,
        px(font),
    );
    let click = node.clone();
    let menu = node.clone();
    let mut line = tree_line(
        ("store-row", ix),
        row.depth,
        selected,
        font,
        disclosure,
        icon.with_size(Size::XSmall).text_color(tint),
        name,
    )
    .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
        this.click_store_row(click.clone(), event.click_count(), cx);
    }))
    .on_mouse_down(
        MouseButton::Right,
        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
            cx.stop_propagation();
            this.open_store_menu(
                menu.clone(),
                (f32::from(event.position.x), f32::from(event.position.y)),
                cx,
            );
        }),
    );
    let meta = theme::font(Family::Content, Role::Meta);
    if row.more {
        line = line.child(
            div()
                .id(("store-more", ix))
                .flex_none()
                .text_size(meta)
                .text_color(theme::text_faint())
                .tooltip(|window, cx| {
                    gpui_component::tooltip::Tooltip::new("More folders: open the listing")
                        .build(window, cx)
                })
                .child("+"),
        );
    }
    if let TreeNode::Conn(conn) = &row.node
        && let Some(info) = store.connection(*conn)
    {
        let label = store
            .driver(&info.conn.driver)
            .map(|driver| driver.label.clone())
            .unwrap_or_else(|| info.conn.driver.clone());
        line = line.child(
            div()
                .flex_none()
                .text_size(meta)
                .text_color(theme::text_faint())
                .child(label),
        );
        if info.conn.read_only {
            line = line.child(div().flex_none().child(type_tag("Read-only")));
        }
    }
    // A connection is connected once its roots have loaded, open or folded.
    let connected = match &row.node {
        TreeNode::Conn(conn) => matches!(
            store.tree.roots.get(conn),
            Some(crate::state::store::Load::Loaded(_))
        ),
        _ => false,
    };
    let problem = match &row.node {
        TreeNode::Conn(conn) => store
            .connection(*conn)
            .and_then(|info| info.problem.clone()),
        _ => None,
    };
    let status = match (&row.failed, row.loading, problem) {
        (Some(message), _, _) => RootStatus::Error(message.clone().into()),
        (None, _, Some(problem)) => RootStatus::Error(problem.into()),
        (None, true, None) => RootStatus::Loading,
        (None, false, None) if connected => RootStatus::Connected,
        _ => RootStatus::Idle,
    };
    line.children(root_status(("store-status", ix), status))
        .into_any_element()
}
