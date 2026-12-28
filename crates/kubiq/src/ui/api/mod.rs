//! The API mode on screen: the explorer's section, the request tab, the APIs settings section and
//! the page the mode draws with no tab open.
//!
//! One file for each area: [`explorer`] the section, [`tab`] the tab's frame, `parts` the flush
//! rows that everything here is built of, `request` and `tables` the form, `environment` the form of an environment file, `response` the answer,
//! [`dialogs`] the one question at a time, [`settings`] the section and the page of a source. This
//! module draws. Every gesture is a method of [`AppState`] in `app/api/`.

use gpui_component::IconName;

use gpui::{
    AnyElement, ClickEvent, Context, IntoElement, KeyBinding, ParentElement, Styled, Window, div,
    point, px,
};

use crate::app::AppState;
use crate::state::MenuId;
use crate::state::api::{ApiAction, MenuOwner};
use crate::theme::{self, Family, Role};
use crate::ui::kit::{ContextItem, KubiqIcon, context_menu};
use crate::ui::{empty, mark};

pub mod dialogs;
mod environment;
pub mod explorer;
mod parts;
mod request;
mod response;
pub mod settings;
pub mod tab;
mod tables;

/// The key context of a request tab's root.
pub const CONTEXT: &str = "ApiRequest";
/// The key context of a table of names and values.
pub const TABLE_CONTEXT: &str = "ApiTable";

/// The modifier the buttons name.
const MOD: &str = if cfg!(target_os = "macos") {
    "\u{2318}"
} else {
    "Ctrl+"
};

gpui::actions!(
    kubiq_api,
    [
        /// Send the request of the tab.
        ApiSend,
        /// Stop the send that runs.
        ApiStop,
        /// Move the caret to the row above in a table.
        ApiRowUp,
        /// Move the caret to the row below in a table.
        ApiRowDown,
        /// Move the caret to the next cell, and make a row after the last one.
        ApiRowNext,
    ]
);

/// The tab's keys. Each is bound for the tab and for the field in it, for the reason
/// `ui::db::keys` gives.
pub fn key_bindings() -> Vec<KeyBinding> {
    fn tab<A: gpui::Action + Clone>(key: &'static str, action: A) -> [KeyBinding; 2] {
        [
            KeyBinding::new(key, action.clone(), Some(CONTEXT)),
            KeyBinding::new(key, action, Some("ApiRequest > Input")),
        ]
    }
    const CELL: Option<&str> = Some("ApiTable > Input");
    let mut binds = Vec::new();
    binds.extend(tab("cmd-enter", ApiSend));
    binds.extend(tab("ctrl-enter", ApiSend));
    binds.extend(tab("cmd-.", ApiStop));
    binds.extend(tab("ctrl-.", ApiStop));
    binds.push(KeyBinding::new("up", ApiRowUp, CELL));
    binds.push(KeyBinding::new("down", ApiRowDown, CELL));
    binds.push(KeyBinding::new("enter", ApiRowNext, CELL));
    binds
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
    let items = api
        .entries(&menu.owner)
        .iter()
        .enumerate()
        .map(|(at, action)| {
            if *action == ApiAction::Separator {
                return ContextItem::separator();
            }
            let item = ContextItem::new(action.label().to_string()).cursor(menu.cursor == Some(at));
            match action.chosen() {
                true => item.icon(IconName::Check),
                false => item,
            }
        })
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

/// Give the open menu its keys. The root of what holds the menu's button takes them first.
fn menu_keys(root: gpui::Div, cx: &mut Context<AppState>) -> gpui::Div {
    use gpui::InteractiveElement as _;
    root.capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
        if !event.keystroke.modifiers.modified()
            && this.api_menu_key(&event.keystroke.key, window, cx)
        {
            cx.stop_propagation();
        }
    }))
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
