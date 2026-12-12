//! The property views of a table tab, for a PostgreSQL connection in advanced mode.
//!
//! The view strip (`Data`, General, Columns, Constraints, Indexes, Privileges, Statistics, SQL)
//! sits above the tab when the connection `is_advanced()`; `Data` is the grid view of
//! [`super::render`], unchanged. The other views draw the one `TableProps` the host read for the
//! tab (`DbTableProps`), read-only: General as labelled fields, the lists as compact grids,
//! Statistics as label and value rows, SQL as the reverse-engineered DDL with Copy and
//! *Open in SQL editor*. Every gesture is a method of [`AppState`] in `app/db/table.rs`.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Context, Div, ElementId, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, px,
};
use gpui_component::IconName;
use gpui_component::text::TextView;
use kubiq_proto::db::TableProps;

use crate::app::AppState;
use crate::state::db::table::{DbTableTab, TableView};
use crate::theme::{self, Family, Role};
use crate::ui::indexed;
use crate::ui::kit::panel::tab_strip;
use crate::ui::kit::{
    Tab, elided, field, ghost_button, icon_button_if, loading, mono, section_label,
};
use crate::ui::viewer::note;

use super::{bar, click, eid, muted, strip as note_strip};

/// The label column of the General view at `ui_scale = 1.0`.
const LABEL_WIDTH: f32 = 120.0;
/// The General and Statistics views' widest, before they stop growing.
const FORM_MAX: f32 = 640.0;
/// A grid row's height at `ui_scale = 1.0`.
const ROW_HEIGHT: f32 = 26.0;

/// The view strip. Refresh, at its right, asks for the properties again; it shows on a property
/// view only, since the Data view has its own.
pub(super) fn strip(tab: &DbTableTab, key: &str, cx: &mut Context<AppState>) -> AnyElement {
    let tabs = TableView::ALL
        .iter()
        .map(|view| Tab::new(view.label()))
        .collect();
    let active = TableView::ALL
        .iter()
        .position(|view| *view == tab.view)
        .unwrap_or(0);
    let select_key = key.to_string();
    let trailing = (tab.view != TableView::Data).then(|| {
        icon_button_if(
            eid("db-tbl-props-refresh", key),
            IconName::RotateCw,
            "Read the properties again",
            !tab.props_loading(),
            click(cx, key, |this, key, _, cx| {
                this.db_table_props_reload(key, cx)
            }),
        )
        .into_any_element()
    });
    tab_strip(
        "db-tbl-views",
        tabs,
        active,
        indexed(&cx.entity(), move |this, index, _, cx| {
            let view = TableView::ALL.get(index).copied().unwrap_or_default();
            this.db_table_set_view(&select_key, view, cx);
        }),
        None,
        trailing,
    )
    .into_any_element()
}

/// The body of a property view.
pub(super) fn render(
    tab: &DbTableTab,
    view: TableView,
    key: &str,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let props = match &tab.props {
        Some(Ok(props)) => props,
        Some(Err(error)) if !tab.props_loading() => {
            return div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h(px(0.))
                .child(note_strip(
                    "db-tbl-props-error",
                    theme::danger(),
                    error.clone(),
                ))
                .into_any_element();
        }
        _ => {
            return div()
                .flex()
                .flex_1()
                .min_h(px(0.))
                .items_center()
                .justify_center()
                .child(loading(
                    eid("db-tbl-props-loading", key),
                    Some("Loading properties…"),
                ))
                .into_any_element();
        }
    };
    match view {
        TableView::Data | TableView::General => scroller(key, general(props)),
        TableView::Columns => columns(props, key),
        TableView::Constraints => constraints(props, key),
        TableView::Indexes => indexes(props, key),
        TableView::Privileges => privileges(props, key),
        TableView::Statistics => scroller(key, statistics(props)),
        TableView::Sql => sql(props, key, cx),
    }
}

/// A view that scrolls as one column.
fn scroller(key: &str, body: Div) -> AnyElement {
    div()
        .id(eid("db-tbl-props-body", key))
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.))
        .overflow_y_scroll()
        .p_4()
        .child(body)
        .into_any_element()
}

// ── General ─────────────────────────────────────────────────────────

fn general(props: &TableProps) -> Div {
    let g = &props.general;
    let mut rows: Vec<(&str, String)> = vec![
        ("Name", g.name.clone()),
        ("Schema", g.schema.clone()),
        ("Owner", g.owner.clone()),
        (
            "Tablespace",
            g.tablespace.clone().unwrap_or_else(|| "pg_default".into()),
        ),
        ("Comment", g.comment.clone().unwrap_or_default()),
        ("Kind", relkind(g.relkind)),
    ];
    match g.persistence {
        'u' => rows.push(("Persistence", "Unlogged".into())),
        't' => rows.push(("Persistence", "Temporary".into())),
        _ => {}
    }
    if g.row_security {
        let rls = if g.force_row_security {
            "On, forced for the owner"
        } else {
            "On"
        };
        rows.push(("Row security", rls.into()));
    }
    if !g.options.is_empty() {
        rows.push(("Options", g.options.join(", ")));
    }
    if !g.inherits.is_empty() {
        rows.push(("Inherits", g.inherits.join(", ")));
    }
    if let Some(partition_key) = &g.partition_key {
        rows.push(("Partition key", partition_key.clone()));
    }
    if let Some(bound) = &g.partition_bound {
        rows.push(("Partition bound", bound.clone()));
    }
    div()
        .flex()
        .flex_col()
        .gap_2()
        .max_w(px(theme::scaled(FORM_MAX)))
        .children(rows.into_iter().enumerate().map(|(ix, (label, value))| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_3()
                .child(
                    div()
                        .w(px(theme::scaled(LABEL_WIDTH)))
                        .flex_none()
                        .text_size(theme::font(Family::Chrome, Role::Label))
                        .text_color(theme::text_muted())
                        .child(label),
                )
                .child(
                    field(theme::border(), false)
                        .flex_1()
                        .min_w(px(0.))
                        .h(px(theme::scaled(ROW_HEIGHT)))
                        .px_2()
                        .child(elided(
                            ("db-tbl-general", ix),
                            value,
                            theme::text(),
                            theme::font(Family::Chrome, Role::Body),
                        )),
                )
        }))
}

fn relkind(kind: char) -> String {
    match kind {
        'r' => "Table".into(),
        'p' => "Partitioned table".into(),
        'v' => "View".into(),
        'm' => "Materialized view".into(),
        'f' => "Foreign table".into(),
        other => other.to_string(),
    }
}

// ── The lists ───────────────────────────────────────────────────────

/// One column of a list: its header and its width at `ui_scale = 1.0`; `None` takes the rest.
type Column = (&'static str, Option<f32>);

/// A compact read-only grid: a header, then one line per row, each cell elided with its whole text
/// as a tooltip.
fn grid(id: &'static str, key: &str, columns: &[Column], rows: Vec<Vec<String>>) -> AnyElement {
    if rows.is_empty() {
        return note("None", theme::text_faint());
    }
    let cell = |width: Option<f32>| {
        let cell = div().flex().items_center().min_w(px(0.)).overflow_hidden();
        match width {
            Some(width) => cell.w(px(theme::scaled(width))).flex_none(),
            None => cell.flex_1(),
        }
    };
    let line = || {
        div()
            .flex()
            .flex_row()
            .flex_none()
            .items_center()
            .gap_3()
            .px_3()
            .h(px(theme::scaled(ROW_HEIGHT)))
            .border_b(px(theme::hairline()))
            .border_color(theme::border())
    };
    let header = line().bg(theme::surface()).children(
        columns
            .iter()
            .map(|(label, width)| cell(*width).child(section_label(label))),
    );
    let body = rows.into_iter().enumerate().map(|(r, row)| {
        line().children(row.into_iter().enumerate().map(|(c, text)| {
            let width = columns.get(c).and_then(|(_, width)| *width);
            cell(width).child(
                elided(
                    ElementId::Name(format!("{id}:{r}:{c}").into()),
                    text,
                    theme::text(),
                    theme::font(Family::Chrome, Role::Label),
                )
                .font_family(theme::MONO_FONT),
            )
        }))
    });
    div()
        .id(eid(id, key))
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.))
        .overflow_y_scroll()
        .child(header)
        .children(body)
        .into_any_element()
}

fn columns(props: &TableProps, key: &str) -> AnyElement {
    let rows = props
        .columns
        .iter()
        .map(|column| {
            let mut name = column.name.clone();
            if column.primary_key {
                name.push_str(" (PK)");
            }
            let default = match (column.identity, column.generated) {
                (Some('a'), _) => "GENERATED ALWAYS AS IDENTITY".to_string(),
                (Some(_), _) => "GENERATED BY DEFAULT AS IDENTITY".to_string(),
                (None, true) => format!(
                    "GENERATED ALWAYS AS ({}) STORED",
                    column.default.as_deref().unwrap_or_default()
                ),
                (None, false) => column.default.clone().unwrap_or_default(),
            };
            vec![
                name,
                column.data_type.clone(),
                if column.not_null { "not null" } else { "null" }.to_string(),
                default,
                column.comment.clone().unwrap_or_default(),
            ]
        })
        .collect();
    grid(
        "db-tbl-columns",
        key,
        &[
            ("Name", Some(160.)),
            ("Type", Some(150.)),
            ("Nullable", Some(70.)),
            ("Default", Some(220.)),
            ("Comment", None),
        ],
        rows,
    )
}

fn constraints(props: &TableProps, key: &str) -> AnyElement {
    let rows = props
        .constraints
        .iter()
        .map(|constraint| {
            let mut kind = match constraint.kind {
                'p' => "PRIMARY KEY".to_string(),
                'u' => "UNIQUE".to_string(),
                'f' => "FOREIGN KEY".to_string(),
                'c' => "CHECK".to_string(),
                'x' => "EXCLUDE".to_string(),
                'n' => "NOT NULL".to_string(),
                other => other.to_string(),
            };
            if !constraint.validated {
                kind.push_str(" (not valid)");
            }
            vec![constraint.name.clone(), kind, constraint.definition.clone()]
        })
        .collect();
    grid(
        "db-tbl-constraints",
        key,
        &[
            ("Name", Some(200.)),
            ("Kind", Some(150.)),
            ("Definition", None),
        ],
        rows,
    )
}

fn indexes(props: &TableProps, key: &str) -> AnyElement {
    let rows = props
        .indexes
        .iter()
        .map(|index| {
            let mut kind = index.method.clone();
            if index.primary {
                kind.push_str(", primary");
            } else if index.unique {
                kind.push_str(", unique");
            }
            if !index.valid {
                kind.push_str(", not valid");
            }
            vec![
                index.name.clone(),
                kind,
                bytes(index.size_bytes),
                index.scans.map(|n| n.to_string()).unwrap_or_default(),
                index.definition.clone(),
            ]
        })
        .collect();
    grid(
        "db-tbl-indexes",
        key,
        &[
            ("Name", Some(200.)),
            ("Method", Some(130.)),
            ("Size", Some(80.)),
            ("Index scans", Some(90.)),
            ("Definition", None),
        ],
        rows,
    )
}

fn privileges(props: &TableProps, key: &str) -> AnyElement {
    let rows = props
        .privileges
        .iter()
        .map(|grant| {
            vec![
                grant.grantee.clone(),
                grant.privileges.join(", "),
                grant.grantable.join(", "),
                grant.grantor.clone(),
            ]
        })
        .collect();
    grid(
        "db-tbl-privileges",
        key,
        &[
            ("Role", Some(160.)),
            ("Privileges", None),
            ("With grant option", Some(200.)),
            ("Grantor", Some(140.)),
        ],
        rows,
    )
}

/// A size as `412 MB`.
fn bytes(size: i64) -> String {
    const UNITS: [&str; 5] = ["B", "kB", "MB", "GB", "TB"];
    let mut value = size.max(0) as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{size} B")
    } else {
        format!("{value:.0} {}", UNITS[unit])
    }
}

// ── Statistics ──────────────────────────────────────────────────────

fn statistics(props: &TableProps) -> Div {
    div()
        .flex()
        .flex_col()
        .max_w(px(theme::scaled(FORM_MAX)))
        .children(props.statistics.iter().map(|stat| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_3()
                .h(px(theme::scaled(ROW_HEIGHT)))
                .border_b(px(theme::hairline()))
                .border_color(theme::border())
                .child(
                    div()
                        .flex_1()
                        .text_size(theme::font(Family::Chrome, Role::Label))
                        .text_color(theme::text_muted())
                        .child(SharedString::from(stat.label.clone())),
                )
                .child(mono(stat.value.clone(), theme::text()))
        }))
}

// ── SQL ─────────────────────────────────────────────────────────────

fn sql(props: &TableProps, key: &str, cx: &mut Context<AppState>) -> AnyElement {
    let toolbar = bar()
        .child(ghost_button(
            eid("db-tbl-ddl-copy", key),
            Some(IconName::Copy),
            "Copy",
            click(cx, key, |this, key, _, cx| this.db_table_copy_ddl(key, cx)),
        ))
        .child(ghost_button(
            eid("db-tbl-ddl-open", key),
            Some(IconName::ExternalLink),
            "Open in SQL editor",
            click(cx, key, |this, key, _, cx| {
                this.db_table_ddl_to_sql(key, cx)
            }),
        ))
        .child(div().flex_1())
        .child(muted("Reverse-engineered · read-only").pr_2());
    // A fence longer than any run of backticks in the DDL, so a quoted one cannot close it.
    let longest = props
        .ddl
        .split(|c| c != '`')
        .map(str::len)
        .max()
        .unwrap_or(0);
    let fence = "`".repeat(longest.max(2) + 1);
    let source = format!("{fence}sql\n{}\n{fence}\n", props.ddl);
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.))
        .child(toolbar)
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h(px(0.))
                .overflow_hidden()
                .when(props.ddl.is_empty(), |this| {
                    this.child(note("No DDL", theme::text_faint()))
                })
                .when(!props.ddl.is_empty(), |this| {
                    this.child(
                        TextView::markdown(eid("db-tbl-ddl", key), source)
                            .text_size(theme::font(Family::Content, Role::Meta))
                            .p_4()
                            .scrollable(true)
                            .selectable(true),
                    )
                }),
        )
        .into_any_element()
}
