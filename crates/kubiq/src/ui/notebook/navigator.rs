//! The notebook's side of the shared navigator (`cells::navigator`): its headings and its code
//! cells, and the cell a pick selects.

use super::*;
use crate::ui::cells::navigator::{self, Item, Mark, Nav, OnPick, Target, Tone};
use body::{Layout, Row};

/// A cell's dot: its run state as a colour, a ring for a state that shares its colour with a
/// commoner one.
fn mark(state: RunState) -> Mark {
    let (tone, hollow) = match state {
        RunState::Idle => (Tone::Idle, false),
        RunState::Queued => (Tone::Running, true),
        RunState::Running => (Tone::Running, false),
        RunState::Waiting => (Tone::Stale, true),
        RunState::Ok => (Tone::Done, false),
        RunState::Error => (Tone::Failed, false),
        RunState::Aborted => (Tone::Failed, true),
        RunState::Stale => (Tone::Stale, false),
    };
    Mark { tone, hollow }
}

/// The places, in row order: a heading at its level, a cell one level under the heading above it.
fn places(layout: &Layout, tab: &Tab) -> Vec<Item> {
    let mut items = Vec::new();
    let mut heading = layout.headings.iter().peekable();
    let mut level = 0u8;
    for (row, item) in layout.rows.iter().enumerate() {
        while let Some((_, l, text)) = heading.next_if(|(r, _, _)| *r == row) {
            level = *l;
            items.push(Item {
                target: Target::Block(row),
                depth: l.saturating_sub(1),
                label: text.clone(),
                mark: None,
            });
        }
        if let Row::Cell { cell, .. } = item
            && cell.kind != CellKind::Markdown
        {
            let first = cell.source.lines().find(|l| !l.trim().is_empty());
            items.push(Item {
                target: Target::Block(row),
                depth: level,
                label: format!("#{} {}", row + 1, first.unwrap_or("empty").trim()),
                mark: Some(mark(tab.run_state(cell))),
            });
        }
    }
    items
}

/// The tab's navigator entity, kept current with the drawn rows.
pub(super) fn nav_entity(
    key: &Key,
    layout: &Rc<Layout>,
    cx: &mut Context<AppState>,
) -> Entity<Nav> {
    let window = cx.entity_id();
    let pick = || -> OnPick {
        let (key, rows) = (key.clone(), layout.clone());
        Rc::new(move |row, cx| {
            if let Some(Row::Cell { cell, .. }) = rows.rows.get(row)
                && let Some(view) = notebooks(cx).views.get_mut(&(key.clone(), window))
            {
                view.select(&cell.id);
                view.result = None;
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
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> Option<AnyElement> {
    let items = |cx: &mut Context<AppState>| {
        with_tab(cx, key, |tab| places(layout, tab)).unwrap_or_default()
    };
    navigator::overlay(key, nav, items, window, cx)
}

/// The tab's header slot: how many headings and cells, and a press opens the navigator.
pub(super) fn control(
    app: &AppState,
    file: &crate::state::editor::OpenFile,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let Some(project) = app.project(cx) else {
        return div().into_any_element();
    };
    let key: Key = (project, file.path.clone());
    let Some(layout) = body::layout_of(cx, &key, cx.entity_id()) else {
        return div().into_any_element();
    };
    let cells = layout.rows.len().saturating_sub(1);
    navigator::control(&key, layout.headings.len(), cells, cx)
}
