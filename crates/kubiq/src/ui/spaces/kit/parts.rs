//! What the components of the kit share: how a value of a script becomes a text, and the frames.

use std::time::Duration;

use crate::state::a2ui::data;
use crate::theme::{self, Family, Role};
use crate::ui::a2ui::registry::{Emit, ExtCtx};
use crate::ui::kit::{card, mono, pulse_animation, slab, status_dot};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnimationExt as _, AnyElement, Div, ElementId, InteractiveElement, IntoElement, ParentElement,
    Pixels, Rgba, SharedString, Stateful, StatefulInteractiveElement, Styled, div,
    pulsating_between, px,
};
use gpui_component::{Icon, Sizable as _, Size};
use serde_json::{Map, Value};

/// The most characters that a line shows. The rest is off every screen, and still costs its shaping.
const LINE: usize = 400;

/// The first characters of a text, with a mark when there are more.
pub fn clip(text: &str, most: usize) -> String {
    match text.char_indices().nth(most) {
        Some((at, _)) => format!("{}\u{2026}", &text[..at]),
        None => text.to_string(),
    }
}

/// A text as one line, whatever breaks are in it.
pub fn line(text: &str) -> String {
    clip(text.trim(), LINE).replace(['\n', '\r', '\t'], " ")
}

/// A property as one line.
pub fn prop(ext: &ExtCtx, key: &str) -> String {
    line(&ext.text(key))
}

/// A field of an item, as the script wrote it.
pub fn field(item: &Value, key: &str) -> String {
    item.get(key).map(data::text).unwrap_or_default()
}

/// The title of an item. An item that is only a text is its own title.
pub fn title(item: &Value) -> String {
    match item {
        Value::Object(_) => line(&field(item, "title")),
        other => line(&data::text(other)),
    }
}

/// The id of an item, or else its place.
pub fn id(item: &Value, index: usize) -> String {
    match field(item, "id") {
        id if id.is_empty() => index.to_string(),
        id => id,
    }
}

/// What an event adds to its context.
pub fn context<const N: usize>(entries: [(&str, Value); N]) -> Map<String, Value> {
    let entries = entries.into_iter();
    entries
        .map(|(key, value)| (key.to_string(), value))
        .collect()
}

pub fn font(role: Role) -> Pixels {
    theme::font(Family::Chrome, role)
}

/// How high a line of the body size is, so that a mark beside it stands on its middle.
pub fn row() -> Pixels {
    px(theme::scaled(20.))
}

/// One line that gives way.
pub fn small(text: impl Into<SharedString>, ink: Rgba, role: Role) -> Div {
    div()
        .min_w(px(0.))
        .truncate()
        .text_size(font(role))
        .text_color(ink)
        .child(text.into())
}

/// The same in the fixed font.
pub fn fixed(text: impl Into<SharedString>, ink: Rgba, role: Role) -> Div {
    mono(text, ink)
        .min_w(px(0.))
        .truncate()
        .text_size(font(role))
}

/// A text over several lines, with the rest left out. The clamp of the framework counts the lines
/// of each paragraph alone, so the paragraphs are counted here.
pub fn wrapped(text: String, ink: Rgba, role: Role, lines: usize) -> Div {
    let text = match text.match_indices('\n').nth(lines - 1) {
        Some((at, _)) => format!("{}\u{2026}", &text[..at]),
        None => text,
    };
    div()
        .min_w(px(0.))
        .line_clamp(lines)
        .text_ellipsis()
        .text_size(font(role))
        .text_color(ink)
        .child(SharedString::from(text))
}

/// What a list says about the items it does not draw.
pub fn left_out(count: usize, what: &str) -> Option<Div> {
    (count > 0).then(|| small(format!("{count} {what}"), theme::text_faint(), Role::Meta))
}

/// The box of a card: the left edge says its state, or that it is the selected one. It answers the
/// pointer only when a click does something.
pub fn frame(ext: &ExtCtx, edge: Rgba, selected: bool, press: Option<Emit>) -> Stateful<Div> {
    let id = ext.eid("card");
    let root = match press {
        Some(press) => {
            card(id, edge, selected).on_click(move |_, window, cx| press(Map::new(), window, cx))
        }
        None => slab(if selected { theme::accent() } else { edge })
            .id(id)
            .when(selected, |this| this.bg(theme::accent_soft())),
    };
    // The ground says that it is selected. The edge still says that it waits or failed.
    let calls = edge == theme::warning() || edge == theme::danger();
    root.when(selected && calls, |this| this.border_color(edge))
        .when(ext.across, |this| this.w_full())
        .when(ext.fills(), |this| this.flex_1())
        .min_w(px(0.))
        .max_w_full()
        .overflow_hidden()
        .p_2p5()
        .gap_1p5()
}

/// The state of a step, an entry or a task.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum State {
    Waiting,
    Active,
    Done,
    Failed,
    Skipped,
}

impl State {
    /// A state nobody here knows is one that has not begun.
    pub fn named(name: &str) -> Self {
        match name {
            "active" => State::Active,
            "done" => State::Done,
            "failed" => State::Failed,
            "skipped" => State::Skipped,
            _ => State::Waiting,
        }
    }

    pub fn ink(self) -> Rgba {
        match self {
            State::Waiting => theme::text_faint(),
            State::Active => theme::accent(),
            State::Done => theme::success(),
            State::Failed => theme::danger(),
            State::Skipped => theme::text_muted(),
        }
    }

    /// The mark. The shape says the state too, and not the colour alone.
    pub fn mark(self, id: ElementId) -> AnyElement {
        let name = match self {
            State::Active => {
                let ink = self.ink();
                return status_dot(ink, theme::fade(ink, 0.25))
                    .with_animation(
                        id,
                        pulse_animation(Duration::from_millis(1600))
                            .with_easing(pulsating_between(0.4, 1.0)),
                        |dot, at| dot.opacity(at),
                    )
                    .into_any_element();
            }
            State::Waiting => "circle",
            State::Done => "circle-check",
            State::Failed => "circle-x",
            State::Skipped => "circle-minus",
        };
        icon(name, self.ink())
            .map(IntoElement::into_any_element)
            .unwrap_or_else(|| div().into_any_element())
    }
}

pub fn icon(name: &str, ink: Rgba) -> Option<Icon> {
    let icon = crate::ui::a2ui::icon(name)?;
    Some(icon.with_size(Size::Small).text_color(ink))
}

/// The column of the marks: a mark, and under it the line to the next one.
pub fn rail(mark: AnyElement, line: Option<Rgba>) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_none()
        .items_center()
        .w(px(theme::scaled(16.)))
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .h(row())
                .child(mark),
        )
        .children(line.map(|ink| div().flex_1().w(px(theme::hairline())).bg(ink)))
}
