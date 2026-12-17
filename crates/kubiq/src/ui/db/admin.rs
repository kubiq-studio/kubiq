//! The admin tab of an advanced connection (`PanelKind::DbAdmin`, `inbox-unified-explorer` §7.1):
//! one centre tab per connection, opened from the explorer's Admin rows.
//!
//! A subtab row names the admin pages the engine serves (`state::db::admin::pages`), in the facet
//! row look of the item tab (`ui::item`). The row is hidden when one page applies, as on SQL
//! Server. Under it the active page draws through its own renderer, unchanged.

use gpui::{
    AnyElement, App, Context, IntoElement, ParentElement as _, Styled as _, Window, div, px,
};

use crate::app::AppState;
use crate::state::db::admin::{AdminPage, pages};
use crate::state::db::db_tab_label;
use crate::theme;
use crate::ui::dock::TabInfo;
use crate::ui::kit::panel::{Tab, tab_strip};
use crate::ui::viewer::note;

/// The tab: `Admin · <connection>`, with the dirty dot while a page holds pending changes.
pub fn tab(app: &AppState, key: &str, cx: &App) -> TabInfo {
    let Some(db) = app.db(cx) else {
        return TabInfo {
            label: db_tab_label(key).into(),
            ..TabInfo::default()
        };
    };
    let conn = db
        .admin_tab(key)
        .and_then(|tab| db.connection(tab.conn))
        .map(|conn| conn.config.name.clone());
    TabInfo {
        label: match conn {
            Some(conn) => format!("Admin \u{b7} {conn}").into(),
            None => db_tab_label(key).into(),
        },
        dot_colour: db.admin_close_blocked(key).then(theme::warning),
        ..TabInfo::default()
    }
}

/// The tab body: the subtab row and the active page.
pub fn render(
    app: &AppState,
    key: &str,
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let Some(db) = app.db(cx) else {
        return note("No project", theme::text_faint());
    };
    let Some(tab) = db.admin_tab(key) else {
        return note(db_tab_label(key), theme::text_faint());
    };
    let (conn, page) = (tab.conn, tab.page);
    let kind = db.connection(conn).map(|c| c.config.kind);
    let mut shown = kind.map(pages).unwrap_or_default();
    // A page whose connection left the advanced mode stays only to show its pending batch: it
    // keeps its subtab while it is on screen.
    if !shown.iter().any(|(_, p)| *p == page) {
        shown.push((page.label(kind), page));
    }
    let page_key = page.key(conn);
    let body = match page {
        AdminPage::Activity => super::activity::render(app, &page_key, window, cx),
        AdminPage::Roles => super::roles::render(app, &page_key, window, cx),
        AdminPage::Tablespaces => super::tablespaces::render(app, &page_key, window, cx),
        AdminPage::Settings => super::pg_settings::render(app, &page_key, cx),
    };
    if shown.len() < 2 {
        return body;
    }
    let active = shown.iter().position(|(_, p)| *p == page).unwrap_or(0);
    let tabs = shown.iter().map(|(label, _)| Tab::new(*label)).collect();
    let picks: Vec<AdminPage> = shown.iter().map(|(_, p)| *p).collect();
    let entity = cx.entity();
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.))
        .child(tab_strip(
            "db-admin-pages",
            tabs,
            active,
            move |index, _, cx| {
                let Some(page) = picks.get(index).copied() else {
                    return;
                };
                entity.update(cx, |this, cx| this.open_db_admin(conn, page, cx));
            },
            None,
            None,
        ))
        .child(body)
        .into_any_element()
}
