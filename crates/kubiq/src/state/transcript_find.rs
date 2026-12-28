//! Find in a chat transcript (⌘F): what the bar searches, the hits it found, and which one is
//! current. The bar and its keys are `ui::conversation::find`.
//!
//! **The bar searches what a reader reads as prose: every user turn and every agent message.**
//! Thinking boxes and tool cards are left out. Both fold away, and a hit inside a closed box is a
//! hit the reader cannot see.
//!
//! A hit is a byte range of the **markdown source** the row draws — the agent's body as it is, a
//! user turn as [`user_markdown`] gives it. `kubiq_md` scans the rendered text (syntax dropped) and
//! maps each match back to source, so `**bold**` is found by `bold` and `*` finds nothing. The row
//! converts the range to its own rendered text when it paints the highlight.

use std::collections::HashMap;
use std::ops::Range;

use gpui::{Entity, Subscription};
use gpui_component::input::InputState;
use kubiq_md::FindOptions;
use kubiq_proto::work::mail_sender;

use super::conversation::ConvBlock;

/// One hit: the block it is in, and its range in that block's markdown source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub block: usize,
    pub range: Range<usize>,
}

/// One chat surface's find state. It lives on the slot's [`super::conversation::TranscriptScroll`],
/// so the chat tab and its focus mode share it.
#[derive(Default)]
pub struct TranscriptFind {
    pub open: bool,
    pub options: FindOptions,
    /// The bar's field, made on the first open: a `gpui_component` input needs a `Window`.
    pub input: Option<Entity<InputState>>,
    pub watch: Option<Subscription>,
    /// A hash of what [`Self::hits`] was computed from.
    pub stamp: Option<u64>,
    pub hits: Vec<Hit>,
    pub current: Option<usize>,
    /// A new query, a flipped facet or a reopened bar: the next refresh lands on a hit.
    pub fresh: bool,
    /// Each block's hits for the query in [`Self::cache_query`], with the source length they were
    /// found in. Only a block whose text moved is scanned again, so a streamed reply does not
    /// re-parse the whole transcript at every delta.
    cache: HashMap<usize, (usize, Vec<Range<usize>>)>,
    cache_query: Option<(String, bool, bool)>,
}

impl TranscriptFind {
    /// Every hit in `visible`, in transcript order, reusing the scans of blocks whose text did not
    /// move since the last call with the same query.
    pub fn search(&mut self, blocks: &[ConvBlock], visible: &[usize], query: &str) {
        let key = (
            query.to_string(),
            self.options.case_sensitive,
            self.options.whole_word,
        );
        if self.cache_query.as_ref() != Some(&key) {
            self.cache.clear();
            self.cache_query = Some(key);
        }
        let mut hits = Vec::new();
        for &ix in visible {
            let Some(source) = blocks.get(ix).and_then(block_source) else {
                continue;
            };
            let found = match self.cache.get(&ix) {
                Some((len, found)) if *len == source.len() => found.clone(),
                _ => {
                    let found = block_hits(&source, query, self.options);
                    self.cache.insert(ix, (source.len(), found.clone()));
                    found
                }
            };
            hits.extend(found.into_iter().map(|range| Hit { block: ix, range }));
        }
        self.hits = hits;
    }

    /// Drop the hits and the scans: the bar closed.
    pub fn forget(&mut self) {
        self.hits.clear();
        self.current = None;
        self.stamp = None;
        self.cache.clear();
        self.cache_query = None;
    }

    /// The hits in `block`, each with whether it is the current one. Empty while the bar is shut.
    pub fn marks(&self, block: usize) -> Vec<(Range<usize>, bool)> {
        if !self.open {
            return Vec::new();
        }
        self.hits
            .iter()
            .enumerate()
            .filter(|(_, hit)| hit.block == block)
            .map(|(at, hit)| (hit.range.clone(), Some(at) == self.current))
            .collect()
    }
}

/// The markdown a block draws as prose, or `None` for a block the bar does not search.
pub fn block_source(block: &ConvBlock) -> Option<String> {
    match block {
        ConvBlock::User { text, .. } => Some(user_source(text)),
        ConvBlock::Agent { body, .. } => Some(body.clone()),
        ConvBlock::Figure(block) => Some(block.figure.title.clone()),
        ConvBlock::Canvas(record) => Some(record.title.clone()),
        ConvBlock::Thought { .. } | ConvBlock::Tool { .. } | ConvBlock::Compacted => None,
    }
}

/// Every match of `query` in one block's markdown, as source ranges, in order. Matched against the
/// rendered text, so markdown syntax is not found and does not split a match.
pub fn block_hits(source: &str, query: &str, options: FindOptions) -> Vec<Range<usize>> {
    if query.trim().is_empty() {
        return Vec::new();
    }
    kubiq_md::parse(source)
        .find(query, options)
        .into_iter()
        .map(|m| m.range)
        .collect()
}

/// Every hit in the blocks of `visible`, in transcript order. [`TranscriptFind::search`] without
/// the cache.
pub fn find_hits(
    blocks: &[ConvBlock],
    visible: &[usize],
    query: &str,
    options: FindOptions,
) -> Vec<Hit> {
    visible
        .iter()
        .filter_map(|&ix| Some((ix, blocks.get(ix).and_then(block_source)?)))
        .flat_map(|(ix, source)| {
            block_hits(&source, query, options)
                .into_iter()
                .map(move |range| Hit { block: ix, range })
        })
        .collect()
}

/// What the bar says about the hits: nothing for an empty query, "no matches", or "3 of 17".
pub fn position_label(query: &str, count: usize, current: Option<usize>) -> String {
    match (query.trim().is_empty(), count, current) {
        (true, _, _) => String::new(),
        (false, 0, _) => "no matches".into(),
        (false, n, Some(c)) => format!("{} of {n}", c + 1),
        (false, n, None) => format!("{n} matches"),
    }
}

/// The markdown a sent turn draws. A turn that another agent sent loses the header the host wrote
/// on its first line, because the row says the sender. When the host joined several messages in one
/// turn, the later headers stay: each one says who wrote the text under it.
pub fn user_source(text: &str) -> String {
    let body = match mail_sender(text) {
        Some(_) => text.split_once('\n').map_or("", |(_, body)| body).trim_start(),
        None => text,
    };
    user_markdown(body)
}

/// A sent turn's text as markdown that keeps the author's line breaks: every single newline outside
/// a code fence becomes a hard break (two trailing spaces), where markdown would fold it into a
/// space. Fences are left byte for byte, so pasted code gets the agent's code-block treatment.
pub fn user_markdown(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    let mut fence: Option<(char, usize)> = None;
    let lines: Vec<&str> = text.split('\n').collect();
    for (at, line) in lines.iter().enumerate() {
        let line = line.trim_end_matches('\r');
        let trimmed = line.trim_start();
        let run = trimmed
            .chars()
            .take_while(|c| matches!(c, '`' | '~'))
            .count();
        // A backtick fence's info string cannot hold a backtick: ```` ```code``` ```` is inline code.
        let mark = trimmed.chars().next().filter(|c| {
            run >= 3 && !(fence.is_none() && *c == '`' && trimmed[run..].contains('`'))
        });
        match (fence, mark) {
            (None, Some(c)) => fence = Some((c, run)),
            (Some((open, len)), Some(c))
                if c == open && run >= len && trimmed[run..].trim().is_empty() =>
            {
                fence = None
            }
            _ => {}
        }
        out.push_str(line);
        if at + 1 < lines.len() {
            let next_blank = lines[at + 1].trim().is_empty();
            if fence.is_none()
                && mark.is_none()
                && !line.trim().is_empty()
                && !next_blank
                && !line.ends_with("  ")
            {
                out.push_str("  ");
            }
            out.push('\n');
        }
    }
    out
}
