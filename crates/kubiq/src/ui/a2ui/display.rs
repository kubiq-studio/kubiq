//! The readings of the catalog: `Badge`, `Status`, `Progress`, `Stat`, `KeyValue`, `Code` and
//! `Log`.
//!
//! A state is a colour **and** a word, never a colour alone. `Code` and `Log` draw only the lines
//! on screen, so a log of a hundred thousand lines costs what its window costs.

use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::time::Duration;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnimationExt as _, AnyElement, Div, ElementId, FontWeight, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, StyledText,
    UniformListScrollHandle, div, pulsating_between, px, relative, uniform_list,
};
use gpui_component::highlighter::{Language, SyntaxHighlighter};
use gpui_component::{ActiveTheme as _, Icon, Rope, Sizable as _, Size};
use serde_json::Value;

use crate::state::a2ui::transient::Memo;
use crate::state::a2ui::{chart, data};
use crate::theme::{self, Family, Role};
use crate::ui::kit::{
    elided, meter, mono, pill, progress_ring_in, pulse_animation, slab, spark_fill, status_dot,
};

use super::controls::caption;
use super::icons;
use super::layout::{Measured, measure, sized};
use super::registry::ExtCtx;
use super::tone::{Tone, tone};

/// A word in the colour of its tone, on a soft fill of it.
pub(super) fn badge_of(text: impl Into<SharedString>, tone: Tone, icon: Option<Icon>) -> Div {
    pill(tone.edge)
        .h(px(20.))
        .px_1p5()
        .gap_1()
        .max_w_full()
        .bg(tone.soft)
        .children(icon.map(|icon| icon.with_size(Size::XSmall).text_color(tone.ink)))
        .child(
            div()
                .min_w(px(0.))
                .truncate()
                .text_size(theme::font(Family::Chrome, Role::Meta))
                .text_color(tone.ink)
                .child(text.into()),
        )
}

pub(super) fn badge(ext: &ExtCtx) -> AnyElement {
    let icon = icons::icon(&ext.text("icon"));
    div()
        .flex()
        .flex_none()
        .max_w_full()
        .child(badge_of(ext.text("text"), ext.tone("tone"), icon))
        .into_any_element()
}

/// A dot and a word. A `busy` one fades slowly in and out, like every running thing in the window.
pub(super) fn status_of(
    id: ElementId,
    text: impl Into<SharedString>,
    tone: Tone,
    busy: bool,
) -> Div {
    let dot = status_dot(tone.ink, theme::fade(tone.ink, 0.2));
    let dot = match busy {
        true => dot
            .with_animation(
                id,
                pulse_animation(Duration::from_millis(1600))
                    .with_easing(pulsating_between(0.35, 1.0)),
                |dot, at| dot.opacity(at),
            )
            .into_any_element(),
        false => dot.into_any_element(),
    };
    div()
        .flex()
        .items_center()
        .gap_1p5()
        .min_w(px(0.))
        .child(dot)
        .child(
            div()
                .min_w(px(0.))
                .truncate()
                .text_size(theme::font(Family::Chrome, Role::Body))
                .text_color(theme::text())
                .child(text.into()),
        )
}

pub(super) fn status(ext: &ExtCtx) -> AnyElement {
    let text = ext.text("text");
    status_of(ext.eid("busy"), text, ext.tone("tone"), ext.flag("busy")).into_any_element()
}

pub(super) fn progress(ext: &ExtCtx) -> AnyElement {
    let value = ext.number("value").unwrap_or(0.0).clamp(0.0, 1.0);
    let label = ext.text("label");
    let colour = match ext.props.contains_key("tone") {
        true => ext.tone("tone").ink,
        false => theme::accent(),
    };
    let percent = mono(chart::format(value, "ratio", 0.01), theme::text());
    if ext.text("variant") == "ring" {
        let ring = progress_ring_in((value * 100.0).round() as u8, 34., colour);
        return div()
            .flex()
            .items_center()
            .gap_2()
            .child(ring)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w(px(0.))
                    .child(percent)
                    .children(caption(label)),
            )
            .into_any_element();
    }
    let named = !label.is_empty();
    div()
        .flex()
        .flex_col()
        .gap_1()
        .min_w(px(0.))
        .when(named, |this| {
            this.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .children(caption(label))
                    .child(percent),
            )
        })
        .child(meter(value as f32, colour))
        .into_any_element()
}

/// A number and its unit, apart, so the unit is drawn smaller. A text stays as it was written.
fn reading(value: &Value, unit: &str) -> (String, String) {
    let Value::Number(number) = value else {
        return (data::text(value), unit.to_string());
    };
    let number = number.as_f64().unwrap_or(0.0);
    // A unit of several words, such as `of 11`, is a text to show and no scale to pick.
    if unit.contains(' ') {
        return (chart::format(number, "", 0.0), unit.to_string());
    }
    let shown = chart::format(number, unit, 0.0);
    match shown.rsplit_once(' ') {
        Some((number, unit)) => (number.to_string(), unit.to_string()),
        None => match shown.strip_suffix('%') {
            Some(number) => (number.to_string(), "%".to_string()),
            None => (shown, String::new()),
        },
    }
}

pub(super) fn stat(ext: &ExtCtx) -> AnyElement {
    let (value, unit) = reading(&ext.value("value"), &ext.text("unit"));
    let (delta, caption) = (ext.text("delta"), ext.text("caption"));
    let toned = ext.props.contains_key("tone");
    let tone = ext.tone("tone");
    let spark: Vec<f64> = ext
        .value("spark")
        .as_array()
        .map(|values| values.iter().filter_map(data::number).collect())
        .unwrap_or_default();
    let line = match toned {
        true => tone.ink,
        false => theme::db_chart(1),
    };
    let small = |text: String, ink| {
        div()
            .min_w(px(0.))
            .truncate()
            .text_size(theme::font(Family::Chrome, Role::Meta))
            .text_color(ink)
            .child(SharedString::from(text))
    };
    slab(tone.edge)
        .when(ext.fills(), |this| this.flex_1())
        .min_w(px(0.))
        .overflow_hidden()
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .px_3()
                .pt_2p5()
                .pb_2()
                .child(small(ext.text("label"), theme::text_muted()))
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .gap_1()
                        .child(
                            div()
                                .flex_none()
                                .text_size(theme::font_display())
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(match toned {
                                    true => tone.ink,
                                    false => theme::text(),
                                })
                                .child(SharedString::from(value)),
                        )
                        .children((!unit.is_empty()).then(|| small(unit, theme::text_muted())))
                        .child(div().flex_1())
                        .children((!delta.is_empty()).then(|| {
                            let ink = match ext.props.contains_key("deltaTone") {
                                true => ext.tone("deltaTone").ink,
                                false => theme::text_muted(),
                            };
                            small(delta, ink).flex_none()
                        })),
                )
                .children((!caption.is_empty()).then(|| small(caption, theme::text_faint()))),
        )
        .children((spark.len() > 1).then(|| {
            // On the floor of the tile, so the lines of a row of tiles share one level.
            div()
                .mt_auto()
                .h(px(theme::scaled(30.)))
                .flex_none()
                .w_full()
                .child(spark_fill(spark, line, true))
        }))
        .into_any_element()
}

pub(super) fn key_value(ext: &ExtCtx) -> AnyElement {
    let columns = ext.number("columns").unwrap_or(1.0).clamp(1.0, 6.0) as u16;
    let width = ext.remembered::<Measured>().width() / theme::ui_scale();
    // A pair needs about 200 px to be read.
    let columns = match width > 0.0 {
        true => columns.min((width / 200.0).floor().max(1.0) as u16),
        false => columns,
    };
    let items = ext.value("items");
    let items: Vec<&Value> = items.as_array().into_iter().flatten().collect();
    // Each column has its keys in one box and its values in another, so the box of the keys is as
    // wide as its longest one. A key takes half of its column at most.
    let pairs = |column: usize| {
        let of_column = items.iter().enumerate();
        of_column.filter(move |(index, _)| index % usize::from(columns) == column)
    };
    let line = || {
        div()
            .flex()
            .items_center()
            .min_w(px(0.))
            .h(px(theme::scaled(26.)))
            .border_b(px(theme::hairline()))
            .border_color(theme::border())
    };
    let word = |item: &Value, key: &str| item.get(key).map(data::text).unwrap_or_default();
    div()
        .relative()
        .w_full()
        .flex()
        .gap_6()
        .child(measure(ext))
        .children((0..usize::from(columns)).map(|column| {
            let keys = pairs(column).map(|(index, item)| {
                line().pr_3().child(elided(
                    ext.eid(format!("key-{index}")),
                    word(item, "key"),
                    theme::text_muted(),
                    theme::font(Family::Chrome, Role::Meta),
                ))
            });
            let values = pairs(column).map(|(index, item)| {
                let fixed = item.get("mono").and_then(Value::as_bool) == Some(true);
                line().child(
                    elided(
                        ext.eid(index),
                        word(item, "value"),
                        tone(&word(item, "tone")).ink,
                        theme::font(Family::Chrome, Role::Body),
                    )
                    .when(fixed, |this| {
                        this.font_family(theme::MONO_FONT)
                            .text_size(theme::font(Family::Chrome, Role::Label))
                    }),
                )
            });
            div()
                .flex()
                .flex_1()
                .min_w(px(0.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_none()
                        .max_w(relative(0.5))
                        .children(keys),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w(px(0.))
                        .children(values),
                )
        }))
        .into_any_element()
}

/// How high one line of `Code` and `Log` is.
fn line_height() -> f32 {
    theme::scaled(19.)
}

/// A box of lines that scrolls by itself: its own height, all of its place, or `rows` lines.
fn lines_box(ext: &ExtCtx, count: usize, rows: usize) -> Div {
    let natural = count.clamp(1, rows) as f32 * line_height() + theme::REM_BASE * theme::ui_scale();
    let root = sized(ext, slab(theme::border()))
        .bg(theme::pane_bg())
        .min_w(px(0.))
        .overflow_hidden();
    match ext.height().is_none() && !ext.fills() {
        true => root.h(px(natural)).flex_none(),
        false if ext.height().is_none() => root.min_h(px(theme::scaled(96.))),
        false => root,
    }
}

/// A source text, highlighted once, and where each of its lines is.
struct Source {
    named: String,
    text: SharedString,
    lines: Vec<Range<usize>>,
    highlighter: RefCell<SyntaxHighlighter>,
}

/// The highlighter's own name for a language a payload names. The usual short names are known to
/// it already.
fn language(name: &str) -> SharedString {
    let name = name.to_ascii_lowercase();
    Language::from_str(match name.as_str() {
        "shell" | "zsh" | "console" => "bash",
        other => other,
    })
    .name()
    .into()
}

impl Source {
    fn read(text: String, named: &str) -> Self {
        let mut highlighter = SyntaxHighlighter::new(&language(named));
        highlighter.update(None, &Rope::from(text.as_str()), None);
        let mut lines = Vec::new();
        let mut start = 0;
        for line in text.split_inclusive('\n') {
            let end = start + line.len();
            lines.push(start..start + line.trim_end_matches(['\n', '\r']).len());
            start = end;
        }
        if lines.is_empty() {
            lines.push(0..0);
        }
        Self {
            named: named.to_string(),
            text: text.into(),
            lines,
            highlighter: RefCell::new(highlighter),
        }
    }
}

pub(super) fn code(ext: &ExtCtx) -> AnyElement {
    let (text, named) = (ext.text("text"), ext.text("language"));
    let source = ext.remembered::<Memo<Source>>().get_from(
        ext.ctx.revision,
        |held| held.text == text && held.named == named,
        || Source::read(text.clone(), &named),
    );
    let count = source.lines.len();
    let gutter = theme::scaled(12. + 8. * count.to_string().len() as f32);
    let rows = {
        let source = source.clone();
        move |range: Range<usize>, _: &mut gpui::Window, cx: &mut gpui::App| {
            let colours = cx.theme().highlight_theme.clone();
            range
                .filter_map(|index| Some((index, source.lines.get(index)?.clone())))
                .map(|(index, line)| {
                    let styles = source.highlighter.borrow().styles(&line, &*colours);
                    let styles = styles.into_iter().filter_map(|(at, style)| {
                        let at = at.start.max(line.start)..at.end.min(line.end);
                        (at.start < at.end)
                            .then(|| (at.start - line.start..at.end - line.start, style))
                    });
                    let styles: Vec<_> = styles.collect();
                    let text = SharedString::from(source.text[line].to_string());
                    div()
                        .w_full()
                        .flex()
                        .h(px(line_height()))
                        .items_center()
                        .child(
                            div()
                                .flex_none()
                                .w(px(gutter))
                                .pr_2()
                                .flex()
                                .justify_end()
                                .text_color(theme::text_faint())
                                .child(SharedString::from((index + 1).to_string())),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .whitespace_nowrap()
                                .child(StyledText::new(text).with_highlights(styles)),
                        )
                        .into_any_element()
                })
                .collect()
        }
    };
    lines_box(ext, count, 18)
        .font_family(theme::MONO_FONT)
        .text_size(theme::font(Family::Chrome, Role::Label))
        .text_color(theme::text())
        .child(
            // The space is in the list, so a line scrolls through it and is not cut before the edge.
            crate::ui::kit::scroll_area(
                uniform_list(ext.eid("code"), count, rows)
                    .py_2()
                    .flex_1()
                    .min_h(px(0.)),
            ),
        )
        .into_any_element()
}

/// The lines of a log as the payload has them, and the most characters of the three parts that
/// stand in columns: the time, the level and the source.
struct Lines {
    given: Vec<Value>,
    widest: [usize; 3],
}

/// The parts of a line that stand in columns, and the most characters each one gets.
const PARTS: [(&str, usize); 3] = [("time", 24), ("level", 8), ("source", 22)];

impl Lines {
    fn read(given: &Value) -> Self {
        let given = given.as_array().cloned().unwrap_or_default();
        let widest = PARTS.map(|(key, most)| {
            let widths = given.iter().map(|line| part(line, key).chars().count());
            widths.max().unwrap_or(0).min(most)
        });
        Self { given, widest }
    }
}

/// One part of a line of a log. A line that is only a text has no parts.
fn part(line: &Value, key: &str) -> String {
    line.get(key).map(data::text).unwrap_or_default()
}

/// Where a log is scrolled to, and what it was then: how many lines it had, how high it was, and
/// whether its last line was on screen.
#[derive(Default)]
struct Tail {
    handle: UniformListScrollHandle,
    seen: Cell<usize>,
    height: Cell<f32>,
    ended: Cell<bool>,
}

/// The tone of a log level. A level nobody here knows is quiet.
fn level_tone(level: &str) -> Tone {
    tone(match level.to_ascii_lowercase().as_str() {
        "error" | "err" | "fatal" | "panic" | "critical" => "danger",
        "warn" | "warning" => "warning",
        "info" | "notice" => "info",
        "ok" | "success" => "success",
        _ => "muted",
    })
}

pub(super) fn log(ext: &ExtCtx) -> AnyElement {
    let given = ext.value("lines");
    let lines = ext.remembered::<Memo<Lines>>().get_from(
        ext.ctx.revision,
        |held| data::same_list(&held.given, &given),
        || Lines::read(&given),
    );
    let count = lines.given.len();

    // The tail is followed until a reader scrolls up, and again once they come back to the end.
    let tail = ext.remembered::<Tail>();
    let follow = ext.value("follow").as_bool().unwrap_or(true);
    let before = tail.seen.replace(count);
    let height = ext.remembered::<Measured>().height();
    let resized = tail.height.replace(height) != height;
    // Another height moves the end away from a reader who did not scroll.
    let ended = match resized {
        true => tail.ended.get(),
        false => tail.handle.is_scrolled_to_end() != Some(false),
    };
    let ended = before == 0 || ended;
    tail.ended.set(ended);
    if follow && ended && (count != before || resized) {
        tail.handle.scroll_to_bottom();
    }
    // At the end the list shows the space under its last line and whole lines over it. What is left
    // of the height is over the list, or else the first line on screen is cut.
    let space = theme::REM_BASE * theme::ui_scale() / 2.0;
    let left = match count as f32 * line_height() + 2.0 * space > height {
        true => (height - space).max(0.0) % line_height(),
        false => 0.0,
    };

    if count == 0 {
        return lines_box(ext, 1, 1)
            .justify_center()
            .px_3()
            .child(mono("no lines", theme::text_faint()))
            .into_any_element();
    }
    let widths = lines.widest.map(|most| most as f32 * theme::scaled(7.4));
    let key = SharedString::from(ext.key.to_string());
    let rows = {
        move |range: Range<usize>, _: &mut gpui::Window, _: &mut gpui::App| {
            range
                .filter_map(|index| Some((index, lines.given.get(index)?)))
                .map(|(index, line)| {
                    let [time, level, source] = PARTS.map(|(key, _)| part(line, key));
                    let tone = level_tone(&level);
                    let loud =
                        tone == super::tone::tone("danger") || tone == super::tone::tone("warning");
                    let column = |width: f32, text: String, ink| {
                        (width > 0.0).then(|| {
                            div()
                                .flex_none()
                                .w(px(width))
                                .truncate()
                                .text_color(ink)
                                .child(SharedString::from(text))
                        })
                    };
                    let whole = match line {
                        Value::String(text) => text.clone(),
                        _ => part(line, "text"),
                    };
                    // One line of the list is one line of the screen.
                    let whole = SharedString::from(whole.replace(['\n', '\r', '\t'], " "));
                    div()
                        .id(crate::ui::eid2("a2ui-log", &key, index))
                        .w_full()
                        .h(px(line_height()))
                        .flex()
                        .items_center()
                        .gap_3()
                        .px_2()
                        .border_l(px(theme::accent_edge()))
                        .border_color(match loud {
                            true => tone.edge,
                            false => theme::transparent(),
                        })
                        .when(loud, |this| this.bg(theme::fade(tone.soft, 0.6)))
                        .hover(|this| this.bg(theme::hover()))
                        .children(column(widths[0], time, theme::text_faint()))
                        .children(column(widths[1], level, tone.ink))
                        .children(column(widths[2], source, theme::text_muted()))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .truncate()
                                .text_color(theme::text())
                                .child(whole.clone()),
                        )
                        // Long enough to be cut in a narrow panel.
                        .when(whole.len() > 60, |this| {
                            this.tooltip(move |window, cx| {
                                gpui_component::tooltip::Tooltip::new(whole.clone())
                                    .build(window, cx)
                            })
                        })
                        .into_any_element()
                })
                .collect()
        }
    };
    lines_box(ext, count, 14)
        .relative()
        .font_family(theme::MONO_FONT)
        .text_size(theme::font(Family::Chrome, Role::Label))
        .child(measure(ext))
        .child(div().flex_none().h(px(left)))
        .child(crate::ui::kit::scroll_area_with(
            &tail.handle,
            uniform_list(ext.eid("log"), count, rows)
                .py_2()
                .flex_1()
                .min_h(px(0.)),
        ))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_unit_of_several_words_stays_whole() {
        let read = |value: Value, unit: &str| {
            let (number, unit) = reading(&value, unit);
            format!("{number}|{unit}")
        };
        assert_eq!(read(json!(8), "of 11"), "8|of 11");
        assert_eq!(read(json!(12), "%"), "12|%");
        assert_eq!(read(json!("8"), "of 11"), "8|of 11");
    }

    #[test]
    fn a_text_and_a_log_are_read_once_for_each_value() {
        use super::super::registry::tests::prepares_once;
        prepares_once::<Source>(
            json!({"component": "Code", "text": {"path": "/text"}, "language": {"path": "/as"}}),
            json!({"text": "let x = 1;", "as": "rust"}),
            &[("/text", json!("let y = 2;")), ("/as", json!("json"))],
        );
        prepares_once::<Lines>(
            json!({"component": "Log", "lines": {"path": "/lines"}}),
            json!({"lines": ["one", {"time": "12:00", "text": "two"}]}),
            &[("/lines/-", json!("three")), ("/lines", json!(null))],
        );
    }

    #[test]
    fn the_columns_of_a_log_are_as_wide_as_their_widest() {
        let lines = json!(["plain", {"time": "12:00", "level": "information", "text": "t"}]);
        assert_eq!(Lines::read(&lines).widest, [5, 8, 0]);
        assert_eq!(Lines::read(&json!("no list")).given.len(), 0);
    }
}
