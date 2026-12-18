//! What the Token usage page sums: the host's hourly usage rows, cut into local days.
//!
//! Pure functions with no GPUI. The page passes `now` and the range, so a test can pin both.
//! A day is a **local** calendar day, so "Today" is the day the reader is living in.

use std::collections::HashMap;

use chrono::{DateTime, NaiveDate, TimeZone, Utc};
use kubiq_proto::stats::UsageRow;

/// One calendar day of the range.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Day {
    pub date: NaiveDate,
    pub total: u64,
    /// Tokens per project id (`""` is no project), largest first.
    pub by_project: Vec<(String, u64)>,
}

/// One row of the top table: a (project, harness, model, subagent) tuple summed over the range.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TopRow {
    pub project: String,
    pub harness: String,
    pub model: String,
    pub subagent: String,
    pub input: u64,
    pub output: u64,
    /// Thinking, cache read and cache creation tokens.
    pub other: u64,
    pub total: u64,
}

/// Everything the page draws.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    /// Oldest first. The last entry is today.
    pub days: Vec<Day>,
    /// Project ids in the range, largest total first.
    pub projects: Vec<String>,
    pub total: u64,
    /// The same length of days right before the range.
    pub previous: u64,
    pub today: u64,
    pub input: u64,
    pub output: u64,
    pub other: u64,
    pub msgs_in: u64,
    pub msgs_out: u64,
    pub tool_calls: u64,
    /// Model name and tokens, largest first. An empty name stays empty.
    pub models: Vec<(String, u64)>,
    /// At most [`TOP_ROWS`], largest first.
    pub top: Vec<TopRow>,
}

/// How many rows the top table keeps.
pub const TOP_ROWS: usize = 10;

impl Usage {
    /// Tokens per day over the range, rounded down.
    pub fn daily_average(&self) -> u64 {
        match self.days.len() {
            0 => 0,
            n => self.total / n as u64,
        }
    }

    /// Share of the total in whole percent, rounded to nearest. Zero when the total is zero.
    pub fn share(&self, part: u64) -> u64 {
        percent(part, self.total)
    }

    /// Change against the previous period in percent. `None` when the previous period is empty.
    pub fn delta_percent(&self) -> Option<i64> {
        if self.previous == 0 {
            return None;
        }
        let change = self.total as i128 - self.previous as i128;
        Some((change * 100 / self.previous as i128) as i64)
    }

    /// Today against the daily average in percent. `None` when the average is zero.
    pub fn today_vs_average(&self) -> Option<i64> {
        let average = self.daily_average();
        if average == 0 {
            return None;
        }
        let change = self.today as i128 - average as i128;
        Some((change * 100 / average as i128) as i64)
    }
}

/// Whole percent of `part` in `whole`, rounded to nearest.
pub fn percent(part: u64, whole: u64) -> u64 {
    if whole == 0 {
        return 0;
    }
    ((part as u128 * 100 + whole as u128 / 2) / whole as u128) as u64
}

/// Sum `rows` over the last `days` local days ending today, in the local zone.
pub fn aggregate(rows: &[UsageRow], days: usize) -> Usage {
    aggregate_in(rows, chrono::Local::now(), days)
}

/// [`aggregate`] with `now` and the zone given.
pub fn aggregate_in<Tz: TimeZone>(rows: &[UsageRow], now: DateTime<Tz>, days: usize) -> Usage {
    let tz = now.timezone();
    let today = now.date_naive();
    let mut usage = Usage::default();
    if days == 0 {
        return usage;
    }
    // Per day: project -> tokens.
    let mut per_day: Vec<HashMap<String, u64>> = vec![HashMap::new(); days];
    let mut per_model: HashMap<String, u64> = HashMap::new();
    let mut per_project: HashMap<String, u64> = HashMap::new();
    let mut top: HashMap<(String, String, String, String), TopRow> = HashMap::new();

    for row in rows {
        let Some(at) = Utc.timestamp_opt(row.bucket, 0).single() else {
            continue;
        };
        let age = (today - at.with_timezone(&tz).date_naive()).num_days();
        let total = row.tokens_total();
        if age < 0 {
            continue;
        }
        let age = age as usize;
        if age >= days * 2 {
            continue;
        }
        if age >= days {
            usage.previous += total;
            continue;
        }
        *per_day[days - 1 - age]
            .entry(row.project.clone())
            .or_default() += total;
        *per_model.entry(row.model.clone()).or_default() += total;
        *per_project.entry(row.project.clone()).or_default() += total;
        usage.total += total;
        usage.input += row.tokens_in;
        usage.output += row.tokens_out;
        usage.other += row.tokens_think + row.tokens_other;
        usage.msgs_in += row.msgs_in;
        usage.msgs_out += row.msgs_out;
        usage.tool_calls += row.tool_calls;
        let key = (
            row.project.clone(),
            row.harness.clone(),
            row.model.clone(),
            row.subagent.clone(),
        );
        let entry = top.entry(key).or_insert_with(|| TopRow {
            project: row.project.clone(),
            harness: row.harness.clone(),
            model: row.model.clone(),
            subagent: row.subagent.clone(),
            input: 0,
            output: 0,
            other: 0,
            total: 0,
        });
        entry.input += row.tokens_in;
        entry.output += row.tokens_out;
        entry.other += row.tokens_think + row.tokens_other;
        entry.total += total;
    }

    usage.days = per_day
        .into_iter()
        .enumerate()
        .map(|(index, map)| {
            let mut by_project: Vec<(String, u64)> =
                map.into_iter().filter(|(_, tokens)| *tokens > 0).collect();
            by_project.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            Day {
                date: today - chrono::Duration::days((days - 1 - index) as i64),
                total: by_project.iter().map(|(_, tokens)| tokens).sum(),
                by_project,
            }
        })
        .collect();
    usage.today = usage.days.last().map(|day| day.total).unwrap_or(0);
    usage.projects = sorted(per_project)
        .into_iter()
        .map(|(project, _)| project)
        .collect();
    usage.models = sorted(per_model);
    let mut top: Vec<TopRow> = top.into_values().filter(|row| row.total > 0).collect();
    top.sort_by(|a, b| {
        b.total.cmp(&a.total).then_with(|| {
            (&a.project, &a.harness, &a.model).cmp(&(&b.project, &b.harness, &b.model))
        })
    });
    top.truncate(TOP_ROWS);
    usage.top = top;
    usage
}

/// Largest first, then by name, with zero entries dropped.
fn sorted(map: HashMap<String, u64>) -> Vec<(String, u64)> {
    let mut list: Vec<(String, u64)> = map.into_iter().filter(|(_, tokens)| *tokens > 0).collect();
    list.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    list
}

/// The input, output and other shares in whole percent. They sum to 100 unless the total is zero.
pub fn mix(usage: &Usage) -> (u64, u64, u64) {
    let input = usage.share(usage.input);
    let output = usage.share(usage.output);
    if usage.total == 0 {
        return (0, 0, 0);
    }
    (input, output, 100u64.saturating_sub(input + output))
}

/// The y-axis step and top for a tallest column of `max` tokens. The step is 1, 2 or 5 times a
/// power of ten, and the top is at most four steps.
pub fn axis(max: u64) -> (u64, u64) {
    if max == 0 {
        return (1_000, 1_000);
    }
    let mut magnitude = 1u64;
    loop {
        for factor in [1, 2, 5] {
            let step = magnitude * factor;
            if max.div_ceil(step) <= 4 && step >= 1_000 {
                return (step, max.div_ceil(step) * step);
            }
        }
        magnitude *= 10;
    }
}

/// Whether day `index` of `count` gets an x label. Counted back from today, which always has one.
pub fn show_x_label(index: usize, count: usize) -> bool {
    let every = match count {
        0..=7 => 1,
        8..=14 => 2,
        _ => 5,
    };
    count > index && (count - 1 - index).is_multiple_of(every)
}

/// The x label of a day: `Today` for the last one, else `Dec 5`.
pub fn x_label(date: NaiveDate, index: usize, count: usize) -> String {
    if index + 1 == count {
        "Today".to_string()
    } else {
        date.format("%b %-d").to_string()
    }
}

/// A token count in compact form: `842`, `58.1k`, `1.2M`.
pub fn compact(tokens: u64) -> String {
    match tokens {
        0..=999 => tokens.to_string(),
        1_000..=99_999 => format!("{:.1}k", tokens as f64 / 1_000.0),
        100_000..=999_999 => format!("{}k", (tokens as f64 / 1_000.0).round() as u64),
        _ => format!("{:.1}M", tokens as f64 / 1_000_000.0),
    }
}
