//! In-file code navigation: go to definition, find occurrences, and the popover both draw into.
//!
//! The component drives the `secondary` gestures through the `DefinitionProvider` in
//! `ui/editor.rs`. This module answers the two things it cannot do: a list of places rather than
//! one, and a history entry for every jump.

use super::*;

use gpui::Point;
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
    /// The hook names its buffer, not a tab key: the key is looked up when the hook runs, so a
    /// rename of the file does not leave the hook on the old key.
    ///
    /// The hook runs inside the buffer's own update, so both answers wait for the end of it.
    pub(super) fn code_nav_show_document(
        app: WeakEntity<AppState>,
        buffer: WeakEntity<EditorState>,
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
            let (app, buffer) = (app.clone(), buffer.clone());
            window.defer(cx, move |_, cx| {
                _ = app.update(cx, |this, cx| {
                    let Some(key) = this.key_of_buffer(&buffer, cx) else {
                        return;
                    };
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

    /// The key of the open tab whose buffer is `buffer`.
    fn key_of_buffer(&self, buffer: &WeakEntity<EditorState>, cx: &App) -> Option<String> {
        let id = buffer.entity_id();
        self.editor(cx)?
            .open
            .iter()
            .find(|file| file.buffer().is_some_and(|b| b.entity_id() == id))
            .map(|file| file.key())
    }

    /// Open the popover for the name at `offset` in the tab `key`: its occurrences, or its
    /// definitions. For an offset on no name the file defines, nothing opens and a popover already
    /// up closes. Returns whether one opened.
    pub fn open_code_nav(&mut self, key: &str, offset: usize, occurrences: bool, cx: &App) -> bool {
        self.code_nav = self.code_nav_for(key, offset, occurrences, cx);
        self.code_nav.is_some()
    }

    fn code_nav_for(
        &self,
        key: &str,
        offset: usize,
        occurrences: bool,
        cx: &App,
    ) -> Option<CodeNav> {
        let project = self.project(cx)?;
        let file = self.file(key, cx)?;
        let state = file.buffer()?.read(cx);
        let ext = kubiq_code::extension(&file.path);
        let text = state.text().to_string();
        let local = kubiq_code::resolve_local(&text, &ext, offset)?;
        let word = local
            .occurrence_at(offset)
            .map_or(offset..offset, |o| o.range.clone());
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
        Some(CodeNav {
            project,
            key: key.to_string(),
            title,
            rows,
            selected: 0,
            word,
            scroll: state.scroll_offset(),
        })
    }

    /// The popover of the tab `key`, when it is still good for what the buffer shows: the same
    /// project, and the scroll it opened at. A stale popover is not drawn and binds no key.
    pub fn code_nav_live(&self, key: &str, buffer: &EditorState, cx: &App) -> Option<&CodeNav> {
        let project = self.project(cx);
        self.code_nav.as_ref().filter(|nav| {
            nav.key == key && Some(nav.project) == project && nav.scroll == buffer.scroll_offset()
        })
    }

    /// Close the popover when `stale` says so of it. The tab, project and edit hooks call this.
    pub(super) fn drop_code_nav_if(&mut self, stale: impl Fn(&CodeNav) -> bool) {
        if self.code_nav.as_ref().is_some_and(stale) {
            self.code_nav = None;
        }
    }

    /// `secondary`+`shift`+click: the occurrences of the name under the pointer. Returns whether
    /// the popover opened. Only then does the buffer take the keyboard, which the popover's keys
    /// need, and only then is the click kept from the buffer.
    pub fn code_nav_click(
        &mut self,
        key: &str,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(buffer) = self.file(key, cx).and_then(|file| file.buffer()).cloned() else {
            return false;
        };
        let opened = offset_at(buffer.read(cx), position)
            .is_some_and(|offset| self.open_code_nav(key, offset, true, cx));
        if opened {
            buffer.update(cx, |state, cx| state.focus(window, cx));
        }
        cx.notify();
        opened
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

/// The byte offset of the character under `position`, in window coordinates. `None` for a point
/// on no character: the gutter, past the end of a line, below the text.
///
/// The component's own mapping is private, and `character_index_for_point` is an input method
/// helper that ignores the line offsets and the scroll. So this asks `range_to_bounds` where each
/// caret position of the lines on screen is painted. That answer already holds the scroll, the
/// gutter, soft wrap and folds. Only the one line under the pointer is walked character by
/// character.
fn offset_at(state: &EditorState, position: Point<Pixels>) -> Option<usize> {
    let line_height = state.line_height()?;
    let text = state.text();
    let caret = |offset: usize| state.range_to_bounds(&(offset..offset)).map(|b| b.origin);
    let on_row = |top: Pixels| top <= position.y && position.y < top + line_height;
    for row in state.visible_row_range()? {
        let start = text.line_start_offset(row);
        let end = text.line_end_offset(row);
        let (Some(first), Some(last)) = (caret(start), caret(end)) else {
            continue;
        };
        // A line inside a fold is not laid out, and both its ends land on the next line drawn.
        if start < end && first == last {
            continue;
        }
        if position.y < first.y || position.y >= last.y + line_height {
            continue;
        }
        let mut at = start;
        for c in text.slice_line(row).chars() {
            let next = at + c.len_utf8();
            if let (Some(left), Some(right)) = (caret(at), caret(next))
                && on_row(left.y)
                && left.x <= position.x
                // The last character of a wrapped row ends where the next row starts.
                && (position.x < right.x || right.y != left.y)
            {
                return Some(at);
            }
            at = next;
        }
    }
    None
}
