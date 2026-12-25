//! `Steps`: a plan with its progress.

use std::cell::Cell;

use crate::state::a2ui::data;
use crate::theme::{self, Role};
use crate::ui::a2ui::registry::ExtCtx;
use crate::ui::kit::meter;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Div, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement,
    Styled, canvas, div, px,
};
use serde_json::{Value, json};

use super::DRAWN;
use super::parts::{
    State, clip, context, field, fixed, id, left_out, line, rail, row, small, title, wrapped,
};

/// The least width of one step beside others, in pixels of the UI scale. With less, the steps go
/// under each other.
const BESIDE: f32 = 96.;

/// How wide the steps were in the last frame.
#[derive(Default)]
struct Width(Cell<f32>);

fn measure(ext: &ExtCtx) -> AnyElement {
    let (held, redraw) = (ext.remembered::<Width>(), ext.redraw());
    canvas(
        move |bounds, window, cx| {
            let now = f32::from(bounds.size.width);
            if (held.0.replace(now) - now).abs() > 0.5 {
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

/// The first step to draw. A long plan shows what goes on now, with a few steps before it.
pub fn first(states: &[State]) -> usize {
    let now = states
        .iter()
        .position(|state| matches!(state, State::Active | State::Waiting | State::Failed));
    let last = states.len().saturating_sub(DRAWN);
    now.map_or(last, |now| now.saturating_sub(5).min(last))
}

pub fn draw(ext: &ExtCtx) -> AnyElement {
    let items = ext.value("items");
    let items = items.as_array().map(Vec::as_slice).unwrap_or_default();
    let states: Vec<State> = items
        .iter()
        .map(|item| State::named(&field(item, "state")))
        .collect();
    if items.is_empty() {
        return small("no steps", theme::text_faint(), Role::Meta).into_any_element();
    }
    let from = first(&states);
    let to = items.len().min(from + DRAWN);
    let over = states
        .iter()
        .filter(|state| matches!(state, State::Done | State::Skipped))
        .count();
    let failed = states.contains(&State::Failed);

    let width = ext.remembered::<Width>().0.get() / theme::ui_scale();
    let asked = ext.text("axis") == "horizontal";
    let beside = asked && (width == 0.0 || width >= BESIDE * (to - from) as f32);

    let selected = data::text(&ext.held("selected"));
    let steps = (from..to).map(|index| {
        let item = &items[index];
        let (state, last) = (states[index], index + 1 == items.len());
        let chosen = !selected.is_empty() && selected == id(item, index);
        let step = match beside {
            true => across(ext, item, index, state, last),
            false => down(ext, item, index, state, last),
        };
        press(ext, step, item, index, chosen)
    });

    let count = items.len();
    let barred = ext.value("progress").as_bool() != Some(false);
    div()
        .relative()
        .flex()
        .flex_col()
        .when(ext.across, |this| this.w_full())
        .when(ext.fills(), |this| this.flex_1())
        .min_w(px(0.))
        .max_w_full()
        .gap_2()
        .children(asked.then(|| measure(ext)))
        .children(barred.then(|| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_2()
                .child(div().flex_1().min_w(px(0.)).child(meter(
                    over as f32 / count as f32,
                    match failed {
                        true => theme::danger(),
                        false if over == count => theme::success(),
                        false => theme::accent(),
                    },
                )))
                .child(
                    fixed(
                        format!("{over} / {count}"),
                        theme::text_muted(),
                        Role::Micro,
                    )
                    .flex_none(),
                )
        }))
        .children(left_out(from, "earlier steps"))
        .child(match beside {
            true => div().flex().w_full().min_w(px(0.)).children(steps),
            false => div().flex().flex_col().min_w(px(0.)).children(steps),
        })
        .children(left_out(count - to, "more steps"))
        .into_any_element()
}

/// A step a person can choose, when the script asked for it.
fn press(ext: &ExtCtx, step: Div, item: &Value, index: usize, chosen: bool) -> AnyElement {
    let step = step.when(chosen, |this| this.bg(theme::accent_soft()));
    if !ext.props.contains_key("selected") && !ext.props.contains_key("onSelect") {
        return step.into_any_element();
    }
    let (hold, event) = (ext.hold("selected"), ext.event("onSelect"));
    let (item, id) = (item.clone(), id(item, index));
    step.id(ext.eid(format!("step-{index}")))
        .cursor_pointer()
        .hover(|this| this.bg(theme::hover()))
        .on_click(move |_, window, cx| {
            hold(json!(id), window, cx);
            if let Some(event) = &event {
                let extra = context([("id", json!(id)), ("step", item.clone())]);
                event(extra, window, cx);
            }
        })
        .into_any_element()
}

/// The words of a step. What is over or not begun steps back behind what goes on.
fn ink(state: State) -> gpui::Rgba {
    match state {
        State::Active | State::Failed => theme::text(),
        State::Done | State::Waiting => theme::text_muted(),
        State::Skipped => theme::text_faint(),
    }
}

/// The line from a step to the next one.
fn link(state: State) -> gpui::Rgba {
    match state {
        State::Done => theme::fade(theme::success(), 0.5),
        _ => theme::border(),
    }
}

fn down(ext: &ExtCtx, item: &Value, index: usize, state: State, last: bool) -> Div {
    let mark = state.mark(ext.eid(format!("mark-{index}")));
    let (detail, time) = (
        clip(&field(item, "detail"), 600),
        line(&field(item, "time")),
    );
    div()
        .flex()
        .w_full()
        .min_w(px(0.))
        .gap_2()
        .px_1()
        .child(rail(mark, (!last).then(|| link(state))))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w(px(0.))
                .when(!last, |this| this.pb_2())
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .line_height(row())
                        .child(wrapped(title(item), ink(state), Role::Body, 2).flex_1())
                        .children((!time.is_empty()).then(|| {
                            fixed(time, theme::text_faint(), Role::Micro)
                                .flex_none()
                                .max_w(px(theme::scaled(90.)))
                        })),
                )
                .children(
                    (!detail.is_empty()).then(|| wrapped(detail, detail_ink(state), Role::Meta, 3)),
                ),
        )
}

/// Why a step failed is the one detail that has to be seen.
fn detail_ink(state: State) -> gpui::Rgba {
    match state {
        State::Failed => theme::danger(),
        State::Active => theme::text_muted(),
        _ => theme::text_faint(),
    }
}

fn across(ext: &ExtCtx, item: &Value, index: usize, state: State, last: bool) -> Div {
    let mark = state.mark(ext.eid(format!("mark-{index}")));
    let words = [field(item, "detail"), field(item, "time")];
    let below = words
        .iter()
        .map(|word| line(word))
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" \u{b7} ");
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w(px(0.))
        .p_1()
        .child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .h(row())
                .child(div().flex().flex_none().child(mark))
                .children((!last).then(|| div().flex_1().h(px(theme::hairline())).bg(link(state)))),
        )
        .child(
            div()
                .pr_2()
                .child(wrapped(title(item), ink(state), Role::Body, 2))
                .children(
                    (!below.is_empty()).then(|| wrapped(below, detail_ink(state), Role::Meta, 2)),
                ),
        )
}
