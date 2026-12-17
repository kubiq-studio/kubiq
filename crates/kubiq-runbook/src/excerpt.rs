//! The bounded excerpt a finished attempt leaves in the document (proposal §3.1): the first and last
//! lines, raw, and between them one [`marker`] line that names the line numbers left out, under a
//! byte cap. A reader numbers the lines itself ([`lines`]): from 1, and after a marker from the
//! line after its range. An excerpt recorded in the older `n | text` form still reads ([`lines`]),
//! and [`raw`] turns it into this form.
//!
//! [`Collector`] is fed the redacted capture as it streams, so nothing ever re-reads the log: it
//! keeps the head, a ring of the tail and the counts.

use std::collections::VecDeque;

/// Lines kept from the start and from the end.
pub const HEAD: usize = 30;
pub const TAIL: usize = 30;
/// The excerpt's byte cap.
pub const MAX_BYTES: usize = 8 * 1024;
/// A line longer than this is clipped in the excerpt (the log keeps it whole).
pub const MAX_LINE: usize = 400;

#[derive(Debug, Default)]
pub struct Collector {
    head: Vec<(u64, String)>,
    tail: VecDeque<(u64, String)>,
    partial: Vec<u8>,
    lines: u64,
    bytes: u64,
}

impl Collector {
    pub fn new() -> Collector {
        Collector::default()
    }

    pub fn push(&mut self, chunk: &[u8]) {
        self.bytes += chunk.len() as u64;
        for &b in chunk {
            if b == b'\n' {
                let line = std::mem::take(&mut self.partial);
                self.line(line);
            } else if self.partial.len() <= MAX_LINE * 4 {
                self.partial.push(b);
            }
        }
    }

    fn line(&mut self, bytes: Vec<u8>) {
        self.lines += 1;
        let text = clip(&strip_ansi(&String::from_utf8_lossy(&bytes)));
        if self.head.len() < HEAD {
            self.head.push((self.lines, text));
        } else {
            self.tail.push_back((self.lines, text));
            if self.tail.len() > TAIL {
                self.tail.pop_front();
            }
        }
    }

    /// Close the last line and answer (lines, bytes, excerpt).
    pub fn finish(mut self) -> (u64, u64, String) {
        if !self.partial.is_empty() {
            let line = std::mem::take(&mut self.partial);
            self.line(line);
        }
        let excerpt = render(&self.head, self.tail.make_contiguous(), self.lines);
        (self.lines, self.bytes, excerpt)
    }
}

fn clip(line: &str) -> String {
    if line.chars().count() <= MAX_LINE {
        return line.to_string();
    }
    let kept: String = line.chars().take(MAX_LINE).collect();
    format!("{kept} …[clipped]")
}

/// Remove ANSI escape sequences (CSI and OSC) for the text excerpt. The log keeps them.
pub fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            if c != '\r' {
                out.push(c);
            }
            continue;
        }
        match chars.peek() {
            Some('[') => {
                chars.next();
                for n in chars.by_ref() {
                    if ('@'..='~').contains(&n) {
                        break;
                    }
                }
            }
            Some(']') => {
                chars.next();
                while let Some(n) = chars.next() {
                    if n == '\u{7}' {
                        break;
                    }
                    if n == '\u{1b}' && chars.peek() == Some(&'\\') {
                        chars.next();
                        break;
                    }
                }
            }
            _ => {
                chars.next();
            }
        }
    }
    out
}

/// `6.1 MB`, `2.0 KB`, `512 B`.
pub fn size(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

/// `48 213`: thousands separated by a space, as the proposal writes counts.
pub fn count(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(' ');
        }
        out.push(c);
    }
    out
}

/// `text` without the `n | ` line numbers an excerpt or a read output carries, for a viewer that
/// numbers lines itself. A line without one (an elision note) is kept as it is.
pub fn unnumbered(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let lead = line.len() - line.trim_start_matches(' ').len();
        let digits = line[lead..]
            .chars()
            .take_while(char::is_ascii_digit)
            .count();
        match line[lead + digits..].strip_prefix(" | ") {
            Some(rest) if digits > 0 => out.push_str(rest),
            _ => out.push_str(line),
        }
    }
    out
}

/// The marker line that stands for the lines an excerpt leaves out:
/// `… lines 31–5461 not shown (5431 lines) …`. Plain digits, so a reader can parse it: the
/// first line after the marker is line `to + 1`.
pub fn marker(from: u64, to: u64) -> String {
    format!("… lines {from}–{to} not shown ({} lines) …", to - from + 1)
}

/// The range a [`marker`] line names.
/// The line must be exactly what [`marker`] writes: the count must match the range.
pub fn parse_marker(line: &str) -> Option<(u64, u64)> {
    let rest = line.strip_prefix("… lines ")?;
    let (from, rest) = rest.split_once('–')?;
    let (to, _) = rest.split_once(' ')?;
    let (from, to): (u64, u64) = (from.parse().ok()?, to.parse().ok()?);
    (from <= to && line == marker(from, to)).then_some((from, to))
}

/// The head and the tail as raw lines with a [`marker`] between them, cut to [`MAX_BYTES`] by
/// dropping lines from the inside out: the marker's range grows, so every line keeps its number.
fn render(head: &[(u64, String)], tail: &[(u64, String)], lines: u64) -> String {
    let mut head: Vec<&(u64, String)> = head.iter().collect();
    let mut tail: VecDeque<&(u64, String)> = tail.iter().collect();
    let size_of = |head: &[&(u64, String)], tail: &VecDeque<&(u64, String)>| {
        head.iter()
            .chain(tail.iter())
            .map(|(_, t)| t.len() + 1)
            .sum::<usize>()
            + 64
    };
    while size_of(&head, &tail) > MAX_BYTES && !(head.is_empty() && tail.is_empty()) {
        let h: usize = head.iter().map(|(_, t)| t.len()).sum();
        let t: usize = tail.iter().map(|(_, t)| t.len()).sum();
        if h >= t && !head.is_empty() || tail.is_empty() {
            head.pop();
        } else {
            tail.pop_front();
        }
    }
    let mut out = String::new();
    let mut next = 1;
    for (n, t) in head.iter().chain(tail.iter()) {
        if *n > next {
            out.push_str(&marker(next, n - 1));
            out.push('\n');
        }
        out.push_str(t);
        out.push('\n');
        next = n + 1;
    }
    // Lines cut from the end, when the cap emptied the tail.
    let last = tail.back().or(head.last()).map(|(n, _)| *n).unwrap_or(0);
    if lines > last {
        out.push_str(&marker(last + 1, lines));
        out.push('\n');
    }
    out
}

/// A line of the old form: `n | text`, the number right-aligned. Answers the number, the text and
/// where ` | ` starts (the alignment).
fn old_row(line: &str) -> Option<(u64, &str, usize)> {
    let lead = line.len() - line.trim_start_matches(' ').len();
    let digits = line[lead..]
        .chars()
        .take_while(char::is_ascii_digit)
        .count();
    let n = line[lead..lead + digits].parse().ok()?;
    let rest = &line[lead + digits..];
    let text = rest.strip_prefix(" | ").or((rest == " |").then_some(""))?;
    Some((n, text, lead + digits))
}

/// An old summary line, exactly as the old form wrote it.
fn old_summary(line: &str) -> bool {
    line.starts_with("… ")
        && (line.ends_with(" elided — open full output") || line.contains(" excerpt capped at "))
}

/// How many of the last lines are Kubiq's own notes, appended after the output by the projection:
/// at most two `[runbook: …]` lines. A retry note (`[runbook: try …`) is a line of the log.
fn trailing_notes(rows: &[&str]) -> usize {
    rows.iter()
        .rev()
        .take(2)
        .take_while(|l| {
            l.starts_with("[runbook: ") && l.ends_with(']') && !l.starts_with("[runbook: try ")
        })
        .count()
}

/// The old excerpt form (`n | text` lines, before the raw form), told strictly so real output
/// that looks like a table stays raw: numbers start at 1 and rise by exactly 1, except across an
/// old summary line, and are all right-aligned to one width. Only Kubiq's trailing notes may be
/// unnumbered. Output that is exactly such a listing of itself cannot be told apart.
fn numbered_form(text: &str) -> bool {
    let rows: Vec<&str> = text.lines().collect();
    let body = &rows[..rows.len() - trailing_notes(&rows)];
    let (mut prev, mut gap, mut width) = (0u64, false, None);
    for line in body {
        if old_summary(line) {
            if prev == 0 {
                return false;
            }
            gap = true;
            continue;
        }
        let Some((n, _, at)) = old_row(line) else {
            return false;
        };
        let follows = n == prev + 1 || (gap && n > prev + 1);
        if !follows || *width.get_or_insert(at) != at {
            return false;
        }
        (prev, gap) = (n, false);
    }
    prev > 0
}

/// Each display line of an excerpt with its real line number in the log: `None` for a note (the
/// [`marker`], a `[runbook: …]` line Kubiq added after the output). Reads both forms: the raw one
/// (numbers counted from 1, a marker skipping its range) and the older `n | text` one.
pub fn lines(text: &str) -> Vec<(Option<u64>, &str)> {
    if numbered_form(text) {
        return text
            .lines()
            .map(|line| match old_row(line) {
                Some((n, t, _)) => (Some(n), t),
                None => (None, line),
            })
            .collect();
    }
    lines_raw(text)
}

/// [`lines`] for a text known to be in the raw form (an `output` block that has `ordinal=`): no
/// guess about the old form.
pub fn lines_raw(text: &str) -> Vec<(Option<u64>, &str)> {
    let rows: Vec<&str> = text.lines().collect();
    let notes = trailing_notes(&rows);
    let mut next = 1;
    rows.iter()
        .enumerate()
        .map(|(i, line)| {
            if i >= rows.len() - notes {
                return (None, *line);
            }
            match parse_marker(line).filter(|(from, _)| *from == next) {
                Some((_, to)) => {
                    next = to + 1;
                    (None, *line)
                }
                None => {
                    next += 1;
                    (Some(next - 1), *line)
                }
            }
        })
        .collect()
}

/// An excerpt in the raw form, whichever form it was recorded in: an old `n | text` excerpt loses
/// its numbers and gets [`marker`] lines for the gaps they showed. A raw one comes back unchanged.
pub fn raw(text: &str) -> String {
    if !numbered_form(text) {
        return text.to_string();
    }
    let mut out = String::new();
    let mut next = 1;
    for (n, line) in lines(text) {
        match n {
            Some(n) => {
                if n > next {
                    out.push_str(&marker(next, n - 1));
                    out.push('\n');
                }
                out.push_str(line);
                out.push('\n');
                next = n + 1;
            }
            // An old summary line: the next numbered line writes its range.
            None if line.starts_with("… ") => {}
            None => {
                out.push_str(line);
                out.push('\n');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unnumbered_drops_the_line_numbers_only() {
        let text = " 9 | a | b\n10 | \n… 3 lines elided\n";
        assert_eq!(unnumbered(text), "a | b\n\n… 3 lines elided\n");
        assert_eq!(unnumbered("x | y\n"), "x | y\n");
    }

    fn collect(text: &str, chunk: usize) -> (u64, u64, String) {
        let mut c = Collector::new();
        for part in text.as_bytes().chunks(chunk.max(1)) {
            c.push(part);
        }
        c.finish()
    }

    #[test]
    fn a_short_output_is_kept_whole_and_raw() {
        let (lines, bytes, ex) = collect("one\ntwo\nthree", 2);
        assert_eq!((lines, bytes), (3, 13));
        assert_eq!(ex, "one\ntwo\nthree\n");
        assert_eq!(
            super::lines(&ex),
            [(Some(1), "one"), (Some(2), "two"), (Some(3), "three")]
        );
    }

    #[test]
    fn a_long_output_keeps_head_and_tail_and_a_marker_with_the_range() {
        let text: String = (1..=48213).map(|n| format!("line {n}\n")).collect();
        let (lines, bytes, ex) = collect(&text, 4096);
        assert_eq!(lines, 48213);
        assert_eq!(bytes, text.len() as u64);
        let rows: Vec<&str> = ex.lines().collect();
        assert_eq!(rows.len(), HEAD + 1 + TAIL);
        assert_eq!(rows[0], "line 1");
        assert_eq!(rows[HEAD], "… lines 31–48183 not shown (48153 lines) …");
        assert_eq!(rows[HEAD + 1], "line 48184");
        let numbered = super::lines(&ex);
        assert_eq!(numbered[HEAD], (None, rows[HEAD]));
        assert_eq!(numbered[HEAD + 1], (Some(48184), "line 48184"));
        assert_eq!(*numbered.last().unwrap(), (Some(48213), "line 48213"));
    }

    #[test]
    fn huge_lines_are_clipped_and_the_cap_widens_the_marker() {
        let text: String = (0..60).map(|_| "x".repeat(5000) + "\n").collect();
        let (_, _, ex) = collect(&text, 999);
        assert!(ex.len() <= MAX_BYTES, "{}", ex.len());
        assert!(ex.contains("[clipped]"));
        let numbered = super::lines(&ex);
        let marker = numbered.iter().find(|(n, _)| n.is_none()).unwrap().1;
        let (from, to) = parse_marker(marker).unwrap();
        let after = numbered.iter().skip_while(|(n, _)| n.is_some()).nth(1);
        assert_eq!(after.map(|(n, _)| *n), Some(Some(to + 1)), "{marker}");
        assert_eq!(numbered[0].0, Some(1));
        assert!(from > 1);
    }

    #[test]
    fn output_that_only_looks_numbered_stays_raw() {
        let raw_rows = |text: &str| -> Vec<Option<u64>> {
            assert_eq!(raw(text), text, "raw() must not rewrite it");
            super::lines(text).into_iter().map(|(n, _)| n).collect()
        };
        // A gap with no summary line, a start past 1, a misaligned column.
        assert_eq!(raw_rows("1 | a\n3 | b\n"), [Some(1), Some(2)]);
        assert_eq!(raw_rows("2 | x\n3 | y\n"), [Some(1), Some(2)]);
        assert_eq!(raw_rows(" 9 | a\n10 | b\n 11 | c\n").len(), 3);
        assert_eq!(raw_rows("1 | a\nplain\n"), [Some(1), Some(2)]);
        // A marker lookalike: a wrong count, or a range that does not follow on.
        assert_eq!(
            raw_rows("x\n… lines 2–4 not shown (9 lines) …\ny\n"),
            [Some(1), Some(2), Some(3)]
        );
        assert_eq!(
            raw_rows("… lines 5–9 not shown (5 lines) …\ny\n"),
            [Some(1), Some(2)]
        );
        // A retry note is a line of the log; a note Kubiq appended is not.
        assert_eq!(raw_rows("a\n[runbook: try 2 of 3]\n"), [Some(1), Some(2)]);
        assert_eq!(raw_rows("a\n[runbook: no shell]\n"), [Some(1), None]);
        // Only the last two lines can be notes.
        assert_eq!(
            raw_rows("[runbook: a]\n[runbook: b]\n[runbook: c]\n"),
            [Some(1), None, None]
        );
    }

    #[test]
    fn an_old_numbered_excerpt_still_reads_and_turns_raw() {
        let old =
            "    1 | one\n    2 | \n… 5 lines / 1.0 KB elided — open full output\n    8 | eight\n";
        assert_eq!(
            super::lines(old),
            [
                (Some(1), "one"),
                (Some(2), ""),
                (None, "… 5 lines / 1.0 KB elided — open full output"),
                (Some(8), "eight")
            ]
        );
        let new = raw(old);
        assert_eq!(new, "one\n\n… lines 3–7 not shown (5 lines) …\neight\n");
        assert_eq!(raw(&new), new);
        assert_eq!(super::lines(&new)[3], (Some(8), "eight"));
        // A note Kubiq added after the output has no number.
        let noted = format!("{new}[runbook: no shell]\n");
        assert_eq!(super::lines(&noted)[4], (None, "[runbook: no shell]"));
    }

    #[test]
    fn ansi_is_stripped_from_the_excerpt() {
        assert_eq!(strip_ansi("\u{1b}[31mred\u{1b}[0m ok\r"), "red ok");
        assert_eq!(strip_ansi("\u{1b}]0;title\u{7}x"), "x");
    }

    #[test]
    fn counts_and_sizes_read_like_the_proposal() {
        assert_eq!(count(48213), "48 213");
        assert_eq!(count(7), "7");
        assert_eq!(size(6_400_000), "6.1 MB");
    }
}
