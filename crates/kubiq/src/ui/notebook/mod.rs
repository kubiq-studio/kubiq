//! The notebook viewer: a `.ipynb` drawn as cells from the host's document (`D204` viewer seam,
//! registered by the base).
//!
//! **The tab's buffer is not the document.** The host reads the file with no cap and owns it
//! (`kubiq-host/src/notebook/`); this viewer mirrors its cell views (`state::notebook`) and sends
//! cell edits, runs and kernel requests as `Message::Notebook`. ⌘S on the tab asks the host to
//! write (`AppState::save_file`'s notebook branch), so the buffer's possibly capped read is never
//! written back.
//!
//! It is the runbook viewer's twin, built on the same layer (`ui::cells`): one virtualised list of
//! rows ([`body`]), a cell as one box with its results inside ([`cell`]), one editor open at a time
//! ([`editing`]), the same header pieces ([`header`]), menu ([`menu`]), find ([`find`]), navigator
//! ([`navigator`]), minimap ([`minimap`]) and keymap ([`actions`], `ui::cells::keys`).

mod actions;
mod body;
mod cell;
pub(crate) mod chart;
mod editing;
mod find;
mod header;
mod menu;
mod minimap;
mod navigator;
pub(crate) mod outputs;
mod table;
mod widgets;

use std::collections::HashMap;
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use gpui_component::IconName;
use gpui_component::input::{Editor, EditorState, InputEvent, InputState};
use kubiq_cells::RunState;
use kubiq_notebook::output as out;
use kubiq_proto::notebook::{
    CellKind, CellOp, EnvAction, Group, KernelChoice, KernelState, NotebookRequest, Output,
    RunPolicy, RunRange,
};

use crate::app::AppState;
use crate::ext::viewer::{self, Claim, ViewerCtx, ViewerSpec};
use crate::ext::{Registry, ids};
use crate::state::editor::{FileLanguage, ViewLayout};
use crate::state::notebook::{
    Confirm, Edit, Held, Key, Menu, ServerForm, Tab, View, language_of, moved, notebooks,
    section_of,
};
use crate::theme::{self, Family, Role};
use crate::ui::cells::frame::{self, button};
use crate::ui::cells::page::page;
use crate::ui::cells::{self, keys, output};
use crate::ui::{self, eid, eid2, handler, kit};

pub fn register(reg: &mut Registry<ViewerSpec>) {
    viewer::register(
        reg,
        ViewerSpec {
            id: ids::NOTEBOOK_VIEWER,
            label: "Notebook",
            claims,
            layouts: &[],
            default_layout: ViewLayout::Preview,
            language: Some(FileLanguage::Json),
            live_reload: false,
            render,
            menu: Some(cells::minimap::menu),
            header_left: Some(navigator::control),
            header_right: None,
        },
    );
}

pub fn claims(path: &str, _head: Option<&str>) -> Claim {
    if path.to_lowercase().ends_with(".ipynb") {
        Claim::Default
    } else {
        Claim::No
    }
}

/// Run `f` on the mirror, if it is there.
fn with_tab<R>(cx: &mut gpui::App, key: &Key, f: impl FnOnce(&mut Tab) -> R) -> Option<R> {
    notebooks(cx).tabs.get_mut(key).map(f)
}

/// This window's view of the notebook.
fn view<'a>(cx: &'a mut Context<AppState>, key: &Key) -> &'a mut View {
    let window = cx.entity_id();
    notebooks(cx)
        .views
        .entry((key.clone(), window))
        .or_default()
}

/// The mirror and this window's view of it, together.
fn with_both<R>(
    cx: &mut Context<AppState>,
    key: &Key,
    f: impl FnOnce(&mut Tab, &mut View) -> R,
) -> Option<R> {
    let window = cx.entity_id();
    let books = notebooks(cx);
    let view = books.views.entry((key.clone(), window)).or_default();
    books.tabs.get_mut(key).map(|tab| f(tab, view))
}

fn render(ctx: &ViewerCtx<'_>, window: &mut Window, cx: &mut Context<AppState>) -> AnyElement {
    let Some(project) = ctx.app.project(cx) else {
        return div().into_any_element();
    };
    let key: Key = (project, ctx.file.path.clone());
    let file_key = ctx.file.key();
    // First draw in this window: subscribe, and ask for the kernels. Each window is a client of
    // the host, which keeps the document and its kernel until the last one is gone.
    if !std::mem::replace(&mut view(cx, &key).opened, true) {
        notebooks(cx).tabs.entry(key.clone()).or_default();
        let default_policy = ctx.app.cells_settings().notebook_policy;
        ctx.app
            .notebook_send(&key, NotebookRequest::Open { default_policy });
        ctx.app
            .notebook_send(&key, NotebookRequest::ResolveKernels { run_project: false });
    }
    let focus = match view(cx, &key).focus.clone() {
        Some(focus) => focus,
        None => {
            let focus = cx.focus_handle();
            view(cx, &key).focus = Some(focus.clone());
            page(cx, &key).focus = Some(focus.clone());
            focus
        }
    };
    output::set_inline_lines(ctx.app.cells_settings().output_lines);
    editing::settle(&key, window, cx);

    let header = header::header(ctx.app, &key, window, cx);
    let loaded = notebooks(cx).tabs.get(&key).is_some_and(|t| t.loaded);
    let metrics = cells::page::metrics(ctx.app, &key, window, cx);
    let body = if loaded {
        body::body(&key, &file_key, ctx.app, &metrics, cx)
    } else {
        div()
            .p_4()
            .child(kit::loading(
                eid("nb-loading", &key.1),
                Some("Reading the notebook\u{2026}"),
            ))
            .into_any_element()
    };
    // A field that has the keyboard is edit mode: the letter keys type instead of acting on cells.
    let typing = editing::in_editor(&key, window, cx)
        || editing::in_field(&key, window, cx)
        || cells::find::typing(&key, window, cx);
    let nav = body::layout(cx, &key).map(|layout| {
        let nav = navigator::nav_entity(&key, &layout, cx);
        (layout, nav)
    });

    let root = div()
        .id(eid("nb", &key.1))
        .key_context(
            format!(
                "{} mode={}",
                keys::CONTEXT,
                if typing { "edit" } else { "command" }
            )
            .as_str(),
        )
        .size_full()
        .flex()
        .flex_col()
        .bg(theme::pane_bg())
        .track_focus(&focus)
        .child(header)
        .child(body);
    let root = actions::actions(root, &key, cx);
    let mut layers = div().size_full().relative().child(root);
    if let Some(menu) = menu::overlay(&key, cx) {
        layers = layers.child(menu);
    }
    if let Some(picker) = header::picker(&key, cx) {
        layers = layers.child(picker);
    }
    if let Some(dialog) = header::dialog(&key, window, cx) {
        layers = layers.child(dialog);
    }
    if let Some(zoom) = cells::page::zoom(&key, &metrics, window, cx) {
        layers = layers.child(zoom);
    }
    if let Some((layout, nav)) = &nav
        && let Some(popover) = navigator::overlay(&key, nav, layout, window, cx)
    {
        layers = layers.child(popover);
    }
    if let Some(zoom) = cells::zoom::overlay(window, cx) {
        layers = layers.child(zoom);
    }
    layers.into_any_element()
}

/// The list takes the keyboard: command mode.
fn focus_list(key: &Key, window: &mut Window, cx: &mut Context<AppState>) {
    if let Some(focus) = view(cx, key).focus.clone() {
        window.focus(&focus, cx);
    }
}
