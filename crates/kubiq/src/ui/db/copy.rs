//! The Import / Export dialog of an advanced PostgreSQL connection: a file into a table, or a
//! table into a file, over `COPY`.
//!
//! The body holds the options the server version and the format take, and no other. The file is
//! a path on the host's machine, typed as text. The footer shows the exact statement, or why it
//! cannot run. Run starts a job in the Jobs panel. State is `state/db/copy.rs`, gestures
//! `app/db/copy.rs`.

use gpui::{
    AnyElement, Context, Focusable as _, IntoElement, ParentElement as _, Styled as _, Window, div,
    px,
};
use gpui_component::input::{Input, InputState};

use kubiq_db::pg::copy::{CopyFormat, CopyLogVerbosity, ForceColumns};
use kubiq_db::pg::version::{
    COPY_DEFAULT, COPY_LOG_SILENT, COPY_LOG_VERBOSITY, COPY_ON_ERROR, COPY_REJECT_LIMIT,
    COPY_TEXT_HEADER,
};

use crate::app::AppState;
use crate::state::db::copy::{CopyDialog, CopyField, DELIMITERS};
use crate::state::overlay::Layer;
use crate::theme;
use crate::ui::kit::{
    check_label, choice_group, field, ghost_button, modal_note, modal_sized, mono,
    primary_button_if, setting_row,
};

/// The dialog's width at `ui_scale = 1.0`.
const WIDTH: f32 = 600.0;

fn check(
    view: &gpui::Entity<AppState>,
    id: &'static str,
    label: &'static str,
    on: bool,
    flip: fn(&mut CopyDialog),
) -> AnyElement {
    let view = view.clone();
    check_label(id, label, on, true, move |_, _, cx| {
        view.update(cx, |this, cx| this.edit_db_copy(cx, flip))
    })
    .into_any_element()
}

/// A one-line text field.
fn text_field(
    input: &gpui::Entity<InputState>,
    width: f32,
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let focused = input.read(cx).focus_handle(cx).is_focused(window);
    field(theme::border(), focused)
        .h(px(30.))
        .w(px(width))
        .px_2()
        .child(Input::new(input).appearance(false))
        .into_any_element()
}

pub fn render(app: &AppState, window: &mut Window, cx: &mut Context<AppState>) -> AnyElement {
    let Some(dialog) = app.db(cx).and_then(|db| db.copy.as_ref()) else {
        return div().into_any_element();
    };
    let view = cx.entity();
    let input = |f: CopyField| {
        dialog
            .fields
            .iter()
            .find(|(field, _)| *field == f)
            .map(|(_, input)| input.clone())
    };
    let text = |f: CopyField| {
        input(f)
            .map(|i| i.read(cx).value().to_string())
            .unwrap_or_default()
    };
    let statement = dialog.statement(text);
    let import = dialog.import();
    let o = &dialog.options;
    let binary = o.format == CopyFormat::Binary;
    let target = format!("{}.{}", dialog.schema, dialog.table);

    let mut rows: Vec<AnyElement> =
        vec![modal_note(&if import {
        format!(
            "Read a file on the host into {target}, PostgreSQL {}. It is one statement: {}. \
             The job shows in the Jobs panel.",
            dialog.version.label(),
            if o.on_error_ignore {
                "a row that does not convert is skipped, and the others go in"
            } else {
                "every row goes in, or none"
            }
        )
    } else {
        format!(
            "Write {target} to a file on the host, PostgreSQL {}. A file that is there is \
             replaced only when the export succeeds. The job shows in the Jobs panel.",
            dialog.version.label()
        )
    })
    .into_any_element()];

    let field_row = |rows: &mut Vec<AnyElement>,
                     f: CopyField,
                     label: &str,
                     note: &str,
                     width: f32,
                     window: &mut Window,
                     cx: &mut Context<AppState>| {
        if let Some(i) = input(f) {
            rows.push(setting_row(label, note, text_field(&i, width, window, cx)));
        }
    };
    field_row(
        &mut rows,
        CopyField::Path,
        "File",
        "A path on the host. A relative path is in the project's folder.",
        360.0,
        window,
        cx,
    );

    let labels: Vec<(&str, Option<&str>)> =
        CopyFormat::ALL.iter().map(|f| (f.sql(), None)).collect();
    let at = CopyFormat::ALL
        .iter()
        .position(|f| *f == o.format)
        .unwrap_or(0);
    let pick = {
        let view = view.clone();
        move |ix: usize, window: &mut Window, cx: &mut gpui::App| {
            let Some(format) = CopyFormat::ALL.get(ix).copied() else {
                return;
            };
            view.update(cx, |this, cx| this.set_db_copy_format(format, window, cx));
        }
    };
    rows.push(setting_row(
        "Format",
        "",
        choice_group("db-copy-format", &labels, at, true, pick).into_any_element(),
    ));

    let mut boxes = Vec::new();
    if !binary && (o.format == CopyFormat::Csv || dialog.has(COPY_TEXT_HEADER)) {
        boxes.push(check(
            &view,
            "db-copy-header",
            "Header line",
            o.header,
            |d| d.options.header ^= true,
        ));
    }
    if !import && o.format == CopyFormat::Csv {
        let all = o.force_quote == ForceColumns::All;
        boxes.push(check(
            &view,
            "db-copy-quote-all",
            "Quote every value",
            all,
            |d| {
                d.options.force_quote = if d.options.force_quote == ForceColumns::All {
                    ForceColumns::None
                } else {
                    ForceColumns::All
                }
            },
        ));
    }
    if import && !binary && dialog.has(COPY_ON_ERROR) {
        boxes.push(check(
            &view,
            "db-copy-ignore",
            "Skip rows that do not convert",
            o.on_error_ignore,
            |d| d.options.on_error_ignore ^= true,
        ));
    }
    if !boxes.is_empty() {
        rows.push(setting_row(
            "Options",
            "",
            div()
                .flex()
                .flex_wrap()
                .gap_3()
                .children(boxes)
                .into_any_element(),
        ));
    }

    if !binary {
        let labels: Vec<(&str, Option<&str>)> =
            DELIMITERS.iter().map(|(l, _)| (*l, None)).collect();
        let at = DELIMITERS
            .iter()
            .position(|(_, d)| d.map(str::to_string) == o.delimiter)
            .unwrap_or(0);
        let view = view.clone();
        rows.push(setting_row(
            "Delimiter",
            "",
            choice_group("db-copy-delimiter", &labels, at, true, move |ix, _, cx| {
                let value = DELIMITERS.get(ix).and_then(|(_, d)| *d).map(str::to_string);
                view.update(cx, |this, cx| {
                    this.edit_db_copy(cx, |d| d.options.delimiter = value)
                });
            })
            .into_any_element(),
        ));
    }
    if o.format == CopyFormat::Csv {
        field_row(
            &mut rows,
            CopyField::Quote,
            "Quote",
            "One character.",
            60.0,
            window,
            cx,
        );
        field_row(
            &mut rows,
            CopyField::Escape,
            "Escape",
            "One character.",
            60.0,
            window,
            cx,
        );
    }
    field_row(
        &mut rows,
        CopyField::Columns,
        "Columns",
        "Names separated by commas, in the file's order.",
        360.0,
        window,
        cx,
    );
    if !binary {
        field_row(
            &mut rows,
            CopyField::Null,
            "NULL text",
            "",
            220.0,
            window,
            cx,
        );
    }
    field_row(
        &mut rows,
        CopyField::Encoding,
        "Encoding",
        "",
        220.0,
        window,
        cx,
    );
    if import && !binary && dialog.has(COPY_DEFAULT) {
        field_row(
            &mut rows,
            CopyField::Default,
            "DEFAULT text",
            "The text that takes the column's default value.",
            220.0,
            window,
            cx,
        );
    }
    if import && o.format == CopyFormat::Csv {
        field_row(
            &mut rows,
            CopyField::ForceNotNull,
            "Force not null",
            "Columns whose empty value is an empty string, not NULL. * is every column.",
            360.0,
            window,
            cx,
        );
        field_row(
            &mut rows,
            CopyField::ForceNull,
            "Force null",
            "Columns whose quoted NULL text is NULL too. * is every column.",
            360.0,
            window,
            cx,
        );
    }
    if import && o.on_error_ignore && dialog.has(COPY_LOG_VERBOSITY) {
        let levels: Vec<CopyLogVerbosity> = CopyLogVerbosity::ALL
            .into_iter()
            .filter(|l| *l != CopyLogVerbosity::Silent || dialog.has(COPY_LOG_SILENT))
            .collect();
        let labels: Vec<(&str, Option<&str>)> = levels.iter().map(|l| (l.sql(), None)).collect();
        let at = levels
            .iter()
            .position(|l| Some(*l) == o.log_verbosity)
            .unwrap_or(0);
        let view = view.clone();
        rows.push(setting_row(
            "Log verbosity",
            "What the server says about the skipped rows. The job keeps its notices.",
            choice_group("db-copy-verbosity", &labels, at, true, move |ix, _, cx| {
                let level = levels.get(ix).copied();
                view.update(cx, |this, cx| {
                    this.edit_db_copy(cx, |d| {
                        d.options.log_verbosity = level.filter(|l| *l != CopyLogVerbosity::Default)
                    })
                });
            })
            .into_any_element(),
        ));
    }
    if import && o.on_error_ignore && dialog.has(COPY_REJECT_LIMIT) {
        field_row(
            &mut rows,
            CopyField::RejectLimit,
            "Reject limit",
            "Fail when more rows than this are skipped.",
            120.0,
            window,
            cx,
        );
    }

    let body = div()
        .flex()
        .flex_col()
        .gap_3()
        .pt_3()
        .children(rows)
        .into_any_element();

    let (line, colour) = match &statement {
        Ok(sql) => (sql.clone(), theme::text()),
        Err(cause) => (cause.clone(), theme::danger()),
    };
    let reason = statement.as_ref().err().cloned().unwrap_or_default();
    let footer = div()
        .flex()
        .flex_1()
        .min_w(px(0.))
        .items_center()
        .gap_2()
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .overflow_hidden()
                .child(mono(line, colour)),
        )
        .child(ghost_button(
            "db-copy-cancel",
            None,
            "Cancel",
            cx.listener(|this, _, _, cx| this.close_db_copy(cx)),
        ))
        .child(primary_button_if(
            "db-copy-run",
            None,
            dialog.direction.verb(),
            statement.is_ok(),
            reason,
            cx.listener(|this, _, _, cx| this.run_db_copy(cx)),
        ))
        .into_any_element();

    let title = format!("{}: {target}", dialog.direction.verb());
    modal_sized(
        "db-copy",
        theme::accent(),
        WIDTH,
        None,
        &title,
        None,
        body,
        footer,
        crate::ui::dismiss(&view, Layer::DbCopy, |this, _, cx| this.close_db_copy(cx)),
        window,
    )
}
