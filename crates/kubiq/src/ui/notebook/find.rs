//! What the shared find (`cells::find`) searches in a notebook: every markdown cell, each code or
//! raw cell's source, and each opened output that shows text.

use std::hash::{Hash, Hasher};

use super::*;
use crate::ui::cells::find::{Spot, plain_hits, prose_hits, query, refresh as refresh_hits};
use body::{Layout, Row};

/// Bring the hits up to date with the rows. Only while the bar is open.
pub(super) fn refresh(key: &Key, layout: &Rc<Layout>, cx: &mut Context<AppState>) {
    let Some((query, options)) = query(key, cx) else {
        return;
    };
    let stamp = {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        // The layout is made again when a cell or what is collapsed changes.
        layout.serial.hash(&mut h);
        query.hash(&mut h);
        (options.case_sensitive, options.whole_word).hash(&mut h);
        h.finish()
    };
    let search = |cx: &mut Context<AppState>| {
        let mut hits = Vec::new();
        if query.trim().is_empty() {
            return hits;
        }
        for (row, item) in layout.rows.iter().enumerate() {
            let Row::Cell { cell, doc } = item else {
                continue;
            };
            let section = section_of(&cell.id);
            let (shut, hidden, editing) = {
                let v = view(cx, key);
                (
                    v.is_shut(&cell.id),
                    v.outputs_shut.contains(&cell.id),
                    v.edit.as_ref().is_some_and(|e| e.cell == cell.id),
                )
            };
            if shut {
                continue;
            }
            if let Some(doc) = doc.as_ref().filter(|_| !editing) {
                prose_hits(row, section, doc, &query, options, &mut hits);
            } else {
                // An open editor draws no highlight. Its hits still lead to the cell.
                let spot = Spot::Source(section);
                plain_hits(row, spot, &cell.source, &query, options, &mut hits);
            }
            if hidden {
                continue;
            }
            for (i, shown) in body::facts_of(key, cell, cx).iter().enumerate() {
                if let Some(text) = shown.text.as_ref()
                    && view(cx, key).result_open(&cell.id, i)
                {
                    let spot = Spot::Output(section, i);
                    plain_hits(row, spot, text, &query, options, &mut hits);
                }
            }
        }
        hits
    };
    refresh_hits(key, stamp, search, cx);
}
