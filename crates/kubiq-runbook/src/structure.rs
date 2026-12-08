//! Structural edits of the document text: move a section, delete it, rename a cell. Pure: each
//! takes the text and returns the new text, and keeps the file's line endings.
//!
//! **A section is a head block and the `output` blocks after it.** A head is any block that is not
//! blank prose and not an `output` block: a prose run (everything between two fences), a cell, or an
//! example fence. Its `output` blocks are the ones that follow it, blank lines between them
//! included ([`crate::edit::section_end`]). This is the viewer's own grouping: the block a row
//! draws, and the one [`crate::edit::Place::After`] names.
//!
//! **A section is addressed by its head's block index** in [`crate::format::scan`] of the same
//! text — the index the viewer enumerates blocks by. An index that is not a head (blank prose, an
//! `output` block) names no section. The by-id variants ([`move_cell`], [`delete_cell`]) address a
//! cell by its `#id` instead, for an agent that has no block index.
//!
//! Two prose runs that a move or a delete puts side by side read back as one prose run: the section
//! count can drop by one.

use std::collections::BTreeSet;
use std::ops::Range;

use crate::edit;
use crate::format::{self, BlockKind, Source};
use crate::model::{OUTPUT, Runbook};

/// Where a section goes, one step at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
}

/// Where a cell goes, for [`move_cell`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Move {
    /// Above the section before it.
    Up,
    /// Below the section after it.
    Down,
    /// Directly after the cell with this id (and its `output` blocks).
    After(String),
    /// Directly before the cell with this id.
    Before(String),
}

/// One section of a document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    /// Its head's block index.
    pub head: usize,
    /// Its bytes: from the head's first non-blank line to the end of its last block, the blank
    /// lines around it left out.
    pub span: Range<usize>,
}

fn is_head(text: &str, src: &Source, i: usize) -> bool {
    match &src.blocks[i].kind {
        BlockKind::Prose => !text[src.blocks[i].span.clone()].trim().is_empty(),
        BlockKind::Fence(f) => f.lang != OUTPUT,
    }
}

/// The sections of `text`, in document order. `output` blocks before the first head belong to
/// none.
pub fn sections(text: &str) -> Vec<Section> {
    let src = format::scan(text);
    (0..src.blocks.len())
        .filter(|i| is_head(text, &src, *i))
        .map(|head| {
            let span = &src.blocks[head].span;
            let piece = &text[span.clone()];
            let start = span.start + (piece.len() - piece.trim_start_matches(['\n', '\r']).len());
            let end = edit::section_end(text, &src, head);
            let end = start + text[start..end].trim_end().len();
            Section {
                head,
                span: start..end,
            }
        })
        .collect()
}

fn position(secs: &[Section], index: usize) -> Option<usize> {
    secs.iter().position(|s| s.head == index)
}

/// `text` with sections `a` and `b` (`a` first) swapped. The bytes between them stay where they
/// are.
fn swap(text: &str, a: &Range<usize>, b: &Range<usize>) -> String {
    let mut out = String::with_capacity(text.len());
    out.push_str(&text[..a.start]);
    out.push_str(&text[b.clone()]);
    out.push_str(&text[a.end..b.start]);
    out.push_str(&text[a.clone()]);
    out.push_str(&text[b.end..]);
    out
}

/// `text` with the section whose head is block `index` moved one section up or down. A cell
/// moves with its `output` blocks. `None`: `index` is not a head, or the section is already
/// first (`Up`) or last (`Down`).
pub fn move_section(text: &str, index: usize, dir: Direction) -> Option<String> {
    let secs = sections(text);
    let k = position(&secs, index)?;
    let (a, b) = match dir {
        Direction::Up => (secs.get(k.checked_sub(1)?)?, &secs[k]),
        Direction::Down => (&secs[k], secs.get(k + 1)?),
    };
    Some(swap(text, &a.span, &b.span))
}

/// `text` without the section whose head is block `index`: a cell goes with its `output` blocks.
/// `None`: `index` is not a head.
pub fn delete_section(text: &str, index: usize) -> Option<String> {
    let secs = sections(text);
    let k = position(&secs, index)?;
    let cut = &secs[k].span;
    Some(if k > 0 {
        // From the end of the section before: the blank lines after this one stay.
        format!("{}{}", &text[..secs[k - 1].span.end], &text[cut.end..])
    } else if let Some(next) = secs.get(1) {
        format!("{}{}", &text[..cut.start], &text[next.span.start..])
    } else {
        format!(
            "{}{}",
            &text[..cut.start],
            text[cut.end..].trim_start_matches(['\n', '\r'])
        )
    })
}

/// The block index of the cell `id` heads.
fn cell_block(text: &str, id: &str) -> Result<usize, String> {
    Runbook::parse(text)
        .cells
        .iter()
        .find(|c| c.explicit && c.id == id)
        .map(|c| c.block)
        .ok_or_else(|| format!("no cell #{id}"))
}

/// `text` with cell `id` (and its `output` blocks) moved. Refused, with the sentence to show, when
/// a cell is missing or the move goes nowhere.
pub fn move_cell(text: &str, id: &str, to: &Move) -> Result<String, String> {
    let index = cell_block(text, id)?;
    let (other, after) = match to {
        Move::Up => {
            return move_section(text, index, Direction::Up)
                .ok_or_else(|| format!("#{id} is already first"));
        }
        Move::Down => {
            return move_section(text, index, Direction::Down)
                .ok_or_else(|| format!("#{id} is already last"));
        }
        Move::After(other) => (other, true),
        Move::Before(other) => (other, false),
    };
    if other == id {
        return Err(format!("#{id} cannot move relative to itself"));
    }
    cell_block(text, other)?;
    let secs = sections(text);
    let k = position(&secs, index).ok_or_else(|| format!("no cell #{id}"))?;
    let chunk = text[secs[k].span.clone()].to_string();
    let rest = delete_section(text, index).ok_or_else(|| format!("no cell #{id}"))?;
    let target = cell_block(&rest, other)?;
    let src = format::scan(&rest);
    let at = if after {
        edit::section_end(&rest, &src, target)
    } else {
        sections(&rest)
            .into_iter()
            .find(|s| s.head == target)
            .map(|s| s.span.start)
            .ok_or_else(|| format!("no cell #{other}"))?
    };
    Ok(edit::insert_at(&rest, at, &chunk))
}

/// `text` without cell `id` and its `output` blocks.
pub fn delete_cell(text: &str, id: &str) -> Result<String, String> {
    let index = cell_block(text, id)?;
    delete_section(text, index).ok_or_else(|| format!("no cell #{id}"))
}

/// Whether `id` can be a cell id: ASCII letters, digits, `-` and `_`, a letter or digit first.
/// That keeps it whole in `needs=a,b`, in an attribute group and in a log file's name.
pub fn valid_id(id: &str) -> bool {
    id.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Every id `book` names: its cells, their `needs=` and `check-of=`, its `output` blocks' `cell=`.
fn used_ids(book: &Runbook) -> BTreeSet<&str> {
    let mut used: BTreeSet<&str> = BTreeSet::new();
    for c in &book.cells {
        used.insert(&c.id);
        used.extend(c.needs.iter().flatten().map(String::as_str));
        used.extend(c.check_of.as_deref());
    }
    for b in &book.source.blocks {
        if let BlockKind::Fence(f) = &b.kind
            && f.lang == OUTPUT
        {
            used.extend(f.attrs.as_ref().and_then(|a| a.get("cell")));
        }
    }
    used
}

/// One item of an attribute group: its bytes, its key, and its value with the quote it had.
struct Token {
    range: Range<usize>,
    key: String,
    value: Option<(String, Option<char>)>,
}

/// The items of an attribute group, read as [`format::parse_attrs`] reads them.
fn tokens(s: &str) -> Vec<Token> {
    let b: Vec<(usize, char)> = s.char_indices().collect();
    let mut out = Vec::new();
    let mut i = 0;
    loop {
        while i < b.len() && b[i].1.is_whitespace() {
            i += 1;
        }
        if i >= b.len() {
            break;
        }
        let start = b[i].0;
        let mut key = String::new();
        while i < b.len() && !b[i].1.is_whitespace() && b[i].1 != '=' {
            key.push(b[i].1);
            i += 1;
        }
        let mut value = None;
        if i < b.len() && b[i].1 == '=' {
            i += 1;
            let mut v = String::new();
            if i < b.len() && (b[i].1 == '"' || b[i].1 == '\'') {
                let q = b[i].1;
                i += 1;
                while i < b.len() {
                    let c = b[i].1;
                    i += 1;
                    if c == '\\' {
                        if i < b.len() {
                            v.push(b[i].1);
                            i += 1;
                        }
                    } else if c == q {
                        break;
                    } else {
                        v.push(c);
                    }
                }
                value = Some((v, Some(q)));
            } else {
                while i < b.len() && !b[i].1.is_whitespace() {
                    v.push(b[i].1);
                    i += 1;
                }
                value = Some((v, None));
            }
        }
        let end = b.get(i).map_or(s.len(), |(at, _)| *at);
        out.push(Token {
            range: start..end,
            key,
            value,
        });
    }
    out
}

/// `key=value` back as text, quoted as it was.
fn pair(key: &str, value: &str, quote: Option<char>) -> String {
    match quote {
        Some(q) => {
            let escaped = value.replace('\\', "\\\\").replace(q, &format!("\\{q}"));
            format!("{key}={q}{escaped}{q}")
        }
        None => format!("{key}={value}"),
    }
}

/// `value` (a `needs=` list or a single id) with every item naming `from` naming `to`, its `#`
/// and the spaces around it kept. `None` when no item names `from`.
fn renamed_list(value: &str, from: &str, to: &str) -> Option<String> {
    let mut hit = false;
    let items: Vec<String> = value
        .split(',')
        .map(|item| {
            let bare = item.trim();
            if bare.trim_start_matches('#') == from {
                hit = true;
                let hashes = &bare[..bare.len() - bare.trim_start_matches('#').len()];
                item.replacen(bare, &format!("{hashes}{to}"), 1)
            } else {
                item.to_string()
            }
        })
        .collect();
    hit.then(|| items.join(","))
}

/// The inline code spans of a prose piece: a run of backticks to the next run of the same length.
/// An unclosed run is literal text.
fn code_spans(piece: &str) -> Vec<Range<usize>> {
    let b = piece.as_bytes();
    let run = |at: usize| b[at..].iter().take_while(|c| **c == b'`').count();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'`' {
            i += 1;
            continue;
        }
        let n = run(i);
        let mut j = i + n;
        let mut close = None;
        while j < b.len() {
            if b[j] == b'`' {
                let m = run(j);
                if m == n {
                    close = Some(j + m);
                    break;
                }
                j += m;
            } else {
                j += 1;
            }
        }
        match close {
            Some(end) => {
                out.push(i..end);
                i = end;
            }
            None => i += n,
        }
    }
    out
}

/// `text` with cell `from` renamed `to`: its `{#id}`, and every `needs=`, `check-of=` and `output`
/// block's `cell=` that names it, and every prose link to it, `[text](#from)`. Every other byte
/// stays as it was: any other mention of `#from` in prose, and anything inside a fence that is
/// not its attribute group, is not touched. Refused when `from` is no cell, `to` is not a valid id ([`valid_id`]), or `to` is
/// already named anywhere (a cell, a `needs=`, a `check-of=`, an `output` block).
pub fn rename_cell(text: &str, from: &str, to: &str) -> Result<String, String> {
    if from == to {
        return Err(format!("#{from} already has that id"));
    }
    if !valid_id(to) {
        return Err(format!(
            "#{to} is not a valid id: use letters, digits, - and _, a letter or digit first"
        ));
    }
    let book = Runbook::parse(text);
    if !book.cells.iter().any(|c| c.explicit && c.id == from) {
        return Err(format!("no cell #{from}"));
    }
    if used_ids(&book).contains(to) {
        return Err(format!("#{to} is already used in this runbook"));
    }
    let mut edits: Vec<(Range<usize>, String)> = Vec::new();
    let link = format!("](#{from})");
    for block in &book.source.blocks {
        let BlockKind::Fence(f) = &block.kind else {
            // A markdown link to the cell, `[text](#from)`, follows it; one in a code span is text.
            let piece = &text[block.span.clone()];
            let code = code_spans(piece);
            for (at, _) in piece.match_indices(&link) {
                if code.iter().any(|r| r.contains(&at)) {
                    continue;
                }
                let start = block.span.start + at;
                edits.push((start..start + link.len(), format!("](#{to})")));
            }
            continue;
        };
        let line_end = text[block.span.clone()]
            .find('\n')
            .map_or(block.span.end, |n| block.span.start + n);
        let line = &text[block.span.start..line_end];
        let (Some(open), Some(close)) = (line.find('{'), line.rfind('}')) else {
            continue;
        };
        if close <= open {
            continue;
        }
        let base = block.span.start + open + 1;
        let output = f.lang == OUTPUT;
        let mut first_id = true;
        for t in tokens(&line[open + 1..close]) {
            let at = base + t.range.start..base + t.range.end;
            match (&t.value, t.key.as_str()) {
                (None, key) if key.len() > 1 && key.starts_with('#') => {
                    if first_id && !output && &key[1..] == from {
                        edits.push((at, format!("#{to}")));
                    }
                    first_id = false;
                }
                (Some((v, q)), "needs" | "check-of") if !output => {
                    if let Some(new) = renamed_list(v, from, to) {
                        edits.push((at, pair(&t.key, &new, *q)));
                    }
                }
                (Some((v, q)), "cell") if output && v == from => {
                    edits.push((at, pair("cell", to, *q)));
                }
                _ => {}
            }
        }
    }
    let mut out = text.to_string();
    edits.sort_by_key(|(r, _)| std::cmp::Reverse(r.start));
    for (range, with) in edits {
        out.replace_range(range, &with);
    }
    Ok(out)
}

// ── edits by id, for an agent ───────────────────────────────────────────────────────────────

/// The block and the opening-line range of explicit cell `id`.
fn cell_line(text: &str, id: &str) -> Result<(Range<usize>, Range<usize>), String> {
    let book = Runbook::parse(text);
    let cell = book
        .cells
        .iter()
        .find(|c| c.explicit && c.id == id)
        .ok_or_else(|| format!("no cell #{id}"))?;
    let span = book.source.blocks[cell.block].span.clone();
    let end = text[span.clone()]
        .find('\n')
        .map_or(span.end, |n| span.start + n);
    let end = if text[..end].ends_with('\r') {
        end - 1
    } else {
        end
    };
    Ok((span.clone(), span.start..end))
}

/// `text` with cell `id`'s command (or checklist) replaced by `body`.
pub fn set_cell_body(text: &str, id: &str, body: &str) -> Result<String, String> {
    let (span, _) = cell_line(text, id)?;
    Ok(edit::replace_fence_body(text, span, body))
}

/// `text` with cell `id`'s attribute group replaced by `attrs` (`needs=a,b readonly`), its id
/// kept. A new id is [`rename_cell`]'s, so `attrs` may not name one.
pub fn set_cell_attrs(text: &str, id: &str, attrs: &str) -> Result<String, String> {
    let attrs = attrs
        .trim()
        .trim_start_matches('{')
        .trim_end_matches('}')
        .trim();
    if format::parse_attrs(attrs).id.is_some() {
        return Err("attrs may not hold an #id: rename the cell with rename_cell".into());
    }
    let (_, line) = cell_line(text, id)?;
    let open = &text[line.clone()];
    let group = if attrs.is_empty() {
        format!("{{#{id}}}")
    } else {
        format!("{{#{id} {attrs}}}")
    };
    let (at, to) = match (open.find('{'), open.rfind('}')) {
        (Some(a), Some(b)) if b > a => (line.start + a, line.start + b + 1),
        _ => (line.end, line.end),
    };
    let lead = if at == line.end { " " } else { "" };
    Ok(format!("{}{lead}{group}{}", &text[..at], &text[to..]))
}

/// A heading's anchor: lowercase, letters and digits kept, spaces and `-` as `-`.
pub fn slug(heading: &str) -> String {
    heading
        .trim()
        .trim_start_matches('#')
        .trim()
        .to_lowercase()
        .chars()
        .filter_map(|c| match c {
            c if c.is_alphanumeric() => Some(c),
            ' ' | '-' | '_' => Some('-'),
            _ => None,
        })
        .collect()
}

/// The prose section `section` names: the head block index of a prose run ([`sections`]), or
/// the slug of a heading in it.
pub fn prose_section(text: &str, section: &str) -> Result<usize, String> {
    let src = format::scan(text);
    let prose: Vec<usize> = sections(text)
        .into_iter()
        .map(|s| s.head)
        .filter(|h| matches!(src.blocks[*h].kind, BlockKind::Prose))
        .collect();
    if let Ok(n) = section.parse::<usize>() {
        return prose
            .contains(&n)
            .then_some(n)
            .ok_or_else(|| format!("block {n} is not a prose section"));
    }
    let want = slug(section);
    prose
        .into_iter()
        .find(|h| {
            text[src.blocks[*h].span.clone()]
                .lines()
                .any(|l| l.starts_with('#') && slug(l) == want)
        })
        .ok_or_else(|| format!("no prose section with a heading {section}"))
}

/// `text` with the prose run at block `index` replaced by `body`, the blank lines around it kept.
pub fn set_prose(text: &str, index: usize, body: &str) -> Result<String, String> {
    let src = format::scan(text);
    let block = src
        .blocks
        .get(index)
        .filter(|b| matches!(b.kind, BlockKind::Prose))
        .ok_or_else(|| format!("block {index} is not prose"))?;
    Ok(edit::replace_block(text, block.span.clone(), body))
}

/// Where [`insert`] puts a new block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum At {
    /// After this cell and its `output` blocks.
    After(String),
    /// Before this cell.
    Before(String),
    End,
}

/// `text` with `chunk` (a fence or prose) inserted at `at`, a blank line around it.
pub fn insert(text: &str, at: &At, chunk: &str) -> Result<String, String> {
    let offset = match at {
        At::End => text.len(),
        At::After(id) => {
            let head = cell_block(text, id)?;
            edit::section_end(text, &format::scan(text), head)
        }
        At::Before(id) => {
            let head = cell_block(text, id)?;
            sections(text)
                .into_iter()
                .find(|s| s.head == head)
                .map(|s| s.span.start)
                .ok_or_else(|| format!("no cell #{id}"))?
        }
    };
    Ok(edit::insert_at(text, offset, chunk))
}

/// A new cell's fence: `lang`, then `{#id attrs}`, then the body. `id` must be valid and unused.
pub fn new_fence(
    text: &str,
    id: &str,
    lang: &str,
    attrs: &str,
    body: &str,
) -> Result<String, String> {
    if !valid_id(id) {
        return Err(format!(
            "#{id} is not a valid id: use letters, digits, - and _, a letter or digit first"
        ));
    }
    if used_ids(&Runbook::parse(text)).contains(id) {
        return Err(format!("#{id} is already used in this runbook"));
    }
    let attrs = attrs
        .trim()
        .trim_start_matches('{')
        .trim_end_matches('}')
        .trim();
    let mut parsed = format::parse_attrs(attrs);
    if parsed.id.is_some() {
        return Err("attrs may not hold an #id: pass `id`".into());
    }
    parsed.id = Some(id.to_string());
    let mut body = body.replace("\r\n", "\n");
    if !body.is_empty() && !body.ends_with('\n') {
        body.push('\n');
    }
    Ok(format::emit_fence(lang, Some(&parsed), &body))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cell_is_edited_by_id_and_a_new_one_inserted() {
        let out = set_cell_body(DOC, "a", "echo A").unwrap();
        assert!(out.contains("```sh {#a}\necho A\n```"), "{out}");
        let out = set_cell_attrs(DOC, "b", "needs= readonly").unwrap();
        assert!(out.contains("```sh {#b needs= readonly}\n"), "{out}");
        assert_eq!(Runbook::parse(&out).cell("b").unwrap().needs, Some(vec![]));
        assert!(set_cell_attrs(DOC, "b", "#c").is_err());
        let bare = set_cell_attrs("```sh\nx\n```\n", "x", "y");
        assert!(bare.is_err(), "no explicit cell");
        let at = prose_section(DOC, "title").unwrap();
        assert_eq!(at, 0);
        let out = set_prose(DOC, at, "# New\n\nText.").unwrap();
        assert!(out.contains("---\n\n# New\n\nText.\n\n```sh {#a}"), "{out}");
        assert!(prose_section(DOC, "nothing").is_err());
        let fence = new_fence(DOC, "c", "bash", "needs=b timeout=5s", "make").unwrap();
        assert_eq!(fence, "```bash {#c needs=b timeout=5s}\nmake\n```\n");
        assert!(new_fence(DOC, "a", "sh", "", "x").is_err(), "taken");
        let out = insert(DOC, &At::After("a".into()), &fence).unwrap();
        let book = Runbook::parse(&out);
        let ids: Vec<_> = book.cells.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["a", "c", "b"]);
        assert!(
            out.contains("a\n```\n\n```bash {#c"),
            "after a's outputs: {out}"
        );
        let out = insert(DOC, &At::Before("a".into()), "Before a.").unwrap();
        assert!(out.contains("Intro.\n\nBefore a.\n\n```sh {#a}"), "{out}");
        let out = insert(DOC, &At::End, "End.").unwrap();
        assert!(out.ends_with("More.\n\nEnd.\n"), "{out}");
        let crlf = DOC.replace('\n', "\r\n");
        let out = set_cell_attrs(&crlf, "a", "readonly").unwrap();
        assert!(out.contains("```sh {#a readonly}\r\n"), "{out:?}");
    }

    const DOC: &str = "---\nrunbook: x\n---\n\n# Title\n\nIntro.\n\n```sh {#a}\necho a\n```\n\n```output {cell=a run=1 attempt=1 exit=0}\na\n```\n\n```sh {#b needs=a}\necho b\n```\n\nMore.\n";

    fn heads(text: &str) -> Vec<usize> {
        sections(text).into_iter().map(|s| s.head).collect()
    }

    #[test]
    fn sections_skip_blank_prose_and_take_their_outputs() {
        // Blocks: 0 prose, 1 #a, 2 blank, 3 output, 4 blank, 5 #b, 6 prose.
        assert_eq!(heads(DOC), [0, 1, 5, 6]);
        let a = &sections(DOC)[1];
        assert!(DOC[a.span.clone()].starts_with("```sh {#a}"));
        assert!(DOC[a.span.clone()].ends_with("a\n```"));
        assert!(DOC[a.span.clone()].contains("```output"));
    }

    #[test]
    fn a_cell_moves_with_its_outputs() {
        let out = move_section(DOC, 5, Direction::Up).unwrap();
        assert_eq!(
            out,
            "---\nrunbook: x\n---\n\n# Title\n\nIntro.\n\n```sh {#b needs=a}\necho b\n```\n\n```sh {#a}\necho a\n```\n\n```output {cell=a run=1 attempt=1 exit=0}\na\n```\n\nMore.\n"
        );
        assert_eq!(move_section(&out, 1, Direction::Down), Some(DOC.into()));
        assert_eq!(move_section(DOC, 0, Direction::Up), None);
        assert_eq!(move_section(DOC, 6, Direction::Down), None);
        assert_eq!(
            move_section(DOC, 3, Direction::Up),
            None,
            "an output is no head"
        );
    }

    #[test]
    fn a_cell_is_deleted_with_its_outputs() {
        let out = delete_section(DOC, 1).unwrap();
        assert_eq!(
            out,
            "---\nrunbook: x\n---\n\n# Title\n\nIntro.\n\n```sh {#b needs=a}\necho b\n```\n\nMore.\n"
        );
        let out = delete_section(DOC, 0).unwrap();
        assert!(
            out.starts_with("---\nrunbook: x\n---\n\n```sh {#a}"),
            "{out}"
        );
        let out = delete_section(DOC, 6).unwrap();
        assert!(out.ends_with("echo b\n```\n"), "{out}");
        assert_eq!(delete_section("Only.\n", 0), Some(String::new()));
    }

    #[test]
    fn by_id_moves_and_deletes() {
        let out = move_cell(DOC, "a", &Move::After("b".into())).unwrap();
        assert!(
            out.contains("Intro.\n\n```sh {#b needs=a}\necho b\n```\n\n```sh {#a}\necho a\n```\n\n```output {cell=a run=1 attempt=1 exit=0}\na\n```\n\nMore.\n"),
            "{out}"
        );
        let back = move_cell(&out, "a", &Move::Before("b".into())).unwrap();
        assert_eq!(back, DOC);
        assert_eq!(
            move_cell(DOC, "a", &Move::Down).unwrap(),
            move_section(DOC, 1, Direction::Down).unwrap()
        );
        assert!(move_cell(DOC, "x", &Move::Up).is_err());
        assert!(move_cell(DOC, "a", &Move::After("a".into())).is_err());
        assert_eq!(
            delete_cell(DOC, "a").unwrap(),
            delete_section(DOC, 1).unwrap()
        );
    }

    #[test]
    fn crlf_is_kept() {
        let text = DOC.replace('\n', "\r\n");
        for out in [
            move_section(&text, 5, Direction::Up).unwrap(),
            delete_section(&text, 1).unwrap(),
            move_cell(&text, "a", &Move::After("b".into())).unwrap(),
            rename_cell(&text, "a", "first").unwrap(),
        ] {
            assert!(!out.replace("\r\n", "").contains('\n'), "{out:?}");
        }
    }

    #[test]
    fn rename_rewrites_the_id_and_every_reference() {
        let text = "```sh {#a timeout=5s}\nx\n```\n\n```output {cell=a run=1}\nx\n```\n\n```sh {#b needs=\"#a, c\"}\ny\n```\n\n```sh {#c check-of=a}\nz\n```\n\nSee #a.\n";
        let out = rename_cell(text, "a", "first").unwrap();
        assert_eq!(
            out,
            "```sh {#first timeout=5s}\nx\n```\n\n```output {cell=first run=1}\nx\n```\n\n```sh {#b needs=\"#first, c\"}\ny\n```\n\n```sh {#c check-of=first}\nz\n```\n\nSee #a.\n"
        );
        let book = Runbook::parse(&out);
        assert_eq!(
            book.cell("b").unwrap().needs,
            Some(vec!["first".into(), "c".into()])
        );
    }

    #[test]
    fn rename_rewrites_prose_links_and_nothing_inside_a_fence() {
        let text = "Run [the first step](#a), then [b](#b). See #a and [x](#ab).\n\n```sh {#a}\necho \"[y](#a)\"\n```\n\n```sh {#b}\nz\n```\n\nBack to [it](#a), not `[c](#a)` nor ``x [d](#a)``.\n";
        let out = rename_cell(text, "a", "first").unwrap();
        assert_eq!(
            out,
            "Run [the first step](#first), then [b](#b). See #a and [x](#ab).\n\n```sh {#first}\necho \"[y](#a)\"\n```\n\n```sh {#b}\nz\n```\n\nBack to [it](#first), not `[c](#a)` nor ``x [d](#a)``.\n"
        );
    }

    #[test]
    fn rename_refuses_a_bad_or_taken_id() {
        assert!(rename_cell(DOC, "a", "b").is_err(), "a cell");
        assert!(rename_cell(DOC, "a", "a b").is_err(), "invalid");
        assert!(rename_cell(DOC, "a", "").is_err());
        assert!(rename_cell(DOC, "a", "a").is_err());
        assert!(rename_cell(DOC, "zz", "y").is_err(), "no cell");
        let orphan = format!("{DOC}\n```output {{cell=gone}}\n```\n");
        assert!(
            rename_cell(&orphan, "a", "gone").is_err(),
            "an output names it"
        );
        assert!(valid_id("step-2_b") && !valid_id("-x") && !valid_id("a,b"));
    }
}
