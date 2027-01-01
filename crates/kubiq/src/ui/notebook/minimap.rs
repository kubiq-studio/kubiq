//! The notebook's colours on the shared minimap (`cells::minimap`): prose light, a code cell in its
//! run state's colour.

use super::*;
use body::{Layout, Row};

/// Each row's run state; `None` is a row that runs nothing.
pub(super) fn states(layout: &Layout, tab: &Tab) -> Vec<Option<RunState>> {
    layout
        .rows
        .iter()
        .map(|row| match row {
            Row::Cell { cell, .. } if cell.kind == CellKind::Code => Some(tab.run_state(cell)),
            _ => None,
        })
        .collect()
}

pub(super) fn tones(states: &[Option<RunState>]) -> Vec<gpui::Rgba> {
    states
        .iter()
        .map(|state| match state {
            Some(state) => cells::run_chip(*state).0,
            None => theme::border(),
        })
        .collect()
}
