//! The runbook's side of the shared navigator (`cells::navigator`): its headings and its cells,
//! and the cell a pick selects.

use super::*;
use crate::ui::cells::navigator::{self, Item, Mark, Nav, OnPick, Target as Goto, Tone};

/// A cell's dot: its step's (or check's) state as a colour, a ring for a state that shares its
/// colour with a commoner one.
fn mark(cell: &kubiq_runbook::model::Cell, snap: Option<&kubiq_proto::runbook::Snapshot>) -> Mark {
    let filled = |tone| Mark {
        tone,
        hollow: false,
    };
    let ring = |tone| Mark { tone, hollow: true };
    if cell.prelude {
        return ring(Tone::Accent);
    }
    let Some(snap) = snap else {
        return filled(Tone::Idle);
    };
    if let Some(step) = snap.states.step(&cell.id) {
        return match step.state {
            StepState::Waiting | StepState::Ready => filled(Tone::Idle),
            StepState::Running | StepState::Checking => filled(Tone::Running),
            StepState::Done => filled(Tone::Done),
            StepState::Overridden => ring(Tone::Done),
            StepState::Failed | StepState::TimedOut | StepState::Cancelled => filled(Tone::Failed),
            StepState::Invalid => ring(Tone::Failed),
            StepState::Stale => filled(Tone::Stale),
            StepState::Interrupted => ring(Tone::Stale),
            StepState::Skipped => filled(Tone::Muted),
        };
    }
    let check = snap
        .states
        .steps
        .iter()
        .flat_map(|s| s.checks.iter())
        .find(|c| c.cell == cell.id);
    match check.map(|c| c.state) {
        Some(CheckState::Passed) => filled(Tone::Done),
        Some(CheckState::Failed) => filled(Tone::Failed),
        Some(CheckState::Running) => filled(Tone::Running),
        Some(CheckState::Pending) => filled(Tone::Stale),
        Some(CheckState::Waiting) | None => filled(Tone::Idle),
    }
}

/// The places of `layout`, in row order: a heading at its level, a cell one level under the
/// heading above it.
fn places(
    layout: &Layout,
    book: &Runbook,
    snap: Option<&kubiq_proto::runbook::Snapshot>,
) -> Vec<Item> {
    let mut items = Vec::new();
    let mut heading = layout.headings.iter().peekable();
    let mut level = 0u8;
    for (row, item) in layout.rows.iter().enumerate() {
        while let Some((_, l, text)) = heading.next_if(|(r, _, _)| *r == row) {
            level = *l;
            items.push(Item {
                target: Goto::Block(row),
                depth: l.saturating_sub(1),
                label: text.clone(),
                mark: None,
            });
        }
        if let Row::Cell { cell, .. } = item
            && let Some(cell) = book.cells.get(*cell)
        {
            items.push(Item {
                target: Goto::Block(row),
                depth: level,
                label: if cell.prelude {
                    format!("#{} · prelude", cell.id)
                } else {
                    format!("#{}", cell.id)
                },
                mark: Some(mark(cell, snap)),
            });
        }
    }
    items
}

/// The tab's navigator entity, kept current with the drawn layout.
pub(super) fn nav_entity(
    key: &Key,
    layout: &Layout,
    book: &Runbook,
    cx: &mut Context<AppState>,
) -> Entity<Nav> {
    let pick = || -> OnPick {
        // The cell drawn at each row, for a pick to select.
        let cells: HashMap<usize, String> = layout
            .rows
            .iter()
            .enumerate()
            .filter_map(|(row, item)| match item {
                Row::Cell { cell, .. } => Some((row, book.cells.get(*cell)?.id.clone())),
                _ => None,
            })
            .collect();
        let key = key.clone();
        Rc::new(move |row, cx| {
            if let Some(cell) = cells.get(&row).cloned() {
                with_tab(cx, &key, |t| {
                    t.selected = Some(cell);
                    t.result = None;
                });
            }
        })
    };
    navigator::nav_entity(key, layout.serial, pick, cx)
}

/// The popover, while it is open.
pub(super) fn overlay(
    key: &Key,
    nav: &Entity<Nav>,
    layout: &Layout,
    book: &Runbook,
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> Option<AnyElement> {
    let items = |cx: &mut Context<AppState>| {
        let snap = runbooks(cx).tabs.get(key).and_then(|t| t.snapshot.clone());
        places(layout, book, snap.as_deref())
    };
    navigator::overlay(key, nav, items, window, cx)
}

/// The header slot: how many headings and cells, and a press opens the navigator. Not drawn in
/// Source, where the rows are not on screen.
pub(super) fn control(
    app: &AppState,
    file: &crate::state::editor::OpenFile,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let Some(project) = app.project(cx) else {
        return div().into_any_element();
    };
    if file.layout == ViewLayout::Source {
        return div().into_any_element();
    }
    let key: Key = (project, file.path.clone());
    let window = cx.entity_id();
    let Some((headings, cells)) = cx.try_global::<MdTabs>().and_then(|tabs| {
        let layout = tabs.0.get(&(key.clone(), window))?.layout.as_ref()?;
        let cells = layout
            .rows
            .iter()
            .filter(|r| matches!(r, Row::Cell { .. }))
            .count();
        Some((layout.headings.len(), cells))
    }) else {
        return div().into_any_element();
    };
    navigator::control(&key, headings, cells, cx)
}
