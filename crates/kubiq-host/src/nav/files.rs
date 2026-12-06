//! The files of a project that contain a piece of text — the whole-word search every nav request
//! below `full` starts from, and every references search at every level.
//!
//! The same files content search would read: the full-text index names candidates when it is
//! ready and the text is at least one trigram long, filtered by the same excludes; otherwise
//! [`crate::search::walk::walks`] visits the project under its own ignore rules. Either way each
//! file is read and matched again, so a stale index costs a read and never a wrong file.

use std::path::Path;
use std::sync::Mutex;

use grep_matcher::Matcher;
use grep_regex::{RegexMatcher, RegexMatcherBuilder};

use super::Job;
use crate::index::{ceiling, text};

/// What to look for.
pub struct Needle<'a> {
    pub text: &'a str,
    /// Only where it stands as a whole word.
    pub word: bool,
    pub case_sensitive: bool,
}

impl<'a> Needle<'a> {
    /// A name, as a reference names it: whole word, exact case.
    pub fn name(text: &'a str) -> Self {
        Self {
            text,
            word: true,
            case_sensitive: true,
        }
    }

    /// The literal matcher for this needle. `None` for an empty one.
    pub fn matcher(&self) -> Option<RegexMatcher> {
        if self.text.is_empty() {
            return None;
        }
        RegexMatcherBuilder::new()
            .case_insensitive(!self.case_sensitive)
            .fixed_strings(true)
            .word(self.word)
            .build(self.text)
            .ok()
    }
}

/// The project-relative paths of the files that contain `needle`, sorted, at most `limit`, and
/// whether more were left out. Every file is matched again before `limit` applies, so the cut
/// keeps the first matching files in path order whichever way they were found.
pub fn containing(job: &Job, needle: &Needle, limit: usize) -> (Vec<String>, bool) {
    let Some(matcher) = needle.matcher() else {
        return (Vec::new(), false);
    };
    let (mut paths, mut truncated) = match candidates(job, needle) {
        Some((paths, truncated)) => {
            let paths = paths
                .into_iter()
                .filter(|rel| !job.cancelled() && read(&job.root.join(rel), &matcher).is_some())
                .collect();
            (paths, truncated)
        }
        None => (walk(job, &matcher), false),
    };
    paths.sort();
    if paths.len() > limit {
        paths.truncate(limit);
        truncated = true;
    }
    (paths, truncated)
}

/// A file's text when it is one the index would keep and `matcher` finds something in it.
pub fn read(abs: &Path, matcher: &RegexMatcher) -> Option<String> {
    let len = std::fs::metadata(abs).ok()?.len();
    if !text::indexable(abs, len) {
        return None;
    }
    let body = std::fs::read_to_string(abs).ok()?;
    matcher
        .is_match(body.as_bytes())
        .unwrap_or(false)
        .then_some(body)
}

/// The paths the full-text index names, filtered by the project's excludes, or `None` when the
/// index cannot answer — no index, not ready, too short a needle, or an error.
fn candidates(job: &Job, needle: &Needle) -> Option<(Vec<String>, bool)> {
    let index = job.index.as_ref()?;
    if !index.ready() || needle.text.chars().count() < ceiling::MIN_QUERY_CHARS {
        return None;
    }
    // Every candidate, not content search's first 2,000 by path: the whole-word re-check runs
    // first and the caller's own ceiling after it, so the index level never changes which files
    // are kept. The index's own file ceiling is the only bound left, and it makes the answer
    // partial.
    let (paths, truncated) = match index.candidates_up_to(needle.text, ceiling::FILES) {
        Ok(Some(found)) => found,
        Ok(None) => return None,
        Err(error) => {
            tracing::warn!(%error, "the index could not answer a nav request; walking instead");
            return None;
        }
    };
    let over = crate::search::worker::overrides(&job.root, &[], &job.excludes)?;
    let paths = paths
        .into_iter()
        .filter(|rel| crate::search::worker::allowed(&over, &job.root, &job.root.join(rel)))
        .collect();
    Some((paths, truncated || index.capped()))
}

/// Every file the walk visits that `matcher` finds something in.
fn walk(job: &Job, matcher: &RegexMatcher) -> Vec<String> {
    let walks = match crate::search::walk::walks(&job.root, &job.root, &[], &job.excludes) {
        Ok(walks) => walks,
        Err(error) => {
            tracing::warn!(%error, "the nav walk could not start");
            return Vec::new();
        }
    };
    let found: Mutex<Vec<String>> = Mutex::new(Vec::new());
    for builder in walks {
        builder.build_parallel().run(|| {
            let found = &found;
            Box::new(move |entry| {
                if job.cancelled() {
                    return ignore::WalkState::Quit;
                }
                let Ok(entry) = entry else {
                    return ignore::WalkState::Continue;
                };
                if !entry.file_type().is_some_and(|kind| kind.is_file()) {
                    return ignore::WalkState::Continue;
                }
                if read(entry.path(), matcher).is_some() {
                    let rel = crate::index::relative(&job.root, entry.path());
                    if let Ok(mut found) = found.lock() {
                        found.push(rel);
                    }
                }
                ignore::WalkState::Continue
            })
        });
    }
    found.into_inner().unwrap_or_default()
}
