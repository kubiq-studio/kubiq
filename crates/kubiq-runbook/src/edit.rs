//! In-place edits a viewer makes to the document text: a prose block, a cell's command, a new block,
//! the `gate:` line. Pure: each takes the text and returns the new text.
//!
//! **A byte span is only valid against the text it came from.** An editor opens on a block and keeps
//! that block's text; [`apply`] finds the block again in the current text by that text (the copy
//! nearest the block's old index), so a reload under the editor (the host wrote an output block)
//! moves nothing it should not, and a block that changed refuses the edit instead of overwriting it.
//!
//! **Line endings are the file's.** A file written with CRLF keeps CRLF in every line an edit writes;
//! an editor's text that differs from the original only in line endings writes nothing.

use std::collections::BTreeSet;
use std::ops::Range;

use crate::format::{self, Attrs, BlockKind, Source};
use crate::model::{OUTPUT, Runbook};

/// A block an edit is anchored to: its index when the editor opened, its whole text then, and how
/// many blocks before it had the same text (the host adds only `output` blocks, so that count
/// survives a reload where the index does not).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Anchor {
    pub block: usize,
    pub original: String,
    pub nth: usize,
}

impl Anchor {
    /// The anchor of block `block` of `text`.
    pub fn new(text: &str, block: usize) -> Option<Anchor> {
        let src = format::scan(text);
        let original = text[src.blocks.get(block)?.span.clone()].to_string();
        let want = editable(&original);
        let nth = (0..block)
            .filter(|i| editable(&text[src.blocks[*i].span.clone()]) == want)
            .count();
        Some(Anchor {
            block,
            original,
            nth,
        })
    }
}

/// What an open editor writes to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// A whole block, rewritten as text: prose, or a fence that is not a cell.
    Block(Anchor),
    /// A cell's command: the fence body. `id` is the attribute id; `original` the body.
    Code {
        block: usize,
        id: Option<String>,
        original: String,
    },
    /// A new prose block after the section `after` heads (`None`: the end of the document).
    NewProse { after: Option<Anchor> },
    /// A new cell, in `lang`, after the section `after` heads.
    NewCode { after: Option<Anchor>, lang: String },
}

/// An edit wrote nothing: the block the editor opened on is not in the text any more.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Refused;

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Edit not applied: the section changed on disk")
    }
}

/// The text with every CRLF as LF.
fn lf(text: &str) -> String {
    text.replace("\r\n", "\n")
}

/// The file's line ending: CRLF when it has one, LF otherwise.
fn eol(text: &str) -> &'static str {
    if text.contains("\r\n") { "\r\n" } else { "\n" }
}

/// `text` with every line ending as `nl`.
fn with_eol(text: &str, nl: &str) -> String {
    let text = lf(text);
    if nl == "\n" {
        text
    } else {
        text.replace('\n', nl)
    }
}

/// Of the blocks where `pred` holds, the one nearest `hint`.
fn find(src: &Source, hint: usize, pred: impl Fn(usize) -> bool) -> Option<usize> {
    (0..src.blocks.len())
        .filter(|i| pred(*i))
        .min_by_key(|i| i.abs_diff(hint))
}

/// The anchor's block: the `nth` copy of its text, else the copy nearest its old index.
fn locate_anchor(text: &str, src: &Source, a: &Anchor) -> Option<usize> {
    let want = editable(&a.original);
    let same = |i: usize| editable(&text[src.blocks[i].span.clone()]) == want;
    (0..src.blocks.len())
        .filter(|i| same(*i))
        .nth(a.nth)
        .or_else(|| find(src, a.block, same))
}

fn locate_code(src: &Source, block: usize, id: &Option<String>, original: &str) -> Option<usize> {
    find(src, block, |i| match &src.blocks[i].kind {
        BlockKind::Fence(f) => {
            f.lang != OUTPUT
                && f.attrs.as_ref().and_then(|a| a.id.as_ref()) == id.as_ref()
                && f.body == original
        }
        BlockKind::Prose => false,
    })
}

fn is_blank_prose(text: &str, src: &Source, i: usize) -> bool {
    matches!(src.blocks[i].kind, BlockKind::Prose)
        && text[src.blocks[i].span.clone()].trim().is_empty()
}

fn is_output(src: &Source, i: usize) -> bool {
    matches!(&src.blocks[i].kind, BlockKind::Fence(f) if f.lang == OUTPUT)
}

/// Where a section ends: after its head block and the host's `output` blocks that follow it (blank
/// lines between them included, the blank lines after the last one not).
pub fn section_end(text: &str, src: &Source, head: usize) -> usize {
    let mut end = src.blocks[head].span.end;
    for j in head + 1..src.blocks.len() {
        if is_blank_prose(text, src, j) {
            continue;
        }
        if !is_output(src, j) {
            break;
        }
        end = src.blocks[j].span.end;
    }
    end
}

/// Where an open editor stands in the current text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// In place of this block.
    Block(usize),
    /// After the section this block heads.
    After(usize),
    /// At the end of the document.
    End,
    /// Its block is gone.
    Lost,
}

pub fn place(text: &str, target: &Target) -> Place {
    let src = format::scan(text);
    let after = |a: &Option<Anchor>| match a {
        None => Place::End,
        Some(a) => locate_anchor(text, &src, a).map_or(Place::Lost, Place::After),
    };
    match target {
        Target::Block(a) => locate_anchor(text, &src, a).map_or(Place::Lost, Place::Block),
        Target::Code {
            block,
            id,
            original,
        } => locate_code(&src, *block, id, original).map_or(Place::Lost, Place::Block),
        Target::NewProse { after: a } | Target::NewCode { after: a, .. } => after(a),
    }
}

/// The part of a block an editor shows: its text less the blank lines around it.
pub fn editable(piece: &str) -> &str {
    &piece[core(piece)]
}

fn core(piece: &str) -> Range<usize> {
    let start = piece.len() - piece.trim_start_matches(['\n', '\r']).len();
    let end = piece.trim_end().len().max(start);
    start..end
}

/// `text` with the block at `span` rewritten to `edited`, the blank lines around it kept.
pub fn replace_block(text: &str, span: Range<usize>, edited: &str) -> String {
    let nl = eol(text);
    let piece = &text[span.clone()];
    let core = core(piece);
    let tail = &piece[core.end..];
    let mut out = String::with_capacity(text.len() + edited.len());
    out.push_str(&text[..span.start]);
    out.push_str(&piece[..core.start]);
    out.push_str(&with_eol(edited.trim_matches(['\n', '\r']), nl));
    out.push_str(tail);
    out.push_str(&text[span.end..]);
    out
}

/// `text` with the fence at `span` given `body`. The opening line's info string is kept; the marker
/// grows past any run of the same character the body starts a line with, so the body cannot close
/// the fence.
pub fn replace_fence_body(text: &str, span: Range<usize>, body: &str) -> String {
    let nl = eol(text);
    let piece = &text[span.clone()];
    let first = piece.find('\n').map_or(piece.len(), |n| n + 1);
    let open = piece[..first].trim_end_matches(['\r', '\n']);
    let indent = open.len() - open.trim_start_matches(' ').len();
    let ch = open[indent..].chars().next().unwrap_or('`');
    let len = open[indent..].chars().take_while(|c| *c == ch).count();
    let info = &open[indent + len..];
    let mut body = lf(body);
    if !body.is_empty() && !body.ends_with('\n') {
        body.push('\n');
    }
    let longest = body
        .lines()
        .map(|l| l.trim_start().chars().take_while(|c| *c == ch).count())
        .max()
        .unwrap_or(0);
    let marker = ch.to_string().repeat(len.max(longest + 1).max(3));
    let pad = " ".repeat(indent);
    let fence = format!("{pad}{marker}{info}\n{body}{pad}{marker}\n");
    let mut out = String::with_capacity(text.len() + fence.len());
    out.push_str(&text[..span.start]);
    out.push_str(&with_eol(&fence, nl));
    out.push_str(&text[span.end..]);
    out
}

/// `text` with `chunk` inserted at byte `at`, a blank line before and after it.
pub fn insert_at(text: &str, at: usize, chunk: &str) -> String {
    let nl = eol(text);
    let (before, after) = text.split_at(at);
    let mut out = before.to_string();
    if !out.is_empty() {
        if !out.ends_with('\n') {
            out.push_str(nl);
        }
        if !out.ends_with(&nl.repeat(2)) {
            out.push_str(nl);
        }
    }
    out.push_str(&with_eol(chunk.trim_end_matches(['\n', '\r']), nl));
    out.push_str(nl);
    if !after.is_empty() && !after.starts_with(['\n', '\r']) {
        out.push_str(nl);
    }
    out.push_str(after);
    out
}

/// A cell id nothing in `book` names: no cell, no `needs=` or `check-of=`, no `output` block's
/// `cell=`. `step-<n>`, `n` from the cell count up.
pub fn new_cell_id(book: &Runbook) -> String {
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
    (book.cells.len() + 1..)
        .map(|n| format!("step-{n}"))
        .find(|id| !used.contains(id.as_str()))
        .expect("an unused id")
}

/// A new cell's fence: `{#id}` and the body.
pub fn new_cell(id: &str, lang: &str, body: &str) -> String {
    let attrs = Attrs {
        id: Some(id.to_string()),
        ..Attrs::default()
    };
    format::emit_fence(lang, Some(&attrs), &lf(body))
}

/// Apply an editor's text. `Ok(None)`: nothing to write (unchanged, or an empty new block).
pub fn apply(text: &str, target: &Target, edited: &str) -> Result<Option<String>, Refused> {
    let src = format::scan(text);
    match target {
        Target::Block(a) => {
            let i = locate_anchor(text, &src, a).ok_or(Refused)?;
            if lf(editable(&a.original)) == lf(edited.trim_matches(['\n', '\r'])) {
                return Ok(None);
            }
            Ok(Some(replace_block(
                text,
                src.blocks[i].span.clone(),
                edited,
            )))
        }
        Target::Code {
            block,
            id,
            original,
        } => {
            let i = locate_code(&src, *block, id, original).ok_or(Refused)?;
            if lf(original).trim_end_matches('\n') == lf(edited).trim_end_matches('\n') {
                return Ok(None);
            }
            Ok(Some(replace_fence_body(
                text,
                src.blocks[i].span.clone(),
                edited,
            )))
        }
        Target::NewProse { after } | Target::NewCode { after, .. } => {
            let chunk = match target {
                Target::NewCode { lang, .. } => {
                    if edited.trim().is_empty() {
                        return Ok(None);
                    }
                    new_cell(&new_cell_id(&Runbook::parse(text)), lang, edited)
                }
                _ => {
                    let edited = edited.trim_matches(['\n', '\r']);
                    if edited.trim().is_empty() {
                        return Ok(None);
                    }
                    edited.to_string()
                }
            };
            let at = match after {
                None => text.len(),
                Some(a) => {
                    let head = locate_anchor(text, &src, a).ok_or(Refused)?;
                    section_end(text, &src, head)
                }
            };
            Ok(Some(insert_at(text, at, &chunk)))
        }
    }
}

/// `text` with the frontmatter's `gate:` set to `gate`: the line replaced, or added before the
/// closing `---`, or a frontmatter added.
pub fn set_gate(text: &str, gate: &str) -> String {
    let nl = eol(text);
    let line = format!("gate: {gate}{nl}");
    let Some((_, span)) = format::scan(text).front else {
        return format!("---{nl}{line}---{nl}{nl}{text}");
    };
    let piece = &text[span.clone()];
    let lines: Vec<&str> = piece.split_inclusive('\n').collect();
    let mut out = text[..span.start].to_string();
    let mut done = false;
    for (n, l) in lines.iter().enumerate() {
        let last = n + 1 == lines.len();
        if !done && n > 0 && !last && l.starts_with("gate:") {
            out.push_str(&line);
            done = true;
        } else if !done && last {
            out.push_str(&line);
            out.push_str(l);
            done = true;
        } else {
            out.push_str(l);
        }
    }
    out.push_str(&text[span.end..]);
    out
}

/// The shells a cell's fence language may name, as `(label, language)`. The empty language is a
/// bare fence: the target's default interpreter.
pub const SHELLS: &[(&str, &str)] = &[
    ("Default", ""),
    ("sh", "sh"),
    ("bash", "bash"),
    ("zsh", "zsh"),
    ("PowerShell (pwsh)", "pwsh"),
    ("Windows PowerShell (powershell)", "powershell"),
    ("cmd", "cmd"),
];

/// `text` with cell `id`'s fence language set to `lang` (`""`: a bare fence). The attribute group
/// is kept as written, less a `shell=` that would override the choice. `None` when no cell has
/// that id, or the cell is a manual ```` ```check ````: its language is what makes it one.
pub fn set_cell_lang(text: &str, id: &str, lang: &str) -> Option<String> {
    let book = Runbook::parse(text);
    let cell = book.cell(id)?;
    if cell.kind == crate::model::CellKind::Manual {
        return None;
    }
    let block = &book.source.blocks[cell.block];
    let BlockKind::Fence(fence) = &block.kind else {
        return None;
    };
    let piece = &text[block.span.clone()];
    let first = piece.find('\n').map_or(piece.len(), |n| n + 1);
    let open = &piece[..first];
    let line = open.trim_end_matches(['\r', '\n']);
    let ending = &open[line.len()..];
    let indent = line.len() - line.trim_start_matches(' ').len();
    let ch = line[indent..].chars().next()?;
    let len = line[indent..].chars().take_while(|c| *c == ch).count();
    let info = &line[indent + len..];
    let group = match (&fence.attrs, info.find('{'), info.rfind('}')) {
        (Some(attrs), _, _) if attrs.get("shell").is_some() => {
            let mut attrs = attrs.clone();
            attrs.pairs.retain(|(k, _)| k != "shell");
            attrs.emit()
        }
        (_, Some(o), Some(c)) if c > o => info[o..=c].to_string(),
        _ => String::new(),
    };
    let mut head = format!("{}{}{lang}", &line[..indent], &line[indent..indent + len]);
    if !group.is_empty() {
        head.push(' ');
        head.push_str(&group);
    }
    let start = block.span.start;
    Some(format!(
        "{}{head}{ending}{}",
        &text[..start],
        &text[start + first..]
    ))
}

/// `text` with cell `id`'s `target=` set to `target` (`None`: the attribute removed, so the cell
/// runs where the document's `target:` says). A `target=` already there keeps its place. The
/// attribute group is written again. `None` when no cell has that id, or the cell is a manual
/// ```` ```check ````: it runs nothing.
pub fn set_cell_target(text: &str, id: &str, target: Option<&str>) -> Option<String> {
    let book = Runbook::parse(text);
    let cell = book.cell(id)?;
    if cell.kind == crate::model::CellKind::Manual {
        return None;
    }
    let block = &book.source.blocks[cell.block];
    let BlockKind::Fence(fence) = &block.kind else {
        return None;
    };
    let mut attrs = fence.attrs.clone()?;
    let at = attrs.pairs.iter().position(|(k, _)| k == "target");
    attrs.pairs.retain(|(k, _)| k != "target");
    if let Some(t) = target {
        let at = at.unwrap_or(attrs.pairs.len());
        attrs.pairs.insert(at, ("target".into(), t.to_string()));
    }
    let piece = &text[block.span.clone()];
    let first = piece.find('\n').map_or(piece.len(), |n| n + 1);
    let open = &piece[..first];
    let line = open.trim_end_matches(['\r', '\n']);
    let ending = &open[line.len()..];
    let indent = line.len() - line.trim_start_matches(' ').len();
    let ch = line[indent..].chars().next()?;
    let len = line[indent..].chars().take_while(|c| *c == ch).count();
    let head = format!(
        "{}{}{} {}",
        &line[..indent],
        &line[indent..indent + len],
        fence.lang,
        attrs.emit()
    );
    let start = block.span.start;
    Some(format!(
        "{}{head}{ending}{}",
        &text[..start],
        &text[start + first..]
    ))
}

/// The frontmatter keys [`set_front_settings`] owns.
const SETTINGS_KEYS: &[&str] = &["env", "secrets", "connections"];

/// A YAML key or list item: bare when it is a plain name, else a double-quoted string.
fn yaml_name(name: &str) -> String {
    let plain = name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        && !matches!(
            name.to_ascii_lowercase().as_str(),
            "true" | "false" | "null" | "yes" | "no" | "on" | "off" | "y" | "n"
        );
    if plain {
        name.to_string()
    } else {
        serde_json::to_string(name).expect("a string serialises")
    }
}

/// `text` with the frontmatter's `env:`, `secrets:` and `connections:` set. Each key is written in
/// flow style before the closing `---`, and an empty one is removed. A key written before (in any
/// style, with its indented lines) is removed first. Every other line is kept. A document with no
/// frontmatter gets one only when there is something to write.
pub fn set_front_settings(
    text: &str,
    env: &std::collections::BTreeMap<String, String>,
    secrets: &[String],
    connections: &[String],
) -> String {
    let nl = eol(text);
    let mut lines = String::new();
    if !env.is_empty() {
        let pairs: Vec<String> = env
            .iter()
            .map(|(k, v)| {
                format!(
                    "{}: {}",
                    yaml_name(k),
                    serde_json::to_string(v).expect("a string serialises")
                )
            })
            .collect();
        lines.push_str(&format!("env: {{ {} }}{nl}", pairs.join(", ")));
    }
    for (key, names) in [("secrets", secrets), ("connections", connections)] {
        if !names.is_empty() {
            let items: Vec<String> = names.iter().map(|n| yaml_name(n)).collect();
            lines.push_str(&format!("{key}: [{}]{nl}", items.join(", ")));
        }
    }
    let Some((_, span)) = format::scan(text).front else {
        if lines.is_empty() {
            return text.to_string();
        }
        return format!("---{nl}{lines}---{nl}{nl}{text}");
    };
    let piece = &text[span.clone()];
    let all: Vec<&str> = piece.split_inclusive('\n').collect();
    let mut out = text[..span.start].to_string();
    let mut skipping = false;
    for (n, l) in all.iter().enumerate() {
        let last = n + 1 == all.len();
        if last {
            out.push_str(&lines);
            out.push_str(l);
            break;
        }
        if n > 0 {
            let owned = SETTINGS_KEYS.iter().any(|k| {
                l.strip_prefix(k)
                    .is_some_and(|rest| rest.trim_start().starts_with(':'))
            });
            if owned {
                skipping = true;
                continue;
            }
            if skipping && l.starts_with([' ', '\t', '-']) {
                continue;
            }
        }
        skipping = false;
        out.push_str(l);
    }
    out.push_str(&text[span.end..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cells_target_is_set_in_place_added_or_removed() {
        let text = "x\n\n```sh {#a target=old readonly}\necho\n```\n";
        let out = set_cell_target(text, "a", Some("db")).unwrap();
        assert_eq!(out, "x\n\n```sh {#a target=db readonly}\necho\n```\n");
        let gone = set_cell_target(&out, "a", None).unwrap();
        assert_eq!(gone, "x\n\n```sh {#a readonly}\necho\n```\n");
        let added = set_cell_target(&gone, "a", Some("ssh:box")).unwrap();
        assert_eq!(
            Runbook::parse(&added).cell("a").unwrap().target.as_deref(),
            Some("ssh:box")
        );
        let crlf = "```bash {#a}\r\necho\r\n```\r\n";
        assert_eq!(
            set_cell_target(crlf, "a", Some("db")).unwrap(),
            "```bash {#a target=db}\r\necho\r\n```\r\n"
        );
        assert!(set_cell_target(text, "zz", Some("db")).is_none());
        let manual = "```check {#m check-of=a manual}\n- [ ] x\n```\n";
        assert!(set_cell_target(manual, "m", Some("db")).is_none());
    }

    #[test]
    fn front_settings_replace_their_keys_and_keep_the_rest() {
        use std::collections::BTreeMap;
        let text = "---\nrunbook: x\nsecrets:\n  - OLD\nenv: { A: \"1\" }\ngate: every-cell\n---\n\nBody.\n";
        let env = BTreeMap::from([("REGION".to_string(), "eu \"west\"".to_string())]);
        let out = set_front_settings(text, &env, &["PW".into()], &["db".into(), "true".into()]);
        assert_eq!(
            out,
            "---\nrunbook: x\ngate: every-cell\nenv: { REGION: \"eu \\\"west\\\"\" }\nsecrets: [PW]\nconnections: [db, \"true\"]\n---\n\nBody.\n"
        );
        let front = Runbook::parse(&out).front;
        assert_eq!(front.env["REGION"], "eu \"west\"");
        assert_eq!(front.secrets, ["PW"]);
        assert_eq!(front.connections, ["db", "true"]);
        assert_eq!(front.runbook.as_deref(), Some("x"));
        // Empty settings remove the keys; with no frontmatter, nothing is added.
        let cleared = set_front_settings(&out, &BTreeMap::new(), &[], &[]);
        assert_eq!(cleared, "---\nrunbook: x\ngate: every-cell\n---\n\nBody.\n");
        assert_eq!(
            set_front_settings("Body.\n", &BTreeMap::new(), &[], &[]),
            "Body.\n"
        );
        let added = set_front_settings("Body.\r\n", &BTreeMap::new(), &[], &["db".into()]);
        assert_eq!(added, "---\r\nconnections: [db]\r\n---\r\n\r\nBody.\r\n");
    }

    #[test]
    fn a_cells_shell_is_its_fence_language_and_drops_shell_attr() {
        let text = "x\n\n```sh {#a needs= shell=bash readonly}\necho\n```\n";
        let out = set_cell_lang(text, "a", "pwsh").unwrap();
        // Dropping `shell=` re-emits the group: an empty value is written quoted.
        assert_eq!(out, "x\n\n```pwsh {#a needs=\"\" readonly}\necho\n```\n");
        let book = Runbook::parse(&out);
        assert_eq!(book.cell("a").unwrap().lang, "pwsh");
        assert_eq!(book.cell("a").unwrap().shell, None);
        assert_eq!(book.cell("a").unwrap().needs, Some(vec![]));
        // Without `shell=` the group is kept as written.
        let bare = set_cell_lang(&out, "a", "").unwrap();
        assert!(bare.contains("``` {#a needs=\"\" readonly}\n"), "{bare}");
        assert_eq!(Runbook::parse(&bare).cell("a").unwrap().lang, "");
        let crlf = "```sh {#a}\r\necho\r\n```\r\n";
        assert_eq!(
            set_cell_lang(crlf, "a", "cmd").unwrap(),
            "```cmd {#a}\r\necho\r\n```\r\n"
        );
        assert_eq!(set_cell_lang(text, "zz", "sh"), None);
        let manual = "```check {#ok check-of=a manual}\n- [ ] fine\n```\n";
        assert_eq!(set_cell_lang(manual, "ok", "sh"), None);
    }

    #[test]
    fn the_template_title_and_intro_edit_into_the_buffer() {
        let text = crate::template();
        let a = Anchor::new(&text, 0).unwrap();
        assert!(editable(&a.original).starts_with("# Untitled runbook"));
        let out = apply(
            &text,
            &Target::Block(a),
            "# Restart the API\n\nWhy and how.",
        )
        .unwrap()
        .unwrap();
        assert!(
            out.contains("---\n\n# Restart the API\n\nWhy and how.\n\n```console {#first}"),
            "{out}"
        );
    }

    const DOC: &str = "---\nrunbook: x\n---\n\n# Title\n\nIntro.\n\n```sh {#a}\necho hi\n```\n\n```output {cell=a run=1 attempt=1 exit=0}\nhi\n```\n\nMore.\n";

    fn anchor(text: &str, i: usize) -> Anchor {
        Anchor::new(text, i).unwrap()
    }

    #[test]
    fn a_prose_edit_keeps_the_blank_lines_around_it() {
        let a = anchor(DOC, 0);
        assert_eq!(editable(&a.original), "# Title\n\nIntro.");
        let out = apply(DOC, &Target::Block(a), "# New\n\nBody.")
            .unwrap()
            .unwrap();
        assert!(
            out.starts_with("---\nrunbook: x\n---\n\n# New\n\nBody.\n\n```sh {#a}\n"),
            "{out}"
        );
    }

    #[test]
    fn an_unchanged_edit_writes_nothing() {
        let a = anchor(DOC, 0);
        assert_eq!(
            apply(DOC, &Target::Block(a), "# Title\n\nIntro.\n"),
            Ok(None)
        );
    }

    #[test]
    fn an_edit_finds_its_block_after_the_text_moved() {
        let a = anchor(DOC, 4);
        let moved = DOC.replace("hi\n```\n\nMore", "hi\nthere\n```\n\nMore");
        let out = apply(&moved, &Target::Block(a), "Less.").unwrap().unwrap();
        assert!(out.ends_with("there\n```\n\nLess.\n"), "{out}");
    }

    #[test]
    fn a_changed_block_refuses_the_edit() {
        let a = anchor(DOC, 4);
        let changed = DOC.replace("More.", "Other.");
        assert_eq!(apply(&changed, &Target::Block(a), "Less."), Err(Refused));
    }

    #[test]
    fn of_two_identical_blocks_the_one_nearest_the_old_index_is_edited() {
        let text = "Same.\n\n```sh {#a}\nx\n```\n\nSame.\n\n```sh {#b}\ny\n```\n\nSame.\n";
        let a = anchor(text, 4);
        // The host put an output block under #a: every later index moves by two.
        let moved = text.replace("x\n```\n\n", "x\n```\n\n```output {cell=a}\nx\n```\n\n");
        let out = apply(&moved, &Target::Block(a), "Changed.")
            .unwrap()
            .unwrap();
        assert!(out.ends_with("Changed.\n"), "{out}");
        assert!(out.starts_with("Same.\n"), "{out}");
        assert_eq!(out.matches("Same.").count(), 2);
    }

    #[test]
    fn a_prose_anchor_ignores_the_blank_lines_around_it() {
        let a = anchor(DOC, 4);
        let spaced = DOC.replace("\n\nMore.\n", "\n\n\nMore.\n\n");
        assert!(
            apply(&spaced, &Target::Block(a), "Less.")
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn crlf_is_kept_and_a_line_ending_change_alone_writes_nothing() {
        let text = DOC.replace('\n', "\r\n");
        let a = anchor(&text, 0);
        assert_eq!(
            apply(&text, &Target::Block(a.clone()), "# Title\n\nIntro."),
            Ok(None)
        );
        let out = apply(&text, &Target::Block(a), "# T\nIntro.")
            .unwrap()
            .unwrap();
        assert!(!out.replace("\r\n", "").contains('\n'), "{out:?}");
        let t = Target::Code {
            block: 1,
            id: Some("a".into()),
            original: "echo hi\r\n".into(),
        };
        let out = apply(&text, &t, "echo bye\n").unwrap().unwrap();
        assert!(out.contains("```sh {#a}\r\necho bye\r\n```\r\n"), "{out:?}");
        assert!(
            !set_gate(&text, "readonly-auto")
                .replace("\r\n", "")
                .contains('\n')
        );
    }

    #[test]
    fn a_new_id_avoids_needs_and_orphan_outputs() {
        let book =
            Runbook::parse("```sh {#a needs=step-2}\nx\n```\n\n```output {cell=step-3}\n```\n");
        assert_eq!(new_cell_id(&book), "step-4");
    }

    #[test]
    fn a_code_edit_rewrites_the_body_and_keeps_the_info_string() {
        let t = Target::Code {
            block: 1,
            id: Some("a".into()),
            original: "echo hi\n".into(),
        };
        let out = apply(DOC, &t, "echo bye").unwrap().unwrap();
        assert!(
            out.contains("```sh {#a}\necho bye\n```\n\n```output"),
            "{out}"
        );
        let book = Runbook::parse(&out);
        assert_eq!(book.cell("a").unwrap().body, "echo bye\n");
    }

    #[test]
    fn a_body_with_a_fence_lengthens_the_marker() {
        let out = replace_fence_body("```sh {#a}\nx\n```\n", 0..17, "```\n");
        assert_eq!(out, "````sh {#a}\n```\n````\n");
    }

    #[test]
    fn a_new_section_goes_after_the_cells_outputs() {
        let a = anchor(DOC, 1);
        let t = Target::NewCode {
            after: Some(a),
            lang: "sh".into(),
        };
        let out = apply(DOC, &t, "ls").unwrap().unwrap();
        assert!(
            out.contains("hi\n```\n\n```sh {#step-2}\nls\n```\n\nMore.\n"),
            "{out}"
        );
        let out = apply(DOC, &Target::NewProse { after: None }, "End.")
            .unwrap()
            .unwrap();
        assert!(out.ends_with("More.\n\nEnd.\n"), "{out}");
        assert_eq!(
            apply(DOC, &Target::NewProse { after: None }, "  \n"),
            Ok(None)
        );
    }

    #[test]
    fn place_follows_the_block() {
        let a = anchor(DOC, 4);
        assert_eq!(place(DOC, &Target::Block(a.clone())), Place::Block(4));
        assert_eq!(
            place(DOC, &Target::NewProse { after: Some(a) }),
            Place::After(4)
        );
    }

    #[test]
    fn new_ids_do_not_collide() {
        let book = Runbook::parse("```sh {#step-2}\nx\n```\n");
        assert_eq!(new_cell_id(&book), "step-3");
    }

    #[test]
    fn the_gate_line_is_replaced_added_or_given_a_frontmatter() {
        assert_eq!(
            set_gate("---\nrunbook: x\n---\nA\n", "readonly-auto"),
            "---\nrunbook: x\ngate: readonly-auto\n---\nA\n"
        );
        assert_eq!(
            set_gate("---\ngate: readonly-auto\nx: 1\n---\n", "every-cell"),
            "---\ngate: every-cell\nx: 1\n---\n"
        );
        assert_eq!(
            set_gate("A\n", "every-cell"),
            "---\ngate: every-cell\n---\n\nA\n"
        );
        assert_eq!(
            Runbook::parse(&set_gate(DOC, "readonly-auto"))
                .front
                .gate
                .as_deref(),
            Some("readonly-auto")
        );
    }
}
