//! The runbook's colours on the shared minimap (`cells::minimap`).

use super::*;

/// Each row's colour on the strip: prose and an example light, a cell its state's colour, the
/// open editor the accent.
pub(super) fn tones(
    layout: &Layout,
    book: &Runbook,
    snap: Option<&kubiq_proto::runbook::Snapshot>,
) -> Vec<gpui::Rgba> {
    layout
        .rows
        .iter()
        .map(|row| match row {
            Row::Prose { .. } => theme::border(),
            Row::Cell { cell, .. } => book
                .cells
                .get(*cell)
                .map_or(theme::text_faint(), |c| cell_tone(c, snap)),
            Row::Run { .. } => theme::text_muted(),
            Row::Editor => theme::accent(),
            Row::First => theme::transparent(),
        })
        .collect()
}

fn cell_tone(
    cell: &kubiq_runbook::model::Cell,
    snap: Option<&kubiq_proto::runbook::Snapshot>,
) -> gpui::Rgba {
    match snap.and_then(|s| s.states.step(&cell.id)).map(|s| s.state) {
        Some(state) if !cell.prelude => state_chip(state).0,
        _ if cell.prelude => theme::accent(),
        _ => theme::text_faint(),
    }
}
