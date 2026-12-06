//! In-file code navigation: go to definition, find occurrences, and the popover both draw into.
//!
//! The component drives the `secondary` gestures through the `DefinitionProvider` in
//! `ui/editor.rs`. This module answers the two things it cannot do: a list of places rather than
//! one, and a history entry for every jump.

use super::*;

use gpui::{EntityInputHandler as _, Point};
use gpui_component::input::{RopeExt as _, ShowDocumentHandler};

use crate::state::editor::CodeNav;
use crate::ui::editor::{NAV_DEFINITIONS, NAV_OCCURRENCES};

/// The most rows the popover lists.
const MAX_ROWS: usize = 20;

impl AppState {
    /// The buffer's `show_document` hook. A `kubiq:nav/…` target opens the popover and keeps the
    /// caret where it is. Any other target is a jump the component makes itself, and is recorded
    /// once it has moved the caret.
    ///
    /// The hook runs inside the buffer's own update, so both answers wait for the end of it.
    pub(super) fn code_nav_show_document(
        app: WeakEntity<AppState>,
        key: String,
    ) -> ShowDocumentHandler {
        Rc::new(move |params, window, cx| {
            let occurrences = match params.uri.as_str() {
                NAV_OCCURRENCES => true,
                NAV_DEFINITIONS => false,
                _ => {
                    let app = app.clone();
                    window.defer(cx, move |_, cx| {
                        _ = app.update(cx, |this, cx| this.record_jump(cx));
                    });
                    return false;
                }
            };
            let Some(word) = params.selection else {
                return true;
            };
            let (app, key) = (app.clone(), key.clone());
            window.defer(cx, move |_, cx| {
                _ = app.update(cx, |this, cx| {
                    let offset = this
                        .file(&key, cx)
                        .and_then(|file| file.buffer())
                        .map(|buffer| buffer.read(cx).text().position_to_offset(&word.start));
                    if let Some(offset) = offset {
                        this.open_code_nav(&key, offset, occurrences, cx);
                    }
                    cx.notify();
                });
            });
            true
        })
    }

    /// Open the popover for the name at `offset` in the tab `key`: its occurrences, or its
    /// definitions. Nothing opens for an offset on no name the file defines.
    pub fn open_code_nav(&mut self, key: &str, offset: usize, occurrences: bool, cx: &mut App) {
        let Some(file) = self.file(key, cx) else {
            return;
        };
        let Some(buffer) = file.buffer() else {
            return;
        };
        let ext = kubiq_code::extension(&file.path);
        let state = buffer.read(cx);
        let text = state.text().to_string();
        let Some(local) = kubiq_code::resolve_local(&text, &ext, offset) else {
            return;
        };
        let word = local
            .occurrence_at(offset)
            .map_or(offset..offset, |o| o.range.clone());
        let Some(bounds) = state.range_to_bounds(&word) else {
            return;
        };
        let list = match occurrences {
            true => local.occurrences.clone(),
            false => local.definition_occurrences(),
        };
        let defs = kubiq_code::extract(&text, &ext);
        let rows = kubiq_code::nav_lines(&text, &local.name, &list, &defs, MAX_ROWS);
        let what = match occurrences {
            true => "Occurrences",
            false => "Definitions",
        };
        let title = match list.len() > MAX_ROWS {
            true => format!(
                "{what} of {}: first {MAX_ROWS} of {}",
                local.name,
                list.len()
            ),
            false => format!("{what} of {}: {}", local.name, list.len()),
        };
        self.code_nav = Some(CodeNav {
            key: key.to_string(),
            title,
            rows,
            selected: 0,
            at: bounds.bottom_left(),
        });
    }

    /// `secondary`+`shift`+click: the occurrences of the name under the pointer. The click never
    /// reached the buffer, so the buffer takes the keyboard here, which the popover's keys need.
    pub fn code_nav_click(
        &mut self,
        key: &str,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(buffer) = self.file(key, cx).and_then(|file| file.buffer()).cloned() else {
            return;
        };
        let offset = buffer.update(cx, |state, cx| {
            state.focus(window, cx);
            state
                .character_index_for_point(position, window, cx)
                .map(|utf16| state.text().offset_utf16_to_offset(utf16))
        });
        if let Some(offset) = offset {
            self.open_code_nav(key, offset, true, cx);
        }
        cx.notify();
    }

    /// `shift-F12`: the occurrences of the name at the caret.
    pub fn code_nav_at_caret(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(offset) = self
            .file(key, cx)
            .and_then(|file| file.buffer())
            .map(|buffer| buffer.read(cx).cursor())
        else {
            return;
        };
        self.open_code_nav(key, offset, true, cx);
        cx.notify();
    }

    pub fn code_nav_move(&mut self, down: bool, cx: &mut Context<Self>) {
        if let Some(nav) = self.code_nav.as_mut()
            && !nav.rows.is_empty()
        {
            let last = nav.rows.len() - 1;
            nav.selected = match down {
                true => (nav.selected + 1).min(last),
                false => nav.selected.saturating_sub(1),
            };
            cx.notify();
        }
    }

    pub fn close_code_nav(&mut self, cx: &mut Context<Self>) {
        if self.code_nav.take().is_some() {
            cx.notify();
        }
    }

    /// Go to one row: select its range in the same buffer, and record the jump.
    pub fn code_nav_pick(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(nav) = self.code_nav.take() else {
            return;
        };
        cx.notify();
        let Some(row) = nav.rows.get(index) else {
            return;
        };
        let Some(buffer) = self
            .file(&nav.key, cx)
            .and_then(|file| file.buffer())
            .cloned()
        else {
            return;
        };
        buffer.update(cx, |state, cx| {
            state.set_selected_range(row.range.clone(), cx);
            state.focus(window, cx);
        });
        self.record_jump(cx);
    }

    /// Give the spot the window is on now its own history entry, so `ctrl--` comes back to the
    /// spot before the jump. A jump stays in one file, which `settle_nav` alone would fold into
    /// the entry already there.
    fn record_jump(&mut self, cx: &App) {
        if let Some(dest) = self.current_destination(cx) {
            self.nav.jump(dest);
        }
    }
}
