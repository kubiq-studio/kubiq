//! The containers of the catalog: `Panel`, `Grid`, `Cell`, `Split`, `Scroll`, `Toolbar`, `Spacer`,
//! `Empty` and `SurfaceView`.
//!
//! **A container is measured and then arranged.** GPUI has no container query, so a `Grid` and a
//! `Split` read their own width while the frame is laid out and ask for one more frame when it
//! changed. The width is kept in the component's transient state, so a frame that moves nothing
//! asks for nothing.

use std::cell::Cell as Slot;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Bounds, Div, ElementId, InteractiveElement, IntoElement, MouseButton,
    MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, SharedString, StatefulInteractiveElement,
    Styled, canvas, div, px, relative, rems,
};
use gpui_component::{Icon, IconName, Sizable as _, Size};
use serde_json::Value;

use crate::state::a2ui::Kind;
use crate::state::a2ui::data::{self, span_at};
use crate::theme::{self, Family, Role};
use crate::ui::kit::{elided, mono, slab};

use super::registry::{Child, ExtCtx};
use super::{Flow, icons, note};

/// Where a component was in the last frame.
#[derive(Default)]
pub(super) struct Measured(Slot<Option<Bounds<Pixels>>>);

impl Measured {
    pub(super) fn bounds(&self) -> Option<Bounds<Pixels>> {
        self.0.get()
    }

    pub(super) fn width(&self) -> f32 {
        self.0.get().map_or(0.0, |at| f32::from(at.size.width))
    }

    pub(super) fn height(&self) -> f32 {
        self.0.get().map_or(0.0, |at| f32::from(at.size.height))
    }
}

/// An empty layer over a component that records its bounds, and asks for a frame when its width is
/// another one than the arrangement was made for.
pub(super) fn measure(ext: &ExtCtx) -> AnyElement {
    let (held, redraw) = (ext.remembered::<Measured>(), ext.redraw());
    canvas(
        move |bounds, window, cx| {
            let before = (held.width(), held.height());
            held.0.set(Some(bounds));
            let moved = |before: f32, now: Pixels| (before - f32::from(now)).abs() > 0.5;
            if moved(before.0, bounds.size.width) || moved(before.1, bounds.size.height) {
                // After this frame: a request made while drawing is part of the frame it is in.
                window.defer(cx, move |window, cx| redraw(window, cx));
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
    .into_any_element()
}

/// The height a component has: its own, or all of its place, or what its content needs.
pub(super) fn sized(ext: &ExtCtx, root: Div) -> Div {
    match ext.height() {
        Some(height) => root.h(px(height)).flex_none(),
        None if ext.fills() => root.flex_1().min_h(px(0.)),
        None => root,
    }
}

pub(super) fn toolbar(ext: &ExtCtx) -> AnyElement {
    let children = ext.children("children");
    let children = children.iter().map(|child| ext.place(child, Flow::Row));
    toolbar_of(children.collect(), ext.across)
}

fn toolbar_of(children: Vec<AnyElement>, across: bool) -> AnyElement {
    div()
        .flex()
        .flex_none()
        .flex_wrap()
        .when(across, |this| this.w_full())
        .items_center()
        .gap_2()
        .min_h(px(theme::scaled(40.)))
        .px_3()
        .py_1()
        .border_b(px(theme::hairline()))
        .border_color(theme::border())
        .children(children)
        .into_any_element()
}

pub(super) fn spacer(_: &ExtCtx) -> AnyElement {
    div().flex_1().into_any_element()
}

pub(super) fn panel(ext: &ExtCtx) -> AnyElement {
    let actions = ext.children("actions");
    let actions = actions.iter().map(|one| ext.place(one, Flow::Row));
    panel_of(ext, actions.collect(), ext.only_child())
}

fn panel_of(ext: &ExtCtx, actions: Vec<AnyElement>, inside: Option<AnyElement>) -> AnyElement {
    let title = ext.text("title");
    let subtitle = ext.text("subtitle");
    let icon = icons::icon(&ext.text("icon"));
    let tone = ext.tone("tone");
    let bounded = ext.height().is_some();
    let child = ext.props.get("child").and_then(Value::as_str);
    let inner = child.is_some_and(|child| ext.ctx.fills_at(child));

    let headed = !title.is_empty() || !subtitle.is_empty() || icon.is_some() || !actions.is_empty();
    let header = headed.then(|| {
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .h(px(theme::scaled(34.)))
            .pl_3()
            .pr_1p5()
            .border_b(px(theme::hairline()))
            .border_color(theme::border())
            .children(icon.map(|icon| {
                icon.with_size(Size::Small)
                    .text_color(match ext.props.contains_key("tone") {
                        true => tone.ink,
                        false => theme::text_muted(),
                    })
            }))
            .children((!title.is_empty()).then(|| {
                div()
                    .flex_none()
                    .max_w(relative(0.7))
                    .truncate()
                    .text_size(theme::font(Family::Chrome, Role::Body))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme::text())
                    .child(SharedString::from(title))
            }))
            // The subtitle gives way first, and its free room pushes the actions to the end.
            .child(match subtitle.is_empty() {
                true => div().flex_1().into_any_element(),
                false => elided(
                    ext.eid("subtitle"),
                    subtitle,
                    theme::text_muted(),
                    theme::font(Family::Chrome, Role::Meta),
                )
                .into_any_element(),
            })
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_1()
                    .children(actions),
            )
    });

    let body = div()
        .id(ext.eid("body"))
        .flex()
        .flex_col()
        .w_full()
        .min_w(px(0.))
        .when(!ext.flag("flush"), |this| this.p_3())
        .when(ext.fills() || bounded, |this| this.flex_1().min_h(px(0.)));
    let scrolls = bounded && !inner;
    sized(ext, slab(tone.edge))
        .when(ext.across, |this| this.w_full())
        .min_w(px(0.))
        .children(header)
        .children(inside.map(|inside| {
            match scrolls {
                true => crate::ui::kit::scroll_area(body.overflow_y_scroll().child(inside))
                    .into_any_element(),
                false => body.child(inside).into_any_element(),
            }
        }))
        .into_any_element()
}

pub(super) fn grid(ext: &ExtCtx) -> AnyElement {
    let columns = ext.number("columns").unwrap_or(12.0).clamp(1.0, 24.0) as u16;
    let gap = ext.number("gap").unwrap_or(12.0).clamp(0.0, 64.0) as f32;
    let width = ext.remembered::<Measured>().width() / theme::ui_scale();
    let children = ext.children("children");
    let cells = children.iter().map(|child| {
        let span = span_of(ext, child).unwrap_or(columns);
        let inside = ext.place(child, Flow::Column { definite: false });
        grid_cell(inside, span_at(width, span, columns))
    });
    let cells = cells.collect();
    grid_of(ext, cells, columns, gap)
}

fn grid_cell(inside: AnyElement, span: u16) -> AnyElement {
    div()
        .col_span(span)
        .flex()
        .flex_col()
        .min_w(px(0.))
        .child(inside)
        .into_any_element()
}

fn grid_of(ext: &ExtCtx, cells: Vec<AnyElement>, columns: u16, gap: f32) -> AnyElement {
    div()
        .relative()
        .flex_none()
        .w_full()
        .grid()
        .grid_cols(columns)
        .gap(rems(gap / theme::REM_BASE))
        .child(measure(ext))
        .children(cells)
        .into_any_element()
}

/// The `span` of a cell, read here because it is the grid that places it.
fn span_of(ext: &ExtCtx, child: &Child) -> Option<u16> {
    let Kind::Extension { props, .. } = &ext.ctx.surface.get(&child.id)?.kind else {
        return None;
    };
    let span = data::resolve(props.get("span")?, ext.ctx.model, child.scope());
    Some(data::number(&span)?.clamp(1.0, 24.0) as u16)
}

pub(super) fn cell(ext: &ExtCtx) -> AnyElement {
    cell_of(ext, ext.only_child())
}

fn cell_of(ext: &ExtCtx, inside: Option<AnyElement>) -> AnyElement {
    let root = div()
        .flex()
        .flex_col()
        .flex_1()
        .when(ext.across, |this| this.w_full())
        .min_w(px(0.));
    match ext.height() {
        Some(height) => root.flex_none().h(px(height)),
        None => root,
    }
    .children(inside)
    .into_any_element()
}

/// The least width at which two panes sit side by side.
const SPLIT_STACKS: f32 = 520.0;

#[derive(Default)]
struct SplitState {
    ratio: Slot<Option<f32>>,
    dragging: Slot<bool>,
}

pub(super) fn split(ext: &ExtCtx) -> AnyElement {
    let children = ext.children("children");
    let [first, second, ..] = children.as_slice() else {
        return note("Split needs two children");
    };
    let half = |child: &Child| {
        let definite = ext.ctx.fills_at(&child.id);
        let inside = ext.place(child, Flow::Column { definite });
        // Content with a height of its own scrolls in its pane.
        let scrolls = (!definite).then(|| ext.eid(format!("pane-{}", child.id)));
        (inside, scrolls)
    };
    let halves = [half(first), half(second)];
    split_of(ext, halves)
}

/// What one pane of a `Split` holds, and the id of its scroller when it has one.
type Half = (AnyElement, Option<ElementId>);

fn split_of(ext: &ExtCtx, [first, second]: [Half; 2]) -> AnyElement {
    let measured = ext.remembered::<Measured>();
    let state = ext.remembered::<SplitState>();
    let width = measured.width() / theme::ui_scale();
    let stacked = width > 0.0 && width < SPLIT_STACKS;
    let row = ext.text("axis") != "vertical" && !stacked;
    let given = ext.number("ratio").unwrap_or(0.5) as f32;
    let ratio = state.ratio.get().unwrap_or(given).clamp(0.1, 0.9);

    let pane = |(inside, scrolls): Half, share: f32| {
        div()
            .flex()
            .flex_col()
            .min_w(px(0.))
            .min_h(px(0.))
            .overflow_hidden()
            .flex_basis(px(0.))
            .flex_grow(share)
            .flex_shrink(1.)
            .child(match scrolls {
                None => inside,
                Some(id) => crate::ui::kit::scroll_area(
                    div()
                        .id(id)
                        .flex_1()
                        .w_full()
                        .min_h(px(0.))
                        .overflow_y_scroll()
                        .child(inside),
                )
                .into_any_element(),
            })
    };

    let grip = {
        let state = state.clone();
        div()
            .id(ext.eid("divider"))
            .flex()
            .flex_none()
            .justify_center()
            .map(|this| match row {
                true => this.w(px(7.)).h_full().cursor_col_resize(),
                false => this.h(px(7.)).w_full().flex_col().cursor_row_resize(),
            })
            .hover(|this| this.bg(theme::hover()))
            .child(div().bg(theme::border()).map(|this| match row {
                true => this.w(px(theme::hairline())).h_full(),
                false => this.h(px(theme::hairline())).w_full(),
            }))
            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                state.dragging.set(true);
                cx.stop_propagation();
            })
    };

    // The pointer leaves the divider while it drags it, so the moves are heard from the window.
    let drag = {
        let (state, measured, redraw) = (state.clone(), measured.clone(), ext.redraw());
        canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                if !state.dragging.get() {
                    return;
                }
                let held = state.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, _, window, cx| {
                    let Some(at) = measured.bounds().filter(|_| held.dragging.get()) else {
                        return;
                    };
                    if event.pressed_button != Some(MouseButton::Left) {
                        held.dragging.set(false);
                        return;
                    }
                    let along = match row {
                        true => (event.position.x - at.origin.x) / at.size.width,
                        false => (event.position.y - at.origin.y) / at.size.height,
                    };
                    held.ratio.set(Some(along.clamp(0.1, 0.9)));
                    redraw(window, cx);
                });
                let held = state.clone();
                window.on_mouse_event(move |_: &MouseUpEvent, _, _, _| held.dragging.set(false));
            },
        )
        .absolute()
        .size_0()
    };

    div()
        .relative()
        .flex()
        .flex_1()
        .when(ext.across, |this| this.w_full())
        .min_w(px(0.))
        // In a place with no height of its own two panes still need some.
        .min_h(px(theme::scaled(160.)))
        .when(!row, |this| this.flex_col())
        .child(measure(ext))
        .child(pane(first, ratio))
        .child(grip)
        .child(pane(second, 1.0 - ratio))
        .child(drag)
        .into_any_element()
}

pub(super) fn scroll(ext: &ExtCtx) -> AnyElement {
    scroll_of(ext, ext.only_child())
}

fn scroll_of(ext: &ExtCtx, inside: Option<AnyElement>) -> AnyElement {
    crate::ui::kit::scroll_area(
        sized(ext, div())
            .id(ext.eid("scroll"))
            .when(ext.across, |this| this.w_full())
            .min_w(px(0.))
            .when(!ext.flag("flush"), |this| this.p_3())
            .overflow_y_scroll()
            .children(inside),
    )
    .into_any_element()
}

pub(super) fn empty(ext: &ExtCtx) -> AnyElement {
    let child = ext.props.get("child").and_then(Value::as_str);
    empty_of(ext, child.map(|child| ext.child(child)))
}

fn empty_of(ext: &ExtCtx, inside: Option<AnyElement>) -> AnyElement {
    let icon = ext.text("icon");
    vacant(
        icons::icon(&icon),
        ext.text("title"),
        ext.text("text"),
        inside,
    )
    .when(ext.fills(), |this| this.flex_1())
    .when(ext.across, |this| this.w_full())
    .into_any_element()
}

/// What a place with nothing in it says: an icon, what is missing, and what to do about it.
pub(super) fn vacant(
    icon: Option<Icon>,
    title: String,
    text: String,
    child: Option<AnyElement>,
) -> Div {
    div()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap_2()
        .px_4()
        .py_6()
        .children(icon.map(|icon| {
            icon.with_size(Size::Size(theme::icon_lg()))
                .text_color(theme::text_faint())
        }))
        .children((!title.is_empty()).then(|| {
            div()
                .text_size(theme::font(Family::Chrome, Role::Body))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme::text())
                .child(SharedString::from(title))
        }))
        .children((!text.is_empty()).then(|| {
            div()
                .max_w(px(theme::scaled(360.)))
                .text_center()
                .text_size(theme::font(Family::Chrome, Role::Body))
                .text_color(theme::text_muted())
                .child(SharedString::from(text))
        }))
        .children(child)
}

pub(super) fn surface(ext: &ExtCtx) -> AnyElement {
    let id = ext.text("surface");
    let inner = match ext.ctx.embed {
        Some(embed) if !id.is_empty() => embed(&id, ext.key),
        _ => no_surface(&id),
    };
    surface_of(ext, inner)
}

/// The host has no surfaces but this one. The place it would take is still kept.
fn no_surface(id: &str) -> AnyElement {
    slab(theme::border())
        .flex_1()
        .items_center()
        .justify_center()
        .gap_1()
        .p_3()
        .child(
            Icon::new(IconName::Frame)
                .with_size(Size::Small)
                .text_color(theme::text_faint()),
        )
        .child(mono(format!("surface: {id}"), theme::text_faint()))
        .into_any_element()
}

fn surface_of(ext: &ExtCtx, inner: AnyElement) -> AnyElement {
    sized(ext, div().flex().flex_col())
        .when(ext.across, |this| this.w_full())
        .min_w(px(0.))
        .overflow_hidden()
        .child(inner)
        .into_any_element()
}
