//! Storage mode on screen: the explorer section, a listing tab, the Storage settings section and
//! the page the mode draws when no listing is open.
//!
//! One file per screen: [`explorer`] the explorer's section, [`listing`] a centre tab, [`preview`]
//! the bottom panel that shows the selected object,
//! [`settings`] the section's list and [`settings::conn_form`] its drill-in form. **No driver id is
//! named here**: every screen reads the driver's `DriverSpec` (`caps`, `fields`, `auth`).

use gpui::{AnyElement, Context, IntoElement, Styled, Window, div, px};

use crate::app::AppState;
use crate::theme;
use crate::ui::kit::KubiqIcon;
use crate::ui::{empty, mark};

pub mod explorer;
pub mod listing;
pub mod preview;
pub mod settings;

/// The centre with no listing open: the explorer is what opens one.
pub fn centre(app: &AppState, _window: &mut Window, cx: &mut Context<AppState>) -> AnyElement {
    let open = app
        .store(cx)
        .is_some_and(|store| !store.listings.is_empty());
    if open {
        // The frame between a tab opening and the dock settling its panel.
        return div()
            .flex()
            .flex_1()
            .min_h(px(0.))
            .bg(theme::app_bg())
            .into_any_element();
    }
    mark::backdrop(
        app,
        empty::empty_page(
            "No folder open",
            "Pick a bucket, a container or a folder in the Storage explorer on the left.",
            KubiqIcon::ModeStorage,
            None,
        )
        .into_any_element(),
        cx,
    )
}
