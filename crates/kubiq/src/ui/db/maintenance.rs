//! The Maintenance dialog of an advanced PostgreSQL connection: `VACUUM`, `ANALYZE`, `REINDEX` or
//! `CLUSTER` on the row the explorer's menu was opened on.
//!
//! The body holds the options the server version has, and no other. The footer shows the exact
//! statement, or why it cannot run. A statement that locks the table asks with the danger confirm
//! before Run starts the job. State is `state/db/maintenance.rs`, gestures `app/db/maintenance.rs`.

use gpui::{
    AnyElement, Context, Focusable as _, IntoElement, ParentElement as _, Styled as _, Window, div,
    px,
};
use gpui_component::input::{Input, InputState};

use kubiq_db::pg::maintenance::IndexCleanup;
use kubiq_db::pg::version::{
    ANALYZE_OPTIONS, BUFFER_USAGE_LIMIT, DISABLE_PAGE_SKIPPING, INDEX_CLEANUP, INDEX_CLEANUP_AUTO,
    PARALLEL, PROCESS_TOAST, REINDEX_CONCURRENTLY, REINDEX_TABLESPACE, REINDEX_VERBOSE,
    SKIP_LOCKED, TRUNCATE,
};

use crate::app::AppState;
use crate::state::db::maintenance::{BUFFER_LIMITS, MaintKind, MaintenanceDialog};
use crate::state::overlay::Layer;
use crate::theme;
use crate::ui::kit::{
    check_label, choice_group, confirm_modal, field, ghost_button, modal_note, modal_sized, mono,
    primary_button_if, setting_row, stepper,
};

/// The dialog's width at `ui_scale = 1.0`.
const WIDTH: f32 = 560.0;

/// One option check box. `on` reads the option, `flip` changes it.
fn check(
    view: &gpui::Entity<AppState>,
    id: &'static str,
    label: &'static str,
    on: bool,
    flip: fn(&mut MaintenanceDialog),
) -> AnyElement {
    let view = view.clone();
    check_label(id, label, on, true, move |_, _, cx| {
        view.update(cx, |this, cx| this.edit_db_maintenance(cx, flip))
    })
    .into_any_element()
}

/// The dialog and, while it asks, the confirm over it.
pub fn render(app: &AppState, window: &mut Window, cx: &mut Context<AppState>) -> AnyElement {
    let Some(dialog) = app.db(cx).and_then(|db| db.maintenance.as_ref()) else {
        return div().into_any_element();
    };
    let view = cx.entity();
    let text = |f: &Option<gpui::Entity<InputState>>| {
        f.as_ref()
            .map(|f| f.read(cx).value().to_string())
            .unwrap_or_default()
    };
    let (tablespace, index) = (text(&dialog.tablespace), text(&dialog.index));
    let statement = dialog.statement(&tablespace, &index);

    // The statement choice.
    let kinds = MaintKind::for_target(&dialog.target);
    let labels: Vec<(&str, Option<&str>)> = kinds.iter().map(|k| (k.label(), None)).collect();
    let selected = kinds.iter().position(|k| *k == dialog.kind).unwrap_or(0);
    let pick = {
        let view = view.clone();
        move |ix: usize, _: &mut Window, cx: &mut gpui::App| {
            let Some(kind) = kinds.get(ix).copied() else {
                return;
            };
            view.update(cx, |this, cx| {
                this.edit_db_maintenance(cx, |d| d.kind = kind)
            });
        }
    };

    let mut rows: Vec<AnyElement> = vec![
        modal_note(&format!(
            "{} on {}, PostgreSQL {}. The job runs on its own session and shows in the Jobs panel.",
            dialog.kind.label(),
            dialog.target.label(),
            dialog.version.label(),
        ))
        .into_any_element(),
        setting_row(
            "Statement",
            "",
            choice_group("db-maint-kind", &labels, selected, true, pick).into_any_element(),
        ),
    ];

    match dialog.kind {
        MaintKind::Vacuum => {
            let o = &dialog.vacuum;
            let mut boxes = vec![
                check(&view, "db-maint-full", "FULL", o.full, |d| {
                    d.vacuum.full ^= true
                }),
                check(&view, "db-maint-freeze", "FREEZE", o.freeze, |d| {
                    d.vacuum.freeze ^= true
                }),
                check(&view, "db-maint-verbose", "VERBOSE", o.verbose, |d| {
                    d.vacuum.verbose ^= true
                }),
                check(&view, "db-maint-analyze", "ANALYZE", o.analyze, |d| {
                    d.vacuum.analyze ^= true
                }),
            ];
            if dialog.has(DISABLE_PAGE_SKIPPING) {
                boxes.push(check(
                    &view,
                    "db-maint-dps",
                    "DISABLE_PAGE_SKIPPING",
                    o.disable_page_skipping,
                    |d| d.vacuum.disable_page_skipping ^= true,
                ));
            }
            if dialog.has(SKIP_LOCKED) {
                boxes.push(check(
                    &view,
                    "db-maint-skip",
                    "SKIP_LOCKED",
                    o.skip_locked,
                    |d| d.vacuum.skip_locked ^= true,
                ));
            }
            if dialog.has(PROCESS_TOAST) {
                boxes.push(check(
                    &view,
                    "db-maint-toast",
                    "PROCESS_TOAST",
                    o.process_toast != Some(false),
                    |d| {
                        d.vacuum.process_toast =
                            (d.vacuum.process_toast != Some(false)).then_some(false)
                    },
                ));
            }
            if dialog.has(TRUNCATE) {
                boxes.push(check(
                    &view,
                    "db-maint-truncate",
                    "TRUNCATE",
                    o.truncate != Some(false),
                    |d| d.vacuum.truncate = (d.vacuum.truncate != Some(false)).then_some(false),
                ));
            }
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
            if dialog.has(INDEX_CLEANUP) {
                let mut choices: Vec<(&str, Option<IndexCleanup>)> = vec![("Default", None)];
                if dialog.has(INDEX_CLEANUP_AUTO) {
                    choices.push(("Auto", Some(IndexCleanup::Auto)));
                }
                choices.push(("On", Some(IndexCleanup::On)));
                choices.push(("Off", Some(IndexCleanup::Off)));
                let labels: Vec<(&str, Option<&str>)> =
                    choices.iter().map(|(l, _)| (*l, None)).collect();
                let at = choices
                    .iter()
                    .position(|(_, v)| *v == o.index_cleanup)
                    .unwrap_or(0);
                let values: Vec<Option<IndexCleanup>> = choices.iter().map(|(_, v)| *v).collect();
                let view = view.clone();
                rows.push(setting_row(
                    "INDEX_CLEANUP",
                    "",
                    choice_group("db-maint-cleanup", &labels, at, true, move |ix, _, cx| {
                        let value = values.get(ix).copied().flatten();
                        view.update(cx, |this, cx| {
                            this.edit_db_maintenance(cx, |d| d.vacuum.index_cleanup = value)
                        });
                    })
                    .into_any_element(),
                ));
            }
            if dialog.has(PARALLEL) {
                let label = o
                    .parallel
                    .map_or_else(|| "default".to_string(), |n| n.to_string());
                let (down, up) = (view.clone(), view.clone());
                rows.push(setting_row(
                    "PARALLEL",
                    "Workers for the index phase. Not with FULL.",
                    stepper(
                        "db-maint-parallel",
                        label,
                        move |_, _, cx| {
                            down.update(cx, |this, cx| {
                                this.edit_db_maintenance(cx, |d| d.step_parallel(false))
                            })
                        },
                        move |_, _, cx| {
                            up.update(cx, |this, cx| {
                                this.edit_db_maintenance(cx, |d| d.step_parallel(true))
                            })
                        },
                    )
                    .into_any_element(),
                ));
            }
            if dialog.has(BUFFER_USAGE_LIMIT) {
                let labels: Vec<(&str, Option<&str>)> = BUFFER_LIMITS
                    .iter()
                    .map(|l| (l.unwrap_or("Default"), None))
                    .collect();
                let at = BUFFER_LIMITS
                    .iter()
                    .position(|l| l.map(str::to_string) == o.buffer_usage_limit)
                    .unwrap_or(0);
                let view = view.clone();
                rows.push(setting_row(
                    "BUFFER_USAGE_LIMIT",
                    "",
                    choice_group("db-maint-buffer", &labels, at, true, move |ix, _, cx| {
                        let value = BUFFER_LIMITS.get(ix).copied().flatten().map(str::to_string);
                        view.update(cx, |this, cx| {
                            this.edit_db_maintenance(cx, |d| d.vacuum.buffer_usage_limit = value)
                        });
                    })
                    .into_any_element(),
                ));
            }
        }
        MaintKind::Analyze => {
            let o = &dialog.analyze;
            let mut boxes = vec![check(
                &view,
                "db-maint-verbose",
                "VERBOSE",
                o.verbose,
                |d| d.analyze.verbose ^= true,
            )];
            if dialog.has(ANALYZE_OPTIONS) && dialog.has(SKIP_LOCKED) {
                boxes.push(check(
                    &view,
                    "db-maint-skip",
                    "SKIP_LOCKED",
                    o.skip_locked,
                    |d| d.analyze.skip_locked ^= true,
                ));
            }
            rows.push(setting_row(
                "Options",
                "",
                div().flex().gap_3().children(boxes).into_any_element(),
            ));
        }
        MaintKind::Reindex => {
            let o = &dialog.reindex;
            let mut boxes = Vec::new();
            if dialog.has(REINDEX_CONCURRENTLY) {
                boxes.push(check(
                    &view,
                    "db-maint-concurrently",
                    "CONCURRENTLY",
                    o.concurrently,
                    |d| d.reindex.concurrently ^= true,
                ));
            }
            if dialog.has(REINDEX_VERBOSE) {
                boxes.push(check(
                    &view,
                    "db-maint-verbose",
                    "VERBOSE",
                    o.verbose,
                    |d| d.reindex.verbose ^= true,
                ));
            }
            if !boxes.is_empty() {
                rows.push(setting_row(
                    "Options",
                    "",
                    div().flex().gap_3().children(boxes).into_any_element(),
                ));
            }
            if dialog.has(REINDEX_TABLESPACE)
                && let Some(input) = dialog.tablespace.as_ref()
            {
                rows.push(setting_row(
                    "TABLESPACE",
                    "Move the rebuilt indexes there. Empty keeps them where they are.",
                    text_field(input, window, cx),
                ));
            }
        }
        MaintKind::Cluster => {
            let o = &dialog.cluster;
            rows.push(setting_row(
                "Options",
                "",
                check(&view, "db-maint-verbose", "VERBOSE", o.verbose, |d| {
                    d.cluster.verbose ^= true
                }),
            ));
            if let Some(input) = dialog.index.as_ref() {
                rows.push(setting_row(
                    "USING",
                    "The index to order by. Empty uses the one the table was clustered on.",
                    text_field(input, window, cx),
                ));
            }
        }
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
            "db-maint-cancel",
            None,
            "Cancel",
            cx.listener(|this, _, _, cx| this.close_db_maintenance(cx)),
        ))
        .child(primary_button_if(
            "db-maint-run",
            None,
            "Run",
            statement.is_ok(),
            reason,
            cx.listener(|this, _, window, cx| this.run_db_maintenance(false, window, cx)),
        ))
        .into_any_element();

    let title = format!("Maintenance: {}", dialog.target.label());
    let modal = modal_sized(
        "db-maintenance",
        theme::accent(),
        WIDTH,
        None,
        &title,
        None,
        body,
        footer,
        crate::ui::dismiss(&view, Layer::DbMaintenance, |this, _, cx| {
            this.close_db_maintenance(cx)
        }),
        window,
    );
    if !dialog.confirming {
        return modal;
    }
    let message = format!(
        "{}\n\nThis statement locks the table for its whole run. Reads and writes wait until it \
         ends.",
        line_or_empty(&statement)
    );
    let confirm = confirm_modal(
        "db-maintenance-confirm",
        "Lock the table?",
        &message,
        "Run",
        true,
        crate::ui::handler(&view, |this, window, cx| {
            this.run_db_maintenance(true, window, cx)
        }),
        crate::ui::handler(&view, |this, _, cx| this.keep_db_maintenance(cx)),
        window,
    );
    div()
        .absolute()
        .size_full()
        .child(modal)
        .child(confirm)
        .into_any_element()
}

fn line_or_empty(statement: &Result<String, String>) -> &str {
    statement.as_deref().unwrap_or("")
}

/// A one-line text field, as the password prompt draws its own.
fn text_field(
    input: &gpui::Entity<InputState>,
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let focused = input.read(cx).focus_handle(cx).is_focused(window);
    field(theme::border(), focused)
        .h(px(30.))
        .w(px(220.))
        .px_2()
        .child(Input::new(input).appearance(false))
        .into_any_element()
}
