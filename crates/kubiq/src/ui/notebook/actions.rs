//! The viewer's keys. `ui::cells::keys` owns the table.

use super::*;
use crate::state::runbook::{first_result, step_selection};
use menu::{Verb, act};

/// Select `cell`, in view.
fn go(key: &Key, cell: Option<String>, result: Option<usize>, cx: &mut Context<AppState>) {
    if let Some(cell) = cell {
        let v = view(cx, key);
        v.select(&cell);
        v.result = result;
        body::reveal(key, &cell, cx);
    }
}

/// How many results each cell shows, and the selected cell's place.
fn counts(key: &Key, cx: &mut Context<AppState>) -> (Vec<usize>, Option<usize>) {
    with_both(cx, key, |tab, view| {
        (
            tab.cells.iter().map(|c| c.outputs.len()).collect(),
            view.selected.as_ref().and_then(|id| tab.index_of(id)),
        )
    })
    .unwrap_or_default()
}

/// Up or Down: across cells, or across the results of the cell in results mode.
fn step(key: &Key, down: bool, cx: &mut Context<AppState>) {
    // A cell this window added is selected and has not come: there is no place to move from.
    if view(cx, key).awaited.is_some() {
        return;
    }
    let (counts, at) = counts(key, cx);
    let result = view(cx, key).result;
    let (cell, result) = step_selection(&counts, at, result, down);
    let id =
        cell.and_then(|c| with_tab(cx, key, |t| t.cells.get(c).map(|c| c.id.clone())).flatten());
    go(key, id, result, cx);
}

/// Left or Right: shut or open the selected result, else the selected cell.
fn fold(key: &Key, open: bool, cx: &mut Context<AppState>) {
    let v = view(cx, key);
    let Some(cell) = v.selected.clone() else {
        return;
    };
    match v.result {
        Some(r) if open => {
            v.results_shut.remove(&(cell, r));
        }
        Some(r) => {
            v.results_shut.insert((cell, r));
        }
        None if open => {
            v.shut.remove(&cell);
        }
        None => {
            v.shut.insert(cell);
        }
    }
    v.serial += 1;
}

/// The selected cell and its kind.
fn selected(key: &Key, cx: &mut Context<AppState>) -> Option<(String, CellKind)> {
    with_both(cx, key, |tab, view| {
        let c = tab.cell(view.selected.as_ref()?)?;
        Some((c.id.clone(), c.kind))
    })
    .flatten()
}

/// The second key of a two-key chord.
fn chord(key: &Key, c: char, cx: &mut Context<AppState>) -> bool {
    let v = view(cx, key);
    if v.chord == Some(c) {
        v.chord = None;
        return true;
    }
    v.chord = Some(c);
    false
}

/// Shift-Enter: run, then the next cell. At the end it adds one and opens its editor.
fn run_advance(this: &mut AppState, key: &Key, window: &mut Window, cx: &mut Context<AppState>) {
    let Some((id, _)) = selected(key, cx) else {
        return;
    };
    this.notebook_run(key, &id, cx);
    editing::close(this, key, window, cx);
    let (counts, at) = counts(key, cx);
    match at {
        Some(at) if at + 1 == counts.len() => {
            this.notebook_insert(key, at + 1, CellKind::Code, true, cx)
        }
        _ => {
            view(cx, key).result = None;
            step(key, true, cx);
        }
    }
}

/// F: the selected result in the zoom dialog, else the cell's outputs, else its source.
fn zoom(key: &Key, cx: &mut Context<AppState>) {
    let Some((n, cell)) = with_both(cx, key, |tab, view| {
        let n = tab.index_of(view.selected.as_ref()?)?;
        Some((n, tab.cells[n].clone()))
    })
    .flatten() else {
        return;
    };
    let title = format!("Cell #{}", n + 1);
    let all = body::facts_of(key, &cell, cx);
    if let Some(r) = view(cx, key).result
        && let (Some(shown), Some(o)) = (all.get(r), cell.outputs.get(r))
    {
        let title = format!("{title} \u{b7} output {}", r + 1);
        let facts = format!("{} \u{b7} {}", shown.label, shown.facts);
        if shown.text.is_none()
            && let Output::Data { bundle, .. } = o
            && let Some((mime, data)) = out::richest(bundle)
            && mime.starts_with("image/")
            && let Some(image) = output::image(cx, mime, data)
        {
            cells::zoom::open_image(cx, title, facts, image);
            return;
        }
        let text = shown.text.clone().unwrap_or_else(|| out::agent_text(o));
        cells::zoom::open_text(cx, title, facts, text, None);
        return;
    }
    let text = cell
        .outputs
        .iter()
        .zip(all.iter())
        .map(|(o, shown)| shown.text.clone().unwrap_or_else(|| out::agent_text(o)))
        .collect::<Vec<_>>()
        .join("\n");
    if text.trim().is_empty() {
        let name = output::language_name(editing::language(key, cell.kind, cx));
        let source = cell.source.clone();
        cells::zoom::open_text(cx, title, "source".into(), source, Some(name));
    } else {
        cells::zoom::open_text(cx, title, "outputs".into(), text, None);
    }
}

pub(super) fn actions(
    root: gpui::Stateful<gpui::Div>,
    key: &Key,
    cx: &mut Context<AppState>,
) -> gpui::Stateful<gpui::Div> {
    let mut root = root;
    macro_rules! on {
        ($action:ty, |$this:ident, $k:ident, $w:ident, $cx:ident| $body:expr) => {{
            let key = key.clone();
            root = root.on_action(cx.listener(
                move |$this: &mut AppState,
                      _: &$action,
                      $w: &mut Window,
                      $cx: &mut Context<AppState>| {
                    let $k = &key;
                    // Any other key ends a chord.
                    let name = std::any::type_name::<$action>();
                    if !name.ends_with("Chord") {
                        view($cx, $k).chord = None;
                    }
                    $body;
                    $cx.notify();
                },
            ));
        }};
    }
    // A verb on the selected cell, which the menu has too.
    macro_rules! verb {
        ($action:ty, $verb:expr) => {
            on!(
                $action,
                |this, k, w, cx| if let Some((id, _)) = selected(k, cx) {
                    act(this, k, &id, $verb, w, cx);
                }
            )
        };
    }

    // A question's or the standard input's field is no cell: the run keys do nothing there.
    on!(
        keys::RunAdvance,
        |this, k, w, cx| if !editing::in_field(k, w, cx) {
            run_advance(this, k, w, cx)
        }
    );
    on!(
        keys::RunInPlace,
        |this, k, w, cx| if !editing::in_field(k, w, cx)
            && let Some((id, kind)) = selected(k, cx)
        {
            this.notebook_run(k, &id, cx);
            // Markdown runs by being shown.
            if kind == CellKind::Markdown {
                editing::close(this, k, w, cx);
            }
        }
    );
    on!(
        keys::RunInsert,
        |this, k, w, cx| if !editing::in_field(k, w, cx)
            && let Some((id, _)) = selected(k, cx)
        {
            this.notebook_run(k, &id, cx);
            editing::close(this, k, w, cx);
            act(this, k, &id, Verb::CodeBelow, w, cx);
        }
    );
    // Escape in a field: the field closes, and the list takes the keyboard.
    on!(keys::CommandMode, |this, k, w, cx| {
        if editing::in_field(k, w, cx) {
            let v = view(cx, k);
            v.ask = None;
            v.server = None;
            focus_list(k, w, cx);
        } else if cells::find::typing(k, w, cx) {
            cells::find::close_find(k, w, cx);
        } else {
            editing::close(this, k, w, cx);
            focus_list(k, w, cx);
        }
    });
    on!(
        keys::EditMode,
        |this, k, w, cx| if let Some((id, _)) = selected(k, cx) {
            editing::open(this, k, &id, None, w, cx);
            body::reveal(k, &id, cx);
        }
    );
    on!(keys::SelectNext, |_this, k, _w, cx| step(k, true, cx));
    on!(keys::SelectPrev, |_this, k, _w, cx| step(k, false, cx));
    on!(keys::CollapseSelected, |_this, k, _w, cx| fold(
        k, false, cx
    ));
    on!(keys::ExpandSelected, |_this, k, _w, cx| fold(k, true, cx));
    on!(keys::EnterResults, |_this, k, _w, cx| {
        let (counts, at) = counts(k, cx);
        let v = view(cx, k);
        if let Some(id) = v.selected.clone() {
            v.shut.remove(&id);
            v.outputs_shut.remove(&id);
            v.serial += 1;
            v.result = first_result(&counts, at);
        }
    });
    // Escape in command mode: leaves results mode. Anything else is not ours.
    on!(
        keys::Back,
        |_this, k, _w, cx| if view(cx, k).result.take().is_none() {
            cx.propagate();
        }
    );
    on!(keys::GoToCell, |_this, k, w, cx| cells::navigator::open(
        k, w, cx
    ));

    on!(keys::InsertAbove, |this, k, _w, cx| {
        let at = counts(k, cx).1.unwrap_or(0);
        this.notebook_insert(k, at, CellKind::Code, false, cx)
    });
    on!(keys::InsertBelow, |this, k, _w, cx| {
        let at = counts(k, cx).1.map_or(0, |at| at + 1);
        this.notebook_insert(k, at, CellKind::Code, false, cx)
    });
    on!(keys::DeleteChord, |this, k, w, cx| if chord(k, 'd', cx)
        && let Some((id, _)) = selected(k, cx)
    {
        act(this, k, &id, Verb::Delete, w, cx);
    });
    verb!(keys::ToMarkdown, Verb::To(CellKind::Markdown));
    verb!(keys::ToCode, Verb::To(CellKind::Code));
    verb!(keys::ToRaw, Verb::To(CellKind::Raw));
    verb!(keys::CopyCell, Verb::Copy);
    verb!(keys::CutCell, Verb::Cut);
    verb!(keys::PasteCell, Verb::PasteBelow);
    verb!(keys::PasteCellAbove, Verb::PasteAbove);
    verb!(keys::DuplicateCell, Verb::Duplicate);
    verb!(keys::MoveCellUp, Verb::MoveUp);
    verb!(keys::MoveCellDown, Verb::MoveDown);
    on!(keys::UndoCells, |this, k, _w, cx| {
        this.notebook_request(k, NotebookRequest::Undo, cx)
    });
    on!(keys::RedoCells, |this, k, _w, cx| {
        this.notebook_request(k, NotebookRequest::Redo, cx)
    });
    on!(
        keys::InterruptChord,
        |this, k, _w, cx| if chord(k, 'i', cx) {
            this.notebook_send(k, NotebookRequest::Interrupt);
        }
    );
    on!(keys::RestartChord, |this, k, _w, cx| if chord(k, '0', cx) {
        this.notebook_request(k, NotebookRequest::Restart { run_all: false }, cx);
    });
    on!(keys::ToggleOutput, |_this, k, _w, cx| {
        let v = view(cx, k);
        if let Some(id) = v.selected.clone() {
            View::flip(&mut v.outputs_shut, id);
            v.result = None;
            v.serial += 1;
        }
    });
    on!(keys::ZoomCell, |_this, k, _w, cx| zoom(k, cx));
    on!(keys::SaveCells, |this, k, w, cx| this
        .save_notebook(k, w, cx));
    cells::page::gestures(root, key, cx)
}
