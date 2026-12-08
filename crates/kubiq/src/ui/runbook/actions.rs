//! The viewer's keys and actions.

use super::*;

pub(super) fn actions(
    root: gpui::Stateful<gpui::Div>,
    key: &Key,
    book: &Runbook,
    buffer: &Entity<EditorState>,
    file_key: &str,
    cx: &mut Context<AppState>,
) -> gpui::Stateful<gpui::Div> {
    // ⌘S: an open editor's text goes into the buffer first, then the tab saves.
    let (k_save, b_save, f_save) = (key.clone(), buffer.clone(), file_key.to_string());
    let ids: Vec<String> = book.cells.iter().map(|c| c.id.clone()).collect();
    let confirms: Vec<(String, Option<String>)> = book
        .cells
        .iter()
        .map(|c| (c.id.clone(), c.confirm.clone()))
        .collect();
    // A prelude never runs on its own: the run keys skip it, as its row has no Run.
    let preludes: Vec<String> = book
        .cells
        .iter()
        .filter(|c| c.prelude)
        .map(|c| c.id.clone())
        .collect();
    let run = {
        let (k, confirms) = (key.clone(), confirms.clone());
        move |this: &mut AppState, cx: &mut Context<AppState>| {
            let Some(cell) = runbooks(cx).tabs.get(&k).and_then(|t| t.selected.clone()) else {
                return;
            };
            if preludes.contains(&cell) {
                return;
            }
            // An agent's request on the cell is what this run answers.
            let request = runbooks(cx)
                .tabs
                .get(&k)
                .and_then(|t| t.snapshot.as_ref())
                .and_then(|s| {
                    s.pending
                        .iter()
                        .find(|p| p.cells.contains(&cell))
                        .map(|p| p.id)
                });
            let lookup = |c: &str| {
                confirms
                    .iter()
                    .find(|(x, _)| x == c)
                    .and_then(|(_, t)| t.clone())
            };
            this.runbook_run(&k, std::slice::from_ref(&cell), request, &lookup, cx);
        }
    };
    let run = Rc::new(run);
    let (r1, r2) = (run.clone(), run.clone());
    let move_sel = {
        let (k, ids) = (key.clone(), ids.clone());
        move |cx: &mut Context<AppState>, step: isize| {
            with_tab(cx, &k, |t| {
                let at = t
                    .selected
                    .as_ref()
                    .and_then(|s| ids.iter().position(|i| i == s));
                let next = match at {
                    Some(n) => {
                        (n as isize + step).clamp(0, ids.len().saturating_sub(1) as isize) as usize
                    }
                    None => 0,
                };
                t.selected = ids.get(next).cloned();
            });
            cx.notify();
        }
    };
    let move_sel = Rc::new(move_sel);
    let (m1, m2) = (move_sel.clone(), move_sel.clone());
    let (k_stop, k_zoom) = (key.clone(), key.clone());
    root.on_action(cx.listener(move |this, _: &keys::RunAdvance, _w, cx| {
        r1(this, cx);
        m1(cx, 1);
    }))
    .on_action(cx.listener(move |this, _: &keys::RunInPlace, _w, cx| r2(this, cx)))
    .on_action(cx.listener(move |_this, _: &keys::SelectNext, _w, cx| m2(cx, 1)))
    .on_action(cx.listener(move |_this, _: &keys::SelectPrev, _w, cx| move_sel(cx, -1)))
    .on_action(cx.listener(move |this, _: &keys::InterruptChord, _w, cx| {
        let second = with_tab(cx, &k_stop, |t| {
            let second = t.chord == Some('i');
            t.chord = if second { None } else { Some('i') };
            second
        });
        if second == Some(true)
            && let Some(cell) = runbooks(cx)
                .tabs
                .get(&k_stop)
                .and_then(|t| t.selected.clone())
        {
            this.runbook_send(&k_stop, RunbookRequest::Stop { cell });
        }
    }))
    .on_action(cx.listener(move |_this, _: &keys::ZoomCell, _w, cx| {
        let Some(tab) = runbooks(cx).tabs.get(&k_zoom) else {
            return;
        };
        let Some(cell) = tab.selected.clone() else {
            return;
        };
        let shown = tab
            .snapshot
            .as_ref()
            .and_then(|s| s.commands.get(&cell))
            .map(|c| (c.display.clone(), format!("{} · hash {}", c.shell, c.hash)));
        if let Some((text, facts)) = shown {
            cells::zoom::open_text(cx, format!("#{cell}"), facts, text, None);
        }
    }))
    .on_action({
        let k = key.clone();
        cx.listener(move |_this, _: &keys::FindInCells, window, cx| open_find(&k, window, cx))
    })
    // The minimap's drag, tracked on the whole tab: its first pixel is usually off the strip.
    .on_mouse_move({
        let k = key.clone();
        cx.listener(move |_this, event: &gpui::MouseMoveEvent, _w, cx| {
            let tab = md_tab(cx, &k);
            let mini = tab.mini.clone();
            if !mini.borrow().dragging {
                return;
            }
            if event.pressed_button != Some(gpui::MouseButton::Left) {
                mini.borrow_mut().dragging = false;
                return;
            }
            if let Some(list) = tab.list.clone() {
                minimap::scrub(&mini, &list, event.position.y);
                cx.notify();
            }
        })
    })
    .on_mouse_up(gpui::MouseButton::Left, {
        let k = key.clone();
        cx.listener(move |_this, _: &gpui::MouseUpEvent, _w, cx| {
            md_tab(cx, &k).mini.borrow_mut().dragging = false;
        })
    })
    .on_action(cx.listener(move |this, _: &keys::SaveCells, window, cx| {
        commit_edit(&k_save, &b_save, window, cx);
        this.save_file(&f_save, window, cx);
    }))
    // The prose's text selections, as in the Markdown view: a press drops them (before the block
    // under the pointer starts its own), ⌘C copies one, Escape closes the zoom.
    .capture_any_mouse_down({
        let k = key.clone();
        cx.listener(move |_this, _, _w, cx| {
            let cleared = md_tab(cx, &k)
                .selections
                .values()
                .fold(false, |any, s| s.clear() || any);
            if cleared {
                cx.notify();
            }
        })
    })
    .on_key_down({
        let k = key.clone();
        cx.listener(move |_this, event: &gpui::KeyDownEvent, window, cx| {
            let key = event.keystroke.key.as_str();
            let tab = md_tab(cx, &k);
            if key == "escape" && tab.zoom.is_some() {
                tab.zoom = None;
                cx.stop_propagation();
                cx.notify();
            } else if key == "escape" && tab.find.open {
                close_find(&k, window, cx);
                cx.stop_propagation();
            } else if key == "c" && event.keystroke.modifiers.secondary() {
                let selections: Vec<Selection> = tab.selections.values().cloned().collect();
                if selections.iter().any(|s| s.copy(cx)) {
                    cx.stop_propagation();
                }
            }
        })
    })
}
