//! The titlebar's chevron menus that the window paints over everything.
//!
//! The overflow chevron beside Settings is not here any more: it is the More button of the
//! titlebar's right strip (`ui::titlebar`, `kit::ToolStrip`), and the strip draws its panel. The
//! panel's fixed rows are still data, `ui::menus::overflow`, through the `ext::menu` container.
//!
//! What stays is the remote-host chevron's menu, painted over the window for the reason
//! [`super::new_pane_menu`] is: the titlebar does not name `AppState` beyond what it already reads.

use gpui::{Context, IntoElement, Window, div};

use crate::app::AppState;
use crate::ext::ids;
use crate::ui::menus;

/// Draw the open remote-host menu (the chevron beside the titlebar's connect button), or nothing.
pub fn remote_overlay(
    app: &AppState,
    _window: &mut Window,
    cx: &mut Context<AppState>,
) -> impl IntoElement {
    let Some(at) = app.workbench.remote_menu else {
        return div().into_any_element();
    };
    menus::overlay(
        &cx.entity(),
        "remote-menu",
        at,
        menus::entries(ids::MENU_REMOTE, app, cx),
        |this, _, cx| this.dismiss_remote_menu(cx),
    )
}
