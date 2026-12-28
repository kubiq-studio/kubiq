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
    let (r1, r2, r3) = (run.clone(), run.clone(), run.clone());
    // The results of each cell (its run boxes, as block index and attributes), in cell order.
    let mut results: Vec<Vec<(usize, kubiq_runbook::format::Attrs)>> =
        vec![Vec::new(); book.cells.len()];
    if let Some(layout) = md_tab(cx, key).layout.clone() {
        for row in &layout.rows {
            if let Row::Cell { cell, runs, .. } = row
                && let Some(slot) = results.get_mut(*cell)
            {
                *slot = runs
                    .iter()
                    .filter_map(|i| match &book.source.blocks.get(*i)?.kind {
                        BlockKind::Fence(f) => Some((*i, f.attrs.clone().unwrap_or_default())),
                        BlockKind::Prose => None,
                    })
                    .collect();
            }
        }
    }
    let results = Rc::new(results);
    let counts: Rc<Vec<usize>> = Rc::new(results.iter().map(Vec::len).collect());
    // Up or Down: across cells, or across the results of the cell in results mode. The selection
    // stays in view.
    let move_sel = {
        let (k, ids, counts) = (key.clone(), ids.clone(), counts.clone());
        move |cx: &mut Context<AppState>, down: bool| {
            let cell = with_tab(cx, &k, |t| {
                let at = t
                    .selected
                    .as_ref()
                    .and_then(|s| ids.iter().position(|i| i == s));
                let (cell, result) = step_selection(&counts, at, t.result, down);
                t.selected = cell.and_then(|c| ids.get(c).cloned());
                t.result = result;
                t.selected.clone()
            })
            .flatten();
            if let Some(cell) = cell {
                reveal(&k, &cell, cx);
            }
            cx.notify();
        }
    };
    let move_sel = Rc::new(move_sel);
    let (m1, m2, m3) = (move_sel.clone(), move_sel.clone(), move_sel.clone());
    let (k_stop, k_zoom, k_adv) = (key.clone(), key.clone(), key.clone());
    let (k_enter, k_back, k_nav, k_fold, k_open, k_res) = (
        key.clone(),
        key.clone(),
        key.clone(),
        key.clone(),
        key.clone(),
        key.clone(),
    );
    let (ids_fold, ids_open, ids_res) = (ids.clone(), ids.clone(), ids.clone());
    let (res_fold, res_open, counts_res) = (results.clone(), results.clone(), counts.clone());
    // Left or Right: shut or open the selected result, else the selected cell.
    let fold = move |this: &mut AppState,
                     key: &Key,
                     ids: &[String],
                     results: &[Vec<(usize, kubiq_runbook::format::Attrs)>],
                     open: bool,
                     cx: &mut Context<AppState>| {
        let Some((cell, result)) = runbooks(cx)
            .tabs
            .get(key)
            .and_then(|t| Some((t.selected.clone()?, t.result)))
        else {
            return;
        };
        let run = result.and_then(|r| {
            let at = ids.iter().position(|i| *i == cell)?;
            results.get(at)?.get(r)
        });
        match run {
            Some((block, attrs)) => runs::set_run_open(this, key, *block, attrs, open, cx),
            None => {
                with_tab(cx, key, |t| {
                    if open {
                        t.shut.remove(&cell);
                    } else {
                        t.shut.insert(cell.clone());
                    }
                });
            }
        }
        cx.notify();
    };
    let fold = Rc::new(fold);
    let fold_open = fold.clone();
    root.on_action(cx.listener(move |this, _: &keys::RunAdvance, _w, cx| {
        r1(this, cx);
        with_tab(cx, &k_adv, |t| t.result = None);
        m1(cx, true);
    }))
    .on_action(cx.listener(move |this, _: &keys::RunInPlace, _w, cx| r2(this, cx)))
    .on_action(cx.listener(move |_this, _: &keys::SelectNext, _w, cx| m2(cx, true)))
    .on_action(cx.listener(move |_this, _: &keys::SelectPrev, _w, cx| m3(cx, false)))
    .on_action(
        cx.listener(move |this, _: &keys::CollapseSelected, _w, cx| {
            fold(this, &k_fold, &ids_fold, &res_fold, false, cx)
        }),
    )
    .on_action(cx.listener(move |this, _: &keys::ExpandSelected, _w, cx| {
        fold_open(this, &k_open, &ids_open, &res_open, true, cx)
    }))
    // Shift-Down: open the cell and enter results mode on its first result.
    .on_action(cx.listener(move |_this, _: &keys::EnterResults, _w, cx| {
        with_tab(cx, &k_res, |t| {
            let at = t
                .selected
                .as_ref()
                .and_then(|s| ids_res.iter().position(|i| i == s));
            if let Some(cell) = t.selected.clone() {
                t.shut.remove(&cell);
            }
            t.result = first_result(&counts_res, at);
        });
        cx.notify();
    }))
    // Enter: answers the run confirmation when one is open, else runs the selected cell. A
    // confirmation takes its answer from this key, so the next Enter runs it.
    .on_action(cx.listener(move |this, _: &keys::EditMode, window, cx| {
        let confirm = runbooks(cx)
            .tabs
            .get(&k_enter)
            .and_then(|t| t.confirm.clone());
        if let Some(c) = confirm {
            this.runbook_send(
                &k_enter,
                RunbookRequest::Run {
                    approvals: c.approvals,
                    options: c.options,
                },
            );
            with_tab(cx, &k_enter, |t| t.confirm = None);
        } else {
            r3(this, cx);
            focus_page(&k_enter, window, cx);
        }
        cx.notify();
    }))
    // Escape: cancels the confirmation, else leaves results mode. Anything else is not ours.
    .on_action(cx.listener(move |_this, _: &keys::Back, window, cx| {
        let used = with_tab(cx, &k_back, |t| {
            t.confirm.take().is_some() || t.result.take().is_some()
        });
        if used == Some(true) {
            focus_page(&k_back, window, cx);
            cx.notify();
        } else {
            cx.propagate();
        }
    }))
    .on_action(
        cx.listener(move |_this, _: &keys::GoToCell, window, cx| {
            navigator::open(&k_nav, window, cx)
        }),
    )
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
            // Every selection is cleared, so no short-circuit here.
            let mut cleared = false;
            for selection in md_tab(cx, &k).selections.values() {
                cleared |= selection.clear();
            }
            if cleared {
                cx.notify();
            }
        })
    })
    .on_key_down({
        let k = key.clone();
        cx.listener(move |_this, event: &gpui::KeyDownEvent, window, cx| {
            let key = event.keystroke.key.as_str();
            let secondary = event.keystroke.modifiers.secondary(cx);
            let tab = md_tab(cx, &k);
            if key == "escape" && tab.zoom.is_some() {
                tab.zoom = None;
                cx.stop_propagation();
                cx.notify();
            } else if key == "escape" && tab.find.open {
                close_find(&k, window, cx);
                cx.stop_propagation();
            } else if key == "c" && secondary {
                let selections: Vec<Selection> = tab.selections.values().cloned().collect();
                if selections.iter().any(|s| s.copy(cx)) {
                    cx.stop_propagation();
                }
            }
        })
    })
}

/// Scrolls the body so `cell`'s row is on screen.
fn reveal(key: &Key, cell: &str, cx: &mut Context<AppState>) {
    let tab = md_tab(cx, key);
    let row = tab
        .layout
        .as_ref()
        .and_then(|l| l.anchors.get(cell).copied());
    if let (Some(list), Some(row)) = (tab.list.clone(), row) {
        list.scroll_to_reveal_item(row);
    }
}

/// Gives the page the focus, so the cell keys act again.
fn focus_page(key: &Key, window: &mut Window, cx: &mut Context<AppState>) {
    if let Some(focus) = runbooks(cx).tabs.get(key).and_then(|t| t.focus.clone()) {
        window.focus(&focus, cx);
    }
}
