//! The outline panel: the definitions in the buffer on screen, and a click that goes to one.
//!
//! **It is answered entirely from the open buffer.** No host message, no index, no project. A file
//! dragged in from outside every project gets its outline the same as one the tree opened, because
//! the only input is text plus an extension. That is the whole point of keeping it here rather than
//! asking the coordinator for it.
//!
//! The extraction itself — grammars, queries, nesting — is `kubiq-code`. This file draws the list.

use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px, uniform_list,
};

use kubiq_code::{enclosing, extension, grammar};

use crate::app::AppState;
use crate::state::editor::{Subject, tab_key};
use crate::state::nav::{Destination, Locus, View, range_for};
use crate::theme;
use crate::ui::empty::empty_panel;
use crate::ui::kit::{mono, panel, row_height};

/// The panel. Read-only: the list is `AppState`'s, refreshed on a debounce after the last edit —
/// see `AppState::schedule_outline`.
pub fn render(app: &AppState, _window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    let Some(file) = app.editor(cx).and_then(|editor| editor.active_file()) else {
        return panel()
            .child(empty_panel("No file open."))
            .into_any_element();
    };
    if app.outline.is_empty() {
        let note = if grammar(&extension(&file.path)).is_some() {
            "No definitions in this file."
        } else {
            "No outline for this file type."
        };
        return panel().child(empty_panel(note)).into_any_element();
    }

    let project = app.project(cx);
    let key = tab_key(&file.path, Subject::File);
    // The list follows the content family's dense size, the way the search results and the tree do.
    let font = f32::from(theme::font(theme::Family::Content, theme::Role::Dense));
    let row = row_height(font);
    // The definition the caret is in, so the row the user is standing in is lit.
    let here = app
        .cursor_line_column(cx)
        .and_then(|(line, _)| enclosing(&app.outline, line))
        .map(|def| def.line);

    // The definitions themselves stay where they are: the list reads them back out of the window
    // when it builds the rows on screen, so a two-thousand-definition file costs a viewport.
    let count = app.outline.len();
    let view = cx.entity();

    panel()
        .child(
            uniform_list("outline-list", count, move |range, window, cx| {
                let defs = &view.read(cx).outline;
                range
                    .filter_map(|index| {
                        let def = defs.get(index)?;
                        let line = def.line;
                        let key = key.clone();
                        Some(
                            div()
                                .id(gpui::ElementId::Name(format!("outline-{line}").into()))
                                .cursor_pointer()
                                .when(here == Some(line), |this| this.bg(theme::selected()))
                                .hover(|this| this.bg(theme::hover()))
                                .on_click(window.listener_for(&view, move |this, _, _, cx| {
                                    this.goto_outline(project, &key, line, cx)
                                }))
                                .h(px(row))
                                .px_3()
                                .flex()
                                .flex_none()
                                .items_center()
                                .gap_2()
                                .child(
                                    mono(def.kind.sigil(), theme::text_faint())
                                        .text_size(theme::font(
                                            theme::Family::Content,
                                            theme::Role::Dense,
                                        ))
                                        .flex_none()
                                        .w(px(font * 2.2)),
                                )
                                .child(
                                    mono(def.name.clone(), theme::text())
                                        .text_size(theme::font(
                                            theme::Family::Content,
                                            theme::Role::Body,
                                        ))
                                        .flex_1()
                                        .min_w(px(0.))
                                        .truncate(),
                                )
                                .child(
                                    mono(format!("{line}"), theme::text_faint())
                                        .text_size(theme::font(
                                            theme::Family::Content,
                                            theme::Role::Dense,
                                        ))
                                        .flex_none(),
                                )
                                .into_any_element(),
                        )
                    })
                    .collect::<Vec<AnyElement>>()
            })
            .flex_1()
            .min_h(px(0.)),
        )
        .into_any_element()
}

impl AppState {
    /// Follow an outline row.
    ///
    /// With a project on screen this is exactly the search panel's jump — one `Destination` through
    /// [`AppState::navigate`], so the row is written into the history like every other arrival.
    /// Without one there is no `ProjectId` to build a destination from, and none is needed: the row
    /// names a spot in the buffer already on screen, so moving the caret *is* the jump.
    fn goto_outline(
        &mut self,
        project: Option<kubiq_proto::ids::ProjectId>,
        key: &str,
        line: u32,
        cx: &mut Context<Self>,
    ) {
        if let Some(project) = project {
            self.navigate(
                Destination {
                    project,
                    view: View::Ide {
                        key: key.to_string(),
                    },
                    locus: Some(Locus::Line { line }),
                },
                cx,
            );
            return;
        }
        let Some(buffer) = self
            .editor(cx)
            .and_then(|editor| editor.active_file())
            .and_then(|file| file.buffer())
            .cloned()
        else {
            return;
        };
        let text = buffer.read(cx).value().to_string();
        if let Some(range) = range_for(&text, &Locus::Line { line }) {
            buffer.update(cx, |state, cx| state.set_selected_range(range, cx));
        }
    }
}
