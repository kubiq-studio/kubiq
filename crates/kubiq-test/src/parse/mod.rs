//! The closed set of report parsers. Each reads one tool's standard report into [`TestResult`]s.
//!
//! A parser that finds nothing parseable in a non-empty input returns `Err`, so the worker can
//! flag the suite as stale. Unknown fields and unknown elements are ignored.

use crate::{ReportFormat, TestResult};

mod jest;
mod junit;
mod libtest;
mod test2json;

/// Parse `text` as `format`.
pub fn parse(format: ReportFormat, text: &str) -> Result<Vec<TestResult>, String> {
    match format {
        ReportFormat::JunitXml => junit::parse(text),
        ReportFormat::Test2Json => test2json::parse(text),
        ReportFormat::JestJson => jest::parse(text),
        ReportFormat::LibtestText => libtest::parse(text),
    }
}

/// The first non-empty line, trimmed, cut to 300 characters.
pub(crate) fn first_line(s: &str) -> String {
    let line = s
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    line.chars().take(300).collect()
}

/// Seconds as milliseconds.
pub(crate) fn secs_to_ms(s: f64) -> Option<u64> {
    (s.is_finite() && s >= 0.0).then(|| (s * 1000.0).round() as u64)
}

/// `file.ext:LINE:` at the start of `s` (after spaces), as a file and a line.
pub(crate) fn file_line(s: &str) -> Option<crate::Location> {
    let s = s.trim_start();
    let mut it = s.splitn(3, ':');
    let file = it.next()?;
    let line: u32 = it.next()?.trim().parse().ok()?;
    let ok = file.rsplit_once('.').is_some_and(|(stem, ext)| {
        !stem.is_empty() && !ext.is_empty() && ext.chars().all(|c| c.is_ascii_alphanumeric())
    }) && !file.contains(' ');
    ok.then(|| crate::Location {
        file: file.to_string(),
        line: Some(line),
    })
}
