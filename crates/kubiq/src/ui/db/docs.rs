//! A document tab — a centre panel for one collection of a document store (MongoDB, Cosmos DB).
//!
//! Top to bottom: the header bar (the query language, Grid or JSON, the count, the request charge,
//! the lock), the query bar (filter, projection and sort for `find`, a SQL text for a SQL store, a
//! pipeline editor for Aggregate) with Run, Stop, the timer and Explain, the parse error of an
//! input, the note of the last run or save, the documents (the sampled columns in the DB grid, or
//! one folded JSON line per document) with Load more, and the lower pane: the selected document
//! pretty-printed, the plan of Explain, or the editor of Edit and Insert.
//!
//! **Read-only.** The tab is read-only when its connection is, and when its lock is on. Then Edit,
//! Insert and Delete are hidden. The host refuses a write anyway.
//!
//! This file draws. Every gesture is a method of [`AppState`] in `app/db/docs.rs`.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, ClickEvent, Context, Div, ElementId, Entity, InteractiveElement as _,
    IntoElement, ParentElement as _, StatefulInteractiveElement as _, Styled as _, Window, div, px,
    relative,
};
use gpui_component::input::{Editor, Input, InputState};
use gpui_component::table::DataTable;
use gpui_component::{IconName, Sizable as _, Size};

use super::table::{bar, eid, muted, read_only_badge};
use crate::app::AppState;
use crate::state::db::docs::{DbDocsTab, DocMode, DocView, Editing, Lower, json_line};
use crate::state::db::{DbState, db_tab_label};
use crate::theme::{self, Family, Role};
use crate::ui::dock::TabInfo;
use crate::ui::kit::{
    Status, choice_pill, field, ghost_button_if, icon_button_if, inline_confirm, primary_button_if,
    status_line,
};
use crate::ui::viewer::note;

/// The height of the pipeline editor, at `ui_scale = 1.0`.
const PIPELINE_HEIGHT: f32 = 96.0;
/// The height of the lower pane, at `ui_scale = 1.0`.
const LOWER_HEIGHT: f32 = 240.0;
/// The height of one row of the JSON view, at `ui_scale = 1.0`.
const JSON_ROW_HEIGHT: f32 = 22.0;

/// The tab: the collection's name, a pulse while a run is in flight, the error dot after a failed
/// one, the read-only dot on a read-only tab.
pub fn tab(app: &AppState, key: &str, cx: &App) -> TabInfo {
    let Some(db) = app.db(cx) else {
        return TabInfo {
            label: db_tab_label(key).into(),
            ..TabInfo::default()
        };
    };
    let Some(tab) = db.docs_tab(key) else {
        return TabInfo {
            label: db_tab_label(key).into(),
            ..TabInfo::default()
        };
    };
    let name = db
        .connection(tab.conn)
        .map_or("connection removed", |c| c.config.name.as_str());
    let (dot_colour, dot_pulse) = if tab.is_running() {
        (Some(theme::info()), true)
    } else if tab.close_blocked() {
        (Some(theme::warning()), false)
    } else if tab.note.as_ref().is_some_and(|note| note.error) {
        (Some(theme::danger()), false)
    } else if tab.read_only(db.is_read_only(tab.conn)) {
        (Some(theme::db_read_only()), false)
    } else {
        (None, false)
    };
    TabInfo {
        label: tab.coll.collection.clone().into(),
        dot_colour,
        dot_pulse,
        tooltip: Some(
            format!(
                "{name} \u{b7} {}.{}",
                tab.coll.database, tab.coll.collection
            )
            .into(),
        ),
        ..TabInfo::default()
    }
}

/// The panel body for the document tab named by `key`.
pub fn render(
    app: &AppState,
    key: &str,
    _window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let Some(db) = app.db(cx) else {
        return note("No project", theme::text_faint());
    };
    let Some(tab) = db.docs_tab(key) else {
        return note(db_tab_label(key), theme::text_faint());
    };
    if tab.widgets.is_none() {
        return note(
            format!("Opening {}\u{2026}", tab.coll.collection),
            theme::text_faint(),
        );
    }
    let conn_ro = db.is_read_only(tab.conn);
    let can_edit = tab.can_edit(conn_ro);

    let results = match tab.view {
        DocView::Grid => grid(tab),
        DocView::Json => json_rows(tab, key, cx),
    };
    div()
        .id(ElementId::Name(format!("db-docs:{key}").into()))
        .flex()
        .flex_col()
        .size_full()
        .min_w(px(0.))
        .min_h(px(0.))
        .bg(theme::pane_bg())
        .child(header(db, tab, key, conn_ro, cx))
        .child(query_bar(tab, key, cx))
        .when(tab.mode == DocMode::Aggregate, |this| {
            this.child(pipeline(tab))
        })
        .when_some(tab.input_error.clone(), |this, error| {
            this.child(line(status_line(Status::Error, &error)))
        })
        .when_some(tab.note.as_ref(), |this, note| {
            let kind = if note.error {
                Status::Error
            } else {
                Status::Ok
            };
            this.child(line(status_line(kind, &note.text)))
        })
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h(px(0.))
                .child(div().flex_1().min_h(px(0.)).child(results))
                .when(tab.has_more, |this| this.child(more_bar(tab, key, cx))),
        )
        .child(lower(tab, key, can_edit, cx))
        .into_any_element()
}

/// A status line in a padded strip of its own.
fn line(element: AnyElement) -> Div {
    div()
        .flex_none()
        .px_2()
        .py_1()
        .border_b(px(theme::hairline()))
        .border_color(theme::border())
        .child(element)
}

/// A click handler that calls `f` on the root view with this tab's key.
fn click<F>(
    cx: &mut Context<AppState>,
    key: &str,
    f: F,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static
where
    F: Fn(&mut AppState, &str, &mut Window, &mut Context<AppState>) + 'static,
{
    let key = key.to_string();
    cx.listener(move |this, _: &ClickEvent, window, cx| f(this, &key, window, cx))
}

/// The header bar: the query language, Grid or JSON, the count, the charge, the lock.
fn header(
    db: &DbState,
    tab: &DbDocsTab,
    key: &str,
    conn_ro: bool,
    cx: &mut Context<AppState>,
) -> Div {
    let mut row = bar();
    let modes = DocMode::offered(tab.caps);
    if modes.len() > 1 {
        for mode in modes {
            row = row.child(choice_pill(
                eid(mode_id(mode), key),
                mode.label(),
                tab.mode == mode,
                click(cx, key, move |this, key, _, cx| {
                    this.db_docs_set_mode(key, mode, cx)
                }),
            ));
        }
        row = row.child(div().w(px(theme::scaled(8.0))));
    }
    for (view, label, id) in [
        (DocView::Grid, "Grid", "db-docs-grid"),
        (DocView::Json, "JSON", "db-docs-json"),
    ] {
        row = row.child(choice_pill(
            eid(id, key),
            label,
            tab.view == view,
            click(cx, key, move |this, key, _, cx| {
                this.db_docs_set_view(key, view, cx)
            }),
        ));
    }
    let shapes = tab.shapes();
    row = row
        .child(div().flex_1())
        .child(muted(tab.count_label()))
        .when(shapes > 1, |this| {
            this.child(
                div()
                    .flex_none()
                    .text_color(theme::warning())
                    .child(format!("\u{26a0} {shapes} shapes")),
            )
        })
        .when_some(tab.charge, |this, charge| {
            this.child(muted(format!("{charge:.2} RU")))
        });
    let place = db
        .connection(tab.conn)
        .map_or(String::new(), |c| c.config.name.clone());
    row = row.child(muted(format!("{place} \u{b7} {}", tab.coll.database)));
    // The lock ends the bar. Forced by the connection: a plain tag. Otherwise a toggle.
    let lock = if conn_ro {
        div()
            .id(eid("db-docs-lock", key))
            .flex_none()
            .tooltip(|window, cx| {
                gpui_component::tooltip::Tooltip::new("The connection is read-only")
                    .build(window, cx)
            })
            .child(read_only_badge("RO"))
            .into_any_element()
    } else {
        choice_pill(
            eid("db-docs-lock", key),
            "Read-only",
            tab.locked,
            click(cx, key, |this, key, _, cx| {
                this.db_docs_toggle_lock(key, cx)
            }),
        )
        .into_any_element()
    };
    row.child(lock).child(div().w(px(theme::scaled(4.0))))
}

fn mode_id(mode: DocMode) -> &'static str {
    match mode {
        DocMode::Find => "db-docs-mode-find",
        DocMode::Aggregate => "db-docs-mode-aggregate",
        DocMode::Sql => "db-docs-mode-sql",
    }
}

/// A labelled field of the query bar.
fn input_box(label: &'static str, input: &Entity<InputState>) -> Div {
    div()
        .flex()
        .flex_row()
        .flex_1()
        .min_w(px(theme::scaled(100.0)))
        .h_full()
        .items_center()
        .gap_1()
        .child(muted(label))
        .child(
            field(theme::border(), false)
                .flex_1()
                .h_full()
                .min_w(px(0.))
                .px_2()
                .child(Input::new(input).appearance(false).small()),
        )
}

/// The query bar: the inputs of the mode, then Run or Stop, the timer and Explain.
fn query_bar(tab: &DbDocsTab, key: &str, cx: &mut Context<AppState>) -> Div {
    let Some(widgets) = tab.widgets.as_ref() else {
        return bar();
    };
    let mut row = bar();
    row = match tab.mode {
        DocMode::Find => row
            .child(input_box("Filter", &widgets.filter))
            .child(input_box("Projection", &widgets.projection))
            .child(input_box("Sort", &widgets.sort)),
        DocMode::Sql => row.child(input_box("SQL", &widgets.sql)),
        DocMode::Aggregate => row.child(
            div()
                .flex_1()
                .child(muted("Pipeline, a JSON array of stages")),
        ),
    };
    let blocked = tab.input_error.is_some();
    let running = tab.is_running();
    let run = if running {
        ghost_button_if(
            eid("db-docs-stop", key),
            Some(IconName::Pause),
            "Stop",
            true,
            "",
            click(cx, key, |this, key, _, cx| this.db_docs_stop(key, cx)),
        )
        .into_any_element()
    } else {
        primary_button_if(
            eid("db-docs-run", key),
            Some(IconName::Play),
            "Run",
            !blocked,
            "Fix the query first.",
            click(cx, key, |this, key, _, cx| this.db_docs_run(key, cx)),
        )
        .into_any_element()
    };
    let timer = match (running, tab.started) {
        (true, Some(at)) => Some(crate::state::db::sql::format_elapsed(
            at.elapsed().as_millis() as u64,
        )),
        _ if tab.shown.is_some() => Some(crate::state::db::sql::format_elapsed(tab.elapsed_ms)),
        _ => None,
    };
    row = row
        .child(run)
        .when_some(timer, |this, timer| this.child(muted(timer)))
        .child(icon_button_if(
            eid("db-docs-refresh", key),
            IconName::RotateCw,
            "Sample the columns again and run the query",
            !running,
            click(cx, key, |this, key, _, cx| this.db_docs_refresh(key, cx)),
        ));
    if tab.caps.explain {
        row = row.child(ghost_button_if(
            eid("db-docs-explain", key),
            None,
            "Explain",
            !blocked && tab.explain_request.is_none(),
            "Fix the query first.",
            click(cx, key, |this, key, _, cx| this.db_docs_explain(key, cx)),
        ));
    }
    row.child(div().w(px(theme::scaled(4.0))))
}

/// The pipeline editor of Aggregate.
fn pipeline(tab: &DbDocsTab) -> Div {
    let Some(widgets) = tab.widgets.as_ref() else {
        return div();
    };
    div()
        .flex_none()
        .h(px(theme::scaled(PIPELINE_HEIGHT)))
        .border_b(px(theme::hairline()))
        .border_color(theme::border())
        .child(
            Editor::new(&widgets.pipeline)
                .h(relative(1.))
                .p_0()
                .border_0()
                .font_family(theme::MONO_FONT)
                .text_size(theme::font(Family::Content, Role::Dense)),
        )
}

/// The documents as the grid draws them: one column per sampled field.
fn grid(tab: &DbDocsTab) -> AnyElement {
    let Some(grid) = tab.grid.as_ref() else {
        return div().into_any_element();
    };
    if tab.docs.is_empty() && tab.is_running() {
        return crate::ui::kit::loading("db-docs-loading", Some("Loading documents\u{2026}"))
            .into_any_element();
    }
    div()
        .size_full()
        .child(
            DataTable::new(grid)
                .with_size(Size::XSmall)
                .stripe(true)
                .bordered(false),
        )
        .into_any_element()
}

/// The documents as folded JSON, one line each.
fn json_rows(tab: &DbDocsTab, key: &str, cx: &mut Context<AppState>) -> AnyElement {
    if tab.docs.is_empty() {
        return note(
            match tab.is_running() {
                true => "Loading documents\u{2026}",
                false => "No documents",
            },
            theme::text_faint(),
        );
    }
    let rows: Vec<AnyElement> = tab
        .docs
        .iter()
        .enumerate()
        .map(|(ix, doc)| {
            let selected = tab.selected == Some(ix);
            let tab_key = key.to_string();
            div()
                .id(("db-docs-json-row", ix))
                .flex()
                .items_center()
                .h(px(theme::scaled(JSON_ROW_HEIGHT)))
                .px_2()
                .cursor_pointer()
                .border_b(px(theme::hairline()))
                .border_color(theme::border())
                .when(selected, |this| this.bg(theme::accent_soft()))
                .hover(|this| this.bg(theme::hover()))
                .font_family(theme::MONO_FONT)
                .text_size(theme::font(Family::Content, Role::Dense))
                .text_color(theme::text())
                .child(
                    div()
                        .min_w(px(0.))
                        .overflow_hidden()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .child(json_line(doc)),
                )
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.db_docs_select(&tab_key, Some(ix), cx)
                }))
                .into_any_element()
        })
        .collect();
    crate::ui::kit::scroll_area(
        div()
            .id(ElementId::Name(format!("db-docs-json:{key}").into()))
            .size_full()
            .overflow_y_scroll()
            .children(rows),
    )
    .into_any_element()
}

/// Load more, under the documents.
fn more_bar(tab: &DbDocsTab, key: &str, cx: &mut Context<AppState>) -> Div {
    bar().child(ghost_button_if(
        eid("db-docs-more", key),
        Some(IconName::ChevronDown),
        "Load more",
        !tab.is_running(),
        "A page is loading.",
        click(cx, key, |this, key, _, cx| this.db_docs_more(key, cx)),
    ))
}

/// The lower pane: its bar (what it shows and the edit verbs), then the editor.
fn lower(tab: &DbDocsTab, key: &str, can_edit: bool, cx: &mut Context<AppState>) -> Div {
    let Some(widgets) = tab.widgets.as_ref() else {
        return div();
    };
    let busy = tab.apply_request.is_some();
    let title = match (&tab.editing, &tab.lower) {
        (Some(Editing::Insert), _) => "New document".to_string(),
        (Some(Editing::Replace(_)), _) => "Editing document".to_string(),
        (None, Lower::Explain(_)) => "Plan".to_string(),
        (None, Lower::Document) => {
            match tab.selected_doc().and_then(crate::state::db::docs::doc_id) {
                Some(id) => format!("Document {}", cell_id(id)),
                None => "Document".to_string(),
            }
        }
    };
    let mut row = bar().child(muted(title)).child(div().flex_1());
    match (&tab.editing, &tab.lower) {
        (Some(_), _) => {
            row = row
                .child(ghost_button_if(
                    eid("db-docs-cancel", key),
                    None,
                    "Cancel",
                    !busy,
                    "Saving.",
                    click(cx, key, |this, key, _, cx| {
                        this.db_docs_cancel_edit(key, cx)
                    }),
                ))
                .child(primary_button_if(
                    eid("db-docs-save", key),
                    None,
                    "Save",
                    !busy,
                    "Saving.",
                    click(cx, key, |this, key, _, cx| this.db_docs_save(key, cx)),
                ));
        }
        (None, Lower::Explain(_)) => {
            row = row.child(ghost_button_if(
                eid("db-docs-back", key),
                None,
                "Show document",
                true,
                "",
                click(cx, key, |this, key, _, cx| {
                    this.db_docs_show_document(key, cx)
                }),
            ));
        }
        (None, Lower::Document) if can_edit => {
            let selected = tab.selected.is_some();
            row = row
                .child(ghost_button_if(
                    eid("db-docs-insert", key),
                    Some(IconName::Plus),
                    "Insert",
                    !busy,
                    "Saving.",
                    click(cx, key, |this, key, window, cx| {
                        this.db_docs_insert(key, window, cx)
                    }),
                ))
                .child(ghost_button_if(
                    eid("db-docs-edit", key),
                    None,
                    "Edit",
                    selected && !busy,
                    "Select a document first.",
                    click(cx, key, |this, key, window, cx| {
                        this.db_docs_edit(key, window, cx)
                    }),
                ))
                .child(ghost_button_if(
                    eid("db-docs-delete", key),
                    Some(IconName::Delete),
                    "Delete",
                    selected && !busy && !tab.confirm_delete,
                    "Select a document first.",
                    click(cx, key, |this, key, _, cx| this.db_docs_ask_delete(key, cx)),
                ));
        }
        (None, Lower::Document) => {}
    }
    let row = row.child(div().w(px(theme::scaled(4.0))));
    let confirm = tab.confirm_delete.then(|| {
        line(inline_confirm(
            "db-docs-confirm",
            "Delete this document?",
            "Delete",
            "Keep",
            true,
            click(cx, key, |this, key, _, cx| this.db_docs_delete(key, cx)),
            click(cx, key, |this, key, _, cx| this.db_docs_keep(key, cx)),
        ))
    });
    let empty = tab.editing.is_none() && tab.lower == Lower::Document && tab.selected.is_none();
    div()
        .flex()
        .flex_col()
        .flex_none()
        .h(px(theme::scaled(LOWER_HEIGHT)))
        .border_t(px(theme::hairline()))
        .border_color(theme::border())
        .child(row)
        .children(confirm)
        .child(
            div()
                .flex_1()
                .min_h(px(0.))
                .when(empty, |this| {
                    this.child(note(
                        "Select a document to see it here.",
                        theme::text_faint(),
                    ))
                })
                .when(!empty, |this| {
                    this.child(
                        Editor::new(&widgets.editor)
                            .h(relative(1.))
                            .p_0()
                            .border_0()
                            .font_family(theme::MONO_FONT)
                            .text_size(theme::font(Family::Content, Role::Dense)),
                    )
                }),
        )
}

/// A document id, short, for the lower pane's title: the inner value of a wrapper.
fn cell_id(id: &kubiq_proto::db::Doc) -> String {
    let text = match crate::state::db::docs::cell(&serde_json::json!({ "id": id }), "id") {
        kubiq_proto::db::Value::Text(text) => text,
        other => other.to_string(),
    };
    match text.char_indices().nth(24) {
        Some((at, _)) => format!("{}\u{2026}", &text[..at]),
        None => text,
    }
}
