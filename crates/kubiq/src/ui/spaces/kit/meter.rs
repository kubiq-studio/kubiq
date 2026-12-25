//! `Meter`: one bar out of several parts. `Callout`: a message that needs attention.

use crate::state::a2ui::{Kind, chart, data};
use crate::theme::{self, Role};
use crate::ui::a2ui::registry::ExtCtx;
use crate::ui::a2ui::tone::{self, tone};
use crate::ui::kit::slab;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Div, FontWeight, IntoElement, ParentElement, Rgba, SharedString, Styled, div, px,
    relative,
};
use serde_json::Value;

use super::parts::{clip, field, fixed, font, icon, line, prop, row, small};

/// The most parts a meter tells apart. The others are one part at its end.
pub const PARTS: usize = 12;

#[derive(Debug, PartialEq)]
pub struct Part {
    pub label: String,
    pub value: f64,
    tone: String,
}

/// The parts of a meter, and how many of them the last one stands for. No part is less than nothing.
pub fn parts(items: &Value) -> (Vec<Part>, usize) {
    let items = items.as_array().map(Vec::as_slice).unwrap_or_default();
    let value = |item: &Value| {
        let value = item.get("value").and_then(data::number);
        value.unwrap_or(0.0).max(0.0)
    };
    let own = match items.len() > PARTS {
        true => PARTS - 1,
        false => items.len(),
    };
    let mut parts: Vec<Part> = items[..own]
        .iter()
        .map(|item| Part {
            label: line(&field(item, "label")),
            value: value(item),
            tone: field(item, "tone"),
        })
        .collect();
    let more = items.len() - own;
    if more > 0 {
        parts.push(Part {
            label: format!("{more} more"),
            value: items[own..].iter().map(value).sum(),
            tone: "muted".to_string(),
        });
    }
    (parts, more)
}

fn ink(part: &Part, index: usize) -> Rgba {
    match part.tone.as_str() {
        "" => tone::series(index),
        "muted" => theme::text_faint(),
        named => tone(named).ink,
    }
}

pub fn draw(ext: &ExtCtx) -> AnyElement {
    let (parts, _) = parts(&ext.value("items"));
    let unit = line(&ext.text("unit"));
    let used: f64 = parts.iter().map(|part| part.value).sum();
    let max = ext.number("max").filter(|max| *max > 0.0);
    // Over its limit the bar is full, and the part over it is still in its place.
    let whole = max.unwrap_or(used).max(used);
    let share = |value: f64| match whole > 0.0 {
        true => (value / whole) as f32,
        false => 0.0,
    };
    let over = max.is_some_and(|max| used > max);
    let total = match max {
        Some(max) => {
            let (used, max) = (
                chart::format(used, &unit, 0.0),
                chart::format(max, &unit, 0.0),
            );
            // Two numbers of one unit say it once.
            let same = match (used.split_once(' '), max.split_once(' ')) {
                (Some((number, a)), Some((_, b))) if a == b => number,
                _ => &used,
            };
            format!("{same} / {max}")
        }
        None => chart::format(used, &unit, 0.0),
    };
    let total_ink = match over {
        true => theme::danger(),
        false => theme::text(),
    };
    let legend = ext.value("legend").as_bool() != Some(false) && !parts.is_empty();

    div()
        .flex()
        .flex_col()
        .when(ext.across, |this| this.w_full())
        .when(ext.fills(), |this| this.flex_1())
        .min_w(px(0.))
        .max_w_full()
        .gap_1p5()
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_2()
                .child(small(prop(ext, "label"), theme::text_muted(), Role::Meta).flex_1())
                .child(
                    fixed(total, total_ink, Role::Label)
                        .flex_none()
                        .max_w(relative(0.7)),
                ),
        )
        .child(
            div()
                .flex()
                .flex_none()
                .w_full()
                .h(px(theme::scaled(8.)))
                .overflow_hidden()
                .bg(theme::fade(theme::text_faint(), 0.25))
                .children(
                    parts
                        .iter()
                        .enumerate()
                        .filter(|(_, part)| part.value > 0.0)
                        .map(|(index, part)| {
                            div()
                                .h_full()
                                .w(relative(share(part.value)))
                                // A part that is there can be seen.
                                .min_w(px(2.))
                                .border_r(px(theme::hairline()))
                                .border_color(theme::pane_bg())
                                .bg(ink(part, index))
                        }),
                ),
        )
        .when(legend, |this| {
            this.child(
                div()
                    .flex()
                    .flex_wrap()
                    .min_w(px(0.))
                    .gap_x_3()
                    .gap_y_0p5()
                    .children(parts.iter().enumerate().map(|(index, part)| {
                        key(
                            part,
                            ink(part, index),
                            chart::format(part.value, &unit, 0.0),
                        )
                    })),
            )
        })
        .into_any_element()
}

/// One entry of the legend.
fn key(part: &Part, ink: Rgba, value: String) -> Div {
    div()
        .flex()
        .max_w_full()
        .items_center()
        .gap_1p5()
        .child(div().flex_none().size(px(theme::scaled(8.))).bg(ink))
        .child(small(part.label.clone(), theme::text_muted(), Role::Meta))
        .child(fixed(value, theme::text(), Role::Micro).flex_none())
}

pub fn callout(ext: &ExtCtx) -> AnyElement {
    let child = ext.props.get("child").and_then(Value::as_str);
    let child = child.map(|child| {
        // A button is as wide as its word, and everything else takes the width.
        let button = ext.ctx.surface.get(child);
        match button.is_some_and(|one| matches!(one.kind, Kind::Button { .. })) {
            true => div().flex().child(ext.child(child)).into_any_element(),
            false => ext.child_across(child),
        }
    });
    callout_of(ext, child)
}

fn callout_of(ext: &ExtCtx, child: Option<AnyElement>) -> AnyElement {
    let named = ext.text("tone");
    let tone = tone(&named);
    let usual = match named.as_str() {
        "success" => "circle-check",
        "warning" => "triangle-alert",
        "danger" => "octagon-alert",
        _ => "info",
    };
    let mark = icon(&ext.text("icon"), tone.ink).or_else(|| icon(usual, tone.ink));
    let title = clip(ext.text("title").trim(), 600);
    // It is counted before it is drawn, so it is not cut here.
    let text = ext.text("text");
    let words = |text: String, role| {
        div()
            .min_w(px(0.))
            .text_size(font(role))
            .text_color(theme::text())
            .child(SharedString::from(text))
    };
    slab(tone.edge)
        .when(ext.across, |this| this.w_full())
        .when(ext.fills(), |this| this.flex_1())
        .min_w(px(0.))
        .max_w_full()
        .overflow_hidden()
        .bg(tone.soft)
        .child(
            div()
                .flex()
                .gap_2()
                .px_2p5()
                .py_2()
                .children(
                    mark.map(|mark| div().flex().flex_none().items_center().h(row()).child(mark)),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w(px(0.))
                        .gap_1()
                        .line_height(row())
                        .children(
                            (!title.is_empty()).then(|| {
                                words(title, Role::Body).font_weight(FontWeight::SEMIBOLD)
                            }),
                        )
                        .children((!text.is_empty()).then(|| words(text, Role::Body)))
                        .children(child.map(|child| {
                            div()
                                .flex()
                                .flex_col()
                                .w_full()
                                .min_w(px(0.))
                                .pt_1()
                                .child(child)
                        })),
                ),
        )
        .into_any_element()
}
