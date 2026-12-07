//! Find references: a whole-word, case-sensitive search for a name, then one parse of each file
//! that contains it to say what every occurrence is (`kubiq_code::classify`).
//!
//! The same at every index level — the index only narrows which files are read. Occurrences
//! stream back in batches, in path order and then file order. A batch goes out when it holds
//! [`BATCH_HITS`] occurrences or [`BATCH_BYTES`] of text, in the middle of a file if it must, so no
//! frame grows with the file. One file answers at most [`MAX_FILE_HITS`] occurrences and the
//! search at most [`MAX_REFERENCES`]; `truncated` is set only when an occurrence was left out.

use grep_matcher::Matcher;
use kubiq_code::Role;
use kubiq_proto::messages::Message;
use kubiq_proto::nav::{HIT_LINE_BYTES, NavHit, NavRole};

use super::files::{self, Needle};
use super::{BATCH_BYTES, BATCH_HITS, Job, MAX_FILE_HITS, MAX_REFERENCES};

/// Run one references search to its `ReferencesFinished`. A window that has gone stops it: no
/// `ReferencesFinished` is sent to nobody.
pub fn run(job: &Job, name: &str, text_matches: bool) {
    if let Some(truncated) = collect(job, name, text_matches, MAX_REFERENCES, |hits| {
        send(job, hits)
    }) {
        finish(job, truncated);
    }
}

/// Search for `name` and hand each batch of at most `limit` occurrences in all to `emit`. The
/// answer is `truncated`, or `None` when `emit` answered `false` and the search stopped there.
/// The window's search and an agent's `find_references` both run this.
pub fn collect(
    job: &Job,
    name: &str,
    text_matches: bool,
    limit: usize,
    mut emit: impl FnMut(Vec<NavHit>) -> bool,
) -> Option<bool> {
    let needle = Needle::name(name);
    let Some(matcher) = needle.matcher() else {
        return Some(false);
    };
    let (paths, mut truncated) = files::containing(job, &needle, usize::MAX);
    let mut batch: Vec<NavHit> = Vec::new();
    let mut bytes = 0usize;
    let mut total = 0usize;
    'files: for rel in paths {
        if job.cancelled() {
            break;
        }
        let Some(text) = files::read(&job.root.join(&rel), &matcher) else {
            continue;
        };
        let (hits, dropped) = occurrences(&rel, &text, &matcher, text_matches, MAX_FILE_HITS);
        truncated |= dropped;
        for hit in hits {
            if total >= limit {
                // Only now is an occurrence actually left out.
                truncated = true;
                break 'files;
            }
            total += 1;
            bytes += hit.path.len() + hit.line_text.len();
            batch.push(hit);
            if batch.len() >= BATCH_HITS || bytes >= BATCH_BYTES {
                bytes = 0;
                if !emit(std::mem::take(&mut batch)) {
                    return None;
                }
            }
        }
    }
    if !batch.is_empty() && !emit(batch) {
        return None;
    }
    Some(truncated)
}

/// The occurrences of the matcher in one file, classified, without the `Text` ones unless asked,
/// at most `limit`. The flag is true when an occurrence past `limit` was dropped.
pub fn occurrences(
    rel: &str,
    text: &str,
    matcher: &grep_regex::RegexMatcher,
    text_matches: bool,
    limit: usize,
) -> (Vec<NavHit>, bool) {
    let mut ranges = Vec::new();
    let _ = matcher.find_iter(text.as_bytes(), |m| {
        ranges.push(m.start()..m.end());
        true
    });
    let roles = kubiq_code::classify(text, &kubiq_code::extension(rel), &ranges);
    let kept: Vec<_> = ranges
        .into_iter()
        .zip(roles)
        .filter(|(_, role)| text_matches || *role != Role::Text)
        .collect();
    let dropped = kept.len() > limit;
    let starts: Vec<usize> = std::iter::once(0)
        .chain(text.match_indices('\n').map(|(at, _)| at + 1))
        .collect();
    let path = rel.replace('\\', "/");
    let hits = kept
        .into_iter()
        .take(limit)
        .map(|(range, role)| {
            let line = starts.partition_point(|&start| start <= range.start) - 1;
            let start = starts[line];
            let end = text[start..].find('\n').map_or(text.len(), |at| start + at);
            let whole = text[start..end].trim_end_matches('\r');
            let col = range.start - start;
            let (line_text, mark) = window(whole, col, col + range.len());
            NavHit {
                path: path.clone(),
                line: line as u32 + 1,
                col: col as u32,
                range: (range.start as u32, range.end as u32),
                line_text,
                mark,
                role: match role {
                    Role::Definition => NavRole::Definition,
                    Role::Reference => NavRole::Reference,
                    Role::Text => NavRole::Text,
                },
            }
        })
        .collect();
    (hits, dropped)
}

/// The part of `line` sent with an occurrence at `start..end`, and the occurrence's range inside
/// it. The whole line when it fits in [`HIT_LINE_BYTES`]. Otherwise a window that keeps about a
/// third of the room ahead of the name, cut on character boundaries.
pub fn window(line: &str, start: usize, end: usize) -> (String, (u32, u32)) {
    let end = end.min(line.len());
    if line.len() <= HIT_LINE_BYTES {
        return (line.to_string(), (start as u32, end as u32));
    }
    let before = HIT_LINE_BYTES.saturating_sub(end - start) / 3;
    let mut from = start.saturating_sub(before);
    while !line.is_char_boundary(from) {
        from += 1;
    }
    let mut to = (from + HIT_LINE_BYTES).clamp(end, line.len());
    while !line.is_char_boundary(to) {
        to -= 1;
    }
    (
        line[from..to].to_string(),
        ((start - from) as u32, (end - from) as u32),
    )
}

fn send(job: &Job, hits: Vec<NavHit>) -> bool {
    job.reply_to.send(Message::ReferencesBatch {
        pane_id: job.pane_id,
        nav_id: job.nav_id,
        hits,
    })
}

fn finish(job: &Job, truncated: bool) {
    job.reply_to.send(Message::ReferencesFinished {
        pane_id: job.pane_id,
        nav_id: job.nav_id,
        truncated,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_line_travels_whole() {
        assert_eq!(window("d.bark();", 2, 6), ("d.bark();".to_string(), (2, 6)));
    }

    #[test]
    fn a_long_line_is_windowed_around_the_name_on_char_boundaries() {
        let line = format!("{}bark{}", "é".repeat(500), "ü".repeat(500));
        let start = "é".repeat(500).len();
        let (text, mark) = window(&line, start, start + 4);
        assert!(text.len() <= HIT_LINE_BYTES);
        assert_eq!(&text[mark.0 as usize..mark.1 as usize], "bark");
        assert!(mark.0 > 0);
    }

    #[test]
    fn a_name_at_either_end_of_a_long_line_stays_in_the_window() {
        let line = format!("bark{}", "x".repeat(1000));
        let (text, mark) = window(&line, 0, 4);
        assert_eq!((text.len(), mark), (HIT_LINE_BYTES, (0, 4)));
        let line = format!("{}bark", "x".repeat(1000));
        let (text, mark) = window(&line, 1000, 1004);
        assert_eq!(&text[mark.0 as usize..mark.1 as usize], "bark");
        assert!(text.ends_with("bark"));
    }
}
