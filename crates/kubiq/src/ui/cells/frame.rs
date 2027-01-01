//! The pieces a cell document's rows and header are made of: the cell's box, its chevron, a
//! result's box, the toolbar buttons, a prose section with its hover toolbar, the running
//! indicator and the notice. Both viewers build their rows from these, so they look the same.

use std::rc::Rc;
use std::time::Duration;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Context, Div, ElementId, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Stateful, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use gpui_component::{Icon, IconName, Sizable as _, Size};

use super::page::{Key, page};
use crate::app::AppState;
use crate::theme::{self, Family, Role};
use crate::ui::{eid, handler, kit};

/// An icon button that acts alone, also on a clickable header (a result's).
pub fn button(
    id: ElementId,
    icon: impl Into<Icon>,
    tip: &'static str,
    enabled: bool,
    cx: &mut Context<AppState>,
    f: impl Fn(&mut AppState, &mut Window, &mut Context<AppState>) + 'static,
) -> AnyElement {
    let entity = cx.entity();
    let f = Rc::new(f);
    let icon: Icon = icon.into();
    kit::icon_button_if(id, icon, tip, enabled, move |_, window, cx| {
        cx.stop_propagation();
        let f = f.clone();
        handler(&entity, move |this, window, cx| f(this, window, cx))(window, cx)
    })
    .into_any_element()
}

/// The `⋯` of a section. `open` gets where the pointer went down, for the menu's place.
pub fn more_button(
    id: ElementId,
    cx: &mut Context<AppState>,
    open: impl Fn((f32, f32), &mut Context<AppState>) + 'static,
) -> AnyElement {
    let entity = cx.entity();
    let open = Rc::new(open);
    kit::icon_button_if(
        id,
        IconName::EllipsisVertical,
        "More",
        true,
        move |event, window, cx| {
            let at = event.position();
            let at: (f32, f32) = (at.x.into(), at.y.into());
            let open = open.clone();
            handler(&entity, move |_this, _w, cx| {
                open(at, cx);
                cx.notify();
            })(window, cx)
        },
    )
    .into_any_element()
}

/// The chevron that collapses a cell to its header line.
pub fn chevron(
    id: ElementId,
    shut: bool,
    cx: &mut Context<AppState>,
    toggle: impl Fn(&mut Context<AppState>) + 'static,
) -> AnyElement {
    let entity = cx.entity();
    let toggle = Rc::new(toggle);
    div()
        .id(id)
        .flex_none()
        .cursor_pointer()
        .child(
            Icon::new(if shut {
                IconName::ChevronRight
            } else {
                IconName::ChevronDown
            })
            .with_size(Size::XSmall)
            .text_color(theme::text_faint()),
        )
        .tooltip(move |window, cx| {
            gpui_component::tooltip::Tooltip::new(if shut { "Expand" } else { "Collapse" })
                .build(window, cx)
        })
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            let toggle = toggle.clone();
            handler(&entity, move |_this, _w, cx| {
                toggle(cx);
                cx.notify();
            })(window, cx)
        })
        .into_any_element()
}

/// The first line of a cell, before anything is on it.
pub fn title_row() -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .text_size(theme::font(Family::Chrome, Role::Label))
}

/// A cell's container: one framed box holding its source and its results. `on_cell` is the
/// keyboard's place on the cell itself, not on one of its results.
pub fn cell_box(
    id: ElementId,
    selected: bool,
    on_cell: bool,
    body: AnyElement,
    cx: &mut Context<AppState>,
    select: impl Fn(&mut Context<AppState>) + 'static,
) -> AnyElement {
    let entity = cx.entity();
    let select = Rc::new(select);
    let edge = if selected {
        theme::accent()
    } else {
        theme::border()
    };
    kit::slab(edge)
        .id(id)
        .w_full()
        .pl_2()
        .py_1()
        .when(on_cell, |d| d.bg(theme::hover()))
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            let select = select.clone();
            handler(&entity, move |_this, _w, cx| {
                select(cx);
                cx.notify();
            })(window, cx)
        })
        .child(body)
        .into_any_element()
}

/// A result's header line, like the chat's tool-box header: one 24px row, Label text, an XSmall
/// chevron, what it is, and its facts. A click opens or shuts the result.
pub fn result_head(
    id: ElementId,
    open: bool,
    label: AnyElement,
    facts: (ElementId, String),
    cx: &mut Context<AppState>,
    toggle: impl Fn(&mut AppState, &mut Context<AppState>) + 'static,
) -> Stateful<Div> {
    let entity = cx.entity();
    let toggle = Rc::new(toggle);
    div()
        .id(id)
        .min_h_6()
        .flex()
        .items_center()
        .gap_2()
        .cursor_pointer()
        .hover(|s| s.bg(theme::hover()))
        .child(
            Icon::new(if open {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            })
            .with_size(Size::XSmall)
            .text_color(theme::text_faint()),
        )
        .child(
            div()
                .flex_none()
                .font_family(theme::MONO_FONT)
                .text_size(theme::font(Family::Chrome, Role::Label))
                .child(label),
        )
        .child(
            div().flex_1().min_w(px(0.)).child(
                kit::elided(
                    facts.0,
                    facts.1,
                    theme::text_muted(),
                    theme::font(Family::Chrome, Role::Label),
                )
                .font_family(theme::MONO_FONT),
            ),
        )
        .on_click(move |_, window, cx| {
            let toggle = toggle.clone();
            handler(&entity, move |this, _w, cx| {
                toggle(this, cx);
                cx.notify();
            })(window, cx)
        })
}

/// A result's box, indented one spacing step inside the cell: it belongs to the cell, apart from
/// its source. The right edge stays the cell's. `picked` is the result the keys stand on.
pub fn result_box(tone: gpui::Rgba, picked: bool, head: impl IntoElement) -> Div {
    div()
        .ml_3()
        .pl_2()
        .pr_1()
        .py_1()
        .flex()
        .flex_col()
        .gap_1()
        .bg(if picked {
            theme::selected()
        } else {
            theme::surface()
        })
        .border_l_2()
        .border_color(theme::fade(tone, 0.5))
        .child(head)
}

/// The group every prose section's toolbar is shown by: the pointer anywhere on it shows it.
const SECTION: &str = "cells-section";

/// A Markdown section with its toolbar at the right, shown while the pointer is on the section or
/// `pinned` (its menu is open, the keyboard is on it).
pub fn prose_row(
    id: ElementId,
    edge: Option<gpui::Rgba>,
    pinned: bool,
    rendered: AnyElement,
    tools: Vec<AnyElement>,
) -> Stateful<Div> {
    div()
        .id(id)
        .group(SECTION)
        .w_full()
        .pl_2()
        .flex()
        .items_start()
        .gap_1()
        .border_l_2()
        .border_color(edge.unwrap_or_else(theme::pane_bg))
        .when(edge.is_none(), |d| {
            d.hover(|s| s.border_color(theme::border()))
        })
        .child(div().flex_1().min_w(px(0.)).child(rendered))
        .child(
            div()
                .flex()
                .flex_none()
                .when(!pinned, |d| {
                    d.opacity(0.).group_hover(SECTION, |s| s.opacity(1.))
                })
                .children(tools),
        )
}

/// A label that jumps to the cell it names.
pub fn jump_label(
    key: &Key,
    id: ElementId,
    target: &str,
    text: String,
    colour: gpui::Rgba,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let (entity, k, t) = (cx.entity(), key.clone(), target.to_string());
    div()
        .id(id)
        .flex_none()
        .text_color(colour)
        .cursor_pointer()
        .hover(|s| s.underline())
        .child(text)
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            let (k, t) = (k.clone(), t.clone());
            handler(&entity, move |_this, _w, cx| {
                page(cx, &k).jump = Some(t.clone());
                cx.notify();
            })(window, cx)
        })
        .into_any_element()
}

/// The header's rows: a tinted band with a coloured edge.
pub fn band(text: String, colour: gpui::Rgba, soft: gpui::Rgba) -> Div {
    kit::slab(colour)
        .w_full()
        .px_2()
        .py_1()
        .bg(soft)
        .text_size(theme::font(Family::Chrome, Role::Body))
        .child(text)
}

/// The header's notice: its words and ×.
pub fn notice(
    id: ElementId,
    edge: gpui::Rgba,
    soft: gpui::Rgba,
    words: AnyElement,
    cx: &mut Context<AppState>,
    dismiss: impl Fn(&mut Context<AppState>) + 'static,
) -> AnyElement {
    kit::slab(edge)
        .w_full()
        .flex_row()
        .items_center()
        .gap_2()
        .pl_2()
        .bg(soft)
        .text_size(theme::font(Family::Chrome, Role::Body))
        .child(words)
        .child(button(
            id,
            IconName::Close,
            "Dismiss",
            true,
            cx,
            move |_this, _w, cx| dismiss(cx),
        ))
        .into_any_element()
}

/// `0:07`, `12:30`, `1:02:09`.
pub fn clock(secs: u64) -> String {
    if secs >= 3600 {
        format!("{}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60)
    } else {
        format!("{}:{:02}", secs / 60, secs % 60)
    }
}

/// While cells run: a dot in the running colour, the cell (or `3 running`) and how long the oldest
/// has run. A click jumps to a running cell and selects it, the next one on each click. A timer
/// draws the header again each second, so the time moves while a cell prints nothing. `running`
/// is each running cell: what the jump takes, and what it is called.
pub fn running_indicator(
    key: &Key,
    running: Vec<(String, String)>,
    elapsed: Option<Duration>,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let label = match running.as_slice() {
        [(_, name)] => name.clone(),
        many => format!("{} running", many.len()),
    };
    // One tick at a time: the timer redraws, and the next draw starts the next.
    if elapsed.is_some() && !std::mem::replace(&mut page(cx, key).ticking, true) {
        let k = key.clone();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            this.update(cx, |_this, cx| {
                page(cx, &k).ticking = false;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
    let tip = if running.len() == 1 {
        "Go to the running cell".to_string()
    } else {
        format!(
            "Go to the next running cell: {}",
            running
                .iter()
                .map(|(_, name)| name.clone())
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    let cells: Vec<String> = running.into_iter().map(|(c, _)| c).collect();
    let (entity, k) = (cx.entity(), key.clone());
    div()
        .id(eid("cells-running", &key.1))
        .flex()
        .items_center()
        .gap_1p5()
        .px_1()
        .cursor_pointer()
        .hover(|s| s.bg(theme::hover()))
        .text_size(theme::font(Family::Chrome, Role::Label))
        .text_color(theme::info())
        .child(
            div()
                .size(px(7.))
                .flex_none()
                .rounded_full()
                .bg(theme::info()),
        )
        .child(div().font_family(theme::MONO_FONT).child(label))
        .children(elapsed.map(|e| {
            div()
                .font_family(theme::MONO_FONT)
                .text_color(theme::text_muted())
                .child(clock(e.as_secs()))
        }))
        .tooltip(move |window, cx| {
            gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
        })
        .on_click(move |_, window, cx| {
            let (k, cells) = (k.clone(), cells.clone());
            handler(&entity, move |_this, _w, cx| {
                // The link jump: scrolls the list to the cell's row and selects it.
                let tab = page(cx, &k);
                let at = tab.running_at % cells.len().max(1);
                tab.running_at = at + 1;
                tab.jump = cells.get(at).cloned();
                cx.notify();
            })(window, cx)
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::clock;

    #[test]
    fn a_long_run_shows_its_hours() {
        assert_eq!(clock(7), "0:07");
        assert_eq!(clock(750), "12:30");
        assert_eq!(clock(3729), "1:02:09");
    }
}
