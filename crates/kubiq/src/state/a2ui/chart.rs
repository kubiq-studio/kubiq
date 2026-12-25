//! The arithmetic of a chart: its series, its scale, its ticks and how a number reads on it.
//!
//! Nothing here draws. `crate::ui::a2ui::chart` paints what this computes, so the ticks, the
//! formats and the curve have tests that need no window.

use serde_json::Value;

use super::data::{number, text};

/// The forms a chart takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Form {
    #[default]
    Line,
    Area,
    Bar,
    Stacked,
    Scatter,
    Donut,
    Heatmap,
    Gauge,
}

impl Form {
    /// The form a payload names. An unknown name is a line.
    pub fn named(name: &str) -> Self {
        match name {
            "area" => Form::Area,
            "bar" => Form::Bar,
            "stacked" => Form::Stacked,
            "scatter" => Form::Scatter,
            "donut" => Form::Donut,
            "heatmap" => Form::Heatmap,
            "gauge" => Form::Gauge,
            _ => Form::Line,
        }
    }

    /// Whether the form has a value axis and a position axis.
    pub fn has_axes(self) -> bool {
        !matches!(self, Form::Donut | Form::Heatmap | Form::Gauge)
    }

    /// Whether the marks stand on zero, so an axis that does not start there would lie.
    fn stands_on_zero(self) -> bool {
        matches!(self, Form::Area | Form::Bar | Form::Stacked)
    }

    /// Whether a value sits in the middle of a slot, not on a point of the axis.
    pub fn slotted(self) -> bool {
        matches!(self, Form::Bar | Form::Stacked)
    }
}

/// One series. A gap in the data is `None`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Series {
    pub name: String,
    pub tone: Option<String>,
    pub values: Vec<Option<f64>>,
    /// The position of each value on the horizontal axis, for a scatter of `[x, y]` pairs.
    pub xs: Option<Vec<f64>>,
}

/// The series of a payload: `{name, tone, values}` each, or one bare list of numbers.
pub fn read_series(value: &Value) -> Vec<Series> {
    let Some(items) = value.as_array() else {
        return Vec::new();
    };
    if !items.is_empty() && items.iter().all(|item| item.is_number() || item.is_null()) {
        return vec![Series {
            values: items.iter().map(number).collect(),
            ..Series::default()
        }];
    }
    items
        .iter()
        .map(|item| {
            let held = item.get("values").and_then(Value::as_array);
            let held = held.map(Vec::as_slice).unwrap_or_default();
            let pair = |value: &Value| Some((number(value.get(0)?)?, number(value.get(1)?)?));
            let paired = !held.is_empty() && held.iter().all(Value::is_array);
            let points: Vec<(f64, f64)> = match paired {
                true => held.iter().filter_map(pair).collect(),
                false => Vec::new(),
            };
            Series {
                name: item.get("name").map(text).unwrap_or_default(),
                tone: item.get("tone").and_then(Value::as_str).map(str::to_string),
                values: match paired {
                    true => points.iter().map(|(_, y)| Some(*y)).collect(),
                    false => held.iter().map(number).collect(),
                },
                xs: paired.then(|| points.iter().map(|(x, _)| *x).collect()),
            }
        })
        .collect()
}

/// A nice scale: its ends, and the ticks between them, both ends included.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Scale {
    pub lo: f64,
    pub hi: f64,
    pub ticks: Vec<f64>,
}

impl Scale {
    /// Where a value is between the ends, 0 to 1. A value outside the ends is outside that range.
    pub fn at(&self, value: f64) -> f32 {
        match self.hi > self.lo {
            true => ((value - self.lo) / (self.hi - self.lo)) as f32,
            false => 0.0,
        }
    }

    pub fn step(&self) -> f64 {
        match self.ticks.as_slice() {
            [first, second, ..] => second - first,
            _ => (self.hi - self.lo).abs(),
        }
    }
}

/// The step of a scale: 1, 2 or 5 times a power of ten, the smallest one that needs at most
/// `count` steps for `span`.
pub fn nice_step(span: f64, count: usize) -> f64 {
    let raw = span / count.max(1) as f64;
    if !raw.is_finite() || raw <= 0.0 {
        return 1.0;
    }
    let base = 10f64.powf(raw.log10().floor());
    [1.0, 2.0, 5.0, 10.0]
        .into_iter()
        .map(|times| times * base)
        // The tolerance keeps `0.1 + 0.2` from costing a whole step.
        .find(|step| *step >= raw * (1.0 - 1e-9))
        .unwrap_or(10.0 * base)
}

/// A scale over `lo..hi` with at most `count` steps. An end the payload fixed stays where it is,
/// and the other goes out to the next tick. Bytes step in 1-2-5 of their own binary unit, so a
/// tick reads `512 MiB` and not `488.3 MiB`.
pub fn scale(lo: f64, hi: f64, count: usize, unit: &str, fixed: (bool, bool)) -> Scale {
    let (mut lo, mut hi) = match lo <= hi {
        true => (lo, hi),
        false => (hi, lo),
    };
    if !(hi - lo).is_finite() {
        // The distance is what the step is made of.
        (lo, hi) = (0.0, 1.0);
    }
    if hi - lo < f64::EPSILON * hi.abs().max(1.0) {
        // One flat value still needs a band to sit in.
        let pad = if hi == 0.0 { 1.0 } else { hi.abs() * 0.5 };
        if !fixed.0 {
            lo = if lo >= 0.0 { 0.0 } else { lo - pad };
        }
        if !fixed.1 || hi <= lo {
            hi = hi.max(lo) + pad;
        }
    }
    let count = count.max(1);
    let step = match is_bytes(unit) {
        // Below one kibibyte a decimal step is also a binary one.
        true => {
            let size = 1024f64.powf((hi.abs().max(lo.abs()).max(1.0).log2() / 10.0).floor());
            let raw = (hi - lo) / size / count as f64;
            match raw < 1.0 && size > 1.0 {
                true => binary_step(raw) * size,
                false if raw * count as f64 > 100.0 => binary_step(raw) * size,
                false => nice_step((hi - lo) / size, count) * size,
            }
        }
        false => nice_step(hi - lo, count),
    };
    let first = (lo / step + 1e-9).floor();
    let last = (hi / step - 1e-9).ceil();
    if !fixed.0 {
        lo = first * step;
    }
    if !fixed.1 {
        hi = last * step;
    }
    let slack = step * 1e-6;
    let ticks = (first as i64..=last as i64)
        // Two ends that a payload fixed can be one float apart, and then a step rounds to nothing.
        .take(count * 2 + 2)
        .map(|index| index as f64 * step)
        .filter(|tick| *tick >= lo - slack && *tick <= hi + slack)
        // `-0` prints with its sign.
        .map(|tick| tick + 0.0)
        .collect();
    Scale { lo, hi, ticks }
}

/// The smallest power of two that is not less than `raw`.
fn binary_step(raw: f64) -> f64 {
    match raw > 0.0 {
        true => 2f64.powf(raw.log2().ceil()),
        false => 1.0,
    }
}

/// The ends of the data a chart shows, before they are made nice. `None` when there is no value.
pub fn extent(form: Form, series: &[Series]) -> Option<(f64, f64)> {
    let (lo, hi) = if form == Form::Stacked {
        let len = series.iter().map(|one| one.values.len()).max().unwrap_or(0);
        let at = |index: usize, sign: f64| -> f64 {
            series
                .iter()
                .filter_map(|one| one.values.get(index).copied().flatten())
                .filter(|value| value * sign > 0.0)
                .sum()
        };
        (0..len).fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), index| {
            (lo.min(at(index, -1.0)), hi.max(at(index, 1.0)))
        })
    } else {
        series
            .iter()
            .flat_map(|one| one.values.iter().flatten())
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), value| {
                (lo.min(*value), hi.max(*value))
            })
    };
    if !lo.is_finite() || !hi.is_finite() {
        return None;
    }
    Some(match form.stands_on_zero() {
        true => (lo.min(0.0), hi.max(0.0)),
        // A line near zero starts at zero. A line far from it shows its own movement.
        false if lo >= 0.0 && lo <= hi * 0.4 => (0.0, hi),
        false => (lo, hi),
    })
}

fn is_bytes(unit: &str) -> bool {
    matches!(
        unit.strip_suffix("/s").unwrap_or(unit),
        "bytes" | "B" | "byte"
    )
}

/// A number with its unit, short enough for an axis. `step` is the distance to the next tick: it
/// decides the decimals, so neighbours never read the same. Pass 0 for a value on its own.
///
/// `bytes` reads in binary units, `s` and `ms` in the unit that fits, `%` as a percentage and
/// `ratio` as a percentage of one. Every other unit follows a number shortened with K, M, G and T.
pub fn format(value: f64, unit: &str, step: f64) -> String {
    if !value.is_finite() {
        return "\u{2013}".to_string();
    }
    let magnitude = value.abs();
    let (base, per) = match unit.strip_suffix("/s") {
        Some(base) if !base.is_empty() => (base, "/s"),
        _ => (unit, ""),
    };
    if is_bytes(base) {
        const UNITS: [&str; 6] = ["B", "KiB", "MiB", "GiB", "TiB", "PiB"];
        let mut size = 1.0;
        let mut index = 0;
        while magnitude >= size * 1024.0 && index + 1 < UNITS.len() {
            size *= 1024.0;
            index += 1;
        }
        return format!(
            "{} {}{per}",
            digits(value / size, step / size),
            UNITS[index]
        );
    }
    match base {
        "%" | "percent" => format!("{}%", digits(value, step)),
        "ratio" => format!("{}%", digits(value * 100.0, step * 100.0)),
        "ms" | "s" => {
            let ms = if base == "s" { 1000.0 } else { 1.0 };
            let (size, name) = match magnitude * ms {
                m if m >= 3_600_000.0 => (3_600_000.0, "h"),
                m if m >= 60_000.0 => (60_000.0, "min"),
                m if m >= 1000.0 || (m == 0.0 && base == "s") => (1000.0, "s"),
                m if m >= 1.0 || m == 0.0 => (1.0, "ms"),
                _ => (0.001, "\u{b5}s"),
            };
            format!(
                "{} {name}{per}",
                digits(value * ms / size, step * ms / size)
            )
        }
        _ => {
            const SIZES: [(f64, &str); 4] = [(1e12, "T"), (1e9, "G"), (1e6, "M"), (1e3, "K")];
            // In full under 10 000: `1200` is as short as `1.2K` and says more.
            let shortened = SIZES
                .into_iter()
                .find(|(size, _)| magnitude >= 10_000.0 && magnitude >= *size);
            let body = match shortened {
                Some((size, name)) => format!("{}{name}", digits(value / size, step / size)),
                None => digits(value, step),
            };
            match (base, per) {
                ("", "") => body,
                _ => format!("{body} {base}{per}"),
            }
        }
    }
}

/// A number with the decimals its step needs, or about three significant digits with no step, and
/// no trailing zeros. A number too long to read in full is a power of ten.
fn digits(value: f64, step: f64) -> String {
    if value.abs() >= 1e15 {
        return format!("{value:.1e}");
    }
    let decimals = match step.abs() > 0.0 {
        true => {
            let exact = (0..6).find(|places| {
                let grown = step.abs() * 10f64.powi(*places);
                (grown - grown.round()).abs() < 1e-6 * grown.max(1.0)
            });
            exact.unwrap_or(2).min(4) as usize
        }
        false => match value.abs() {
            v if v >= 100.0 || v == 0.0 => 0,
            v if v >= 10.0 => 1,
            v if v >= 1.0 => 2,
            v => ((-v.log10()).ceil() as usize + 1).min(6),
        },
    };
    let text = format!("{value:.decimals$}");
    let text = match text.contains('.') {
        true => text.trim_end_matches('0').trim_end_matches('.').to_string(),
        false => text,
    };
    if text == "-0" { "0".to_string() } else { text }
}

/// Whether the labels of an axis are numbers or points in time.
///
/// A reader fills in what is between two of these, so an axis may leave some out. A category that
/// is left out is lost.
pub fn in_sequence(labels: &[String]) -> bool {
    const NAMES: [&str; 19] = [
        "january",
        "february",
        "march",
        "april",
        "may",
        "june",
        "july",
        "august",
        "september",
        "october",
        "november",
        "december",
        "monday",
        "tuesday",
        "wednesday",
        "thursday",
        "friday",
        "saturday",
        "sunday",
    ];
    const WORDS: [&str; 21] = [
        "ms", "s", "sec", "m", "min", "h", "d", "w", "week", "q", "y", "day", "am", "pm", "t", "z",
        "utc", "gmt", "ago", "now", "today",
    ];
    let known = |word: &str| {
        let word = word.to_lowercase();
        WORDS.contains(&word.as_str())
            || NAMES
                .iter()
                .any(|name| *name == word || (word.len() == 3 && name.starts_with(&word)))
    };
    labels.iter().all(|label| {
        label
            .split(|c: char| !c.is_alphabetic())
            .filter(|word| !word.is_empty())
            .all(known)
    })
}

/// Every which label of a horizontal axis shows, so that `width` holds them with air between.
pub fn label_stride(count: usize, widest: f32, width: f32) -> usize {
    if count == 0 || width <= 0.0 {
        return 1;
    }
    let fit = (width / (widest + 16.0)).floor().max(1.0) as usize;
    count.div_ceil(fit).max(1)
}

/// The tangents of a smooth line that never passes a data point: monotone cubic (Fritsch and
/// Carlson). A curve that overshoots would draw a value nobody measured.
pub fn tangents(points: &[(f32, f32)]) -> Vec<f32> {
    let n = points.len();
    if n < 2 {
        return vec![0.0; n];
    }
    let slopes: Vec<f32> = points
        .windows(2)
        .map(|pair| {
            let dx = pair[1].0 - pair[0].0;
            if dx.abs() < f32::EPSILON {
                0.0
            } else {
                (pair[1].1 - pair[0].1) / dx
            }
        })
        .collect();
    let mut out = vec![0.0; n];
    out[0] = slopes[0];
    out[n - 1] = slopes[n - 2];
    for i in 1..n - 1 {
        out[i] = match slopes[i - 1] * slopes[i] <= 0.0 {
            true => 0.0,
            false => (slopes[i - 1] + slopes[i]) / 2.0,
        };
    }
    for i in 0..n - 1 {
        if slopes[i].abs() < f32::EPSILON {
            out[i] = 0.0;
            out[i + 1] = 0.0;
            continue;
        }
        let (a, b) = (out[i] / slopes[i], out[i + 1] / slopes[i]);
        let length = (a * a + b * b).sqrt();
        if length > 3.0 {
            out[i] = 3.0 / length * a * slopes[i];
            out[i + 1] = 3.0 / length * b * slopes[i];
        }
    }
    out
}

/// The runs of a series between its gaps, as ranges of indices.
pub fn runs(values: &[Option<f64>]) -> Vec<std::ops::Range<usize>> {
    let mut runs = Vec::new();
    let mut start = None;
    for (index, value) in values.iter().enumerate() {
        match (value, start) {
            (Some(_), None) => start = Some(index),
            (None, Some(from)) => {
                runs.push(from..index);
                start = None;
            }
            _ => {}
        }
    }
    if let Some(from) = start {
        runs.push(from..values.len());
    }
    runs
}

/// The index whose position is nearest to `x`, 0 to 1 across the plot.
pub fn index_at(x: f32, count: usize, slotted: bool) -> Option<usize> {
    if count == 0 {
        return None;
    }
    let x = x.clamp(0.0, 1.0);
    let index = match slotted {
        true => (x * count as f32).floor(),
        false => (x * (count - 1) as f32).round(),
    };
    Some((index as usize).min(count - 1))
}

/// The slices of a donut: one for each series with its sum, or, for one series, one for each of
/// its values with the label of that value.
pub fn slices(series: &[Series], labels: &[String]) -> Vec<Series> {
    if let [only] = series
        && only.values.len() > 1
    {
        return only
            .values
            .iter()
            .enumerate()
            .map(|(index, value)| Series {
                name: labels
                    .get(index)
                    .cloned()
                    .unwrap_or_else(|| (index + 1).to_string()),
                values: vec![*value],
                ..Series::default()
            })
            .collect();
    }
    series
        .iter()
        .map(|one| Series {
            name: one.name.clone(),
            tone: one.tone.clone(),
            values: vec![Some(one.values.iter().flatten().sum())],
            xs: None,
        })
        .collect()
}
