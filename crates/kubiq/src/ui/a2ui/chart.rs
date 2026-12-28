//! `Chart`: series painted on a canvas, with the reading of each point under the pointer.
//!
//! The arithmetic — ticks, formats, the smooth curve, the order of slices — is
//! [`crate::state::a2ui::chart`], which has no window. What is here is ink: one axis, a hairline
//! grid, thin marks, text in the text tokens and never in the colour of a series.
//!
//! **The canvas is measured as it is painted.** The room for the axis depends on how wide its
//! labels come out, so the painter leaves the plot's bounds and its scale behind in the component's
//! transient state, and the pointer is read against those.

use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Bounds, Hsla, InteractiveElement, IntoElement, MouseButton, MouseMoveEvent,
    ParentElement, PathBuilder, Pixels, Point, Rgba, ShapedLine, SharedString,
    StatefulInteractiveElement, Styled, TextAlign, TextRun, Window, anchored, canvas, deferred,
    div, fill, point, px, relative, size,
};
use serde_json::{Value, json};

use crate::state::a2ui::chart::{self as math, Form, Scale, Series};
use crate::state::a2ui::data;
use crate::state::a2ui::transient::Memo;
use crate::theme::{self, Family, Role};
use crate::ui::kit::menu::MENU_LAYER;
use crate::ui::kit::mono;

use super::controls::context;
use super::layout::sized;
use super::note;
use super::registry::{Emit, ExtCtx};
use super::tone::{self, tone};

/// How wide a line of a series is.
const STROKE: f32 = 2.0;
/// The widest a bar gets. A bar is a mark and not a block of colour.
const BAR: f32 = 24.0;
/// The surface between two fills that touch.
const GAP: f32 = 2.0;
/// The start of a gauge's arc and its length, in turns clockwise from the top.
const GAUGE: (f32, f32) = (-1.0 / 3.0, 2.0 / 3.0);

struct Prepared {
    form: Form,
    series: Vec<Series>,
    labels: Vec<String>,
    unit: String,
    ends: Option<(f64, f64)>,
    fixed: (bool, bool),
    thresholds: Vec<(f64, String)>,
    smooth: bool,
    count: usize,
}

/// The place of the pointer, a drag in progress, and what the last frame drew them against.
#[derive(Default)]
struct Pointer {
    at: Cell<Option<Point<Pixels>>>,
    from: Cell<Option<Point<Pixels>>>,
    plot: Cell<Option<Bounds<Pixels>>>,
    scale: RefCell<Scale>,
}

/// What the pointer is on.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Hit {
    index: usize,
    series: usize,
}

impl Prepared {
    fn read(ext: &ExtCtx) -> Self {
        let form = Form::named(&ext.text("kind"));
        let labels: Vec<String> = ext
            .value("labels")
            .as_array()
            .map(|labels| labels.iter().map(data::text).collect())
            .unwrap_or_default();
        let mut series = math::read_series(&ext.value("series"));
        if form == Form::Donut {
            series = math::slices(&series, &labels);
        }
        let (min, max) = (ext.number("min"), ext.number("max"));
        let thresholds: Vec<(f64, String)> = ext
            .value("thresholds")
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|one| {
                let named = one.get("tone").and_then(Value::as_str);
                Some((
                    data::number(one.get("value")?)?,
                    named.unwrap_or("danger").to_string(),
                ))
            })
            .collect();
        let ends = math::extent(form, &series).map(|(lo, hi)| {
            // A threshold near the data is worth the room. One far above it would press the data
            // flat, and then neither is read.
            let near = |value: f64| value > hi && value <= hi + (hi - lo.min(0.0)) * 0.5;
            let hi = thresholds
                .iter()
                .map(|(value, _)| *value)
                .filter(|value| near(*value))
                .fold(hi, f64::max);
            (min.unwrap_or(lo), max.unwrap_or(hi))
        });
        // Ends in the wrong order are the same two ends.
        let (ends, fixed) = match ends {
            Some((lo, hi)) if lo > hi => (Some((hi, lo)), (max.is_some(), min.is_some())),
            ends => (ends, (min.is_some(), max.is_some())),
        };
        let longest = series.iter().map(|one| one.values.len()).max();
        Self {
            form,
            count: longest.unwrap_or(0),
            series,
            labels,
            unit: ext.text("unit"),
            ends,
            fixed,
            thresholds,
            smooth: ext.flag("smooth"),
        }
    }

    fn ink(&self, index: usize) -> Rgba {
        match self.series.get(index).and_then(|one| one.tone.as_deref()) {
            Some(named) => tone(named).ink,
            None => tone::series(index),
        }
    }

    fn label(&self, index: usize) -> String {
        let label = self.labels.get(index).cloned();
        label.unwrap_or_else(|| (index + 1).to_string())
    }

    /// The horizontal place of a value, 0 to 1.
    fn along(&self, index: usize) -> f32 {
        match (self.form.slotted(), self.count) {
            (true, count) => (index as f32 + 0.5) / count.max(1) as f32,
            (false, 0 | 1) => 0.5,
            (false, count) => index as f32 / (count - 1) as f32,
        }
    }

    /// The ends of the horizontal axis of a scatter whose points carry their own position.
    fn across(&self) -> Option<(f64, f64)> {
        let xs = self.series.iter().filter_map(|one| one.xs.as_ref());
        let (lo, hi) = xs
            .flatten()
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), x| {
                (lo.min(*x), hi.max(*x))
            });
        (lo <= hi).then_some((lo, hi))
    }

    fn total(&self) -> f64 {
        let values = self.series.iter().flat_map(|one| one.values.first());
        values.flatten().filter(|value| **value > 0.0).sum()
    }

    /// The number a gauge shows: the last one of its series.
    fn reading(&self) -> Option<f64> {
        let values = self.series.first()?.values.iter();
        values.rev().flatten().next().copied()
    }
}

pub(super) fn draw(ext: &ExtCtx) -> AnyElement {
    let memo = ext.remembered::<Memo<Prepared>>();
    let chart = memo.get(ext.ctx.revision, || Prepared::read(ext));
    let pointer = ext.remembered::<Pointer>();

    if chart.ends.is_none() {
        return frame(ext)
            .items_center()
            .justify_center()
            .child(note("no data"))
            .into_any_element();
    }

    let hit = pointer.at.get().and_then(|at| hit(&chart, &pointer, at));
    let ink = {
        let (chart, pointer) = (chart.clone(), pointer.clone());
        canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| paint(&chart, &pointer, hit, bounds, window, cx),
        )
        .absolute()
        .inset_0()
        .size_full()
    };

    let (point_event, range_event) = (ext.event("onPoint"), ext.event("onRange"));
    let clicks = point_event.is_some();
    let drags = range_event.is_some() && chart.form.has_axes();
    let area = {
        let redraw = ext.redraw();
        let (moved, left, down) = (pointer.clone(), pointer.clone(), pointer.clone());
        let (redraw_moved, redraw_left) = (redraw.clone(), redraw.clone());
        let release = Rc::new(release(&chart, &pointer, point_event, range_event, redraw));
        let outside = release.clone();
        div()
            .id(ext.eid("plot"))
            .relative()
            .flex_1()
            .min_w(px(0.))
            .min_h(px(0.))
            .when(clicks || drags, |this| this.cursor_pointer())
            .child(ink)
            .on_mouse_move(move |event: &MouseMoveEvent, window, cx| {
                if event.pressed_button != Some(MouseButton::Left) {
                    moved.from.set(None);
                }
                moved.at.set(Some(event.position));
                redraw_moved(window, cx);
            })
            .on_hover(move |inside, window, cx| {
                if !*inside {
                    left.at.set(None);
                    redraw_left(window, cx);
                }
            })
            .on_mouse_down(MouseButton::Left, move |event, _, _| {
                down.from.set(Some(event.position))
            })
            .on_mouse_up(MouseButton::Left, move |event, window, cx| {
                release(event.position, true, window, cx)
            })
            .on_mouse_up_out(MouseButton::Left, move |event, window, cx| {
                outside(event.position, false, window, cx)
            })
    };

    let wanted = ext.value("legend").as_bool();
    let shown = wanted.unwrap_or(chart.series.len() > 1) && chart.form != Form::Gauge;
    let beside = chart.form == Form::Donut;
    let legend = shown.then(|| legend(&chart, beside));
    frame(ext)
        .when(beside, |this| this.flex_row().items_center().gap_3())
        .child(area.when(beside, |this| this.h_full()))
        .children(legend)
        .children(
            hit.zip(pointer.at.get())
                .map(|(hit, at)| tooltip(&chart, hit, at)),
        )
        .into_any_element()
}

/// The box of a chart. It has a height in every case, because a canvas has none of its own.
fn frame(ext: &ExtCtx) -> gpui::Div {
    let usual = theme::scaled(180.);
    sized(ext, div().relative().flex().flex_col().gap_2())
        .min_w(px(0.))
        .map(|this| match (ext.height(), ext.fills()) {
            (Some(_), _) => this,
            // Its place decides, down to what still reads as a chart.
            (None, true) => this.min_h(px(theme::scaled(60.))),
            (None, false) => this.h(px(usual)).flex_none(),
        })
}

/// What the end of a press is: a range when it was a drag, or else a click on a point.
fn release(
    chart: &Rc<Prepared>,
    pointer: &Rc<Pointer>,
    on_point: Option<Emit>,
    on_range: Option<Emit>,
    redraw: super::Redraw,
) -> impl Fn(Point<Pixels>, bool, &mut Window, &mut App) + 'static {
    let (chart, pointer) = (chart.clone(), pointer.clone());
    move |at, inside, window, cx| {
        let (Some(from), Some(plot)) = (pointer.from.take(), pointer.plot.get()) else {
            return;
        };
        redraw(window, cx);
        let place = |at: Point<Pixels>| {
            let along = (at.x - plot.origin.x) / plot.size.width;
            math::index_at(along, chart.count, chart.form.slotted())
        };
        let moved = f32::from(at.x - from.x).abs() > 4.0;
        if let (true, true, Some(fire)) = (moved, chart.form.has_axes(), &on_range) {
            if let (Some(a), Some(b)) = (place(from), place(at)) {
                let (a, b) = (a.min(b), a.max(b));
                let range = context([
                    ("from", json!(a)),
                    ("to", json!(b)),
                    ("fromLabel", json!(chart.label(a))),
                    ("toLabel", json!(chart.label(b))),
                ]);
                fire(range, window, cx);
            }
            return;
        }
        let hit = hit(&chart, &pointer, at).filter(|_| inside && !moved);
        if let (Some(fire), Some(hit)) = (&on_point, hit) {
            let series = &chart.series[hit.series];
            let label = match chart.form {
                Form::Donut | Form::Gauge => series.name.clone(),
                _ => chart.label(hit.index),
            };
            let point = context([
                ("series", json!(series.name)),
                ("index", json!(hit.index)),
                (
                    "value",
                    json!(series.values.get(hit.index).copied().flatten()),
                ),
                ("label", json!(label)),
            ]);
            fire(point, window, cx);
        }
    }
}

fn hit(chart: &Prepared, pointer: &Pointer, at: Point<Pixels>) -> Option<Hit> {
    let plot = pointer.plot.get()?;
    let x = (at.x - plot.origin.x) / plot.size.width;
    let y = (at.y - plot.origin.y) / plot.size.height;
    match chart.form {
        Form::Gauge => None,
        Form::Donut => {
            let (centre, radius) = ring(plot);
            let (dx, dy) = (f32::from(at.x - centre.x), f32::from(at.y - centre.y));
            let away = (dx * dx + dy * dy).sqrt();
            if away > radius + 4.0 || away < radius * 0.5 {
                return None;
            }
            let turn = (dx.atan2(-dy) / std::f32::consts::TAU).rem_euclid(1.0);
            let slices = turns(chart);
            let series = slices.iter().position(|slice| slice.contains(&turn))?;
            Some(Hit { index: 0, series })
        }
        Form::Heatmap => {
            if !(0.0..1.0).contains(&x) || !(0.0..1.0).contains(&y) {
                return None;
            }
            let series = (y * chart.series.len() as f32) as usize;
            let index = math::index_at(x, chart.count, true)?;
            (series < chart.series.len()).then_some(Hit { index, series })
        }
        _ => {
            if !(-0.02..=1.02).contains(&x) || !(-0.05..=1.05).contains(&y) {
                return None;
            }
            let scale = pointer.scale.borrow();
            // The point nearest to the pointer, measured in pixels on both axes.
            let across = chart.across();
            if let Some(ends) = across.filter(|_| chart.form == Form::Scatter) {
                let place = math::scale(ends.0, ends.1, 6, "", (false, false));
                let far = |one: &Series, index: usize| -> Option<f32> {
                    let to_x = place.at(*one.xs.as_ref()?.get(index)?);
                    let to_y = 1.0 - scale.at((*one.values.get(index)?)?);
                    let dx = (x - to_x) * f32::from(plot.size.width);
                    let dy = (y - to_y) * f32::from(plot.size.height);
                    Some((dx * dx + dy * dy).sqrt())
                };
                let points = chart.series.iter().enumerate().flat_map(|(series, one)| {
                    (0..one.values.len())
                        .filter_map(move |index| Some((far(one, index)?, Hit { index, series })))
                });
                return points
                    .filter(|(far, _)| *far < 24.0)
                    .min_by(|a, b| a.0.total_cmp(&b.0))
                    .map(|(_, hit)| hit);
            }
            let index = math::index_at(x, chart.count, chart.form.slotted())?;
            let value = |one: &Series| one.values.get(index).copied().flatten();
            let series = match chart.form {
                Form::Stacked => {
                    let mut below = 0.0;
                    let aim = scale.lo + f64::from(1.0 - y) * (scale.hi - scale.lo);
                    chart
                        .series
                        .iter()
                        .position(|one| {
                            below += value(one).unwrap_or(0.0).max(0.0);
                            aim <= below
                        })
                        .unwrap_or(chart.series.len() - 1)
                }
                Form::Bar => {
                    let slot = (x * chart.count as f32).fract();
                    let place = (slot * chart.series.len() as f32) as usize;
                    place.min(chart.series.len() - 1)
                }
                _ => {
                    let far = |one: &Series| {
                        value(one).map_or(f32::MAX, |value| (1.0 - y - scale.at(value)).abs())
                    };
                    let near = chart
                        .series
                        .iter()
                        .enumerate()
                        .min_by(|a, b| far(a.1).total_cmp(&far(b.1)));
                    near.map_or(0, |(series, _)| series)
                }
            };
            Some(Hit { index, series })
        }
    }
}

fn swatch(ink: Rgba) -> gpui::Div {
    div().flex_none().size(px(8.)).bg(ink)
}

fn legend(chart: &Prepared, beside: bool) -> AnyElement {
    if chart.form == Form::Heatmap {
        let (lo, hi) = chart.ends.unwrap_or_default();
        let end = |value| {
            mono(math::format(value, &chart.unit, 0.0), theme::text_muted())
                .text_size(theme::font(Family::Chrome, Role::Meta))
        };
        return div()
            .flex()
            .flex_none()
            .items_center()
            .justify_end()
            .gap_1p5()
            .child(end(lo))
            .child(div().flex().children((0..6).map(|step| {
                div()
                    .w(px(14.))
                    .h(px(8.))
                    .bg(heat(chart, step as f32 / 5.0))
            })))
            .child(end(hi))
            .into_any_element();
    }
    let total = chart.total();
    let items = chart.series.iter().enumerate().map(|(index, one)| {
        let value = one.values.first().copied().flatten().unwrap_or(0.0);
        div()
            .flex()
            .items_center()
            .gap_1p5()
            .min_w(px(0.))
            .text_size(theme::font(Family::Chrome, Role::Meta))
            .text_color(theme::text_muted())
            .child(swatch(chart.ink(index)))
            .child(
                div()
                    .min_w(px(0.))
                    .truncate()
                    .when(beside, |this| this.flex_1())
                    .child(SharedString::from(one.name.clone())),
            )
            .children(beside.then(|| {
                let part = if total > 0.0 { value / total } else { 0.0 };
                div()
                    .flex_none()
                    .font_family(theme::MONO_FONT)
                    .text_color(theme::text())
                    .child(SharedString::from(math::format(part, "ratio", 0.01)))
            }))
    });
    div()
        .flex()
        .flex_none()
        .map(|this| match beside {
            true => this
                .flex_col()
                .gap_1()
                .w(relative(0.42))
                .max_w(px(theme::scaled(190.))),
            false => this.flex_wrap().gap_x_4().gap_y_1(),
        })
        .children(items)
        .into_any_element()
}

/// The readings at the pointer: every series of a position, or the one mark it is on.
fn tooltip(chart: &Prepared, hit: Hit, at: Point<Pixels>) -> AnyElement {
    let every = matches!(
        chart.form,
        Form::Line | Form::Area | Form::Bar | Form::Stacked
    ) || (chart.form == Form::Scatter && chart.across().is_none());
    let read = |value: Option<f64>| math::format(value.unwrap_or(f64::NAN), &chart.unit, 0.0);
    let value = |series: usize| {
        chart.series[series]
            .values
            .get(hit.index)
            .copied()
            .flatten()
    };
    let line = |ink: Option<Rgba>, name: String, reading: String| {
        div()
            .flex()
            .items_center()
            .gap_2()
            .children(ink.map(swatch))
            .child(
                div()
                    .flex_1()
                    .max_w(px(theme::scaled(220.)))
                    .truncate()
                    .text_color(theme::text_muted())
                    .child(SharedString::from(name)),
            )
            .child(
                div()
                    .flex_none()
                    .pl_3()
                    .font_family(theme::MONO_FONT)
                    .text_color(theme::text())
                    .child(SharedString::from(reading)),
            )
    };
    let title = match chart.form {
        Form::Donut => String::new(),
        Form::Scatter if chart.across().is_some() => chart.series[hit.series]
            .xs
            .as_ref()
            .and_then(|xs| xs.get(hit.index))
            .map(|x| math::format(*x, "", 0.0))
            .unwrap_or_default(),
        _ => chart.label(hit.index),
    };
    let mut lines = Vec::new();
    if every {
        // A stack is read from the top, as it is drawn.
        let mut order: Vec<usize> = (0..chart.series.len()).collect();
        if chart.form == Form::Stacked {
            order.reverse();
        }
        for series in order {
            let name = chart.series[series].name.clone();
            lines.push(line(Some(chart.ink(series)), name, read(value(series))));
        }
        if chart.form == Form::Stacked && chart.series.len() > 1 {
            let total = (0..chart.series.len()).filter_map(value).sum();
            lines.push(line(None, "Total".into(), read(Some(total))));
        }
    } else {
        let ink = match chart.form {
            Form::Heatmap => None,
            _ => Some(chart.ink(hit.series)),
        };
        let name = chart.series[hit.series].name.clone();
        let reading = read(value(hit.series));
        let reading = match (chart.form, value(hit.series)) {
            (Form::Donut, Some(value)) if chart.total() > 0.0 => format!(
                "{reading} ({})",
                math::format(value / chart.total(), "ratio", 0.01)
            ),
            _ => reading,
        };
        lines.push(line(ink, name, reading));
    }
    deferred(
        anchored()
            .position(at + point(px(14.), px(14.)))
            .snap_to_window_with_margin(px(8.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .min_w(px(theme::scaled(130.)))
                    .px_2p5()
                    .py_2()
                    .bg(theme::surface_raised())
                    .border_1()
                    .border_color(theme::border())
                    .shadow_md()
                    .text_size(theme::font(Family::Chrome, Role::Meta))
                    .children((!title.is_empty()).then(|| {
                        div()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme::text())
                            .child(SharedString::from(title))
                    }))
                    .children(lines),
            ),
    )
    .priority(MENU_LAYER)
    .into_any_element()
}

// ── ink ─────────────────────────────────────────────────────────────

fn paint(
    chart: &Prepared,
    pointer: &Pointer,
    hit: Option<Hit>,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    if bounds.size.width < px(24.) || bounds.size.height < px(24.) {
        return;
    }
    match chart.form {
        Form::Donut => {
            pointer.plot.set(Some(bounds));
            donut(chart, hit, bounds, window, cx);
        }
        Form::Gauge => {
            pointer.plot.set(Some(bounds));
            gauge(chart, bounds, window, cx);
        }
        Form::Heatmap => heatmap(chart, pointer, hit, bounds, window, cx),
        _ => axes(chart, pointer, hit, bounds, window, cx),
    }
}

fn shape(text: String, size: Pixels, ink: Rgba, mono: bool, window: &Window) -> ShapedLine {
    let mut font = window.text_style().font();
    if mono {
        font.family = theme::MONO_FONT.into();
    }
    let text = SharedString::from(text);
    let run = TextRun {
        len: text.len(),
        font,
        color: Hsla::from(ink),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window.text_system().shape_line(text, size, &[run], None)
}

/// A label with its reference point at `at`: `along` 0 is its left end and 1 its right, `down` 0 is
/// its top and 1 its bottom.
fn label(
    line: &ShapedLine,
    at: Point<Pixels>,
    along: f32,
    down: f32,
    window: &mut Window,
    cx: &mut App,
) {
    let height = line.ascent + line.descent;
    let origin = at - point(line.width() * along, height * down);
    let _ = line.paint(origin, height, TextAlign::Left, None, window, cx);
}

fn small() -> Pixels {
    theme::font(Family::Chrome, Role::Micro)
}

fn box_at(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
    Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
}

/// Where the labels of a horizontal axis go: the marks they name, and the two ends that no label
/// goes past.
struct Row {
    left: f32,
    width: f32,
    ends: (f32, f32),
    y: f32,
}

/// The labels under a chart, never two on top of each other.
///
/// A sequence shows every label that fits, and a reader fills in the rest. A category that is left
/// out is lost, so each one keeps its label, cut to the room of its mark. When even a cut label
/// does not fit, every mark has a tick, and a tick with no label says that there is one.
fn axis_labels(chart: &Prepared, row: &Row, window: &mut Window, cx: &mut App) {
    let count = chart.labels.len().min(chart.count);
    let whole: Vec<ShapedLine> = chart.labels[..count]
        .iter()
        .map(|text| shape(text.clone(), small(), theme::text_muted(), false, window))
        .collect();
    let widest = |labels: &[ShapedLine]| {
        let widths = labels.iter().map(|text| f32::from(text.width()));
        widths.fold(0.0, f32::max)
    };
    let slot = row.width / chart.count.max(1) as f32;
    // The marks of a line go to both ends of the axis, and the label of an end moves inward.
    let slotted = chart.form.slotted() || chart.form == Form::Heatmap;
    let most = match slotted {
        true => slot - 6.0,
        false => slot * 0.66,
    };
    let sequence = math::in_sequence(&chart.labels[..count]);
    let (labels, stride) = match sequence || widest(&whole) <= most {
        true => {
            let stride = math::label_stride(count, widest(&whole), row.width);
            (whole, if sequence { stride } else { 1 })
        }
        false => {
            let room = most.max(f32::from(small()) * 3.0);
            let cut = |middle: bool| -> Vec<ShapedLine> {
                whole
                    .iter()
                    .zip(&chart.labels)
                    .map(|(whole, text)| shorten(whole, text, room, middle, window))
                    .collect()
            };
            // Names that start alike differ in their ends, so those lose the middle.
            let ends = cut(false);
            let mut said = std::collections::HashSet::new();
            let cut = match ends.iter().all(|text| said.insert(text.text.clone())) {
                true => ends,
                false => cut(true),
            };
            let stride = match room > most {
                true => math::label_stride(count, widest(&cut), row.width),
                false => 1,
            };
            (cut, stride)
        }
    };
    for (index, text) in labels.iter().enumerate() {
        let at = match slotted {
            true => row.left + slot * (index as f32 + 0.5),
            false => row.left + row.width * chart.along(index),
        };
        if stride > 1 && !sequence {
            let tick = box_at(at.round(), row.y - 5.0, theme::hairline(), 4.0);
            window.paint_quad(fill(tick, theme::text_faint()));
        }
        if index % stride != 0 {
            continue;
        }
        // The first and the last label stay inside the chart. One wider than the chart starts at
        // its left end.
        let half = f32::from(text.width()) / 2.0;
        let at = at.min(row.ends.1 - half).max(row.ends.0 + half);
        label(text, point(px(at), px(row.y)), 0.5, 0.0, window, cx);
    }
}

/// A label cut to `room` at its end or in its middle, with a mark where it is cut.
fn shorten(whole: &ShapedLine, text: &str, room: f32, middle: bool, window: &Window) -> ShapedLine {
    if f32::from(whole.width()) <= room {
        return whole.clone();
    }
    let ends: Vec<usize> = text.char_indices().map(|(at, _)| at).collect();
    let cut = |chars: usize| {
        let tail = if middle { chars / 2 } else { 0 };
        let last = match tail {
            0 => "",
            tail => &text[ends[ends.len() - tail]..],
        };
        let text = format!("{}\u{2026}{last}", text[..ends[chars - tail]].trim_end());
        shape(text, small(), theme::text_muted(), false, window)
    };
    // The most characters that fit, and one at least.
    let (mut fits, mut over) = (1, ends.len().max(2));
    while over - fits > 1 {
        let half = (fits + over) / 2;
        match f32::from(cut(half).width()) <= room {
            true => fits = half,
            false => over = half,
        }
    }
    match fits < ends.len() {
        true => cut(fits),
        false => whole.clone(),
    }
}

fn axes(
    chart: &Prepared,
    pointer: &Pointer,
    hit: Option<Hit>,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let (lo, hi) = chart.ends.unwrap_or((0.0, 1.0));
    let across = chart.across().filter(|_| chart.form == Form::Scatter);
    let line = f32::from(small()) * 1.4;
    let foot = match !chart.labels.is_empty() || across.is_some() {
        true => line + 6.0,
        false => 4.0,
    };
    let head = line * 0.5 + 1.0;
    let room = f32::from(bounds.size.height) - foot - head;
    let steps = ((room / 40.0).floor() as usize).clamp(2, 6);
    let scale = math::scale(lo, hi, steps, &chart.unit, chart.fixed);
    let ticks: Vec<(f64, ShapedLine)> = scale
        .ticks
        .iter()
        .map(|tick| {
            let text = math::format(*tick, &chart.unit, scale.step());
            (
                *tick,
                shape(text, small(), theme::text_muted(), true, window),
            )
        })
        .collect();
    let gutter = ticks
        .iter()
        .map(|(_, text)| f32::from(text.width()))
        .fold(0.0, f32::max)
        + 8.0;

    let left = f32::from(bounds.origin.x) + gutter;
    let top = f32::from(bounds.origin.y) + head;
    let width = (f32::from(bounds.size.width) - gutter - 6.0).max(1.0);
    let height = room.max(1.0);
    let y = |value: f64| top + height * (1.0 - scale.at(value));
    pointer.plot.set(Some(box_at(left, top, width, height)));

    // The grid is behind everything, and one hairline.
    for (tick, text) in &ticks {
        let at = y(*tick).round();
        let ink = match *tick == 0.0 && scale.lo < 0.0 {
            true => theme::text_faint(),
            false => theme::fade(theme::border(), 0.8),
        };
        window.paint_quad(fill(box_at(left, at, width, theme::hairline()), ink));
        label(text, point(px(left - 8.0), px(at)), 1.0, 0.5, window, cx);
    }
    // The labels of the horizontal axis: every one that fits, and never two on top of each other.
    let below = top + height + 6.0;
    if let Some(ends) = across {
        let place = math::scale(ends.0, ends.1, 6, "", (false, false));
        for tick in &place.ticks {
            let at = left + width * place.at(*tick);
            let text = math::format(*tick, "", place.step());
            let text = shape(text, small(), theme::text_muted(), true, window);
            label(&text, point(px(at), px(below)), 0.5, 0.0, window, cx);
        }
    } else {
        let row = Row {
            left,
            width,
            ends: (left - gutter + 2.0, left + width + 6.0),
            y: below,
        };
        axis_labels(chart, &row, window, cx);
    }

    // What is under a drag, then the marks.
    if let (Some(from), Some(at)) = (pointer.from.get(), pointer.at.get()) {
        let clip = |x: Pixels| f32::from(x).clamp(left, left + width);
        let (a, b) = (clip(from.x), clip(at.x));
        if (a - b).abs() > 4.0 {
            let over = box_at(a.min(b), top, (a - b).abs(), height);
            window.paint_quad(fill(over, theme::accent_soft()));
        }
    }
    let plot = Plot {
        left,
        top,
        width,
        height,
        scale: &scale,
    };
    if let Some(hit) = hit {
        let at = left + width * chart.along(hit.index);
        match chart.form {
            Form::Bar | Form::Stacked => {
                let slot = width / chart.count.max(1) as f32;
                let over = box_at(at - slot / 2.0, top, slot, height);
                window.paint_quad(fill(over, theme::hover()));
            }
            Form::Scatter if across.is_some() => {}
            _ => {
                let over = box_at(at.round(), top, theme::hairline(), height);
                window.paint_quad(fill(over, theme::text_faint()));
            }
        }
    }
    // The marks of one chart are one layer. A scene looks for the place of each mark among all the
    // others when they are in none. In a layer they are drawn in the order they come, so a dot is
    // still over the one before it.
    let marks = plot.reach();
    match chart.form {
        Form::Bar => {
            crate::ui::engine::paint_layer(window, marks, |window| bars(chart, &plot, window))
        }
        Form::Stacked => {
            crate::ui::engine::paint_layer(window, marks, |window| stack(chart, &plot, window))
        }
        Form::Scatter => crate::ui::engine::paint_layer(window, marks, |window| {
            points(chart, &plot, across, hit, window)
        }),
        _ => lines(chart, &plot, hit, window),
    }

    // A threshold is over the marks: it is what they are read against.
    for (value, named) in &chart.thresholds {
        if *value < scale.lo || *value > scale.hi {
            continue;
        }
        let (ink, at) = (tone(named).ink, y(*value).round());
        let mut path = PathBuilder::stroke(px(1.5)).dash_array(&[px(5.), px(4.)]);
        path.move_to(point(px(left), px(at)));
        path.line_to(point(px(left + width), px(at)));
        if let Ok(path) = path.build() {
            window.paint_path(path, ink);
        }
        // The axis already says a value that is one of its ticks.
        if scale
            .ticks
            .iter()
            .any(|tick| (tick - value).abs() < scale.step() * 0.05)
        {
            continue;
        }
        let text = math::format(*value, &chart.unit, 0.0);
        let text = shape(text, small(), theme::text_muted(), true, window);
        // On a scrap of the surface, so that a mark behind it does not cut it.
        let (w, h) = (
            f32::from(text.width()),
            f32::from(text.ascent + text.descent),
        );
        let over = at - h - 2.0;
        let over = if over < top - head { at + 3.0 } else { over };
        window.paint_quad(fill(
            box_at(left + width - w - 6.0, over, w + 6.0, h),
            theme::fade(theme::surface(), 0.85),
        ));
        label(
            &text,
            point(px(left + width - 3.0), px(over)),
            1.0,
            0.0,
            window,
            cx,
        );
    }
    *pointer.scale.borrow_mut() = scale;
}

/// Where values become pixels.
struct Plot<'a> {
    left: f32,
    top: f32,
    width: f32,
    height: f32,
    scale: &'a Scale,
}

impl Plot<'_> {
    /// A value outside a fixed axis ends on the edge of the plot.
    fn y(&self, value: f64) -> f32 {
        self.top + self.height * (1.0 - self.scale.at(value).clamp(0.0, 1.0))
    }

    fn at(&self, along: f32, value: f64) -> (f32, f32) {
        (self.left + self.width * along, self.y(value))
    }

    /// Everything a mark can touch: a dot on the edge of the plot is partly outside of it.
    fn reach(&self) -> Bounds<Pixels> {
        let out = 8.0;
        box_at(
            self.left - out,
            self.top - out,
            self.width + out * 2.0,
            self.height + out * 2.0,
        )
    }

    /// The line the marks stand on: zero, or the end of the axis nearest to it.
    fn floor(&self) -> f32 {
        self.y(0f64.clamp(self.scale.lo, self.scale.hi))
    }
}

fn dot(at: (f32, f32), radius: f32, ink: Rgba, window: &mut Window) {
    let of = |radius: f32, ink: Rgba| {
        fill(
            box_at(at.0 - radius, at.1 - radius, radius * 2.0, radius * 2.0),
            ink,
        )
        .corner_radii(px(radius))
    };
    // A ring of the surface keeps two marks that overlap apart.
    window.paint_quad(of(radius + 1.5, theme::surface()));
    window.paint_quad(of(radius, ink));
}

/// The points of one run, no more than two for each pixel: the lowest and the highest of each
/// column, so a spike never disappears.
fn thinned(chart: &Prepared, plot: &Plot, one: &Series, run: Range<usize>) -> Vec<(f32, f32)> {
    let value = |index: usize| one.values[index].unwrap_or(0.0);
    let stride = (run.len() as f32 / plot.width).ceil().max(1.0) as usize;
    let at = |index: usize| plot.at(chart.along(index), value(index));
    if stride <= 2 {
        return run.map(at).collect();
    }
    let mut points = Vec::new();
    for start in run.clone().step_by(stride) {
        let part = start..(start + stride).min(run.end);
        let low = part.clone().min_by(|a, b| value(*a).total_cmp(&value(*b)));
        let high = part.max_by(|a, b| value(*a).total_cmp(&value(*b)));
        if let (Some(low), Some(high)) = (low, high) {
            points.push(at(low.min(high)));
            if low != high {
                points.push(at(low.max(high)));
            }
        }
    }
    points
}

fn trace(path: &mut PathBuilder, points: &[(f32, f32)], smooth: bool) {
    let to = |at: (f32, f32)| point(px(at.0), px(at.1));
    if !smooth {
        for at in &points[1..] {
            path.line_to(to(*at));
        }
        return;
    }
    let slopes = math::tangents(points);
    for (index, pair) in points.windows(2).enumerate() {
        let third = (pair[1].0 - pair[0].0) / 3.0;
        path.cubic_bezier_to(
            to(pair[1]),
            to((pair[0].0 + third, pair[0].1 + slopes[index] * third)),
            to((pair[1].0 - third, pair[1].1 - slopes[index + 1] * third)),
        );
    }
}

fn lines(chart: &Prepared, plot: &Plot, hit: Option<Hit>, window: &mut Window) {
    let to = |at: (f32, f32)| point(px(at.0), px(at.1));
    let mut runs = Vec::new();
    for (index, one) in chart.series.iter().enumerate() {
        for run in math::runs(&one.values) {
            runs.push((index, thinned(chart, plot, one, run)));
        }
    }
    // Every wash is under every line.
    if chart.form == Form::Area {
        for (index, points) in &runs {
            let (Some(first), Some(last)) = (points.first(), points.last()) else {
                continue;
            };
            let mut path = PathBuilder::fill();
            path.move_to(to((first.0, plot.floor())));
            path.line_to(to(*first));
            trace(&mut path, points, chart.smooth);
            path.line_to(to((last.0, plot.floor())));
            path.close();
            if let Ok(path) = path.build() {
                window.paint_path(path, theme::fade(chart.ink(*index), 0.14));
            }
        }
    }
    for (index, points) in &runs {
        let ink = chart.ink(*index);
        // A value between two gaps is a point, and a line of one point is nothing.
        if let [only] = points.as_slice() {
            dot(*only, 2.5, ink, window);
            continue;
        }
        let mut path = PathBuilder::stroke(px(STROKE));
        path.move_to(to(points[0]));
        trace(&mut path, points, chart.smooth);
        if let Ok(path) = path.build() {
            window.paint_path(path, ink);
        }
    }
    if let Some(hit) = hit {
        for (index, one) in chart.series.iter().enumerate() {
            if let Some(value) = one.values.get(hit.index).copied().flatten() {
                let at = plot.at(chart.along(hit.index), value);
                dot(at, 4.0, chart.ink(index), window);
            }
        }
    }
}

fn bars(chart: &Prepared, plot: &Plot, window: &mut Window) {
    let slot = plot.width / chart.count.max(1) as f32;
    let many = chart.series.len().max(1) as f32;
    let gap = if slot / many > 6.0 { GAP } else { 0.0 };
    let bar = ((slot * 0.76 - gap * (many - 1.0)) / many).clamp(1.0, BAR);
    let group = bar * many + gap * (many - 1.0);
    let floor = plot.floor();
    for (series, one) in chart.series.iter().enumerate() {
        for (index, value) in one.values.iter().enumerate() {
            let Some(value) = value else { continue };
            let centre = plot.left + plot.width * chart.along(index);
            let x = centre - group / 2.0 + series as f32 * (bar + gap);
            let y = plot.y(*value);
            // A value that is there but nearly nothing is still seen.
            let height = (y - floor).abs().max(if *value == 0.0 { 0.0 } else { 1.0 });
            let top = if *value < 0.0 { floor } else { floor - height };
            window.paint_quad(fill(box_at(x, top, bar, height), chart.ink(series)));
        }
    }
}

fn stack(chart: &Prepared, plot: &Plot, window: &mut Window) {
    let slot = plot.width / chart.count.max(1) as f32;
    let bar = (slot * 0.76).clamp(1.0, BAR * 1.5);
    for index in 0..chart.count {
        let (mut above, mut below) = (0.0, 0.0);
        let x = plot.left + plot.width * chart.along(index) - bar / 2.0;
        for (series, one) in chart.series.iter().enumerate() {
            let value = one.values.get(index).copied().flatten().unwrap_or(0.0);
            if value == 0.0 {
                continue;
            }
            let base = if value > 0.0 { &mut above } else { &mut below };
            let (from, to) = (plot.y(*base), plot.y(*base + value));
            *base += value;
            let (top, height) = (from.min(to), (from - to).abs());
            // The gap is taken from the segment that is on top of another one.
            let (top, height) = match from == plot.floor() || height <= GAP + 1.0 {
                true => (top, height),
                false if value > 0.0 => (top, height - GAP),
                false => (top + GAP, height - GAP),
            };
            window.paint_quad(fill(box_at(x, top, bar, height), chart.ink(series)));
        }
    }
}

fn points(
    chart: &Prepared,
    plot: &Plot,
    across: Option<(f64, f64)>,
    hit: Option<Hit>,
    window: &mut Window,
) {
    let place = across.map(|(lo, hi)| math::scale(lo, hi, 6, "", (false, false)));
    for (series, one) in chart.series.iter().enumerate() {
        for (index, value) in one.values.iter().enumerate() {
            let Some(value) = value else { continue };
            let along = match (&place, &one.xs) {
                (Some(place), Some(xs)) => place.at(xs[index]),
                _ => chart.along(index),
            };
            let near = hit == Some(Hit { index, series });
            dot(
                plot.at(along, *value),
                if near { 6.0 } else { 4.0 },
                chart.ink(series),
                window,
            );
        }
    }
}

/// The colour of a cell: one hue, stronger with the value.
fn heat(chart: &Prepared, part: f32) -> Rgba {
    let named = chart.series.first().and_then(|one| one.tone.as_deref());
    let ink = named.map_or(theme::db_chart(1), |named| tone(named).ink);
    theme::fade(ink, 0.08 + 0.92 * part.clamp(0.0, 1.0))
}

fn heatmap(
    chart: &Prepared,
    pointer: &Pointer,
    hit: Option<Hit>,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let (lo, hi) = chart.ends.unwrap_or((0.0, 1.0));
    let names: Vec<ShapedLine> = chart
        .series
        .iter()
        .map(|one| {
            // A name takes a third of the chart at most.
            let most = (f32::from(bounds.size.width) / 3.0 / 6.0) as usize;
            let mut name: String = one.name.chars().take(most.max(3)).collect();
            if name.len() < one.name.len() {
                name.push('\u{2026}');
            }
            shape(name, small(), theme::text_muted(), false, window)
        })
        .collect();
    let gutter = names
        .iter()
        .map(|text| f32::from(text.width()))
        .fold(0.0, f32::max)
        + 8.0;
    let foot = match chart.labels.is_empty() {
        true => 0.0,
        false => f32::from(small()) * 1.4 + 6.0,
    };
    let (left, top) = (
        f32::from(bounds.origin.x) + gutter,
        f32::from(bounds.origin.y),
    );
    let width = (f32::from(bounds.size.width) - gutter).max(1.0);
    let height = (f32::from(bounds.size.height) - foot).max(1.0);
    pointer.plot.set(Some(box_at(left, top, width, height)));

    let (w, h) = (
        width / chart.count.max(1) as f32,
        height / chart.series.len().max(1) as f32,
    );
    let gap = if w > 6.0 && h > 6.0 { GAP } else { 0.0 };
    for (row, one) in chart.series.iter().enumerate() {
        let y = top + row as f32 * h;
        let at = point(px(left - 8.0), px(y + h / 2.0));
        label(&names[row], at, 1.0, 0.5, window, cx);
        // No cell is over another one, so a row of them is one layer.
        crate::ui::engine::paint_layer(window, box_at(left, y, width, h), |window| {
            for (index, value) in one.values.iter().enumerate() {
                let over = box_at(left + index as f32 * w, y, w - gap, h - gap);
                let ink = match value {
                    Some(value) => {
                        let part = if hi > lo {
                            (value - lo) / (hi - lo)
                        } else {
                            1.0
                        };
                        heat(chart, part as f32)
                    }
                    // A gap is the surface, and a low value is a faint cell.
                    None => continue,
                };
                window.paint_quad(fill(over, ink));
                if hit == Some(Hit { index, series: row }) {
                    window.paint_quad(gpui::outline(over, theme::text(), gpui::BorderStyle::Solid));
                }
            }
        });
    }
    let row = Row {
        left: left - gap / 2.0,
        width,
        ends: (left, left + width),
        y: top + height + 5.0,
    };
    axis_labels(chart, &row, window, cx);
}

/// The centre and the outer radius of a donut in its box.
fn ring(bounds: Bounds<Pixels>) -> (Point<Pixels>, f32) {
    let short = f32::from(bounds.size.width.min(bounds.size.height));
    (bounds.center(), (short / 2.0 - 6.0).max(4.0))
}

/// The part of the circle each slice takes, in turns.
fn turns(chart: &Prepared) -> Vec<Range<f32>> {
    let total = chart.total();
    let mut from = 0.0;
    chart
        .series
        .iter()
        .map(|one| {
            let value = one
                .values
                .first()
                .copied()
                .flatten()
                .unwrap_or(0.0)
                .max(0.0);
            let to = from + if total > 0.0 { value / total } else { 0.0 };
            let turns = from as f32..to as f32;
            from = to;
            turns
        })
        .collect()
}

/// A band of a circle, from one turn to another, as a filled path.
fn band(
    centre: Point<Pixels>,
    outer: f32,
    inner: f32,
    turns: Range<f32>,
    ink: Rgba,
    window: &mut Window,
) {
    let length = turns.end - turns.start;
    if length <= 0.0 {
        return;
    }
    let steps = ((length * 180.0).ceil() as usize).max(2);
    let at = |radius: f32, step: usize| {
        let turn = turns.start + length * step as f32 / steps as f32;
        let (sin, cos) = (turn * std::f32::consts::TAU).sin_cos();
        centre + point(px(sin * radius), px(-cos * radius))
    };
    let mut path = PathBuilder::fill();
    path.move_to(at(outer, 0));
    for step in 1..=steps {
        path.line_to(at(outer, step));
    }
    for step in (0..=steps).rev() {
        path.line_to(at(inner, step));
    }
    path.close();
    if let Ok(path) = path.build() {
        window.paint_path(path, ink);
    }
}

fn donut(
    chart: &Prepared,
    hit: Option<Hit>,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let (centre, radius) = ring(bounds);
    let slices = turns(chart);
    let several = slices.iter().filter(|one| one.end > one.start).count() > 1;
    // The gap is the same number of pixels on every slice.
    let gap = match several {
        true => GAP / (std::f32::consts::TAU * radius * 0.82),
        false => 0.0,
    };
    for (series, slice) in slices.into_iter().enumerate() {
        let near = hit.is_some_and(|hit| hit.series == series);
        let outer = if near { radius + 4.0 } else { radius };
        let end = (slice.end - gap).max(slice.start + gap.min(slice.end - slice.start) * 0.5);
        band(
            centre,
            outer,
            radius * 0.64,
            slice.start..end,
            chart.ink(series),
            window,
        );
    }
    let total = math::format(chart.total(), &chart.unit, 0.0);
    let size = theme::font(Family::Content, Role::Title).min(px(radius * 0.4));
    let total = shape(total, size, theme::text(), false, window);
    label(&total, centre, 0.5, 0.5, window, cx);
}

fn gauge(chart: &Prepared, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
    let value = chart.reading();
    let (lo, hi) = match (chart.fixed, chart.ends) {
        ((_, true), Some((lo, hi))) => (if chart.fixed.0 { lo } else { 0.0 }, hi),
        // With no end given, a percentage ends at one hundred and a ratio at one.
        (_, Some((lo, hi))) => {
            let end = match chart.unit.as_str() {
                "%" | "percent" => 100.0,
                "ratio" => 1.0,
                unit => math::scale(0.0, hi, 4, unit, (true, false)).hi,
            };
            (if chart.fixed.0 { lo } else { 0.0 }, end)
        }
        _ => (0.0, 1.0),
    };
    let part = |value: f64| match hi > lo {
        true => ((value - lo) / (hi - lo)).clamp(0.0, 1.0) as f32,
        false => 0.0,
    };
    // The arc is open at the foot, so its box is lower than a circle's.
    let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    let foot = f32::from(small()) * 1.6;
    let radius = (width / 2.0 - 6.0)
        .min((height - foot - 8.0) / 1.5)
        .max(8.0);
    let used = radius * 1.5 + foot;
    let centre = point(
        bounds.center().x,
        bounds.origin.y + px((height - used) / 2.0 + radius),
    );
    let inner = radius * 0.8;
    let turn = |part: f32| GAUGE.0 + GAUGE.1 * part;

    band(
        centre,
        radius,
        inner,
        turn(0.0)..turn(1.0),
        theme::fade(theme::text_faint(), 0.22),
        window,
    );
    let mut steps: Vec<&(f64, String)> = chart.thresholds.iter().collect();
    steps.sort_by(|a, b| a.0.total_cmp(&b.0));
    let reached = value.and_then(|value| steps.iter().rev().find(|(at, _)| value >= *at));
    let ink = match (
        reached,
        chart.series.first().and_then(|one| one.tone.as_deref()),
    ) {
        (Some((_, named)), _) => tone(named).ink,
        (None, Some(named)) => tone(named).ink,
        (None, None) => theme::accent(),
    };
    if let Some(value) = value {
        band(
            centre,
            radius,
            inner,
            turn(0.0)..turn(part(value)),
            ink,
            window,
        );
    }
    // Each threshold is a thin arc outside, from its start to the next one.
    for (index, (from, named)) in steps.iter().enumerate() {
        let to = steps.get(index + 1).map_or(hi, |(next, _)| *next);
        let arc = turn(part(*from))..turn(part(to));
        band(
            centre,
            radius + 5.0,
            radius + 2.0,
            arc,
            tone(named).ink,
            window,
        );
    }

    let reading = math::format(value.unwrap_or(f64::NAN), &chart.unit, 0.0);
    let big = theme::font_display().min(px(radius * 0.46));
    let reading = shape(reading, big, theme::text(), false, window);
    label(&reading, centre, 0.5, 0.55, window, cx);
    let name = chart.series.first().map(|one| one.name.clone());
    if let Some(name) = name.filter(|name| !name.is_empty()) {
        let name = shape(name, small(), theme::text_muted(), false, window);
        let under = centre + point(px(0.), px(f32::from(big) * 0.75));
        label(&name, under, 0.5, 0.0, window, cx);
    }
    // The ends of the scale, under the ends of the arc.
    for (end, value) in [(0.0, lo), (1.0, hi)] {
        let (sin, cos) = (turn(end) * std::f32::consts::TAU).sin_cos();
        let middle = (radius + inner) / 2.0;
        let at = centre + point(px(sin * middle), px(-cos * middle + 7.0));
        let text = math::format(value, &chart.unit, 0.0);
        let text = shape(text, small(), theme::text_muted(), true, window);
        label(&text, at, 0.5, 0.0, window, cx);
    }
}
