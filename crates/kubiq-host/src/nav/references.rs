//! Find references: a whole-word, case-sensitive search for a name, then one parse of each file
//! that contains it to say what every occurrence is (`kubiq_code::classify`).
//!
//! The same at every index level — the index only narrows which files are read. Occurrences
//! stream back in batches, in path order and then file order, and the search stops at
//! [`MAX_REFERENCES`] with `truncated` set.

use grep_matcher::Matcher;
use kubiq_code::Role;
use kubiq_proto::messages::Message;
use kubiq_proto::nav::{NavHit, NavRole};

use super::files::{self, Needle};
use super::{BATCH_HITS, Job, MAX_REFERENCES};

/// Run one references search to its `ReferencesFinished`.
pub fn run(job: &Job, name: &str, text_matches: bool) {
    let needle = Needle::name(name);
    let Some(matcher) = needle.matcher() else {
        finish(job, false);
        return;
    };
    let (paths, mut truncated) = files::containing(job, &needle, usize::MAX);
    let mut batch: Vec<NavHit> = Vec::new();
    let mut total = 0usize;
    for rel in paths {
        if job.cancelled() {
            break;
        }
        let Some(text) = files::read(&job.root.join(&rel), &matcher) else {
            continue;
        };
        let hits = occurrences(&rel, &text, &matcher, text_matches);
        for hit in hits {
            if total >= MAX_REFERENCES {
                truncated = true;
                break;
            }
            total += 1;
            batch.push(hit);
        }
        if batch.len() >= BATCH_HITS {
            send(job, std::mem::take(&mut batch));
        }
        if total >= MAX_REFERENCES {
            truncated = true;
            break;
        }
    }
    if !batch.is_empty() {
        send(job, batch);
    }
    finish(job, truncated);
}

/// Every occurrence of the matcher in one file, classified, without the `Text` ones unless asked.
pub fn occurrences(
    rel: &str,
    text: &str,
    matcher: &grep_regex::RegexMatcher,
    text_matches: bool,
) -> Vec<NavHit> {
    let mut ranges = Vec::new();
    let _ = matcher.find_iter(text.as_bytes(), |m| {
        ranges.push(m.start()..m.end());
        true
    });
    let roles = kubiq_code::classify(text, &kubiq_code::extension(rel), &ranges);
    let starts: Vec<usize> = std::iter::once(0)
        .chain(text.match_indices('\n').map(|(at, _)| at + 1))
        .collect();
    let path = rel.replace('\\', "/");
    ranges
        .into_iter()
        .zip(roles)
        .filter(|(_, role)| text_matches || *role != Role::Text)
        .map(|(range, role)| {
            let line = starts.partition_point(|&start| start <= range.start) - 1;
            let start = starts[line];
            let end = text[start..].find('\n').map_or(text.len(), |at| start + at);
            NavHit {
                path: path.clone(),
                line: line as u32 + 1,
                col: (range.start - start) as u32,
                range: (range.start as u32, range.end as u32),
                line_text: text[start..end].trim_end_matches('\r').to_string(),
                role: match role {
                    Role::Definition => NavRole::Definition,
                    Role::Reference => NavRole::Reference,
                    Role::Text => NavRole::Text,
                },
            }
        })
        .collect()
}

fn send(job: &Job, hits: Vec<NavHit>) {
    job.reply_to.send(Message::ReferencesBatch {
        pane_id: job.pane_id,
        nav_id: job.nav_id,
        hits,
    });
}

fn finish(job: &Job, truncated: bool) {
    job.reply_to.send(Message::ReferencesFinished {
        pane_id: job.pane_id,
        nav_id: job.nav_id,
        truncated,
    });
}
