//! The API mode on screen: the explorer's section, the request tab, the APIs settings section and
//! the page the mode draws with no tab open.
//!
//! One file for each area: [`explorer`] the section, [`tab`] the tab's frame, `request` and
//! `tables` its form, `environment` the form of an environment file, `response` the answer,
//! [`dialogs`] the one question at a time, [`settings`] the section and the page of a source. This
//! module draws. Every gesture is a method of [`AppState`] in `app/api/`.

use gpui::{
    AnyElement, ClickEvent, Context, IntoElement, KeyBinding, ParentElement, Styled, Window, div,
    point, px,
};

use crate::app::AppState;
use crate::state::MenuId;
use crate::state::api::MenuOwner;
use crate::theme::{self, Family, Role};
use crate::ui::kit::{ContextItem, KubiqIcon, context_menu};
use crate::ui::{empty, mark};

pub mod dialogs;
mod environment;
pub mod explorer;
mod request;
mod response;
pub mod settings;
pub mod tab;
mod tables;

/// The key context of a request tab's root.
pub const CONTEXT: &str = "ApiRequest";

gpui::actions!(
    kubiq_api,
    [
        /// Send the request of the tab, or cancel the send that runs.
        ApiSend,
    ]
);

/// The tab's keys. Each is bound for the tab and for the field in it, for the reason
/// `ui::db::keys` gives.
pub fn key_bindings() -> Vec<KeyBinding> {
    ["cmd-enter", "ctrl-enter"]
        .into_iter()
        .flat_map(|key| {
            [
                KeyBinding::new(key, ApiSend, Some(CONTEXT)),
                KeyBinding::new(key, ApiSend, Some("ApiRequest > Input")),
            ]
        })
        .collect()
}

/// The centre with no tab open: the explorer is what opens one.
pub fn centre(app: &AppState, _window: &mut Window, cx: &mut Context<AppState>) -> AnyElement {
    if app.api(cx).is_some_and(|api| !api.tabs.is_empty()) {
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
            "No request open",
            "Pick a request in the API explorer on the left, or make one with +.",
            KubiqIcon::ModeApi,
            None,
        )
        .into_any_element(),
        cx,
    )
}

/// Where a press happened, for the menu it opens.
fn at(event: &ClickEvent) -> (f32, f32) {
    let at = event.position();
    (f32::from(at.x), f32::from(at.y))
}

/// The open menu, when `mine` says it belongs to the caller.
fn menu(
    app: &AppState,
    mine: impl Fn(&MenuOwner) -> bool,
    cx: &mut Context<AppState>,
) -> Option<AnyElement> {
    if app.workbench.open_menu != Some(MenuId::Api) {
        return None;
    }
    let api = app.api(cx)?;
    let menu = api.menu.as_ref().filter(|menu| mine(&menu.owner))?;
    let epoch = menu.epoch;
    let items = menu
        .owner
        .entries(!api.sources.is_empty())
        .iter()
        .map(|action| ContextItem::new(action.label()))
        .collect();
    Some(
        context_menu(
            "api-menu",
            point(px(menu.at.0), px(menu.at.1)),
            items,
            crate::ui::indexed(&cx.entity(), |this, index, window, cx| {
                this.pick_api_action(index, window, cx);
            }),
            crate::ui::handler(&cx.entity(), move |this, _, cx| {
                this.dismiss_api_menu(epoch, cx)
            }),
        )
        .into_any_element(),
    )
}

/// A method in its own colour, in the text's font.
fn method_mark(method: &str) -> gpui::Div {
    div()
        .flex_none()
        .font_family(theme::MONO_FONT)
        .text_size(theme::font(Family::Content, Role::Micro))
        .text_color(theme::api_method(method))
        .child(method.to_string())
}

/// A quiet line of text.
fn quiet(text: impl Into<gpui::SharedString>) -> gpui::Div {
    div()
        .text_size(theme::font(Family::Chrome, Role::Meta))
        .text_color(theme::text_faint())
        .child(text.into())
}
