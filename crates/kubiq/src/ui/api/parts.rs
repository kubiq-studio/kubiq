//! The flush rows of the API mode. A control takes the full height of its row and touches the next
//! one: a hairline separates them, and no margin does ("Chrome is flush", `ui-and-design.md`).
//! Every control here is a tab stop, and Enter or Space presses it.

use std::rc::Rc;

use gpui::{
    AnyElement, App, ClickEvent, Context, Div, ElementId, Entity, Focusable as _,
    InteractiveElement, IntoElement, ParentElement, Pixels, Rgba, SharedString, Stateful,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::input::{Input, InputState};
use gpui_component::{Icon, IconName, Sizable as _, Size};

use super::at;
use crate::app::AppState;
use crate::state::api::MenuOwner;
use crate::theme::{self, Family, Role};
use crate::ui::kit::{ghost_button_if, icon_button_if};

/// The height of every row, at the window's scale.
pub(super) fn height() -> Pixels {
    px(theme::scaled(28.0))
}

/// One row, with the line under it.
pub(super) fn line() -> Div {
    div()
        .h(height())
        .w_full()
        .flex()
        .flex_none()
        .items_center()
        .border_b(px(theme::hairline()))
        .border_color(theme::border())
}

/// A row of controls.
pub(super) fn bar() -> Div {
    line().bg(theme::pane_bg())
}

/// The line between two controls of a row.
pub(super) fn rule() -> Div {
    div()
        .w(px(theme::hairline()))
        .h_full()
        .flex_none()
        .bg(theme::border())
}

/// Make a control a tab stop that shows when the keyboard is on it.
pub(super) fn stop(control: Stateful<Div>) -> Stateful<Div> {
    control
        .tab_index(0)
        .focus_visible(|this| this.bg(theme::accent_soft()))
}

/// A square icon button of the row's height.
pub(super) fn icon_action(
    id: impl Into<ElementId>,
    icon: impl Into<Icon>,
    tip: impl Into<SharedString>,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let button = icon_button_if(id, icon, tip, enabled, on_click)
        .h_full()
        .w(height());
    match enabled {
        true => stop(button),
        false => button,
    }
}

/// A button with a word, of the row's height.
pub(super) fn text_action(
    id: impl Into<ElementId>,
    icon: Option<IconName>,
    label: impl Into<SharedString>,
    enabled: bool,
    reason: impl Into<SharedString>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let button = ghost_button_if(id, icon, label, enabled, reason, on_click).h_full();
    match enabled {
        true => stop(button),
        false => button,
    }
}

/// A value that opens a menu of the others.
pub(super) fn picker(
    id: &'static str,
    label: impl Into<SharedString>,
    ink: Rgba,
    tip: &'static str,
    owner: MenuOwner,
    cx: &mut Context<AppState>,
) -> Stateful<Div> {
    stop(div().id(id))
        .h_full()
        .px_2()
        .flex()
        .flex_none()
        .items_center()
        .gap_1()
        .max_w(px(theme::scaled(180.0)))
        .cursor_pointer()
        .hover(|this| this.bg(theme::hover()))
        .child(
            div()
                .min_w(px(0.))
                .truncate()
                .text_size(theme::font(Family::Chrome, Role::Body))
                .text_color(ink)
                .child(label.into()),
        )
        .child(
            Icon::new(IconName::ChevronDown)
                .with_size(Size::Size(theme::icon_sm()))
                .text_color(theme::text_faint()),
        )
        .tooltip(move |window, cx| gpui_component::tooltip::Tooltip::new(tip).build(window, cx))
        .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
            this.open_api_menu(owner.clone(), at(event), cx)
        }))
}

/// Subtabs, or the two sides of a switch. The one on screen has the accent under it.
pub(super) fn subtabs(
    id: &'static str,
    labels: Vec<String>,
    active: usize,
    on_pick: impl Fn(usize, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let pick = Rc::new(on_pick);
    div()
        .h_full()
        .flex()
        .flex_none()
        .children(labels.into_iter().enumerate().map(|(ix, label)| {
            let (on, pick) = (ix == active, pick.clone());
            stop(div().id((id, ix)))
                .h_full()
                .px_2p5()
                .flex()
                .flex_none()
                .items_center()
                .border_b(px(theme::accent_edge()))
                .border_color(match on {
                    true => theme::accent(),
                    false => gpui::transparent_black().into(),
                })
                .text_size(theme::font(Family::Chrome, Role::Body))
                .text_color(match on {
                    true => theme::text(),
                    false => theme::text_muted(),
                })
                .cursor_pointer()
                .hover(|this| this.text_color(theme::text()))
                .child(label)
                .on_click(move |_, window, cx| pick(ix, window, cx))
        }))
        .into_any_element()
}

/// A text input that fills its cell, with no frame of its own. The cell shows the focus.
pub(super) fn input(
    id: impl Into<ElementId>,
    input: &Entity<InputState>,
    window: &Window,
    cx: &App,
    build: impl FnOnce(Input) -> Input,
) -> Stateful<Div> {
    let focused = input.read(cx).focus_handle(cx).is_focused(window);
    div()
        .id(id)
        .h_full()
        .flex()
        .flex_1()
        .min_w(px(0.))
        .items_center()
        .when(focused, |this| this.bg(theme::accent_soft()))
        .child(build(
            Input::new(input)
                .appearance(false)
                .font_family(theme::MONO_FONT)
                .text_size(theme::font(Family::Content, Role::Dense)),
        ))
}

/// The first cell of a form row: what the row holds.
pub(super) fn label(text: &str) -> Div {
    div()
        .h_full()
        .flex()
        .flex_none()
        .items_center()
        .w(px(theme::scaled(110.0)))
        .px_2p5()
        .border_r(px(theme::hairline()))
        .border_color(theme::border())
        .text_size(theme::font(Family::Chrome, Role::Label))
        .text_color(theme::text_muted())
        .child(text.to_string())
}
