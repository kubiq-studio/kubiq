//! The body: every section of the document, in order, in a virtualised list (`gpui::list`).
//!
//! **Built once, drawn on demand.** The rows are laid out once per parse of the buffer and per open
//! editor ([`Layout`], kept on the tab's [`MdTab`]); each frame builds only the rows on screen and
//! an overdraw band, and every other row keeps the height the list measured for it. A cell's runs
//! are drawn inside its row, so a cell is one row with its results.

use super::*;
use crate::ui::cells::list::{self, Tones};

/// One row of the body.
pub(super) enum Row {
    /// The open editor, standing alone: a prose block's, a new block's, or one whose block is gone.
    Editor,
    /// A prose block or an example fence, parsed by the Markdown engine.
    Prose { block: usize, doc: Rc<Document> },
    /// A cell (its index in `book.cells`) and the `output` blocks of its section, drawn inside it.
    Cell {
        block: usize,
        cell: usize,
        runs: Vec<usize>,
    },
    /// An `output` block that is not in its cell's section.
    Run { block: usize },
    /// `+ Markdown` and `+ Code` for a document with no section yet.
    First,
}

/// The body's rows for one parse of the buffer and one open editor.
pub(super) struct Layout {
    pub(super) generation: u64,
    pub(super) target: Option<Target>,
    /// Where the open editor stands.
    pub(super) place: Option<Place>,
    /// The open editor is a cell's command.
    pub(super) code_edit: bool,
    pub(super) rows: Vec<Row>,
    /// Where each cell id and heading slug is drawn, for an in-document link.
    pub(super) anchors: HashMap<String, usize>,
    /// The latest run of each cell, by block: it opens by default, an earlier one stays shut.
    pub(super) latest: HashMap<String, usize>,
    /// The prose sections with a diagram fence: their diagrams are asked for each frame.
    pub(super) diagrams: Vec<Rc<Document>>,
    /// Every heading of the prose sections: its row, its level and its text, for the navigator.
    pub(super) headings: Vec<(usize, u8, String)>,
    /// Each row's text, hashed: what the next layout compares to splice only the rows that moved.
    signatures: Vec<u64>,
    /// Unique to this layout: what a cache built on its rows (the find's hits) is keyed by.
    pub(super) serial: u64,
}

/// A row's text, hashed: its kind and the bytes of every block it draws.
fn signature(row: &Row, text: &str, blocks: &[kubiq_runbook::format::Block]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let mut piece = |i: usize| {
        if let Some(b) = blocks.get(i) {
            text[b.span.clone()].hash(&mut h);
        }
    };
    match row {
        Row::Prose { block, .. } | Row::Run { block } => piece(*block),
        Row::Cell { block, runs, .. } => {
            piece(*block);
            for &r in runs {
                piece(r);
            }
        }
        Row::Editor | Row::First => {}
    }
    std::mem::discriminant(row).hash(&mut h);
    h.finish()
}

/// The rows of `parsed` with the editor open on `target`, if any.
fn build(parsed: &Parsed, target: Option<&Target>) -> Layout {
    let (text, book) = (parsed.text.as_str(), &parsed.book);
    let place = target.map(|t| edit::place(text, t));
    let blocks = &book.source.blocks;
    let latest: HashMap<String, usize> = blocks
        .iter()
        .enumerate()
        .filter_map(|(i, b)| match &b.kind {
            BlockKind::Fence(f) if f.lang == OUTPUT => {
                let a = f.attrs.as_ref()?;
                a.get("attempt")?;
                Some((a.get("cell")?.to_string(), i))
            }
            _ => None,
        })
        .collect();

    let mut rows: Vec<Row> = Vec::new();
    let mut anchors: HashMap<String, usize> = HashMap::new();
    let mut diagrams: Vec<Rc<Document>> = Vec::new();
    let mut headings: Vec<(usize, u8, String)> = Vec::new();
    let mut prose =
        |piece: &str, block: usize, rows: &mut Vec<Row>, anchors: &mut HashMap<String, usize>| {
            let doc = prose_doc(piece, anchors, rows.len());
            if !mdview::fences::fences(&doc).is_empty() {
                diagrams.push(doc.clone());
            }
            headings.extend(
                doc.outline()
                    .into_iter()
                    .map(|(_, level, text)| (rows.len(), level, text)),
            );
            rows.push(Row::Prose { block, doc });
        };
    if place == Some(Place::Lost) {
        rows.push(Row::Editor);
    }
    // The block that heads the current section: prose, a cell, an example fence.
    let mut head: Option<usize> = None;
    // The row and id of the cell heading the current section: its runs go into that row.
    let mut open_cell: Option<(usize, &str)> = None;
    for (i, block) in blocks.iter().enumerate() {
        let piece = &text[block.span.clone()];
        let blank = is_blank(text, block);
        if !blank && !is_output(block) {
            head = Some(i);
            open_cell = None;
        }
        let cell = book.cells.iter().position(|c| c.block == i);
        let is_cell =
            matches!(&block.kind, BlockKind::Fence(f) if f.lang != OUTPUT) && cell.is_some();
        if place == Some(Place::Block(i)) && !is_cell {
            rows.push(Row::Editor);
        } else {
            match &block.kind {
                BlockKind::Prose => {
                    if !piece.trim().is_empty() {
                        prose(piece, i, &mut rows, &mut anchors);
                    }
                }
                BlockKind::Fence(f) if f.lang == OUTPUT => {
                    let of = f.attrs.as_ref().and_then(|a| a.get("cell"));
                    match open_cell {
                        Some((row, id)) if of == Some(id) => {
                            if let Some(Row::Cell { runs, .. }) = rows.get_mut(row) {
                                runs.push(i);
                            }
                        }
                        _ => rows.push(Row::Run { block: i }),
                    }
                }
                BlockKind::Fence(_) => match cell {
                    Some(c) => {
                        let id = book.cells[c].id.as_str();
                        anchors.insert(id.to_string(), rows.len());
                        open_cell = Some((rows.len(), id));
                        rows.push(Row::Cell {
                            block: i,
                            cell: c,
                            runs: Vec::new(),
                        });
                    }
                    None => prose(piece, i, &mut rows, &mut anchors),
                },
            }
        }
        // A new block opened from a section's `⋯` stands where the section ends: after the
        // section's own output blocks.
        let next = blocks[i + 1..].iter().find(|b| !is_blank(text, b));
        let ends = !blank && next.is_none_or(|b| !is_output(b));
        if ends && head.is_some() && place == head.map(Place::After) {
            rows.push(Row::Editor);
        }
    }
    if place == Some(Place::End) {
        rows.push(Row::Editor);
    } else if head.is_none() {
        // An empty document has no section to hang a menu on.
        rows.push(Row::First);
    }
    let signatures = rows.iter().map(|r| signature(r, text, blocks)).collect();
    Layout {
        signatures,
        serial: list::serial(),
        generation: parsed.generation,
        target: target.cloned(),
        place,
        code_edit: matches!(target, Some(Target::Code { .. })),
        rows,
        anchors,
        latest,
        diagrams,
        headings,
    }
}

/// What a row needs to draw itself after the frame's own draw has ended.
struct RowCtx {
    key: Key,
    parsed: Rc<Parsed>,
    layout: Rc<Layout>,
    file_key: String,
    metrics: Metrics,
    buffer: Entity<EditorState>,
    unsaved: bool,
    can_edit: bool,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn body(
    key: &Key,
    parsed: &Rc<Parsed>,
    file_key: &str,
    app: &AppState,
    metrics: &Metrics,
    buffer: &Entity<EditorState>,
    unsaved: bool,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let can_edit = editable_doc(key, cx);
    let target = runbooks(cx)
        .tabs
        .get(key)
        .and_then(|t| t.edit.as_ref())
        .map(|e| e.target.clone());
    let state = list::list_state(page(cx, key));
    let layout = {
        let tab = md_tab(cx, key);
        match &tab.layout {
            Some(l) if l.generation == parsed.generation && l.target == target => l.clone(),
            _ => {
                let l = Rc::new(build(parsed, target.as_ref()));
                let old = tab.layout.as_ref().map(|o| o.signatures.as_slice());
                list::splice(&state, old, &l.signatures);
                tab.layout = Some(l.clone());
                l
            }
        }
    };
    // The rows read the diagrams back while they draw.
    for doc in &layout.diagrams {
        mdview::fences::publish(app, doc, Some(metrics.column));
    }
    // A link's jump, answered from the rows' numbers.
    if let Some(target) = page(cx, key).jump.take() {
        match layout.anchors.get(&target) {
            Some(row) => {
                state.scroll_to_reveal_item(*row);
                if parsed.book.cell(&target).is_some() {
                    with_tab(cx, key, |t| t.selected = Some(target.clone()));
                }
            }
            None => {
                with_tab(cx, key, |t| {
                    t.notice = Some((format!("No cell or heading #{target}"), true))
                });
            }
        }
    }
    // The find's hits, for the rows to read back while they draw.
    find::refresh(key, parsed, &layout, unsaved, cx);
    let snap = runbooks(cx).tabs.get(key).and_then(|t| t.snapshot.clone());
    let tones = {
        let (layout, parsed) = (layout.clone(), parsed.clone());
        Tones {
            stamp: snap.as_ref().map_or(0, |s| Rc::as_ptr(s) as u64),
            tones: move || minimap::tones(&layout, &parsed.book, snap.as_deref()),
        }
    };
    let serial = layout.serial;
    let rows = RowCtx {
        key: key.clone(),
        parsed: parsed.clone(),
        layout,
        file_key: file_key.to_string(),
        metrics: metrics.clone(),
        buffer: buffer.clone(),
        unsaved,
        can_edit,
    };
    list::body(
        key,
        file_key,
        serial,
        tones,
        move |_this, ix, window, cx| row(&rows, ix, window, cx),
        cx,
    )
}

/// The one row the list asked for.
fn row(
    r: &RowCtx,
    ix: usize,
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> Option<AnyElement> {
    let item = r.layout.rows.get(ix)?;
    let (key, book) = (&r.key, &r.parsed.book);
    match item {
        Row::Editor => Some(editor_view(key, &r.buffer, None, cx)),
        Row::Prose { block, doc } => Some(prose_row(
            key,
            *block,
            doc.clone(),
            &r.metrics,
            r.can_edit,
            &r.buffer,
            cx,
        )),
        Row::Cell { block, cell, runs } => book.cells.get(*cell).map(|cell| {
            let editing_code = r.layout.code_edit && r.layout.place == Some(Place::Block(*block));
            cell_row(
                key,
                book,
                cell,
                runs,
                &r.layout.latest,
                &r.file_key,
                &r.buffer,
                r.can_edit,
                editing_code,
                r.unsaved,
                window,
                cx,
            )
        }),
        Row::Run { block } => match book.source.blocks.get(*block).map(|b| &b.kind) {
            Some(BlockKind::Fence(f)) => {
                let of = f.attrs.as_ref().and_then(|a| a.get("cell")).unwrap_or("");
                // A collapsed cell hides its runs.
                (!tab_shut(key, of, cx)).then(|| {
                    let open = open_by_default(&r.layout.latest, of, *block);
                    output_block(key, *block, f, open, r.can_edit, true, false, cx)
                })
            }
            _ => None,
        },
        Row::First => r.can_edit.then(|| first_section(key, &r.buffer, cx)),
    }
}

#[cfg(test)]
mod tests {
    use crate::ui::cells::list::changed;

    #[test]
    fn only_the_rows_that_moved_are_spliced() {
        assert_eq!(changed(&[1, 2, 3], &[1, 2, 3]), None);
        // A row inserted above the reader's place.
        assert_eq!(changed(&[1, 2, 3], &[1, 9, 2, 3]), Some((1..1, 1)));
        // A row's text changed.
        assert_eq!(changed(&[1, 2, 3], &[1, 7, 3]), Some((1..2, 1)));
        // A row removed at the end, and the first build.
        assert_eq!(changed(&[1, 2, 3], &[1, 2]), Some((2..3, 0)));
        assert_eq!(changed(&[], &[1, 2]), Some((0..0, 2)));
    }
}
