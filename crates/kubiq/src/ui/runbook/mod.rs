//! The runbook viewer: a `*.runbook.md` drawn as prose and runnable cells (`D204` viewer seam,
//! registered by the base, claimed over the Markdown view with `Claim::Specific`).
//!
//! **The tab's buffer is the document.** The editor reads, saves and (with `live_reload`) re-reads
//! it when the host writes a run's output into it; Source is the buffer itself. This view parses
//! the buffer (pure, `kubiq_runbook`) and draws, per cell: its id, kind and derived state, what it
//! needs, the command after substitution (secrets as `•••`, selectable, zoomable), its controls,
//! an agent's pending request as a Run · Edit · Skip bar, a fixed-height live tail while it runs,
//! and the output blocks the host wrote, each selectable with a zoom and a full-output view. The
//! header carries the role, Run ready (n), the provider's actions, the parameters and the bound
//! agent. Keys: `ui::cells::keys` (Shift/Ctrl-Enter = approve and run, `I I` = Stop, F = zoom).
//!
//! Every run is a person's click on the command shown: the approval carries the command's hash,
//! and an edit (or an unsaved buffer) refuses it.
//!
//! **Preview edits the buffer in place** (`kubiq_runbook::edit`, `kubiq_runbook::structure`).
//! Every section carries a toolbar: a cell its Edit, Run, Stop, Skip, shell and `⋯`; a prose
//! section Edit and `⋯`, shown while the pointer is on it. Edit swaps the section for a code
//! editor field, highlighted in the cell's language; `⋯` adds a block after it, moves it, renames a cell, deletes it or its runs. Save (⌘⏎,
//! or leaving the field) writes the buffer, which turns the tab dirty; Escape writes nothing. The
//! field keeps its own text until then, so a live reload never clobbers it: the save finds its
//! block again by that block's text, and refuses when the block changed. Deleting runs and
//! renaming a cell are the host's (`AppState::runbook_delete_runs`, `runbook_rename_cell`): the
//! runs are its evidence. The header's gate switch rewrites the frontmatter's `gate:` line. A run
//! box and a code cell open and shut — view state, never written.
//!
//! Modules: `header` (the bar over the body), `body` (the sections in order), `prose` (the
//! Markdown view's renderer and its per-tab state), `cell` (a code or check cell), `runs` (a run
//! box), `menu` (the `⋯` and shell menus, the dialogs, the structural verbs), `editing` (the
//! in-place editor), `actions` (the keys).

mod actions;
mod body;
mod cell;
mod editing;
mod find;
mod header;
mod menu;
mod minimap;
mod navigator;
mod prose;
mod runs;
mod settings;

use actions::*;
use body::*;
use cell::*;
use editing::*;
use find::*;
use header::*;
use menu::*;
use minimap::Mini;
use navigator::Nav;
use prose::*;
use runs::*;
use settings::*;

use std::collections::HashMap;
use std::rc::Rc;

use gpui::SharedString;
use kubiq_md::Document;

use gpui::Entity;
use gpui::{
    AnyElement, AppContext as _, Context, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::input::{Editor, EditorState, Input, InputEvent, InputState};
use gpui_component::{Icon, IconName, Sizable as _, Size};
use kubiq_proto::runbook::{CheckState, RunbookRequest, StepState};
use kubiq_runbook::edit::{self, Anchor, Place, Target};
use kubiq_runbook::format::BlockKind;
use kubiq_runbook::gate::{EVERY_CELL, READONLY_AUTO};
use kubiq_runbook::model::{CellKind, OUTPUT, Runbook};
use kubiq_runbook::structure;

use crate::app::AppState;
use crate::ext::viewer::{self, Claim, ViewerCtx, ViewerSpec};
use crate::ext::{Registry, ids};
use crate::state::editor::{FileLanguage, ViewLayout};
use crate::state::runbook::{
    Ask, Delete, Edit, Key, Parsed, Saved, Section, Tab, first_result, runbooks, step_selection,
};
use crate::theme::{self, Family, Role};
use crate::ui::cells::{self, keys, output};
use crate::ui::mdview::{
    self,
    blocks::Metrics,
    selection::Selection,
    zoom::{Action as MdAction, BlockUi, ToolHandler, Zoom},
};
use crate::ui::{self, eid, eid2, handler, kit};

const LAYOUTS: &[ViewLayout] = &[ViewLayout::Preview, ViewLayout::Source];

pub fn register(reg: &mut Registry<ViewerSpec>) {
    viewer::register(
        reg,
        ViewerSpec {
            id: ids::RUNBOOK_VIEWER,
            label: "Runbook",
            claims,
            layouts: LAYOUTS,
            default_layout: ViewLayout::Preview,
            language: Some(FileLanguage::Markdown),
            live_reload: true,
            render,
            menu: Some(minimap::menu),
            header_left: Some(navigator::control),
            header_right: None,
        },
    );
}

/// `*.runbook.md` opens here, over the Markdown view.
pub fn claims(path: &str, _head: Option<&str>) -> Claim {
    if kubiq_runbook::is_runbook(path) {
        Claim::Specific
    } else {
        Claim::No
    }
}

fn tab_shut(key: &Key, cell: &str, cx: &mut gpui::App) -> bool {
    runbooks(cx)
        .tabs
        .get(key)
        .is_some_and(|t| t.shut.contains(cell))
}

fn tab_code_shut(key: &Key, cell: &str, cx: &mut gpui::App) -> bool {
    runbooks(cx)
        .tabs
        .get(key)
        .is_some_and(|t| t.code_shut.contains(cell))
}

fn with_tab<R>(cx: &mut gpui::App, key: &Key, f: impl FnOnce(&mut Tab) -> R) -> Option<R> {
    runbooks(cx).tabs.get_mut(key).map(f)
}

/// A step state's colour and word. Status by colour and word together.
pub fn state_chip(state: StepState) -> (gpui::Rgba, &'static str) {
    let colour = match state {
        StepState::Waiting => theme::text_faint(),
        StepState::Ready | StepState::Running => theme::info(),
        StepState::Done => theme::success(),
        StepState::Failed | StepState::Invalid => theme::danger(),
        StepState::Skipped => theme::text_muted(),
        StepState::Checking
        | StepState::Overridden
        | StepState::Cancelled
        | StepState::TimedOut
        | StepState::Interrupted
        | StepState::Stale => theme::warning(),
    };
    (colour, state.label())
}

fn check_chip(state: CheckState) -> (gpui::Rgba, &'static str) {
    match state {
        CheckState::Waiting => (theme::text_faint(), "waiting"),
        CheckState::Pending => (theme::warning(), "pending"),
        CheckState::Running => (theme::info(), "running"),
        CheckState::Passed => (theme::success(), "passed"),
        CheckState::Failed => (theme::danger(), "failed"),
    }
}

fn render(ctx: &ViewerCtx<'_>, window: &mut Window, cx: &mut Context<AppState>) -> AnyElement {
    let Some(project) = ctx.app.project(cx) else {
        return div().into_any_element();
    };
    let key: Key = (project, ctx.file.path.clone());
    // The buffer is parsed once per change, not once per frame: a draw compares the buffer with
    // the text it last parsed, chunk by chunk, and copies it only when it moved.
    let previous = runbooks(cx)
        .tabs
        .entry(key.clone())
        .or_default()
        .parsed
        .clone();
    let parsed = Parsed::refresh(
        previous.as_ref(),
        |text| holds(ctx.buffer, text, cx),
        || ctx.buffer.read(cx).value().to_string(),
    );
    with_tab(cx, &key, |t| t.parsed = Some(parsed.clone()));
    let (rev, book) = (&parsed.rev, &parsed.book);
    let dirty = ctx.file.dirty();
    // First draw, and every time the saved file moved past the host's last word: (re)open.
    let (first, behind) = {
        let tab = runbooks(cx).tabs.entry(key.clone()).or_default();
        let behind = tab.snapshot.as_ref().is_some_and(|s| s.rev != *rev);
        (!tab.opened, behind)
    };
    if first {
        let focus = cx.focus_handle();
        with_tab(cx, &key, |t| {
            t.opened = true;
            t.focus = Some(focus);
        });
    }
    if ctx.app.runbook_unsupported(&key) {
        return kit::slab(theme::warning())
            .m_2()
            .px_2()
            .py_1()
            .bg(theme::warning_soft())
            .child("The drone serving this project is too old to run runbooks: update it.")
            .into_any_element();
    }
    if first || (behind && !dirty) {
        ctx.app.runbook_send(&key, RunbookRequest::Open);
    }
    let file_key = ctx.file.key();
    // What the host runs until the buffer is saved: taken while the buffer is the file, once per
    // text.
    if !dirty
        && !behind
        && runbooks(cx)
            .tabs
            .get(&key)
            .is_some_and(|t| t.snapshot.is_some() && t.saved.as_ref().is_none_or(|s| s.rev != *rev))
    {
        let saved = Saved {
            rev: rev.clone(),
            gate: book.front.gate.clone(),
            scripts: parsed.scripts.clone(),
        };
        with_tab(cx, &key, |t| t.saved = Some(saved));
    }

    let header = header(ctx.app, &key, book, ctx.buffer, dirty || behind, window, cx);
    let page = md_page(ctx.app, &key, window, cx);
    let body = body(
        &key,
        &parsed,
        &file_key,
        ctx.app,
        &page,
        ctx.buffer,
        dirty || behind,
        cx,
    );
    let focus = runbooks(cx).tabs.get(&key).and_then(|t| t.focus.clone());
    // An open editor, the find field or the navigator's field is edit mode: the letter keys type
    // instead of acting on cells.
    let (layout, nav) = match md_tab(cx, &key).layout.clone() {
        Some(layout) => {
            let nav = navigator::nav_entity(&key, &layout, book, cx);
            (Some(layout), Some(nav))
        }
        None => (None, None),
    };
    let find_input = md_tab(cx, &key).find.typing_input();
    let typing = find_input
        .is_some_and(|i| gpui::Focusable::focus_handle(i.read(cx), cx).is_focused(window))
        || nav.as_ref().is_some_and(|n| n.read(cx).is_open());
    // A reason, rename, form or settings field is a text input too: no cell key may fire there.
    let fields = runbooks(cx).tabs.get(&key).is_some_and(|t| {
        t.ask.is_some()
            || t.rename.is_some()
            || t.target_menu.is_some()
            || t.form.is_some()
            || t.settings.is_some()
    });
    let mode = if editing(&key, cx) || typing || fields {
        "edit"
    } else {
        "command"
    };
    let mut root = div()
        .id(eid("rb", &key.1))
        .key_context(format!("{} mode={mode}", keys::CONTEXT).as_str())
        .size_full()
        .flex()
        .flex_col()
        .bg(theme::pane_bg())
        .child(header)
        .child(body);
    if let Some(focus) = &focus {
        root = root.track_focus(focus);
    }
    let root = actions(root, &key, book, ctx.buffer, &file_key, cx);
    let mut layers = div().size_full().relative().child(root);
    if let Some(zoom) = cells::zoom::overlay(window, cx) {
        layers = layers.child(zoom);
    }
    if let Some(menu) = section_menu(&key, book, ctx.buffer, cx) {
        layers = layers.child(menu);
    }
    if let Some(menu) = shell_menu(&key, ctx.buffer, cx) {
        layers = layers.child(menu);
    }
    if let Some(popover) = required_popover(&key, cx) {
        layers = layers.child(popover);
    }
    if let Some(popover) = after_popover(&key, cx) {
        layers = layers.child(popover);
    }
    if let Some(dialog) = dialogs(&key, ctx.buffer, window, cx) {
        layers = layers.child(dialog);
    }
    if let Some(dialog) = settings_dialog(
        &key,
        &ctx.app.workbench.settings.host.ssh_profiles,
        ctx.buffer,
        window,
        cx,
    ) {
        layers = layers.child(dialog);
    }
    if let Some(zoom) = md_zoom(&key, &page, window, cx) {
        layers = layers.child(zoom);
    }
    if let (Some(layout), Some(nav)) = (&layout, &nav)
        && let Some(popover) = navigator::overlay(&key, nav, layout, book, window, cx)
    {
        layers = layers.child(popover);
    }
    layers.into_any_element()
}

fn button(
    id: gpui::ElementId,
    icon: impl Into<Icon>,
    tip: &'static str,
    enabled: bool,
    cx: &mut Context<AppState>,
    f: impl Fn(&mut AppState, &mut Window, &mut Context<AppState>) + 'static,
) -> AnyElement {
    let entity = cx.entity();
    let f = Rc::new(f);
    let icon: Icon = icon.into();
    kit::icon_button_if(id, icon, tip, enabled, move |_, window, cx| {
        // A button on a clickable header (a run's) acts alone.
        cx.stop_propagation();
        let f = f.clone();
        handler(&entity, move |this, window, cx| f(this, window, cx))(window, cx)
    })
    .into_any_element()
}

// ── shared helpers ─────────────────────────────────────────────────────────────────────────

/// Whether the buffer holds exactly `text`. Reads the buffer's rope chunk by chunk: no copy.
pub(crate) fn holds(buffer: &Entity<EditorState>, text: &str, cx: &gpui::App) -> bool {
    let rope = buffer.read(cx).text();
    if rope.len() != text.len() {
        return false;
    }
    let mut at = 0;
    for chunk in rope.chunks() {
        let end = at + chunk.len();
        if text.as_bytes().get(at..end) != Some(chunk.as_bytes()) {
            return false;
        }
        at = end;
    }
    true
}

/// Whether the document may be edited here: a provider's `locked` says it may not.
fn editable_doc(key: &Key, cx: &mut Context<AppState>) -> bool {
    runbooks(cx)
        .tabs
        .get(key)
        .and_then(|t| t.snapshot.as_ref())
        .is_none_or(|s| s.status.locked.is_none())
}

fn is_blank(text: &str, block: &kubiq_runbook::format::Block) -> bool {
    matches!(block.kind, BlockKind::Prose) && text[block.span.clone()].trim().is_empty()
}

fn is_output(block: &kubiq_runbook::format::Block) -> bool {
    matches!(&block.kind, BlockKind::Fence(f) if f.lang == OUTPUT)
}

/// A command's own part: its display less the displays of the preludes it runs after. `None` when
/// the display does not start with them.
fn own_display(
    command: &kubiq_runbook::graph::Command,
    snap: Option<&kubiq_proto::runbook::Snapshot>,
) -> Option<String> {
    let mut rest = command.display.as_str();
    for id in &command.prelude {
        let mut part = snap?.commands.get(id)?.display.clone();
        if !part.ends_with('\n') {
            part.push('\n');
        }
        rest = rest.strip_prefix(part.as_str())?;
    }
    Some(rest.to_string())
}
