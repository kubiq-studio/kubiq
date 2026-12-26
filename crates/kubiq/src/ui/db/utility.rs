//! The Backup and Restore dialogs of an advanced PostgreSQL connection: one database, one file,
//! and the options of `pg_dump` or `pg_restore`.
//!
//! The body holds the file, the options the server and the found tool both have, and the command
//! line the host will run, password masked, or why it cannot run. The note names the tool the
//! host found, its version and its path. A restore of an archive lists its entries on request,
//! each with a check box. A plain SQL file that the found `psql` refuses gets *Open in SQL tab*.
//! A restore asks with the danger confirm, which names the target database, before Run starts the
//! job. State is `state/db/utility.rs`, gestures `app/db/utility.rs`.

use gpui::{
    AnyElement, Context, Focusable as _, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use gpui_component::input::{Input, InputState};

use kubiq_db::pg::dump::{DumpContent, DumpFormat, NO_COMMENTS, Statistics, Tool};

use crate::app::AppState;
use crate::state::db::utility::{UtilityDialog, UtilityKind};
use crate::state::overlay::Layer;
use crate::theme;
use crate::ui::kit::{
    check_label, choice_group, confirm_modal, field, ghost_button, modal_note, modal_sized, mono,
    primary_button_if, setting_row, stepper,
};

/// The dialog's width at `ui_scale = 1.0`.
const WIDTH: f32 = 600.0;
/// The archive's entry list, at its tallest before it scrolls.
const TOC_HEIGHT: f32 = 180.0;

/// One option check box. `on` reads the option, `flip` changes it.
fn check(
    view: &gpui::Entity<AppState>,
    id: &'static str,
    label: &'static str,
    on: bool,
    flip: fn(&mut UtilityDialog),
) -> AnyElement {
    let view = view.clone();
    check_label(id, label, on, true, move |_, _, cx| {
        view.update(cx, |this, cx| this.edit_db_utility(cx, flip))
    })
    .into_any_element()
}

fn boxes(items: Vec<AnyElement>) -> AnyElement {
    div()
        .flex()
        .flex_wrap()
        .gap_3()
        .children(items)
        .into_any_element()
}

/// The dialog and, while it asks, the restore confirm over it.
pub fn render(app: &AppState, window: &mut Window, cx: &mut Context<AppState>) -> AnyElement {
    let fields = app.db_utility_fields(cx);
    let Some(dialog) = app.db(cx).and_then(|db| db.utility.as_ref()) else {
        return div().into_any_element();
    };
    let view = cx.entity();
    let command = dialog.command(&fields);
    let backup = dialog.kind == UtilityKind::Backup;

    let plain = !backup && UtilityDialog::plain(&fields.file);
    let tool = match (backup, plain) {
        (true, _) => Tool::PgDump,
        (false, false) => Tool::PgRestore,
        (false, true) => Tool::Psql,
    };
    let found = match dialog.found(tool) {
        Some(t) => format!("{} {} at {}", tool.name(), t.version.label(), t.path),
        None if dialog.tools.is_empty() => format!("{} (looking for it)", tool.name()),
        None => format!("{} (not found on the host)", tool.name()),
    };
    let mut rows: Vec<AnyElement> = vec![
        modal_note(&format!(
            "{} database {}, PostgreSQL {}. The host runs {found} with the connection's password \
             and SSH tunnel. A relative file is in the project's folder. The job shows in the \
             Jobs panel.",
            if backup { "Back up" } else { "Restore into" },
            dialog.database,
            dialog.version.label(),
        ))
        .into_any_element(),
    ];
    if let Some(input) = dialog.file.as_ref() {
        rows.push(setting_row(
            "File",
            if backup {
                "A directory backup is a folder."
            } else {
                "A backup file, or the folder of a directory backup."
            },
            text_field(input, 360.0, window, cx),
        ));
    }

    // The content choice, the same for both tools.
    let content = if backup {
        dialog.dump.content
    } else {
        dialog.restore.content
    };
    let content_labels: Vec<(&str, Option<&str>)> =
        DumpContent::ALL.iter().map(|c| (c.label(), None)).collect();
    let content_at = DumpContent::ALL
        .iter()
        .position(|c| *c == content)
        .unwrap_or(0);
    let content_row = |pick, id| {
        setting_row(
            "Content",
            "",
            choice_group(id, &content_labels, content_at, true, pick).into_any_element(),
        )
    };
    let pick_content = {
        let view = view.clone();
        move |ix: usize, _: &mut Window, cx: &mut gpui::App| {
            let Some(content) = DumpContent::ALL.get(ix).copied() else {
                return;
            };
            view.update(cx, |this, cx| {
                this.edit_db_utility(cx, |d| match d.kind {
                    UtilityKind::Backup => d.dump.content = content,
                    UtilityKind::Restore => d.restore.content = content,
                })
            });
        }
    };

    if backup {
        let o = &dialog.dump;
        let labels: Vec<(&str, Option<&str>)> =
            DumpFormat::ALL.iter().map(|f| (f.label(), None)).collect();
        let at = DumpFormat::ALL
            .iter()
            .position(|f| *f == o.format)
            .unwrap_or(0);
        let pick = {
            let view = view.clone();
            move |ix: usize, window: &mut Window, cx: &mut gpui::App| {
                let Some(format) = DumpFormat::ALL.get(ix).copied() else {
                    return;
                };
                view.update(cx, |this, cx| this.set_db_dump_format(format, window, cx));
            }
        };
        rows.push(setting_row(
            "Format",
            "Custom, directory and tar are read by pg_restore. Plain SQL is read by psql.",
            choice_group("db-dump-format", &labels, at, true, pick).into_any_element(),
        ));
        rows.push(content_row(pick_content, "db-dump-content"));
        let mut items = vec![
            check(&view, "db-dump-owner", "No owner", o.no_owner, |d| {
                d.dump.no_owner ^= true
            }),
            check(
                &view,
                "db-dump-privileges",
                "No privileges",
                o.no_privileges,
                |d| d.dump.no_privileges ^= true,
            ),
            check(&view, "db-dump-clean", "Clean", o.clean, |d| {
                d.dump.clean ^= true;
                d.dump.if_exists &= d.dump.clean;
            }),
        ];
        if o.clean {
            items.push(check(
                &view,
                "db-dump-if-exists",
                "If exists",
                o.if_exists,
                |d| d.dump.if_exists ^= true,
            ));
        }
        items.push(check(
            &view,
            "db-dump-create",
            "Create database",
            o.create,
            |d| d.dump.create ^= true,
        ));
        items.push(check(
            &view,
            "db-dump-blobs",
            "Large objects",
            o.large_objects,
            |d| d.dump.large_objects ^= true,
        ));
        if dialog.has(NO_COMMENTS) {
            items.push(check(
                &view,
                "db-dump-comments",
                "No comments",
                o.no_comments,
                |d| d.dump.no_comments ^= true,
            ));
        }
        items.push(check(
            &view,
            "db-dump-inserts",
            "INSERT statements",
            o.inserts,
            |d| d.dump.inserts ^= true,
        ));
        rows.push(setting_row("Options", "", boxes(items)));
        if o.format == DumpFormat::Directory {
            rows.push(jobs_row(&view, "db-dump-jobs", o.jobs, true));
        }
        if o.format != DumpFormat::Tar {
            let label = o
                .compression
                .map_or_else(|| "default".to_string(), |n| n.to_string());
            let (down, up) = (view.clone(), view.clone());
            rows.push(setting_row(
                "Compression",
                "0 is none, 9 is the most.",
                stepper(
                    "db-dump-compress",
                    label,
                    move |_, _, cx| {
                        down.update(cx, |this, cx| {
                            this.edit_db_utility(cx, |d| d.step_compression(false))
                        })
                    },
                    move |_, _, cx| {
                        up.update(cx, |this, cx| {
                            this.edit_db_utility(cx, |d| d.step_compression(true))
                        })
                    },
                )
                .into_any_element(),
            ));
        }
    } else {
        let o = &dialog.restore;
        rows.push(content_row(pick_content, "db-restore-content"));
        // A plain SQL file takes Single transaction only: the script holds the rest.
        let mut items = Vec::new();
        if !plain {
            items.push(check(&view, "db-restore-clean", "Clean", o.clean, |d| {
                d.restore.clean ^= true;
                d.restore.if_exists &= d.restore.clean;
            }));
            if o.clean {
                items.push(check(
                    &view,
                    "db-restore-if-exists",
                    "If exists",
                    o.if_exists,
                    |d| d.restore.if_exists ^= true,
                ));
            }
            items.extend([
                check(
                    &view,
                    "db-restore-create",
                    "Create database",
                    o.create,
                    |d| d.restore.create ^= true,
                ),
                check(&view, "db-restore-owner", "No owner", o.no_owner, |d| {
                    d.restore.no_owner ^= true
                }),
                check(
                    &view,
                    "db-restore-privileges",
                    "No privileges",
                    o.no_privileges,
                    |d| d.restore.no_privileges ^= true,
                ),
            ]);
        }
        items.push(check(
            &view,
            "db-restore-single",
            "Single transaction",
            o.single_transaction,
            |d| {
                d.restore.single_transaction ^= true;
                if d.restore.single_transaction {
                    d.restore.jobs = None;
                }
            },
        ));
        if !plain {
            items.push(check(
                &view,
                "db-restore-stop",
                "Stop at the first error",
                o.exit_on_error,
                |d| d.restore.exit_on_error ^= true,
            ));
            items.push(check(
                &view,
                "db-restore-failed",
                "No data for failed tables",
                o.no_data_for_failed_tables,
                |d| d.restore.no_data_for_failed_tables ^= true,
            ));
        }
        rows.push(setting_row("Options", "", boxes(items)));
        if !plain && !o.single_transaction {
            rows.push(jobs_row(&view, "db-restore-jobs", o.jobs, false));
        }
        if !plain
            && o.create
            && let Some(input) = dialog.create_name.as_ref()
        {
            rows.push(setting_row(
                "Database to create",
                "The database the archive makes. It must be the name in the archive. List \
                     contents fills it in.",
                text_field(input, 240.0, window, cx),
            ));
        }
    }
    if !plain && dialog.has_statistics() {
        let stats = if backup {
            dialog.dump.statistics
        } else {
            dialog.restore.statistics
        };
        let labels: Vec<(&str, Option<&str>)> =
            Statistics::ALL.iter().map(|s| (s.label(), None)).collect();
        let at = Statistics::ALL
            .iter()
            .position(|s| *s == stats)
            .unwrap_or(0);
        let pick = {
            let view = view.clone();
            move |ix: usize, _: &mut Window, cx: &mut gpui::App| {
                let Some(stats) = Statistics::ALL.get(ix).copied() else {
                    return;
                };
                view.update(cx, |this, cx| {
                    this.edit_db_utility(cx, |d| match d.kind {
                        UtilityKind::Backup => d.dump.statistics = stats,
                        UtilityKind::Restore => d.restore.statistics = stats,
                    })
                });
            }
        };
        rows.push(setting_row(
            "Statistics",
            "The planner's statistics, PostgreSQL 18 and later.",
            choice_group("db-utility-statistics", &labels, at, true, pick).into_any_element(),
        ));
    }

    let pattern_note = "Comma-separated. Patterns as the tool reads them (sales.*).";
    if let Some(input) = dialog.schemas.as_ref() {
        rows.push(setting_row(
            "Schemas",
            pattern_note,
            text_field(input, 240.0, window, cx),
        ));
    }
    if let Some(input) = dialog.tables.as_ref() {
        rows.push(setting_row(
            "Tables",
            pattern_note,
            text_field(input, 240.0, window, cx),
        ));
    }
    if let Some(input) = dialog.exclude_tables.as_ref() {
        rows.push(setting_row(
            "Leave out tables",
            pattern_note,
            text_field(input, 240.0, window, cx),
        ));
    }
    if !plain {
        let exact = "Semicolon-separated. Exact names; a function with its arguments, add(integer, integer).";
        for (label, input) in [
            ("Functions", dialog.functions.as_ref()),
            ("Triggers", dialog.triggers.as_ref()),
            ("Indexes", dialog.indexes.as_ref()),
        ] {
            if let Some(input) = input {
                rows.push(setting_row(
                    label,
                    exact,
                    text_field(input, 240.0, window, cx),
                ));
            }
        }
    }
    if !backup && !plain {
        rows.push(contents(dialog, &fields.file, &view));
    }

    // The command line, or why it cannot run.
    let (line, colour) = match &command {
        Ok(line) => (line.clone(), theme::text()),
        Err(cause) => (cause.clone(), theme::danger()),
    };
    rows.push(setting_row(
        "Command",
        "As saved. The host runs it with the tool it finds and the connection's tunnel.",
        div()
            .min_w(px(0.))
            .child(mono(line.clone(), colour))
            .into_any_element(),
    ));

    let body = div()
        .flex()
        .flex_col()
        .gap_3()
        .pt_3()
        .children(rows)
        .into_any_element();

    let reason = command.as_ref().err().cloned().unwrap_or_default();
    // A psql without `\restrict` refuses the script: the user reads it and runs it in a SQL tab.
    let open_script = (plain && dialog.psql_refuses()).then(|| {
        ghost_button(
            "db-utility-open-script",
            None,
            if dialog.reading {
                "Opening\u{2026}"
            } else {
                "Open in SQL tab"
            },
            cx.listener(|this, _, _, cx| this.read_db_restore_file(true, cx)),
        )
    });
    let footer = div()
        .flex()
        .flex_1()
        .justify_end()
        .items_center()
        .gap_2()
        .children(open_script)
        .child(ghost_button(
            "db-utility-cancel",
            None,
            "Cancel",
            cx.listener(|this, _, _, cx| this.close_db_utility(cx)),
        ))
        .child(primary_button_if(
            "db-utility-run",
            None,
            if backup { "Back up" } else { "Restore" },
            command.is_ok(),
            reason,
            cx.listener(|this, _, _, cx| this.run_db_utility(false, cx)),
        ))
        .into_any_element();

    let title = format!(
        "{}: {}",
        if backup { "Backup" } else { "Restore" },
        dialog.database
    );
    let modal = modal_sized(
        "db-utility",
        theme::accent(),
        WIDTH,
        None,
        &title,
        None,
        body,
        footer,
        crate::ui::dismiss(&view, Layer::DbUtility, |this, _, cx| {
            this.close_db_utility(cx)
        }),
        window,
    );
    if !dialog.confirming {
        return modal;
    }
    let target = dialog.target(&fields);
    let what = if dialog.restore.create && !plain {
        format!(
            "Create database is on: database {target} is {}made again from the archive. The \
             archive must name {target}.",
            if dialog.restore.clean {
                "dropped and "
            } else {
                ""
            },
        )
    } else {
        format!("What the file holds replaces or adds to what is in {target}.")
    };
    let message = format!(
        "Restore {} into database {target}?\n\n{what} This cannot be undone.\n\n{line}",
        fields.file.trim(),
    );
    let confirm = confirm_modal(
        "db-utility-confirm",
        &format!("Restore into {target}?"),
        &message,
        "Restore",
        true,
        crate::ui::handler(&view, |this, _, cx| this.run_db_utility(true, cx)),
        crate::ui::handler(&view, |this, _, cx| this.keep_db_utility(cx)),
        window,
    );
    div()
        .absolute()
        .size_full()
        .child(modal)
        .child(confirm)
        .into_any_element()
}

/// An archive's contents: *List contents*, then one check box for each entry. An unticked entry
/// is not restored. The list is for the file it was read from.
fn contents(dialog: &UtilityDialog, file: &str, view: &gpui::Entity<AppState>) -> AnyElement {
    let listed = dialog.listed.as_deref() == Some(file.trim());
    let list = {
        let view = view.clone();
        ghost_button(
            "db-restore-list",
            None,
            if dialog.reading {
                "Reading\u{2026}"
            } else {
                "List contents"
            },
            move |_, _, cx| view.update(cx, |this, cx| this.read_db_restore_file(false, cx)),
        )
    };
    let mut column = div().flex().flex_col().gap_1().min_w(px(0.)).child(list);
    if let Some(error) = &dialog.read_error {
        column = column.child(mono(error.clone(), theme::danger()));
    }
    if listed {
        let rows = dialog.toc.iter().map(|entry| {
            let (id, view) = (entry.id, view.clone());
            check_label(
                gpui::ElementId::Name(format!("db-restore-toc-{id}").into()),
                format!("{id}  {}", entry.text),
                !dialog.unticked.contains(&id),
                true,
                move |_, _, cx| {
                    view.update(cx, |this, cx| {
                        this.edit_db_utility(cx, |d| d.toggle_entry(id))
                    })
                },
            )
            .into_any_element()
        });
        column = column.child(crate::ui::kit::scroll_area(
            div()
                .id("db-restore-toc")
                .flex()
                .flex_col()
                .max_h(px(theme::scaled(TOC_HEIGHT)))
                .overflow_y_scroll()
                .children(rows),
        ));
    }
    setting_row(
        "Contents",
        "The archive's entries, read with pg_restore --list. Untick what not to restore.",
        column.into_any_element(),
    )
}

/// The parallel jobs stepper. `backup`: the directory format's; else `pg_restore`'s.
fn jobs_row(
    view: &gpui::Entity<AppState>,
    id: &'static str,
    jobs: Option<u32>,
    backup: bool,
) -> AnyElement {
    let label = jobs.map_or_else(|| "1".to_string(), |n| n.to_string());
    let (down, up) = (view.clone(), view.clone());
    let step = move |d: &mut UtilityDialog, up: bool| {
        let jobs = if backup {
            &mut d.dump.jobs
        } else {
            &mut d.restore.jobs
        };
        UtilityDialog::step_jobs(jobs, up);
    };
    setting_row(
        "Parallel jobs",
        "Tables are read or written by this many connections at once.",
        stepper(
            id,
            label,
            move |_, _, cx| {
                down.update(cx, |this, cx| this.edit_db_utility(cx, |d| step(d, false)))
            },
            move |_, _, cx| up.update(cx, |this, cx| this.edit_db_utility(cx, |d| step(d, true))),
        )
        .into_any_element(),
    )
}

/// A one-line text field, as the Maintenance dialog draws its own.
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
