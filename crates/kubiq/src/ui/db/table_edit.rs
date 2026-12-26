//! The property views' pending batch, drawn: the Pending strip under the view, the add and edit
//! dialogs, and the question a destructive batch asks before it runs.
//!
//! The strip shows the batch as the SQL it renders to (`Render::Preview`), one block per change in
//! run order, each with its own remove. A change that does not render shows its reason in its
//! place, in the danger colour, and Apply refuses the batch. Copy SQL and *Open in SQL editor* take
//! the whole text; the SQL editor runs it on its own, apart from Apply. Every gesture is a method
//! of [`AppState`] in `app/db/table_props.rs`. The strip draws the tab's batch of either engine
//! ([`DbTableTab::pending`]); the dialogs have a SQL Server set of fields of their own.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Context, ElementId, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use gpui_component::IconName;
use gpui_component::input::Input;
use kubiq_db::pg::acl::table_privileges;

use crate::app::AppState;
use crate::state::db::table::{DbTableTab, DialogKind};
use crate::theme::{self, Family, Role};
use crate::ui::kit::{
    check_label, confirm_modal, field, form_group, ghost_button, ghost_button_if, icon_button_if,
    modal_note, modal_sized, primary_button, primary_button_if, section_label,
};

use super::{TableWidgets, bar, click, eid, muted, strip};

/// The Pending strip's list at its tallest, at `ui_scale = 1.0`, before it scrolls.
const PENDING_HEIGHT: f32 = 160.0;
/// The dialogs' width at `ui_scale = 1.0`.
const DIALOG_WIDTH: f32 = 460.0;

/// The Pending strip, while the batch holds anything or the last Apply failed.
pub(super) fn pending(
    tab: &DbTableTab,
    key: &str,
    can_edit: bool,
    advanced: bool,
    cx: &mut Context<AppState>,
) -> Option<AnyElement> {
    let batch = tab.pending();
    if batch.is_empty() && tab.batch_error.is_none() {
        return None;
    }
    let busy = tab.batch_applying();
    let n = batch.len();
    let blocked = batch.render_error();
    let outside = if tab.ms_props().is_some() {
        "Runs outside a transaction: RESUMABLE"
    } else {
        "Runs statement by statement: CONCURRENTLY"
    };
    let header = bar()
        .child(section_label(&format!("Pending ({n})")))
        .child(div().flex_1())
        .when(!batch.transactional(), |this| {
            this.child(muted(outside).pr_2())
        })
        .when(busy, |this| this.child(muted("Applying…").pr_2()))
        .child(ghost_button(
            eid("db-props-copy", key),
            Some(IconName::Copy),
            "Copy SQL",
            click(cx, key, |this, key, _, cx| this.db_props_copy_sql(key, cx)),
        ))
        .child(ghost_button(
            eid("db-props-open", key),
            Some(IconName::ExternalLink),
            "Open in SQL editor",
            click(cx, key, |this, key, _, cx| this.db_props_to_sql(key, cx)),
        ))
        .child(ghost_button_if(
            eid("db-props-discard", key),
            Some(IconName::Undo),
            "Discard",
            !busy && n > 0,
            "Nothing to discard while the batch runs",
            click(cx, key, |this, key, _, cx| this.db_props_discard(key, cx)),
        ))
        .child(primary_button_if(
            eid("db-props-apply", key),
            Some(IconName::Check),
            "Apply",
            can_edit && !busy && n > 0 && blocked.is_none(),
            if !advanced {
                "The advanced mode is off for this connection".to_string()
            } else if !can_edit {
                "The tab is read-only".to_string()
            } else if let Some(error) = &blocked {
                format!("Cannot apply: {error}")
            } else {
                "The batch is running".to_string()
            },
            click(cx, key, |this, key, _, cx| this.db_props_apply(key, cx)),
        ));

    let blocks = batch.preview().into_iter().map(|(index, lines)| {
        let (text, error) = match lines {
            Ok(lines) => (lines.join("\n"), false),
            Err(error) => (format!("-- {error}"), true),
        };
        div()
            .flex()
            .flex_row()
            .items_start()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .text_color(if error {
                        theme::danger()
                    } else {
                        theme::text()
                    })
                    .child(SharedString::from(text)),
            )
            .child(icon_button_if(
                ElementId::Name(format!("db-props-remove:{key}:{index}").into()),
                IconName::Close,
                "Remove this change",
                !busy,
                {
                    let key = key.to_string();
                    cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                        this.db_props_remove(&key, index, cx)
                    })
                },
            ))
            .into_any_element()
    });

    Some(
        div()
            .flex()
            .flex_col()
            .flex_none()
            .border_t(px(theme::hairline()))
            .border_color(theme::border())
            .child(header)
            .when_some(tab.batch_error.clone(), |this, error| {
                this.child(strip("db-props-error", theme::danger(), error))
            })
            .child(crate::ui::kit::scroll_area(
                div()
                    .id(eid("db-props-pending", key))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .max_h(px(theme::scaled(PENDING_HEIGHT)))
                    .overflow_y_scroll()
                    .px_2()
                    .py_1()
                    .bg(theme::surface_raised())
                    .font_family(theme::MONO_FONT)
                    .text_size(theme::font(Family::Content, Role::Body))
                    .children(blocks),
            ))
            .into_any_element(),
    )
}

/// The question a batch with a drop or a revoke asks before it runs, naming what it loses.
pub(super) fn confirm(
    tab: &DbTableTab,
    key: &str,
    window: &Window,
    cx: &mut Context<AppState>,
) -> Option<AnyElement> {
    if !tab.confirm_apply {
        return None;
    }
    let targets = tab.pending().destructive_targets().join(", ");
    // SQL Server refuses a column drop or alter while an index or a constraint uses the column
    let dependents = tab.dependents();
    let warning = if dependents.is_empty() {
        String::new()
    } else {
        format!(
            " Warning: {}. The server refuses the change until they are dropped.",
            dependents.join("; ")
        )
    };
    let yes = key.to_string();
    let no = key.to_string();
    Some(confirm_modal(
        "db-props-confirm",
        "Apply changes",
        &format!(
            "The batch drops or revokes: {targets}.{warning} This cannot be undone from here. \
             Apply?"
        ),
        "Apply",
        true,
        crate::ui::handler(&cx.entity(), move |this, _, cx| {
            this.db_props_confirm(&yes, true, cx)
        }),
        crate::ui::handler(&cx.entity(), move |this, _, cx| {
            this.db_props_confirm(&no, false, cx)
        }),
        window,
    ))
}

/// The open add or edit dialog.
pub(super) fn dialog(
    tab: &DbTableTab,
    widgets: &TableWidgets,
    key: &str,
    window: &Window,
    cx: &mut Context<AppState>,
) -> Option<AnyElement> {
    let dialog = tab.props_dialog.as_ref()?;
    let input = |ix: usize, label: &'static str| -> AnyElement {
        let Some(state) = widgets.dialog.get(ix) else {
            return div().into_any_element();
        };
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .text_size(theme::font(Family::Chrome, Role::Label))
                    .text_color(theme::text_muted())
                    .child(label),
            )
            .child(
                field(theme::border(), false).h(px(30.)).px_2().child(
                    Input::new(state)
                        .appearance(false)
                        .text_size(theme::font(Family::Chrome, Role::Body)),
                ),
            )
            .into_any_element()
    };
    let flag = |ix: usize, label: &'static str, cx: &mut Context<AppState>| -> AnyElement {
        let key = key.to_string();
        check_label(
            ElementId::Name(format!("db-props-flag:{ix}").into()),
            label,
            dialog.flags[ix],
            true,
            cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                this.db_props_dialog_toggle(&key, ix, false, cx)
            }),
        )
        .into_any_element()
    };
    let rows: Vec<AnyElement> = match &dialog.kind {
        _ if tab.ms_props().is_some() => ms_rows(dialog, &input, &flag, key, cx),
        DialogKind::AddColumn | DialogKind::EditColumn(_) | DialogKind::EditNewColumn(_) => vec![
            form_group(
                "Column",
                vec![input(0, "Name"), input(1, "Type"), flag(0, "Not null", cx)],
            ),
            form_group(
                "Optional",
                vec![input(2, "Default (an SQL expression)"), input(3, "Comment")],
            ),
        ],
        DialogKind::AddConstraint => vec![form_group(
            "Constraint",
            vec![
                input(0, "Name (empty: the server picks one)"),
                input(1, "Definition"),
            ],
        )],
        DialogKind::AddIndex => vec![
            form_group(
                "Index",
                vec![
                    input(0, "Name (empty: the server picks one)"),
                    input(1, "Columns or expressions, comma-separated"),
                    flag(0, "Unique", cx),
                ],
            ),
            form_group(
                "Optional",
                vec![
                    input(2, "Method"),
                    input(3, "Predicate (a partial index)"),
                    flag(1, "Concurrently (runs outside a transaction)", cx),
                ],
            ),
        ],
        DialogKind::Grant => {
            let maintain = tab.pg_props().is_some_and(|p| p.general.maintain);
            let boxes = table_privileges(maintain)
                .iter()
                .enumerate()
                .map(|(ix, keyword)| {
                    let key = key.to_string();
                    check_label(
                        ElementId::Name(format!("db-props-priv:{ix}").into()),
                        *keyword,
                        dialog.privileges[ix],
                        true,
                        cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                            this.db_props_dialog_toggle(&key, ix, true, cx)
                        }),
                    )
                    .into_any_element()
                })
                .collect::<Vec<_>>();
            vec![
                form_group("Grantee", vec![input(0, "Role")]),
                form_group(
                    "Privileges",
                    vec![
                        crate::ui::kit::pill_row(boxes).gap_3().into_any_element(),
                        flag(0, "With grant option", cx),
                    ],
                ),
            ]
        }
        DialogKind::RenameIndex(_) => Vec::new(),
    };
    let body = div()
        .flex()
        .flex_col()
        .gap_3()
        .pt_2()
        .children(rows)
        .when_some(dialog.error.clone(), |this, error| {
            this.child(
                div()
                    .text_size(theme::font(Family::Chrome, Role::Label))
                    .text_color(theme::danger())
                    .child(SharedString::from(error)),
            )
        })
        .child(modal_note("The change is pending until Apply."))
        .into_any_element();
    let footer = div()
        .flex()
        .items_center()
        .gap_2()
        .child(ghost_button(
            "db-props-dialog-cancel",
            None,
            "Cancel",
            click(cx, key, |this, key, _, cx| {
                this.db_props_close_dialog(key, cx)
            }),
        ))
        .child(primary_button(
            "db-props-dialog-save",
            None,
            "Add to pending",
            click(cx, key, |this, key, _, cx| {
                this.db_props_dialog_save(key, cx)
            }),
        ))
        .into_any_element();
    let close = key.to_string();
    Some(modal_sized(
        "db-props-dialog",
        theme::accent(),
        theme::scaled(DIALOG_WIDTH),
        None,
        match dialog.kind {
            DialogKind::Grant if tab.ms_props().is_some() => "Grant permissions",
            _ => dialog.kind.title(),
        },
        None,
        body,
        footer,
        crate::ui::handler(&cx.entity(), move |this, _, cx| {
            this.db_props_close_dialog(&close, cx)
        }),
        window,
    ))
}

/// The fields of a dialog on a SQL Server table.
fn ms_rows(
    dialog: &crate::state::db::table::PropsDialog,
    input: &dyn Fn(usize, &'static str) -> AnyElement,
    flag: &dyn Fn(usize, &'static str, &mut Context<AppState>) -> AnyElement,
    key: &str,
    cx: &mut Context<AppState>,
) -> Vec<AnyElement> {
    match &dialog.kind {
        DialogKind::EditColumn(_) => vec![
            form_group(
                "Column",
                vec![input(0, "Name"), input(1, "Type"), flag(0, "Not null", cx)],
            ),
            form_group(
                "Optional",
                vec![
                    input(2, "Default (a T-SQL expression)"),
                    input(3, "Collation"),
                    input(4, "Description"),
                ],
            ),
        ],
        DialogKind::AddColumn | DialogKind::EditNewColumn(_) => vec![
            form_group(
                "Column",
                vec![
                    input(0, "Name"),
                    input(1, "Type (empty for a computed column)"),
                    flag(0, "Not null", cx),
                ],
            ),
            form_group(
                "Optional",
                vec![
                    input(2, "Default (a T-SQL expression)"),
                    input(3, "Collation"),
                    input(4, "Description"),
                    input(5, "Identity: seed, increment"),
                    input(6, "Computed: an expression"),
                    flag(1, "Persisted (a computed column)", cx),
                    flag(2, "Sparse", cx),
                ],
            ),
        ],
        DialogKind::AddConstraint => vec![form_group(
            "Constraint",
            vec![
                input(0, "Name (empty: the server picks one)"),
                input(1, "Definition"),
                flag(0, "With no check (the rows are not checked: untrusted)", cx),
            ],
        )],
        DialogKind::AddIndex => vec![
            form_group(
                "Index",
                vec![
                    input(0, "Name"),
                    input(1, "Key columns, comma-separated, each with ASC or DESC"),
                    flag(0, "Unique", cx),
                    flag(1, "Clustered", cx),
                ],
            ),
            form_group(
                "Optional",
                vec![
                    input(2, "Included columns"),
                    input(3, "Filter (a filtered index)"),
                    input(4, "Fill factor"),
                    flag(2, "Online (Enterprise, Developer or Azure)", cx),
                ],
            ),
        ],
        DialogKind::Grant => {
            let boxes = kubiq_db::mssql::TABLE_PERMISSIONS
                .iter()
                .enumerate()
                .map(|(ix, keyword)| {
                    let key = key.to_string();
                    check_label(
                        ElementId::Name(format!("db-props-perm:{ix}").into()),
                        *keyword,
                        dialog.privileges[ix],
                        true,
                        cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                            this.db_props_dialog_toggle(&key, ix, true, cx)
                        }),
                    )
                    .into_any_element()
                })
                .collect::<Vec<_>>();
            vec![
                form_group("Grantee", vec![input(0, "User or role")]),
                form_group(
                    "Permissions",
                    vec![
                        crate::ui::kit::pill_row(boxes).gap_3().into_any_element(),
                        flag(0, "With grant option", cx),
                    ],
                ),
            ]
        }
        DialogKind::RenameIndex(name) => vec![form_group(
            &format!("Index {name}"),
            vec![input(0, "New name")],
        )],
    }
}
