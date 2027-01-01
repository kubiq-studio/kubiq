//! What the shared find (`cells::find`) searches in a runbook: every prose section, each cell's
//! command as its row draws it (the saved one while the buffer's is unsaved), and each opened run
//! whose text the row shows (`runs::run_shown`, the same call the row makes).

use std::hash::{Hash, Hasher};

use super::*;
use crate::ui::cells::find::{Hit, plain_hits, prose_hits, query, refresh as refresh_hits};
use kubiq_md::FindOptions;

/// Bring the hits up to date with what the frame draws. Only while the bar is open.
pub(super) fn refresh(
    key: &Key,
    parsed: &Parsed,
    layout: &Layout,
    unsaved: bool,
    cx: &mut Context<AppState>,
) {
    let Some((query, options)) = query(key, cx) else {
        return;
    };
    let tab = runbooks(cx).tabs.get(key);
    let stamp = {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        parsed.generation.hash(&mut h);
        // The rows themselves: an open editor adds or replaces one, and moves the indices.
        layout.serial.hash(&mut h);
        query.hash(&mut h);
        (options.case_sensitive, options.whole_word).hash(&mut h);
        unsaved.hash(&mut h);
        if let Some(t) = tab {
            let mut shut: Vec<&String> = t.shut.iter().collect();
            shut.sort();
            shut.hash(&mut h);
            let mut code: Vec<&String> = t.code_shut.iter().collect();
            code.sort();
            code.hash(&mut h);
            let mut runs: Vec<(&String, &bool)> = t.runs_open.iter().collect();
            runs.sort();
            runs.hash(&mut h);
            let mut got: Vec<&(String, u64)> = t
                .excerpts
                .iter()
                .filter(|(_, v)| v.is_some())
                .map(|(k, _)| k)
                .collect();
            got.sort();
            got.hash(&mut h);
            t.snapshot.as_ref().map(|s| s.rev.clone()).hash(&mut h);
            t.snapshot
                .as_ref()
                .map(|s| Rc::as_ptr(s) as usize)
                .hash(&mut h);
        }
        h.finish()
    };
    refresh_hits(
        key,
        stamp,
        |cx| {
            if query.trim().is_empty() {
                return Vec::new();
            }
            let tab = runbooks(cx).tabs.get(key);
            search(tab, parsed, layout, &query, options, unsaved)
        },
        cx,
    );
}

/// Every hit, in row order: a prose section's in its order, a cell's command before its runs.
fn search(
    tab: Option<&Tab>,
    parsed: &Parsed,
    layout: &Layout,
    query: &str,
    options: FindOptions,
    unsaved: bool,
) -> Vec<Hit> {
    let book = &parsed.book;
    let mut hits = Vec::new();
    let shut = |cell: &str| tab.is_some_and(|t| t.shut.contains(cell));
    let run = |row: usize, i: usize, hits: &mut Vec<Hit>| {
        if let Some(BlockKind::Fence(f)) = book.source.blocks.get(i).map(|b| &b.kind) {
            let of = f.attrs.as_ref().and_then(|a| a.get("cell")).unwrap_or("");
            let open = open_by_default(&layout.latest, of, i);
            if let Some(text) = run_shown(tab, i, f, open).1.searchable() {
                plain_hits(row, Spot::Output(i as u64, 0), &text, query, options, hits);
            }
        }
    };
    for (row, item) in layout.rows.iter().enumerate() {
        match item {
            Row::Prose { block, doc } => {
                prose_hits(row, *block as u64, doc, query, options, &mut hits)
            }
            Row::Cell { cell, runs, .. } => {
                let Some(cell) = book.cells.get(*cell) else {
                    continue;
                };
                if shut(&cell.id) {
                    continue;
                }
                let not_saved = tab.is_some_and(|t| not_saved(t, cell, unsaved));
                let snap = tab.and_then(|t| t.snapshot.as_deref());
                let shown = shown_command(cell, snap, not_saved);
                // A collapsed code block shows only its first lines: no hit in it.
                let code_shut = tab.is_some_and(|t| t.code_shut.contains(&cell.id));
                if !(code_shut && first_lines(&shown).is_some()) {
                    let spot = Spot::Source(cell.block as u64);
                    plain_hits(row, spot, &shown, query, options, &mut hits);
                }
                for &i in runs {
                    run(row, i, &mut hits);
                }
            }
            Row::Run { block } => {
                let of = match book.source.blocks.get(*block).map(|b| &b.kind) {
                    Some(BlockKind::Fence(f)) => f.attrs.as_ref().and_then(|a| a.get("cell")),
                    _ => None,
                };
                if !of.is_some_and(shut) {
                    run(row, *block, &mut hits);
                }
            }
            Row::Editor | Row::First => {}
        }
    }
    hits
}
