//! The `chart` source: a few series of numbers, drawn as a scene.
//!
//! The picture stays quiet: thin marks, hairlines for the grid, and text in the text tokens. The
//! colour of a series is only on its marks and on its key in the legend.

use std::f64::consts::{FRAC_PI_2, PI, TAU};

use kubiq_archify::scene::{
    Anchor, Bounds, Cmd, Detail, Fill, Group, GroupId, GroupKind, Layer, PathShape, PolylineShape,
    RectShape, SceneBuilder, Shape, Stroke,
};
use kubiq_archify::tokens::{Kind, Token};
use serde_json::{Map, Value};

use crate::checks;
use crate::json::{clean, only, text, word};
use crate::model::{Drawn, Format};
use crate::words::{line, short, widest, width, wrap};

const FIELDS: &[&str] = &[
    "type", "x", "series", "title", "unit", "x_label", "y_label", "stacked",
];
const TYPES: &[&str] = &["bar", "line", "area", "scatter", "donut"];

/// The colours of the series, in their fixed order. Neighbours stay apart for a reader with a
/// colour vision deficiency. A new series never moves the colour of another one.
const COLOURS: [Kind; 6] = [
    Kind::Frontend,
    Kind::Cloud,
    Kind::Security,
    Kind::Database,
    Kind::Messagebus,
    Kind::Backend,
];

const POINTS_MAX: usize = 500;
const BARS_MAX: usize = 60;
const NAME_MAX: usize = 60;
/// A larger number has no useful axis.
const VALUE_MAX: f64 = 1e15;
const VALUE_LEAST: f64 = 1e-200;

const WIDTH: f64 = 660.0;
const PLOT: f64 = 230.0;
const MARGIN: f64 = 16.0;
const SMALL: f64 = 10.0;
const HEAD: f64 = 13.0;
const ROW: f64 = 13.0;
/// The thickest bar.
const BAR_MAX: f64 = 30.0;
/// Between two marks that touch.
const GAP: f64 = 2.0;
/// The round end of a bar.
const BAR_RADIUS: f64 = 4.0;
const LINE: f64 = 2.0;
/// The least distance between a text and the edge of the picture.
const EDGE: f64 = 4.0;
/// With more points than this, a line has no dots.
const DOTS_MAX: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Type {
    Bar,
    Line,
    Area,
    Scatter,
    Donut,
}

#[derive(Clone, Debug, PartialEq)]
enum Xs {
    Labels(Vec<String>),
    Numbers(Vec<f64>),
}

impl Xs {
    fn len(&self) -> usize {
        match self {
            Xs::Labels(labels) => labels.len(),
            Xs::Numbers(numbers) => numbers.len(),
        }
    }
    fn label(&self, index: usize) -> String {
        match self {
            Xs::Labels(labels) => labels[index].clone(),
            Xs::Numbers(numbers) => plain(numbers[index], years(numbers)),
        }
    }
}

struct Chart {
    kind: Type,
    x: Xs,
    series: Vec<(String, Vec<f64>)>,
    title: Option<String>,
    unit: String,
    x_label: Option<String>,
    y_label: Option<String>,
    stacked: bool,
}

/// Draw a chart source.
pub fn draw(source: &Map<String, Value>, text: String) -> Result<Drawn, String> {
    let chart = Chart::parse(source)?;
    let scene = match chart.kind {
        Type::Donut => chart.donut(),
        Type::Bar if chart.wants_rows() => chart.rows(),
        _ => chart.plot(),
    };
    let points: usize = chart.series.iter().map(|(_, values)| values.len()).sum();
    let mut drawn = Drawn::source_only(Format::Chart, text);
    [drawn.width, drawn.height] = scene.view_box;
    drawn.counts = format!(
        "{} series, {points} {}",
        chart.series.len(),
        if points == 1 { "point" } else { "points" }
    );
    drawn.findings = checks::geometry(&scene);
    drawn.scene = Some(scene);
    Ok(drawn)
}

impl Chart {
    fn parse(source: &Map<String, Value>) -> Result<Self, String> {
        only(source, "", FIELDS)?;
        let kind = word(source, "", "type", TYPES, |it| match it {
            "bar" => Some(Type::Bar),
            "line" => Some(Type::Line),
            "area" => Some(Type::Area),
            "scatter" => Some(Type::Scatter),
            "donut" => Some(Type::Donut),
            _ => None,
        })?
        .ok_or_else(|| format!("type: write one of {}", TYPES.join(", ")))?;
        let x = xs(source.get("x"))?;
        let series = series(source.get("series"), x.len())?;
        let stacked = match source.get("stacked") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(stacked)) => *stacked,
            Some(_) => return Err("stacked: write true or false".into()),
        };
        if stacked && !matches!(kind, Type::Bar | Type::Area) {
            return Err("stacked: only bar and area can be stacked".into());
        }
        let chart = Chart {
            kind,
            x,
            series,
            title: text(source, "", "title", 100)?.map(|it| it.replace('\n', " ")),
            unit: text(source, "", "unit", 12)?.unwrap_or_default(),
            x_label: text(source, "", "x_label", 80)?.map(|it| it.replace('\n', " ")),
            y_label: text(source, "", "y_label", 80)?.map(|it| it.replace('\n', " ")),
            stacked,
        };
        chart.check()?;
        Ok(chart)
    }

    fn check(&self) -> Result<(), String> {
        let count = self.x.len();
        match self.kind {
            Type::Bar if count > BARS_MAX => Err(format!(
                "x: there are {count} bars, and the limit is {BARS_MAX}. Use the type line"
            )),
            Type::Scatter if matches!(self.x, Xs::Labels(_)) => {
                Err("x: a scatter chart needs numbers".into())
            }
            Type::Area if self.stacked => {
                let mixed = |index: usize| {
                    let has = |sign: fn(f64) -> bool| {
                        self.series.iter().any(|(_, values)| sign(values[index]))
                    };
                    has(|v| v < 0.0) && has(|v| v > 0.0)
                };
                match (0..count).find(|index| mixed(*index)) {
                    Some(index) => Err(format!(
                        "series: at \"{}\" some values are below zero, so the areas cannot be \
                         stacked. Use the type line",
                        self.x.label(index)
                    )),
                    None => Ok(()),
                }
            }
            Type::Donut => {
                let (name, values) = &self.series[0];
                if self.series.len() != 1 {
                    return Err("series: a donut has one series. Use the type bar".into());
                }
                if count > COLOURS.len() {
                    return Err(format!(
                        "x: a donut has at most {} parts, and there are {count}. Join the small \
                         ones as \"Other\", or use the type bar",
                        COLOURS.len()
                    ));
                }
                if let Some(index) = values.iter().position(|value| *value < 0.0) {
                    return Err(format!(
                        "series.{name}[{index}]: a part of a donut cannot be below zero"
                    ));
                }
                if values.iter().sum::<f64>() <= 0.0 {
                    return Err(format!("series.{name}: the sum is zero"));
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn colour(index: usize) -> Token {
        Token::KindStroke(COLOURS[index % COLOURS.len()])
    }

    /// A value with its unit, for a label or a tooltip.
    fn value(&self, value: f64) -> String {
        self.with_unit(plain(value, false))
    }

    fn with_unit(&self, number: String) -> String {
        match self.unit.as_str() {
            "" => number,
            "$" | "€" | "£" | "¥" => match number.strip_prefix('-') {
                Some(number) => format!("-{}{number}", self.unit),
                None => format!("{}{number}", self.unit),
            },
            "%" | "°" | "x" | "×" => format!("{number}{}", self.unit),
            unit => format!("{number} {unit}"),
        }
    }

    /// What a pointer over a mark shows.
    fn tip(&self, series: usize, index: usize) -> String {
        let (name, values) = &self.series[series];
        format!(
            "{} · {name} · {}",
            self.x.label(index),
            self.value(values[index])
        )
    }

    /// The bounds of the value axis.
    fn range(&self) -> (f64, f64) {
        let all = || {
            self.series
                .iter()
                .flat_map(|(_, values)| values.iter().copied())
        };
        let (mut low, mut high) = if self.stacked {
            let mut range = (0.0f64, 0.0f64);
            for index in 0..self.x.len() {
                let sum = |sign: fn(&f64) -> bool| -> f64 {
                    self.series.iter().map(|(_, v)| v[index]).filter(sign).sum()
                };
                range.0 = range.0.min(sum(|v| *v < 0.0));
                range.1 = range.1.max(sum(|v| *v > 0.0));
            }
            range
        } else {
            (
                all().fold(f64::INFINITY, f64::min),
                all().fold(f64::NEG_INFINITY, f64::max),
            )
        };
        // The length of a bar and the height of an area mean something, so they start at zero. A
        // line starts there too, unless that makes it flat.
        let filled = matches!(self.kind, Type::Bar | Type::Area);
        if filled || (low >= 0.0 && low <= high * 0.6) {
            low = low.min(0.0);
        }
        if filled || (high <= 0.0 && high >= low * 0.6) {
            high = high.max(0.0);
        }
        (low, high)
    }

    /// Bars run to the right if the names under the columns do not fit.
    fn wants_rows(&self) -> bool {
        let slot = (WIDTH - 90.0) / self.x.len() as f64;
        let longest = (0..self.x.len())
            .flat_map(|index| {
                let label = self.x.label(index);
                let words: Vec<f64> = label.split_whitespace().map(|w| width(w, SMALL)).collect();
                let lines = (width(&label, SMALL) / (slot - 6.0).max(1.0)).ceil();
                words
                    .into_iter()
                    .chain((lines > 2.0).then_some(f64::INFINITY))
            })
            .fold(0.0, f64::max);
        matches!(self.x, Xs::Labels(_)) && longest > slot - 6.0
    }

    /// The title, the name of the value axis and the legend. The answer is the free place below.
    fn head(&self, pen: &mut Pen, value_name: Option<&str>) -> f64 {
        let mut y = MARGIN;
        if let Some(title) = &self.title {
            for row in wrap(title, ((WIDTH - 2.0 * MARGIN) / (HEAD * 0.6)) as u32) {
                let style = (600, Anchor::Start, Token::Text, Detail::Anchor);
                pen.text(&row, MARGIN, y + 8.0, HEAD, style);
                y += 18.0;
            }
            y += 6.0;
        }
        if self.series.len() > 1 {
            let mut x = MARGIN;
            for (index, (name, _)) in self.series.iter().enumerate() {
                let wide = 15.0 + width(name, SMALL) + 18.0;
                if x > MARGIN && x + wide > WIDTH - MARGIN {
                    x = MARGIN;
                    y += 16.0;
                }
                pen.swatch(x, y + 7.0, Self::colour(index));
                let style = (500, Anchor::Start, Token::TextMuted, Detail::Anchor);
                pen.text(name, x + 15.0, y + 7.0, SMALL, style);
                x += wide;
            }
            y += 24.0;
        }
        if let Some(name) = value_name {
            let style = (500, Anchor::Start, Token::TextMuted, Detail::Context);
            pen.text(name, MARGIN, y + 6.0, SMALL, style);
            y += 20.0;
        }
        y
    }

    /// Columns, lines, areas and points over a horizontal axis.
    fn plot(&self) -> kubiq_archify::scene::Scene {
        let mut pen = Pen::new();
        let top = self.head(&mut pen, self.y_label.as_deref()) + 8.0;
        let bottom = top + PLOT;
        let (low, high) = self.range();
        let scale = Scale::new(low, high, 5);
        let ticks: Vec<(f64, String)> = scale
            .ticks()
            .into_iter()
            .map(|(value, label)| (value, self.with_unit(label)))
            .collect();
        let left = MARGIN
            + ticks
                .iter()
                .map(|(_, l)| width(l, SMALL))
                .fold(0.0, f64::max)
            + 10.0;
        let right = WIDTH - MARGIN;
        let y = |value: f64| bottom - scale.part(value) * (bottom - top);

        for (value, label) in &ticks {
            pen.rule([left, y(*value)], [right, y(*value)], *value == 0.0);
            pen.text(
                label,
                left - 10.0 - width(label, SMALL),
                y(*value),
                SMALL,
                TICK,
            );
        }

        let count = self.x.len();
        let slot = (right - left) / count as f64;
        let across = match (&self.x, self.kind) {
            (Xs::Numbers(numbers), Type::Line | Type::Area | Type::Scatter) => {
                let low = numbers.iter().copied().fold(f64::INFINITY, f64::min);
                let high = numbers.iter().copied().fold(f64::NEG_INFINITY, f64::max);
                Some(Scale::along(low, high, years(numbers)))
            }
            _ => None,
        };
        let inset = 10.0;
        let x = |index: usize| match (&across, &self.x) {
            (Some(scale), Xs::Numbers(numbers)) => {
                left + inset + scale.part(numbers[index]) * (right - left - 2.0 * inset)
            }
            _ => left + slot * (index as f64 + 0.5),
        };

        let mut under = bottom + 13.0;
        match &across {
            Some(scale) => {
                let room = right - left - 2.0 * inset;
                for (value, label) in sparse(scale.ticks(), |value| scale.part(value) * room) {
                    let at = left + inset + scale.part(value) * room;
                    pen.rule([at, bottom], [at, bottom + 4.0], true);
                    let half = width(&label, SMALL) / 2.0;
                    let at = at.min(WIDTH - EDGE - half).max(EDGE + half);
                    pen.text(&label, at, under, SMALL, UNDER);
                }
            }
            None => {
                let labels: Vec<String> = (0..count).map(|index| self.x.label(index)).collect();
                let columns = self.kind == Type::Bar;
                let units = (((slot - 6.0) / (SMALL * 0.6)) as u32).max(1);
                // A name takes more than one line only under a column. Under a line, some names
                // go away before the others touch.
                let rows: Vec<Vec<String>> = labels
                    .iter()
                    .map(|label| match columns {
                        true => wrap(label, units),
                        false => vec![label.replace('\n', " ")],
                    })
                    .collect();
                let widest = rows.iter().map(|r| widest(r, SMALL)).fold(0.0, f64::max);
                let every = ((widest + 10.0) / slot).ceil().max(1.0) as usize;
                let mut most = 1;
                for (index, rows) in rows.iter().enumerate().step_by(every) {
                    let half = rows.iter().map(|r| width(r, SMALL)).fold(0.0, f64::max) / 2.0;
                    let at = x(index).min(WIDTH - EDGE - half).max(EDGE + half);
                    for (row, text) in rows.iter().enumerate() {
                        pen.text(text, at, under + row as f64 * ROW, SMALL, UNDER);
                    }
                    most = most.max(rows.len());
                }
                under += (most - 1) as f64 * ROW;
            }
        }
        if let Some(name) = &self.x_label {
            under += 18.0;
            let style = (500, Anchor::Middle, Token::TextMuted, Detail::Context);
            pen.text(name, (left + right) / 2.0, under, SMALL, style);
        }

        match self.kind {
            Type::Bar => self.columns(&mut pen, slot, &x, &y),
            Type::Scatter => {
                for (series, (_, values)) in self.series.iter().enumerate() {
                    for (index, value) in values.iter().enumerate() {
                        let id = pen.hit([x(index), y(*value)], self.tip(series, index));
                        pen.dot(id, [x(index), y(*value)], 4.0, Self::colour(series));
                    }
                }
            }
            _ => self.curves(&mut pen, &x, &y),
        }
        pen.build(WIDTH, under + 8.0 + MARGIN / 2.0)
    }

    fn columns(&self, pen: &mut Pen, slot: f64, x: &dyn Fn(usize) -> f64, y: &dyn Fn(f64) -> f64) {
        let (count, groups) = (self.x.len(), self.series.len());
        let side = if self.stacked { 1 } else { groups };
        let thick = ((slot * 0.72 - (side - 1) as f64 * GAP) / side as f64).clamp(1.5, BAR_MAX);
        let zero = y(0.0);
        for index in 0..count {
            let first = x(index) - (side as f64 * (thick + GAP) - GAP) / 2.0;
            for bar in self.bars(index) {
                let (from, to) = (y(bar.from), y(bar.to));
                let left = first
                    + if self.stacked {
                        0.0
                    } else {
                        bar.series as f64 * (thick + GAP)
                    };
                let mut rect = Bounds::new(left, from.min(to), thick, (from - to).abs());
                if bar.from != 0.0 && rect.height > 2.0 * GAP {
                    // The gap to the bar that this one stands on.
                    rect.height -= GAP;
                    if bar.to < 0.0 {
                        rect.y += GAP;
                    }
                }
                let end = bar
                    .last
                    .then_some(if to > zero { Edge::Bottom } else { Edge::Top });
                pen.bar(
                    rect,
                    end,
                    Self::colour(bar.series),
                    self.tip(bar.series, index),
                );
            }
            // One number above each column is the exact value. More of them are only noise.
            if groups == 1 {
                let value = self.series[0].1[index];
                let label = self.value(value);
                if width(&label, SMALL) + 4.0 <= slot {
                    let at = y(value) + if value < 0.0 { 9.0 } else { -9.0 };
                    let left = x(index) - width(&label, SMALL) / 2.0;
                    pen.number(&label, left, at);
                }
            }
        }
    }

    /// The bars of one name, each one from the end of the bar that it stands on.
    fn bars(&self, index: usize) -> Vec<Bar> {
        let mut ends = [0.0f64; 2];
        let mut bars: Vec<Bar> = Vec::new();
        for (series, (_, values)) in self.series.iter().enumerate() {
            let value = values[index];
            let end = &mut ends[usize::from(value < 0.0)];
            let from = if self.stacked { *end } else { 0.0 };
            *end = from + value;
            bars.push(Bar {
                series,
                from,
                to: from + value,
                last: true,
            });
        }
        if self.stacked {
            for bar in &mut bars {
                bar.last = bar.to == ends[usize::from(bar.to < 0.0)] && bar.to != bar.from;
            }
        }
        bars
    }

    fn curves(&self, pen: &mut Pen, x: &dyn Fn(usize) -> f64, y: &dyn Fn(f64) -> f64) {
        let count = self.x.len();
        let mut base = vec![0.0; count];
        let mut tops: Vec<Vec<[f64; 2]>> = Vec::new();
        for (series, (_, values)) in self.series.iter().enumerate() {
            let points: Vec<[f64; 2]> = (0..count)
                .map(|index| {
                    let from = if self.stacked { base[index] } else { 0.0 };
                    [x(index), y(from + values[index])]
                })
                .collect();
            if self.kind == Type::Area && count > 1 {
                let floor = (0..count).rev().map(|index| [x(index), y(base[index])]);
                let mut cmds: Vec<Cmd> = Vec::new();
                for point in points.iter().copied().chain(floor) {
                    cmds.push(if cmds.is_empty() {
                        Cmd::M(point)
                    } else {
                        Cmd::L(point)
                    });
                }
                cmds.push(Cmd::Z);
                let alpha = if self.stacked { 0.32 } else { 0.14 };
                pen.path(None, cmds, Some((Self::colour(series), alpha)), None);
            }
            if self.stacked {
                for (index, value) in values.iter().enumerate() {
                    base[index] += value;
                }
            }
            tops.push(points);
        }
        // Every line is over every area, and every dot is over every line.
        for (series, points) in tops.iter().enumerate() {
            if count > 1 {
                pen.line(points.clone(), Self::colour(series));
            }
        }
        for (series, points) in tops.iter().enumerate() {
            for (index, point) in points.iter().enumerate() {
                let id = pen.hit(*point, self.tip(series, index));
                if count <= DOTS_MAX {
                    pen.dot(id, *point, 3.2, Self::colour(series));
                }
            }
        }
        // The last value of the only line is what the reader looks for.
        if self.series.len() == 1 {
            let (last, value) = (tops[0][count - 1], self.series[0].1[count - 1]);
            let label = self.value(value);
            let half = width(&label, SMALL) / 2.0;
            let rises = count < 2 || last[1] <= tops[0][count - 2][1];
            let at = [
                last[0].min(WIDTH - EDGE - half),
                last[1] + if rises { -12.0 } else { 13.0 },
            ];
            let style = (600, Anchor::Middle, Token::Text, Detail::Context);
            pen.text(&label, at[0], at[1], SMALL, style);
        }
    }

    /// Bars that run to the right, for long names.
    fn rows(&self) -> kubiq_archify::scene::Scene {
        let mut pen = Pen::new();
        let top = self.head(&mut pen, self.x_label.as_deref()) + 2.0;
        let (count, groups) = (self.x.len(), self.series.len());
        let names: Vec<Vec<String>> = (0..count).map(|i| wrap(&self.x.label(i), 30)).collect();
        let left = MARGIN + names.iter().map(|n| widest(n, SMALL)).fold(0.0, f64::max) + 10.0;
        let (low, high) = self.range();
        let scale = Scale::new(low, high, 5);
        let alone = groups == 1;
        let label = |index: usize| self.value(self.series[0].1[index]);
        let most = (0..count)
            .map(|i| width(&label(i), SMALL))
            .fold(0.0, f64::max)
            + 8.0;
        let ticks: Vec<(f64, String)> = scale
            .ticks()
            .into_iter()
            .map(|(value, label)| (value, self.with_unit(label)))
            .collect();
        // Half of a tick label is outside the axis at each end.
        let half = |tick: Option<&(f64, String)>| {
            EDGE + tick.map_or(0.0, |(_, label)| width(label, SMALL) / 2.0)
        };
        let right = WIDTH - MARGIN - if alone && high > 0.0 { most } else { 8.0 };
        let right = right.min(WIDTH - half(ticks.last()));
        let left = left + if alone && low < 0.0 { most } else { 0.0 };
        let left = left.max(half(ticks.first()));
        let x = |value: f64| left + scale.part(value) * (right - left);

        let side = if self.stacked { 1 } else { groups };
        let thick = if side == 1 { 16.0 } else { 11.0 };
        let bars = side as f64 * (thick + GAP) - GAP;
        let step = |rows: &Vec<String>| (rows.len() as f64 * ROW).max(bars) + 11.0;
        let bottom = top + names.iter().map(step).sum::<f64>();
        for (value, _) in &ticks {
            pen.rule([x(*value), top], [x(*value), bottom], *value == 0.0);
        }
        for (value, label) in sparse(ticks, x) {
            pen.text(&label, x(value), bottom + 12.0, SMALL, UNDER);
        }
        let mut y = top;
        for (index, rows) in names.iter().enumerate() {
            let middle = y + step(rows) / 2.0;
            for (row, text) in rows.iter().enumerate() {
                let at = middle + (row as f64 - (rows.len() - 1) as f64 / 2.0) * ROW;
                let style = (500, Anchor::Start, Token::TextMuted, Detail::Context);
                let end = left - 10.0 - if alone && low < 0.0 { most } else { 0.0 };
                pen.text(text, end - width(text, SMALL), at, SMALL, style);
            }
            for bar in self.bars(index) {
                let row = if self.stacked { 0 } else { bar.series };
                let (from, to) = (x(bar.from), x(bar.to));
                let mut rect = Bounds::new(
                    from.min(to),
                    middle - bars / 2.0 + row as f64 * (thick + GAP),
                    (from - to).abs(),
                    thick,
                );
                if bar.from != 0.0 && rect.width > 2.0 * GAP {
                    rect.width -= GAP;
                    if bar.to > 0.0 {
                        rect.x += GAP;
                    }
                }
                let end = bar
                    .last
                    .then_some(if to < x(0.0) { Edge::Left } else { Edge::Right });
                pen.bar(
                    rect,
                    end,
                    Self::colour(bar.series),
                    self.tip(bar.series, index),
                );
            }
            if alone {
                let value = self.series[0].1[index];
                let wide = width(&label(index), SMALL);
                let at = x(value) + if value < 0.0 { -6.0 - wide } else { 6.0 };
                pen.number(&label(index), at, middle);
            }
            y += step(rows);
        }
        let mut under = bottom + 12.0;
        if let Some(name) = &self.y_label {
            under += 18.0;
            let style = (500, Anchor::Middle, Token::TextMuted, Detail::Context);
            pen.text(name, (left + right) / 2.0, under, SMALL, style);
        }
        pen.build(WIDTH, under + 8.0 + MARGIN / 2.0)
    }

    fn donut(&self) -> kubiq_archify::scene::Scene {
        const OUTER: f64 = 88.0;
        const INNER: f64 = 56.0;
        let mut pen = Pen::new();
        let top = self.head(&mut pen, None);
        let values = &self.series[0].1;
        let total: f64 = values.iter().sum();
        let (cx, cy) = (MARGIN + 24.0 + OUTER, top + OUTER + 4.0);
        let mut from = -FRAC_PI_2;
        for (index, value) in values.iter().enumerate() {
            let turn = value / total * TAU;
            if turn > 0.0 {
                let id = pen.group(
                    Bounds::new(cx - OUTER, cy - OUTER, 2.0 * OUTER, 2.0 * OUTER),
                    String::new(),
                );
                let cmds = ring([cx, cy], OUTER, INNER, from, turn);
                // The gap between two parts is a line in the colour of the ground.
                let gap = (turn < TAU - 1e-6).then(|| Stroke::solid(Token::Mask, GAP));
                pen.path(Some(id), cmds, Some((Self::colour(index), 1.0)), gap);
            }
            from += turn;
        }
        let style = (600, Anchor::Middle, Token::Text, Detail::Anchor);
        let sum = self.value(tidy(total));
        let size = (2.0 * INNER - 16.0) / (width(&sum, 1.0)).max(1.0);
        pen.text(&sum, cx, cy - 6.0, size.min(17.0), style);
        let name = &wrap(&self.series[0].0, 15);
        for (row, text) in name.iter().take(2).enumerate() {
            let style = (400, Anchor::Middle, Token::TextMuted, Detail::Context);
            pen.text(text, cx, cy + 11.0 + row as f64 * 11.0, 9.0, style);
        }

        let labels: Vec<Vec<String>> = (0..values.len())
            .map(|index| wrap(&self.x.label(index), 32))
            .collect();
        let shares: Vec<String> = values
            .iter()
            .map(|value| {
                let share = value / total * 100.0;
                match share {
                    // The values are the shares already.
                    _ if self.unit == "%" => String::new(),
                    s if s > 0.0 && s < 0.1 => "<0.1%".into(),
                    s => format!("{s:.1}%"),
                }
            })
            .collect();
        let amounts: Vec<String> = values.iter().map(|value| self.value(*value)).collect();
        let left = cx + OUTER + 40.0;
        let name_end = left + 16.0 + labels.iter().map(|l| widest(l, 11.0)).fold(0.0, f64::max);
        let amount_end = name_end + 28.0 + widest(&amounts, 11.0);
        let share_end = match widest(&shares, 11.0) {
            0.0 => amount_end,
            wide => amount_end + 22.0 + wide,
        };
        let height = |rows: &Vec<String>| rows.len() as f64 * 14.0 + 10.0;
        let tall: f64 = labels.iter().map(height).sum();
        let mut y = (cy - tall / 2.0).max(top);
        for (index, rows) in labels.iter().enumerate() {
            let middle = y + height(rows) / 2.0;
            let first = middle - (rows.len() - 1) as f64 * 7.0;
            pen.swatch(left, first, Self::colour(index));
            for (row, text) in rows.iter().enumerate() {
                let style = (500, Anchor::Start, Token::Text, Detail::Anchor);
                pen.text(text, left + 16.0, first + row as f64 * 14.0, 11.0, style);
            }
            for (text, end, token) in [
                (&amounts[index], amount_end, Token::Text),
                (&shares[index], share_end, Token::TextMuted),
            ] {
                let style = (400, Anchor::Start, token, Detail::Anchor);
                pen.text(text, end - width(text, 11.0), first, 11.0, style);
            }
            y += height(rows);
        }
        pen.build(
            (share_end + MARGIN + 8.0).max(420.0),
            (cy + OUTER).max(y) + MARGIN,
        )
    }
}

/// One bar, in values.
struct Bar {
    series: usize,
    from: f64,
    to: f64,
    /// It ends the stack, so its end is round.
    last: bool,
}

/// The side of a bar that is round.
#[derive(Clone, Copy, PartialEq)]
enum Edge {
    Top,
    Bottom,
    Left,
    Right,
}

type Style = (u16, Anchor, Token, Detail);
const TICK: Style = (400, Anchor::Start, Token::TextMuted, Detail::Context);
const UNDER: Style = (400, Anchor::Middle, Token::TextMuted, Detail::Context);

/// Writes the scene. A mark is a group with a label, so a pointer over it shows its value.
struct Pen(SceneBuilder, u32);

impl Pen {
    fn new() -> Self {
        // `build` sets the true size.
        Pen(SceneBuilder::new(0.0, 0.0), 0)
    }

    fn build(mut self, width: f64, height: f64) -> kubiq_archify::scene::Scene {
        let (width, height) = (width.ceil(), height.ceil());
        self.0.push(
            Layer::Background,
            Shape::Rect(RectShape {
                rect: Bounds::new(0.0, 0.0, width, height),
                radius: 0.0,
                fill: Some(Fill::new(Token::Bg)),
                stroke: None,
            }),
        );
        let mut scene = self.0.build();
        scene.view_box = [width, height];
        scene
    }

    fn group(&mut self, bounds: Bounds, label: String) -> GroupId {
        let mut group = Group::new(GroupKind::Label, format!("mark-{}", self.1), bounds);
        group.label = label;
        self.1 += 1;
        self.0.group(group)
    }

    /// The place around a point that a pointer hits.
    fn hit(&mut self, at: [f64; 2], label: String) -> GroupId {
        self.group(Bounds::new(at[0] - 6.0, at[1] - 6.0, 12.0, 12.0), label)
    }

    fn text(&mut self, text: &str, x: f64, y: f64, size: f64, style: Style) {
        self.0.push(Layer::Legend, line(text, x, y, size, style));
    }

    /// The value beside a bar. A plate under it stops the grid.
    fn number(&mut self, text: &str, x: f64, y: f64) {
        let plate = Bounds::new(x - 2.0, y - 6.0, width(text, SMALL) + 4.0, 12.0);
        self.0
            .push(Layer::Legend, Shape::Rect(RectShape::mask(plate, 2.0)));
        let style = (500, Anchor::Start, Token::Text, Detail::Context);
        self.text(text, x, y, SMALL, style);
    }

    fn swatch(&mut self, x: f64, y: f64, token: Token) {
        self.0.push(
            Layer::Legend,
            Shape::Rect(RectShape {
                rect: Bounds::new(x, y - 4.5, 9.0, 9.0),
                radius: 2.5,
                fill: Some(Fill::new(token)),
                stroke: None,
            }),
        );
    }

    fn rule(&mut self, from: [f64; 2], to: [f64; 2], strong: bool) {
        let token = if strong {
            Token::TextDim
        } else {
            Token::LaneStroke
        };
        let width = if strong { 1.0 } else { 0.6 };
        self.stroke(Layer::Frames, vec![from, to], token, width);
    }

    fn line(&mut self, points: Vec<[f64; 2]>, token: Token) {
        self.stroke(Layer::Nodes, points, token, LINE);
    }

    fn stroke(&mut self, layer: Layer, points: Vec<[f64; 2]>, token: Token, width: f64) {
        self.0.push(
            layer,
            Shape::Polyline(PolylineShape {
                points,
                radius: 0.0,
                stroke: Stroke::solid(token, width),
                marker: None,
                halo: false,
            }),
        );
    }

    /// A dot with a ring in the colour of the ground, so that it stays clear on a line.
    fn dot(&mut self, group: GroupId, at: [f64; 2], radius: f64, token: Token) {
        for (radius, token) in [(radius + 1.6, Token::Mask), (radius, token)] {
            let rect = Bounds::new(at[0] - radius, at[1] - radius, 2.0 * radius, 2.0 * radius);
            let shape = RectShape {
                rect,
                radius,
                fill: Some(Fill::new(token)),
                stroke: None,
            };
            self.0.push_in(group, Layer::Nodes, Shape::Rect(shape));
        }
    }

    fn path(
        &mut self,
        group: Option<GroupId>,
        cmds: Vec<Cmd>,
        fill: Option<(Token, f64)>,
        stroke: Option<Stroke>,
    ) {
        let shape = Shape::Path(PathShape {
            cmds,
            transform: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            stroke,
            fill: fill.map(|(token, alpha)| Fill { token, alpha }),
            opacity: 1.0,
            non_scaling: false,
        });
        match group {
            Some(group) => self.0.push_in(group, Layer::Nodes, shape),
            None => self.0.push(Layer::Nodes, shape),
        }
    }

    /// A bar, square where it starts and round where it ends.
    fn bar(&mut self, rect: Bounds, round: Option<Edge>, token: Token, label: String) {
        let id = self.group(rect, label);
        let (x0, y0) = (rect.x, rect.y);
        let (x1, y1) = (rect.x + rect.width, rect.y + rect.height);
        let limit = match round {
            Some(Edge::Top | Edge::Bottom) => (rect.width / 2.0).min(rect.height),
            _ => (rect.height / 2.0).min(rect.width),
        };
        let r = BAR_RADIUS.min(limit);
        let corners = [
            ([x0, y0], matches!(round, Some(Edge::Top | Edge::Left))),
            ([x1, y0], matches!(round, Some(Edge::Top | Edge::Right))),
            ([x1, y1], matches!(round, Some(Edge::Bottom | Edge::Right))),
            ([x0, y1], matches!(round, Some(Edge::Bottom | Edge::Left))),
        ];
        // Clockwise: how each corner is entered and left.
        let steps = [
            ([0.0, 1.0], [1.0, 0.0]),
            ([-1.0, 0.0], [0.0, 1.0]),
            ([0.0, -1.0], [-1.0, 0.0]),
            ([1.0, 0.0], [0.0, -1.0]),
        ];
        let mut cmds = Vec::new();
        for ((at, round), (enter, leave)) in corners.into_iter().zip(steps) {
            let near = |by: [f64; 2]| [at[0] + by[0] * r, at[1] + by[1] * r];
            let start = if round { near(enter) } else { at };
            cmds.push(if cmds.is_empty() {
                Cmd::M(start)
            } else {
                Cmd::L(start)
            });
            if round {
                cmds.push(Cmd::Q(at, near(leave)));
            }
        }
        cmds.push(Cmd::Z);
        self.path(Some(id), cmds, Some((token, 1.0)), None);
    }
}

/// A part of a ring that starts at the angle `from` and runs for `turn`.
fn ring(centre: [f64; 2], outer: f64, inner: f64, from: f64, turn: f64) -> Vec<Cmd> {
    let at = |r: f64, a: f64| [centre[0] + r * a.cos(), centre[1] + r * a.sin()];
    let arc = |cmds: &mut Vec<Cmd>, r: f64, from: f64, turn: f64| {
        let parts = (turn.abs() / (PI / 4.0)).ceil().max(1.0) as usize;
        let step = turn / parts as f64;
        let k = 4.0 / 3.0 * (step / 4.0).tan() * r;
        for part in 0..parts {
            let (a, b) = (from + step * part as f64, from + step * (part + 1) as f64);
            let (p, q) = (at(r, a), at(r, b));
            cmds.push(Cmd::C(
                [p[0] - k * a.sin(), p[1] + k * a.cos()],
                [q[0] + k * b.sin(), q[1] - k * b.cos()],
                q,
            ));
        }
    };
    let mut cmds = vec![Cmd::M(at(outer, from))];
    arc(&mut cmds, outer, from, turn);
    cmds.push(Cmd::L(at(inner, from + turn)));
    arc(&mut cmds, inner, from + turn, -turn);
    cmds.push(Cmd::Z);
    cmds
}

/// An axis with round steps.
struct Scale {
    low: f64,
    high: f64,
    step: f64,
    /// The numbers are years, or other names, so they take no separator.
    bare: bool,
    /// The ends are the data and not a round step.
    tight: bool,
}

impl Scale {
    fn new(low: f64, high: f64, steps: usize) -> Self {
        // One value has no range. It gets one around it that keeps the zero, if it can.
        let (low, high) = if high - low > (high.abs() + low.abs()) * 1e-9 {
            (low, high)
        } else if low == 0.0 {
            (0.0, 1.0)
        } else {
            (low - low.abs() * 0.5, high + high.abs() * 0.5)
        };
        let step = nice((high - low) / steps as f64);
        Scale {
            low: (low / step + 1e-9).floor() * step,
            high: (high / step - 1e-9).ceil() * step,
            step,
            bare: false,
            tight: false,
        }
    }

    /// The horizontal axis. It ends where the data ends.
    fn along(low: f64, high: f64, bare: bool) -> Self {
        let mut scale = Scale::new(low, high, 7);
        scale.bare = bare;
        if bare {
            scale.step = scale.step.max(1.0).round();
        }
        if high > low {
            (scale.low, scale.high, scale.tight) = (low, high, true);
        }
        scale
    }

    fn part(&self, value: f64) -> f64 {
        (value - self.low) / (self.high - self.low)
    }

    fn ticks(&self) -> Vec<(f64, String)> {
        let first = if self.tight {
            (self.low / self.step - 1e-9).ceil()
        } else {
            (self.low / self.step).round()
        };
        let places = decimals(self.step);
        let largest = self.low.abs().max(self.high.abs());
        let values: Vec<f64> = (0..40)
            .map(|index| (first + index as f64) * self.step)
            .take_while(|value| *value <= self.high + self.step * 1e-6)
            .map(|value| match value.abs() < self.step * 1e-6 {
                true => 0.0,
                false => value,
            })
            .collect();
        // One tick that needs more places gives every tick the long form.
        let compact = largest >= 1e6
            && values
                .iter()
                .all(|value| decimals(self.step / unit(*value).0) <= COMPACT_PLACES);
        values
            .into_iter()
            .map(|value| {
                let label = if self.bare {
                    format!("{value:.0}")
                } else if compact {
                    self::compact(value, self.step)
                } else if places > 6 {
                    powers(value, self.step)
                } else {
                    grouped(value, places)
                };
                (value, label)
            })
            .collect()
    }
}

/// The next step of 1, 2, 2.5 or 5 times a power of ten.
fn nice(rough: f64) -> f64 {
    let power = 10f64.powf(rough.log10().floor());
    let part = rough / power;
    let round = [1.0, 2.0, 2.5, 5.0, 10.0]
        .into_iter()
        .find(|it| part <= *it + 1e-9);
    round.unwrap_or(10.0) * power
}

/// The ticks whose labels do not touch: all of them, or each second one, and so on. `at` is the
/// place of a value on the axis.
fn sparse(ticks: Vec<(f64, String)>, at: impl Fn(f64) -> f64) -> Vec<(f64, String)> {
    let wide = ticks.iter().map(|(_, label)| width(label, SMALL));
    let wide = wide.fold(0.0, f64::max) + 8.0;
    let apart = match ticks.as_slice() {
        [(first, _), (second, _), ..] => (at(*second) - at(*first)).abs().max(1.0),
        _ => wide,
    };
    let every = (wide / apart).ceil().max(1.0) as usize;
    ticks.into_iter().step_by(every).collect()
}

/// How many decimal places a step needs.
fn decimals(step: f64) -> usize {
    (0..12)
        .find(|places| {
            let scaled = step * 10f64.powi(*places);
            (scaled - scaled.round()).abs() < 1e-6 * scaled.abs()
        })
        .unwrap_or(12) as usize
}

/// `12345.5` as `12,345.5`.
fn grouped(value: f64, places: usize) -> String {
    let text = format!("{:.places$}", value.abs());
    let (whole, rest) = match text.split_once('.') {
        Some((whole, rest)) => (whole.to_string(), format!(".{rest}")),
        None => (text, String::new()),
    };
    let mut out = String::new();
    for (index, digit) in whole.chars().enumerate() {
        if index > 0 && (whole.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    let zero = out.chars().all(|c| c == '0') && rest.chars().all(|c| matches!(c, '0' | '.'));
    let sign = if value < 0.0 && !zero { "-" } else { "" };
    format!("{sign}{out}{rest}")
}

/// The most decimal places of a large tick.
const COMPACT_PLACES: usize = 3;

/// The unit of a large number, and its letter.
fn unit(value: f64) -> (f64, &'static str) {
    [(1e12, "T"), (1e9, "B"), (1e6, "M"), (1e3, "K")]
        .into_iter()
        .find(|(unit, _)| value.abs() >= *unit)
        .unwrap_or((1.0, ""))
}

/// A very small tick, such as `1.5e-9`. `step` sets the number of places.
fn powers(value: f64, step: f64) -> String {
    if value == 0.0 {
        return "0".into();
    }
    let places = decimals(step / 10f64.powf(value.abs().log10().floor()));
    format!("{value:.places$e}")
}

/// A large tick, such as `2.5M`. `step` sets the number of places.
fn compact(value: f64, step: f64) -> String {
    if value == 0.0 {
        return "0".into();
    }
    let (unit, name) = unit(value);
    format!("{}{name}", grouped(value / unit, decimals(step / unit)))
}

/// A value as a label: at most three places, or three digits for a very small one.
fn plain(value: f64, bare: bool) -> String {
    if bare {
        return format!("{value:.0}");
    }
    let size = value.abs();
    if size > 0.0 && size < 1e-6 {
        return format!("{value:.2e}");
    }
    let places = if size >= 1.0 || size == 0.0 {
        3
    } else {
        (-size.log10().floor()) as usize + 2
    };
    let text = grouped(value, places);
    match text.contains('.') {
        true => text.trim_end_matches('0').trim_end_matches('.').to_string(),
        false => text,
    }
}

/// A sum without the noise of binary fractions.
fn tidy(value: f64) -> f64 {
    format!("{value:.6}").parse().unwrap_or(value)
}

/// Whole numbers that all look like years.
fn years(numbers: &[f64]) -> bool {
    numbers
        .iter()
        .all(|n| n.fract() == 0.0 && (1500.0..=2500.0).contains(n))
}

fn xs(value: Option<&Value>) -> Result<Xs, String> {
    let Some(Value::Array(items)) = value else {
        return Err("x: write a list of labels or numbers".into());
    };
    if items.is_empty() {
        return Err("x: it is empty".into());
    }
    if items.len() > POINTS_MAX {
        return Err(format!(
            "x: there are {} values, and the limit is {POINTS_MAX}",
            items.len()
        ));
    }
    if items.iter().all(Value::is_number) {
        let numbers = items.iter().enumerate();
        let numbers = numbers.map(|(index, item)| number(item, &format!("x[{index}]")));
        return Ok(Xs::Numbers(numbers.collect::<Result<_, _>>()?));
    }
    let labels = items.iter().enumerate().map(|(index, item)| {
        let label = match item {
            Value::String(label) => clean(label),
            Value::Number(number) => number.to_string(),
            _ => return Err(format!("x[{index}]: write a label or a number")),
        };
        if label.is_empty() || label.chars().count() > NAME_MAX {
            return Err(format!("x[{index}]: use 1 to {NAME_MAX} characters"));
        }
        Ok(label)
    });
    Ok(Xs::Labels(labels.collect::<Result<_, _>>()?))
}

fn series(value: Option<&Value>, count: usize) -> Result<Vec<(String, Vec<f64>)>, String> {
    let Some(Value::Object(series)) = value else {
        return Err("series: write an object, such as {\"Revenue\": [10, 12, 15]}".into());
    };
    if series.is_empty() {
        return Err("series: it is empty".into());
    }
    if series.len() > COLOURS.len() {
        return Err(format!(
            "series: there are {}, and the limit is {}. Join the small ones as \"Other\", or draw \
             two charts",
            series.len(),
            COLOURS.len()
        ));
    }
    let read = |(name, values): (&String, &Value)| {
        let shown = clean(name).replace('\n', " ");
        if shown.is_empty() || shown.chars().count() > NAME_MAX {
            return Err(format!(
                "series: \"{}\" is not a name. Use 1 to {NAME_MAX} characters",
                short(name)
            ));
        }
        let name = short(name);
        let Value::Array(values) = values else {
            return Err(format!("series.{name}: write a list of numbers"));
        };
        if values.len() != count {
            return Err(format!(
                "series.{name}: it has {} values, and x has {count}. Give one value for each x",
                values.len()
            ));
        }
        let numbers = values.iter().enumerate();
        let numbers: Result<Vec<f64>, String> = numbers
            .map(|(index, item)| number(item, &format!("series.{name}[{index}]")))
            .collect();
        Ok((shown, numbers?))
    };
    series.iter().map(read).collect()
}

fn number(value: &Value, at: &str) -> Result<f64, String> {
    match value.as_f64() {
        // A step of the axis is not zero, so a value below the least one is zero.
        Some(number) if number.abs() < VALUE_LEAST => Ok(0.0),
        Some(number) if number.is_finite() && number.abs() <= VALUE_MAX => Ok(number),
        Some(_) => Err(format!(
            "{at}: {value} is too large. The limit is {VALUE_MAX:e}"
        )),
        None => Err(format!(
            "{at}: {} is not a number",
            short(&value.to_string())
        )),
    }
}
