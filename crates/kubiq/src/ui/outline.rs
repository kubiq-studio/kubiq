//! The outline panel: the definitions in the buffer on screen, and a click that goes to one.
//!
//! **It is answered entirely from the open buffer.** No host message, no index, no project. A file
//! dragged in from outside every project gets its outline the same as one the tree opened, because
//! the only input is text plus an extension. That is the whole point of keeping it here rather than
//! asking the coordinator for it.
//!
//! The extraction itself — grammars, queries, nesting — is `kubiq-code`. This file draws the list.

use gpui::{
    AnyElement, Context, Focusable, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px, uniform_list,
};
use gpui_component::input::Input;

use kubiq_code::{enclosing_index, extension, grammar, tree_rows};

use crate::app::AppState;
use crate::state::MenuId;
use crate::state::editor::{Subject, tab_key};
use crate::state::nav::{Destination, Locus, View, range_for};
use crate::theme;
use crate::ui::empty::empty_panel;
use crate::ui::kit::{
    ContextItem, context_menu, filter_bar, mono, panel, row_height, row_indent, twisty,
};

/// The panel: a filter bar over the nested tree. The list is `AppState`'s, refreshed on a debounce
/// after the last edit — see `AppState::schedule_outline`.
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
    let indent = row_indent(font);
    let filter = app.outline_filter.read(cx).value().to_string();
    let rows = tree_rows(&app.outline, &filter, app.outline_by_name, |def| {
        app.outline_folded.contains(&(def.name.clone(), def.line))
    });
    // The definition the caret is in, so the row the user is standing in is lit. A row is keyed by
    // its index, because two definitions can share a line. When a fold hides that row, its nearest
    // ancestor on screen is lit instead.
    let here = app
        .outline_follow
        .then(|| app.cursor_line_column(cx))
        .flatten()
        .and_then(|(line, _)| enclosing_index(&app.outline, line))
        .and_then(|mut index| {
            loop {
                if let Some(at) = rows.iter().position(|r| r.index == index) {
                    return Some((index, at));
                }
                index = app.outline.get(index)?.parent?;
            }
        });
    // Scroll only when the caret moves to another definition, so a wheel scroll is not undone.
    if let Some((index, at)) = here {
        if app.outline_scrolled.get() != Some(index) {
            app.outline_scroll
                .scroll_to_item(at, gpui::ScrollStrategy::Center);
            app.outline_scrolled.set(Some(index));
        }
    } else {
        app.outline_scrolled.set(None);
    }
    let here = here.map(|(index, _)| index);

    let focused = app
        .outline_filter
        .read(cx)
        .focus_handle(cx)
        .is_focused(_window);
    let options = div()
        .flex()
        .flex_none()
        .items_center()
        .gap_0p5()
        .child(glyph_toggle(
            "outline-follow",
            "F",
            "Follow cursor",
            app.outline_follow,
            cx.listener(|this, _, _, cx| {
                this.outline_follow = !this.outline_follow;
                this.outline_scrolled.set(None);
                cx.notify();
            }),
        ))
        .child(glyph_toggle(
            "outline-sort",
            "Az",
            "Sort by name",
            app.outline_by_name,
            cx.listener(|this, _, _, cx| {
                this.outline_by_name = !this.outline_by_name;
                cx.notify();
            }),
        ));
    let bar = filter_bar(
        Input::new(&app.outline_filter).appearance(false),
        options,
        focused,
    );

    // The definitions themselves stay where they are: the list reads them back out of the window
    // when it builds the rows on screen, so a two-thousand-definition file costs a viewport.
    let count = rows.len();
    let view = cx.entity();
    // "Find occurrences" is for code only. A Markdown heading is not a name a reference points at.
    let occurrences = crate::ui::code_nav::navigable(&extension(&file.path));
    let body = if rows.is_empty() {
        empty_panel("No matching definitions.").into_any_element()
    } else {
        crate::ui::kit::scroll_area_with(
            &app.outline_scroll,
            uniform_list("outline-list", count, move |range, window, cx| {
                let state = view.read(cx);
                let defs = &state.outline;
                range
                    .filter_map(|at| {
                        let tree = rows.get(at)?;
                        let index = tree.index;
                        let def = defs.get(index)?;
                        let line = def.line;
                        let folded = state.outline_folded.contains(&(def.name.clone(), line));
                        let toggle = (def.name.clone(), line);
                        let name = def.name.clone();
                        let key = key.clone();
                        Some(
                            div()
                                .id(gpui::ElementId::Name(format!("outline-{index}").into()))
                                .cursor_pointer()
                                .when(here == Some(index), |this| this.bg(theme::selected()))
                                .hover(|this| this.bg(theme::hover()))
                                .on_click(window.listener_for(&view, move |this, _, _, cx| {
                                    this.goto_outline(project, &key, line, cx)
                                }))
                                .when(occurrences, |this| {
                                    this.on_mouse_down(
                                        gpui::MouseButton::Right,
                                        window.listener_for(
                                            &view,
                                            move |this, event: &gpui::MouseDownEvent, _, cx| {
                                                cx.stop_propagation();
                                                let at = event.position;
                                                this.open_outline_menu(
                                                    name.clone(),
                                                    (f32::from(at.x), f32::from(at.y)),
                                                    cx,
                                                );
                                            },
                                        ),
                                    )
                                })
                                .h(px(row))
                                .w_full()
                                .pl_3()
                                .pr_3()
                                .flex()
                                .flex_none()
                                .items_center()
                                .gap_1()
                                .child(div().w(px(def.depth as f32 * indent)).flex_none())
                                .child(if tree.has_children {
                                    twisty(
                                        gpui::ElementId::Name(
                                            format!("outline-fold-{index}").into(),
                                        ),
                                        !folded,
                                        window.listener_for(&view, move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            let key = toggle.clone();
                                            if !this.outline_folded.remove(&key) {
                                                this.outline_folded.insert(key);
                                            }
                                            cx.notify();
                                        }),
                                    )
                                    .into_any_element()
                                } else {
                                    div().size(px(16.)).flex_none().into_any_element()
                                })
                                .child(
                                    mono(def.kind.sigil(), theme::text_muted())
                                        .text_size(theme::font(
                                            theme::Family::Content,
                                            theme::Role::Dense,
                                        ))
                                        .flex_none()
                                        .w(px(font * 2.4)),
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
                                    mono(format!("{line}"), theme::text_muted())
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
    };

    let mut panel = panel().child(bar).child(body);
    // The right-click menu of a row: "Find occurrences" opens the References panel for it.
    if app.workbench.open_menu == Some(MenuId::OutlineRow)
        && let Some(menu) = &app.outline_menu
    {
        let mut item = ContextItem::new("Find occurrences");
        // Occurrences are a project's: a file from outside every project has none to list.
        item.enabled = project.is_some();
        panel = panel.child(context_menu(
            "outline-menu",
            gpui::point(px(menu.x), px(menu.y)),
            vec![item],
            crate::ui::indexed(&cx.entity(), |this, _, window, cx| {
                this.pick_outline_menu(window, cx)
            }),
            crate::ui::handler(&cx.entity(), |this, _, cx| this.dismiss_outline_menu(cx)),
        ));
    }
    panel.into_any_element()
}

/// A bare-glyph switch for the filter bar, lit when on. The same shape as the search panel's.
fn glyph_toggle(
    id: &'static str,
    label: &'static str,
    tip: &'static str,
    active: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    let colour = if active {
        theme::accent()
    } else {
        theme::text_faint()
    };
    div()
        .id(id)
        .size(px(18.))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(|this| this.bg(theme::hover()))
        .child(
            mono(label, colour).text_size(theme::font(theme::Family::Content, theme::Role::Meta)),
        )
        .tooltip(move |window, cx| gpui_component::tooltip::Tooltip::new(tip).build(window, cx))
        .on_click(on_click)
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
        self.cancel_nav_pending();
        if let Some(project) = project {
            self.navigate(
                Destination {
                    project,
                    view: View::Ide {
                        key: key.to_string(),
                    },
                    lens: None,
                    workspace: None,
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
