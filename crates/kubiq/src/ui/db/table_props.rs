//! The property views of a table tab, for a connection in advanced mode.
//!
//! The object tab's subtabs (Data, Structure, DDL, `ui/db/item.rs`) sit above the tab when the
//! connection serves table properties (`AdminFeature::TableProps`). Data is the grid view of
//! [`super::render`], unchanged. Structure has a view strip of its own (General, Columns,
//! Constraints, Indexes, Privileges, Statistics), and DDL is the SQL view. The views draw the PostgreSQL variant of the engine `TableProps` the host read for the tab
//! (`DbTableProps`): General as labelled fields, the lists as compact grids, Statistics as label
//! and value rows, SQL as the reverse-engineered DDL with Copy and *Open in SQL editor*. A SQL
//! Server table draws its own views ([`super::ms_props`]) with the same kit: the helpers below
//! are shared.
//!
//! On a tab that can edit, General's Name, Owner, Tablespace and Comment edit in place, the
//! Columns, Constraints and Indexes rows carry Edit and Drop with an Add over the list, and the
//! Privileges view is a grid of boxes. Every edit is a pending change of the tab's batch, drawn
//! bold on the edited tint like a pending cell of the data grid; [`super::table_edit`] draws the
//! batch. Every gesture is a method of [`AppState`] in `app/db/table.rs` and
//! `app/db/table_props.rs`. On a view, a materialized view or a foreign table, only the
//! Privileges view edits: the other views are read-only.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Context, Div, ElementId, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, div, px,
};
use gpui_component::IconName;
use gpui_component::input::Input;
use gpui_component::text::TextView;
use kubiq_db::pg::TableProps;
use kubiq_db::pg::acl::table_privileges;
use kubiq_db::pg::change::PgChange;

use crate::app::AppState;
use crate::state::db::changes::{Slot, column_def, grantees as catalog_grantees, held, slot};
use crate::state::db::pending::RowMark;
use crate::state::db::table::{DbTableTab, DialogKind, PropsMenu, TableView};
use crate::theme::{self, Family, Role};
use crate::ui::indexed;
use crate::ui::kit::panel::tab_strip;
use crate::ui::kit::{
    Picker, PickerStyle, RowAction, Tab, check_box_if, check_label, elided, field, ghost_button,
    icon_button_if, loading, mono, primary_button, row_action, section_label,
};
use crate::ui::viewer::note;

use super::{TableWidgets, bar, click, eid, muted, strip as note_strip};

/// The label column of the General view at `ui_scale = 1.0`.
const LABEL_WIDTH: f32 = 120.0;
/// The General and Statistics views' widest, before they stop growing.
pub(super) const FORM_MAX: f32 = 640.0;
/// A grid row's height at `ui_scale = 1.0`.
pub(super) const ROW_HEIGHT: f32 = 26.0;
/// The actions column of an editable list, at `ui_scale = 1.0`.
const ACTIONS_WIDTH: f32 = 130.0;
/// A privilege box's column, at `ui_scale = 1.0`.
pub(super) const PRIV_WIDTH: f32 = 86.0;

/// The view strip of the Structure subtab: the structure views of the table.
pub(super) fn strip(tab: &DbTableTab, key: &str, cx: &mut Context<AppState>) -> AnyElement {
    // SQL Server calls its grants permissions
    let ms = tab.ms_props().is_some();
    let tabs = TableView::STRUCTURE
        .iter()
        .map(|view| match view {
            TableView::Privileges if ms => Tab::new("Permissions"),
            view => Tab::new(view.label()),
        })
        .collect();
    let active = TableView::STRUCTURE
        .iter()
        .position(|view| *view == tab.view)
        .unwrap_or(0);
    let select_key = key.to_string();
    tab_strip(
        "db-tbl-views",
        tabs,
        active,
        indexed(&cx.entity(), move |this, index, _, cx| {
            let view = TableView::STRUCTURE
                .get(index)
                .copied()
                .unwrap_or(TableView::General);
            this.db_table_set_view(&select_key, view, cx);
        }),
        None,
        None,
    )
    .into_any_element()
}

/// What the object tab's subtab row carries at its right for a table. On Structure and DDL,
/// Refresh asks for the properties again. On the Data of a table, Import and Export open the
/// `COPY` dialog.
pub(super) fn trailing(
    tab: &DbTableTab,
    key: &str,
    cx: &mut Context<AppState>,
) -> Option<AnyElement> {
    if tab.view != TableView::Data {
        Some(
            icon_button_if(
                eid("db-tbl-props-refresh", key),
                IconName::RotateCw,
                "Read the properties again",
                !tab.props_loading(),
                click(cx, key, |this, key, _, cx| {
                    this.db_table_props_reload(key, cx)
                }),
            )
            .into_any_element(),
        )
    } else {
        // A table's Data view: the Import / Export dialog (`COPY`).
        tab.editable.then(|| {
            use kubiq_db::pg::copy::CopyDirection;
            div()
                .flex()
                .gap_1()
                .child(ghost_button(
                    eid("db-tbl-import", key),
                    None,
                    "Import\u{2026}",
                    click(cx, key, |this, key, _, cx| {
                        this.db_table_copy(key, CopyDirection::Import, cx)
                    }),
                ))
                .child(ghost_button(
                    eid("db-tbl-export", key),
                    None,
                    "Export\u{2026}",
                    click(cx, key, |this, key, _, cx| {
                        this.db_table_copy(key, CopyDirection::Export, cx)
                    }),
                ))
                .into_any_element()
        })
    }
}

/// The body of a property view. With `can_edit` the General fields, the lists' rows and the
/// privilege boxes edit; every edit is a pending change ([`super::table_edit`]).
pub(super) fn render(
    tab: &DbTableTab,
    widgets: &TableWidgets,
    view: TableView,
    key: &str,
    can_edit: bool,
    cx: &mut Context<AppState>,
) -> AnyElement {
    // Each engine draws its own views of its own properties.
    let props = match &tab.props {
        Some(Ok(props)) => match &**props {
            kubiq_db::admin::TableProps::Pg(props) => props,
            kubiq_db::admin::TableProps::Ms(props) => {
                let edit = Edit {
                    tab,
                    key,
                    can_edit: can_edit && !tab.batch_applying(),
                };
                return super::ms_props::render(props, &edit, widgets, view, cx);
            }
        },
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
    // The batch's statements are `ALTER TABLE` and `COMMENT ON TABLE`: on a view, a materialized
    // view or a foreign table only the grants edit.
    let table = matches!(props.general.relkind, 'r' | 'p');
    let edit = Edit {
        tab,
        key,
        can_edit: can_edit && !tab.batch_applying() && (table || view == TableView::Privileges),
    };
    match view {
        TableView::Data | TableView::General => scroller(key, general(props, &edit, widgets, cx)),
        TableView::Columns => columns(props, &edit, cx),
        TableView::Constraints => constraints(props, &edit, cx),
        TableView::Indexes => indexes(props, &edit, cx),
        TableView::Privileges => privileges(props, &edit, cx),
        TableView::Statistics => scroller(key, statistics(props)),
        TableView::Sql => sql(&props.ddl, key, cx),
    }
}

/// What every editable view reads.
pub(super) struct Edit<'a> {
    pub tab: &'a DbTableTab,
    pub key: &'a str,
    pub can_edit: bool,
}

/// A view that scrolls as one column.
pub(super) fn scroller(key: &str, body: Div) -> AnyElement {
    crate::ui::kit::scroll_area(
        div()
            .id(eid("db-tbl-props-body", key))
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .p_4()
            .child(body),
    )
    .into_any_element()
}

/// A row's action that calls `f` with the tab's key and `name`.
pub(super) fn named<F>(
    cx: &mut Context<AppState>,
    key: &str,
    name: &str,
    f: F,
) -> impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static
where
    F: Fn(&mut AppState, &str, &str, &mut gpui::Window, &mut Context<AppState>) + 'static,
{
    let (key, name) = (key.to_string(), name.to_string());
    cx.listener(move |this, _: &gpui::ClickEvent, window, cx| f(this, &key, &name, window, cx))
}

// ── General ─────────────────────────────────────────────────────────

/// One label and value row of the General view.
pub(super) fn labelled(label: &'static str, value: AnyElement) -> AnyElement {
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
        .child(div().flex_1().min_w(px(0.)).child(value))
        .into_any_element()
}

/// A read-only value in the field shape. `dirty` draws it as a pending value: bold, accent.
pub(super) fn value_box(id: ElementId, value: String, dirty: bool) -> Div {
    field(
        if dirty {
            theme::accent()
        } else {
            theme::border()
        },
        false,
    )
    .h(px(theme::scaled(ROW_HEIGHT)))
    .px_2()
    .child(
        elided(
            id,
            value,
            if dirty {
                theme::accent()
            } else {
                theme::text()
            },
            theme::font(Family::Chrome, Role::Body),
        )
        .when(dirty, |this| this.font_weight(FontWeight::BOLD)),
    )
}

/// A text field of the General view, bold while its value is pending.
pub(super) fn text_box(
    input: &gpui::Entity<gpui_component::input::InputState>,
    dirty: bool,
) -> AnyElement {
    field(
        if dirty {
            theme::accent()
        } else {
            theme::border()
        },
        false,
    )
    .h(px(theme::scaled(ROW_HEIGHT)))
    .px_2()
    .when(dirty, |this| {
        this.font_weight(FontWeight::BOLD)
            .text_color(theme::accent())
    })
    .child(
        Input::new(input)
            .appearance(false)
            .text_size(theme::font(Family::Chrome, Role::Body)),
    )
    .into_any_element()
}

fn general(
    props: &TableProps,
    edit: &Edit,
    widgets: &TableWidgets,
    cx: &mut Context<AppState>,
) -> Div {
    let g = &props.general;
    let batch = edit.tab.batch.pg();
    let key = edit.key;
    let owner = match batch.get(&Slot::Owner) {
        Some(PgChange::SetOwner { owner, .. }) => owner.clone(),
        _ => g.owner.clone(),
    };
    let tablespace = match batch.get(&Slot::Tablespace) {
        Some(PgChange::SetTablespace { tablespace, .. }) => tablespace.clone(),
        _ => g.tablespace.clone(),
    }
    .unwrap_or_else(|| "pg_default".into());

    let mut rows: Vec<AnyElement> = Vec::new();
    let inputs = widgets.general.as_ref().filter(|_| edit.can_edit);
    match inputs {
        Some(inputs) => {
            rows.push(labelled(
                "Name",
                text_box(&inputs.name, batch.has(&Slot::TableName)),
            ));
        }
        None => rows.push(labelled(
            "Name",
            value_box(
                "db-tbl-general-name".into(),
                batch.renamed_to().unwrap_or(&g.name).to_string(),
                batch.has(&Slot::TableName),
            )
            .into_any_element(),
        )),
    }
    rows.push(labelled(
        "Schema",
        value_box("db-tbl-general-schema".into(), g.schema.clone(), false).into_any_element(),
    ));
    // Owner and Tablespace: a choice list when the tab can edit.
    let menu = |menu: PropsMenu,
                id: &'static str,
                current: String,
                items: Vec<String>,
                dirty: bool,
                cx: &mut Context<AppState>|
     -> AnyElement {
        if !edit.can_edit || items.is_empty() {
            return value_box(id.into(), current, dirty).into_any_element();
        }
        let entity = cx.entity();
        let (toggle, pick, dismiss) = (key.to_string(), key.to_string(), key.to_string());
        let mut picker = Picker::new(eid(id, key), current.clone())
            .style(PickerStyle::Field)
            .items(items.iter())
            .open(edit.tab.props_menu == Some(menu))
            .on_toggle(crate::ui::handler(&entity, move |this, _, cx| {
                this.db_props_toggle_menu(&toggle, menu, cx)
            }))
            .on_pick(indexed(&entity, move |this, index, _, cx| {
                this.db_props_pick(&pick, menu, index, cx)
            }))
            .on_dismiss(crate::ui::handler(&entity, move |this, _, cx| {
                this.db_props_close_menu(&dismiss, cx)
            }));
        if let Some(at) = items.iter().position(|item| *item == current) {
            picker = picker.selected(at);
        }
        div()
            .when(dirty, |this| {
                this.font_weight(FontWeight::BOLD)
                    .border_l(px(theme::accent_edge()))
                    .border_color(theme::accent())
            })
            .child(picker)
            .into_any_element()
    };
    rows.push(labelled(
        "Owner",
        menu(
            PropsMenu::Owner,
            "db-tbl-general-owner",
            owner,
            g.roles.clone(),
            batch.has(&Slot::Owner),
            cx,
        ),
    ));
    let mut spaces = vec!["pg_default".to_string()];
    spaces.extend(g.tablespaces.iter().filter(|t| *t != "pg_default").cloned());
    rows.push(labelled(
        "Tablespace",
        menu(
            PropsMenu::Tablespace,
            "db-tbl-general-tablespace",
            tablespace,
            spaces,
            batch.has(&Slot::Tablespace),
            cx,
        ),
    ));
    match inputs {
        Some(inputs) => rows.push(labelled(
            "Comment",
            text_box(&inputs.comment, batch.has(&Slot::TableComment)),
        )),
        None => rows.push(labelled(
            "Comment",
            value_box(
                "db-tbl-general-comment".into(),
                g.comment.clone().unwrap_or_default(),
                false,
            )
            .into_any_element(),
        )),
    }

    let mut facts: Vec<(&str, String)> = vec![("Kind", relkind(g.relkind))];
    match g.persistence {
        'u' => facts.push(("Persistence", "Unlogged".into())),
        't' => facts.push(("Persistence", "Temporary".into())),
        _ => {}
    }
    if g.row_security {
        let rls = if g.force_row_security {
            "On, forced for the owner"
        } else {
            "On"
        };
        facts.push(("Row security", rls.into()));
    }
    if !g.options.is_empty() {
        facts.push(("Options", g.options.join(", ")));
    }
    if !g.inherits.is_empty() {
        facts.push(("Inherits", g.inherits.join(", ")));
    }
    if let Some(partition_key) = &g.partition_key {
        facts.push(("Partition key", partition_key.clone()));
    }
    if let Some(bound) = &g.partition_bound {
        facts.push(("Partition bound", bound.clone()));
    }
    for (ix, (label, value)) in facts.into_iter().enumerate() {
        rows.push(labelled(
            label,
            value_box(("db-tbl-general", ix).into(), value, false).into_any_element(),
        ));
    }
    div()
        .flex()
        .flex_col()
        .gap_2()
        .max_w(px(theme::scaled(FORM_MAX)))
        .children(rows)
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
pub(super) type Column = (&'static str, Option<f32>);

/// One line of a list: its cells, which of them are pending (bold), the row's mark and its
/// actions.
pub(super) struct GridRow {
    pub cells: Vec<String>,
    pub dirty: Vec<bool>,
    pub mark: RowMark,
    pub actions: Vec<AnyElement>,
}

impl GridRow {
    pub(super) fn plain(cells: Vec<String>) -> Self {
        Self {
            dirty: vec![false; cells.len()],
            cells,
            mark: RowMark::Clean,
            actions: Vec::new(),
        }
    }
}

/// A compact grid: an optional bar with the view's Add, a header, then one line per row, each cell
/// elided with its whole text as a tooltip. A pending row is tinted the way the data grid tints
/// one; a pending cell is bold.
pub(super) fn grid(
    id: &'static str,
    key: &str,
    columns: &[Column],
    rows: Vec<GridRow>,
    add: Option<AnyElement>,
) -> AnyElement {
    let with_actions = add.is_some();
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
    let actions_cell = || {
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .flex_none()
            .w(px(theme::scaled(ACTIONS_WIDTH)))
    };
    let header = line()
        .bg(theme::surface())
        .children(
            columns
                .iter()
                .map(|(label, width)| cell(*width).child(section_label(label))),
        )
        .when(with_actions, |this| this.child(actions_cell()));
    let empty = rows.is_empty();
    let body = rows.into_iter().enumerate().map(|(r, row)| {
        let line = match row.mark {
            RowMark::Clean => line(),
            RowMark::Edited => line().bg(theme::db_row_edited()),
            RowMark::Inserted => line().bg(theme::db_row_inserted()),
            RowMark::Deleted => line().bg(theme::db_row_deleted()).line_through(),
        };
        let deleted = row.mark == RowMark::Deleted;
        line.children(row.cells.into_iter().enumerate().map(|(c, text)| {
            let width = columns.get(c).and_then(|(_, width)| *width);
            let dirty = row.dirty.get(c).copied().unwrap_or(false);
            let colour = if deleted {
                theme::text_faint()
            } else if dirty {
                theme::accent()
            } else {
                theme::text()
            };
            cell(width).child(
                elided(
                    ElementId::Name(format!("{id}:{r}:{c}").into()),
                    text,
                    colour,
                    theme::font(Family::Chrome, Role::Label),
                )
                .font_family(theme::MONO_FONT)
                .when(dirty, |this| this.font_weight(FontWeight::BOLD)),
            )
        }))
        .when(with_actions, |this| {
            this.child(actions_cell().children(row.actions))
        })
    });
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.))
        .children(add.map(|add| bar().child(add)))
        .child(crate::ui::kit::scroll_area(
            div()
                .id(eid(id, key))
                .flex()
                .flex_col()
                .flex_1()
                .min_h(px(0.))
                .overflow_y_scroll()
                .child(header)
                .children(body)
                .when(empty, |this| this.child(note("None", theme::text_faint()))),
        ))
        .into_any_element()
}

/// The view's Add button, when the tab can edit.
pub(super) fn add_button(
    edit: &Edit,
    id: &'static str,
    label: &'static str,
    kind: DialogKind,
    cx: &mut Context<AppState>,
) -> Option<AnyElement> {
    edit.can_edit.then(|| {
        let key = edit.key.to_string();
        primary_button(
            eid(id, edit.key),
            Some(IconName::Plus),
            label,
            cx.listener(move |this, _: &gpui::ClickEvent, window, cx| {
                this.db_props_open_dialog(&key, kind.clone(), window, cx)
            }),
        )
        .into_any_element()
    })
}

/// A drop that toggles: the row's Delete, or Undo on a row already marked, with the Cascade box
/// beside it while the drop is pending.
#[allow(clippy::too_many_arguments)]
pub(super) fn drop_actions(
    edit: &Edit,
    id: &'static str,
    name: &str,
    what: &'static str,
    marked: Option<bool>,
    cascade_of: Option<bool>,
    toggle: fn(&mut AppState, &str, &str, &mut gpui::Window, &mut Context<AppState>),
    cx: &mut Context<AppState>,
) -> Vec<AnyElement> {
    let mut out = Vec::new();
    let button = match marked {
        Some(_) => icon_button_if(
            ElementId::Name(format!("{id}-undo:{}:{name}", edit.key).into()),
            IconName::Undo,
            format!("Keep the {what}"),
            edit.can_edit,
            named(cx, edit.key, name, toggle),
        )
        .into_any_element(),
        None => row_action(
            ElementId::Name(format!("{id}-drop:{}:{name}", edit.key).into()),
            RowAction::Delete,
            named(cx, edit.key, name, toggle),
        )
        .tip(format!("Drop the {what}"))
        .enabled(edit.can_edit)
        .into_any_element(),
    };
    out.push(button);
    if let (Some(cascade), Some(column)) = (marked, cascade_of) {
        let (key, name) = (edit.key.to_string(), name.to_string());
        out.push(
            check_label(
                ElementId::Name(format!("{id}-cascade:{key}:{name}").into()),
                "Cascade",
                cascade,
                edit.can_edit,
                cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                    this.db_props_toggle_cascade(&key, (column, name.clone()), cx)
                }),
            )
            .into_any_element(),
        );
    }
    out
}

/// The × of a row the batch adds: it takes the pending change back.
fn remove_new(edit: &Edit, id: &'static str, slot: Slot, cx: &mut Context<AppState>) -> AnyElement {
    let key = edit.key.to_string();
    icon_button_if(
        ElementId::Name(format!("{id}-remove:{key}:{slot:?}").into()),
        IconName::Close,
        "Remove the pending addition",
        edit.can_edit,
        cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
            this.db_props_remove_slot(&key, slot.clone(), cx)
        }),
    )
    .into_any_element()
}

fn columns(props: &TableProps, edit: &Edit, cx: &mut Context<AppState>) -> AnyElement {
    let batch = edit.tab.batch.pg();
    let mut rows: Vec<GridRow> = props
        .columns
        .iter()
        .map(|column| {
            let original = column_def(column);
            let view = batch.column_view(&original);
            let dropped = match batch.get(&Slot::DropColumn(column.name.clone())) {
                Some(PgChange::DropColumn { cascade, .. }) => Some(*cascade),
                _ => None,
            };
            let mut name = view.name.clone();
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
                (None, false) => view.default.clone().unwrap_or_default(),
            };
            let dirty = vec![
                view.name != original.name,
                view.data_type != original.data_type,
                view.not_null != original.not_null,
                view.default != original.default,
                view.comment != original.comment,
            ];
            let mark = if dropped.is_some() {
                RowMark::Deleted
            } else if dirty.iter().any(|d| *d) {
                RowMark::Edited
            } else {
                RowMark::Clean
            };
            let mut actions = Vec::new();
            if dropped.is_none() {
                let kind = DialogKind::EditColumn(column.name.clone());
                let key = edit.key.to_string();
                actions.push(
                    row_action(
                        ElementId::Name(format!("db-col-edit:{key}:{}", column.name).into()),
                        RowAction::Edit,
                        cx.listener(move |this, _: &gpui::ClickEvent, window, cx| {
                            this.db_props_open_dialog(&key, kind.clone(), window, cx)
                        }),
                    )
                    .tip("Edit the column")
                    .enabled(edit.can_edit)
                    .into_any_element(),
                );
            }
            actions.extend(drop_actions(
                edit,
                "db-col",
                &column.name,
                "column",
                dropped,
                Some(true),
                |this, key, name, _, cx| this.db_props_toggle_drop_column(key, name, cx),
                cx,
            ));
            GridRow {
                cells: vec![
                    name,
                    view.data_type.clone(),
                    if view.not_null { "not null" } else { "null" }.to_string(),
                    default,
                    view.comment.clone().unwrap_or_default(),
                ],
                dirty,
                mark,
                actions,
            }
        })
        .collect();
    for column in batch.added_columns() {
        let kind = DialogKind::EditNewColumn(column.name.clone());
        let key = edit.key.to_string();
        let edit_button = row_action(
            ElementId::Name(format!("db-col-edit-new:{key}:{}", column.name).into()),
            RowAction::Edit,
            cx.listener(move |this, _: &gpui::ClickEvent, window, cx| {
                this.db_props_open_dialog(&key, kind.clone(), window, cx)
            }),
        )
        .tip("Edit the new column")
        .enabled(edit.can_edit)
        .into_any_element();
        let cells = vec![
            column.name.clone(),
            column.data_type.clone(),
            if column.not_null { "not null" } else { "null" }.to_string(),
            column.default.clone().unwrap_or_default(),
            column.comment.clone().unwrap_or_default(),
        ];
        rows.push(GridRow {
            dirty: vec![true; cells.len()],
            cells,
            mark: RowMark::Inserted,
            actions: vec![
                edit_button,
                remove_new(edit, "db-col", Slot::AddColumn(column.name.clone()), cx),
            ],
        });
    }
    let add = add_button(edit, "db-col-add", "Add column", DialogKind::AddColumn, cx);
    grid(
        "db-tbl-columns",
        edit.key,
        &[
            ("Name", Some(160.)),
            ("Type", Some(150.)),
            ("Nullable", Some(70.)),
            ("Default", Some(220.)),
            ("Comment", None),
        ],
        rows,
        add,
    )
}

fn constraints(props: &TableProps, edit: &Edit, cx: &mut Context<AppState>) -> AnyElement {
    let batch = edit.tab.batch.pg();
    let mut rows: Vec<GridRow> = props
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
            let dropped = match batch.get(&Slot::DropConstraint(constraint.name.clone())) {
                Some(PgChange::DropConstraint { cascade, .. }) => Some(*cascade),
                _ => None,
            };
            let mut row = GridRow::plain(vec![
                constraint.name.clone(),
                kind,
                constraint.definition.clone(),
            ]);
            if dropped.is_some() {
                row.mark = RowMark::Deleted;
            }
            row.actions = drop_actions(
                edit,
                "db-con",
                &constraint.name,
                "constraint",
                dropped,
                Some(false),
                |this, key, name, _, cx| this.db_props_toggle_drop_constraint(key, name, cx),
                cx,
            );
            row
        })
        .collect();
    for change in batch.changes() {
        if let PgChange::AddConstraint {
            name, definition, ..
        } = change
        {
            let mut row = GridRow::plain(vec![
                name.clone().unwrap_or_default(),
                "new".to_string(),
                definition.clone(),
            ]);
            row.dirty = vec![true; 3];
            row.mark = RowMark::Inserted;
            row.actions = vec![remove_new(edit, "db-con", slot(change), cx)];
            rows.push(row);
        }
    }
    let add = add_button(
        edit,
        "db-con-add",
        "Add constraint",
        DialogKind::AddConstraint,
        cx,
    );
    grid(
        "db-tbl-constraints",
        edit.key,
        &[
            ("Name", Some(200.)),
            ("Kind", Some(150.)),
            ("Definition", None),
        ],
        rows,
        add,
    )
}

fn indexes(props: &TableProps, edit: &Edit, cx: &mut Context<AppState>) -> AnyElement {
    let batch = edit.tab.batch.pg();
    let mut rows: Vec<GridRow> = props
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
            let dropped = batch
                .has(&Slot::DropIndex(index.name.clone()))
                .then_some(false);
            let mut row = GridRow::plain(vec![
                index.name.clone(),
                kind,
                bytes(index.size_bytes),
                index.scans.map(|n| n.to_string()).unwrap_or_default(),
                index.definition.clone(),
            ]);
            if dropped.is_some() {
                row.mark = RowMark::Deleted;
            }
            // An index a constraint owns goes with the constraint.
            if !index.constraint {
                row.actions = drop_actions(
                    edit,
                    "db-idx",
                    &index.name,
                    "index",
                    dropped,
                    None,
                    |this, key, name, _, cx| this.db_props_toggle_drop_index(key, name, cx),
                    cx,
                );
            }
            row
        })
        .collect();
    for change in batch.changes() {
        if let PgChange::CreateIndex { index, .. } = change {
            let mut kind = index.method.clone().unwrap_or_else(|| "btree".into());
            if index.unique {
                kind.push_str(", unique");
            }
            let mut definition = format!("({})", index.columns.join(", "));
            if let Some(predicate) = &index.predicate {
                definition.push_str(&format!(" WHERE {predicate}"));
            }
            let mut row = GridRow::plain(vec![
                index.name.clone().unwrap_or_default(),
                kind,
                String::new(),
                String::new(),
                definition,
            ]);
            row.dirty = vec![true; 5];
            row.mark = RowMark::Inserted;
            row.actions = vec![remove_new(edit, "db-idx", slot(change), cx)];
            rows.push(row);
        }
    }
    let add = add_button(edit, "db-idx-add", "Add index", DialogKind::AddIndex, cx);
    grid(
        "db-tbl-indexes",
        edit.key,
        &[
            ("Name", Some(200.)),
            ("Method", Some(130.)),
            ("Size", Some(80.)),
            ("Index scans", Some(90.)),
            ("Definition", None),
        ],
        rows,
        add,
    )
}

/// One row per grantee, with one box per privilege and one for the grant option. A grantee that
/// holds grants from several grantors is one row: the union of its privileges. A box whose value
/// is pending sits on the edited tint. The grant option can be given here, not taken off.
fn privileges(props: &TableProps, edit: &Edit, cx: &mut Context<AppState>) -> AnyElement {
    let batch = edit.tab.batch.pg();
    let held_names = catalog_grantees(props);
    let several_grantors = held_names.iter().any(|g| held(props, g).grantors.len() > 1);
    let mut grantees: Vec<String> = held_names.iter().map(|g| g.to_string()).collect();
    grantees.extend(
        batch
            .new_grantees(&held_names)
            .into_iter()
            .map(str::to_string),
    );
    let cell = |width: f32| {
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .w(px(theme::scaled(width)))
            .h_full()
    };
    let line = || {
        div()
            .flex()
            .flex_row()
            .flex_none()
            .items_center()
            .gap_1()
            .px_3()
            .h(px(theme::scaled(ROW_HEIGHT)))
            .border_b(px(theme::hairline()))
            .border_color(theme::border())
    };
    let name_cell = || {
        div()
            .flex()
            .items_center()
            .min_w(px(0.))
            .overflow_hidden()
            .w(px(theme::scaled(160.)))
            .flex_none()
    };
    let set = table_privileges(props.general.maintain);
    let header = line()
        .bg(theme::surface())
        .child(name_cell().child(section_label("Role")))
        .children(set.iter().map(|k| cell(PRIV_WIDTH).child(section_label(k))))
        .child(cell(PRIV_WIDTH).child(section_label("Grant option")))
        .child(div().flex_1().min_w(px(0.)).child(section_label("Grantor")));
    let reason = "The tab is read-only";
    let body: Vec<AnyElement> = grantees
        .into_iter()
        .enumerate()
        .map(|(r, grantee)| {
            let held = held(props, &grantee);
            let option = held.option_all();
            let grantor = held.grantors.join(", ");
            let have = held.privileges;
            let (wanted, pending_option) = batch.privileges_view(&grantee, &have);
            let with_grant = option || pending_option;
            let boxes = set.iter().enumerate().map(|(i, keyword)| {
                let on = wanted.iter().any(|p| p == keyword);
                let changed = on != have.iter().any(|p| p == keyword);
                let (key, g) = (edit.key.to_string(), grantee.clone());
                cell(PRIV_WIDTH)
                    .when(changed, |this| this.bg(theme::db_row_edited()))
                    .child(
                        check_box_if(
                            ElementId::Name(format!("db-priv:{}:{r}:{i}", edit.key).into()),
                            on,
                            edit.can_edit,
                            reason,
                            cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                                this.db_props_toggle_privilege(&key, &g, Some(i), cx)
                            }),
                        )
                        .tooltip({
                            let tip: SharedString = format!("{keyword} for {grantee}").into();
                            move |window, cx| {
                                gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
                            }
                        }),
                    )
            });
            let (key, g) = (edit.key.to_string(), grantee.clone());
            let option_box = check_box_if(
                ElementId::Name(format!("db-priv-opt:{}:{r}", edit.key).into()),
                with_grant,
                edit.can_edit && !option,
                if option {
                    "Revoke a privilege to take its grant option off"
                } else {
                    reason
                },
                cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                    this.db_props_toggle_privilege(&key, &g, None, cx)
                }),
            );
            let mark = if have.is_empty() {
                RowMark::Inserted
            } else if wanted != have || pending_option {
                RowMark::Edited
            } else {
                RowMark::Clean
            };
            let row = line();
            let row = match mark {
                RowMark::Inserted => row.bg(theme::db_row_inserted()),
                _ => row,
            };
            row.child(
                name_cell().child(
                    elided(
                        ElementId::Name(format!("db-priv-role:{r}").into()),
                        grantee.clone(),
                        theme::text(),
                        theme::font(Family::Chrome, Role::Label),
                    )
                    .font_family(theme::MONO_FONT)
                    .when(mark != RowMark::Clean, |this| {
                        this.font_weight(FontWeight::BOLD)
                    }),
                ),
            )
            .children(boxes)
            .child(
                cell(PRIV_WIDTH)
                    .when(pending_option, |this| this.bg(theme::db_row_edited()))
                    .child(option_box),
            )
            .child(div().flex_1().min_w(px(0.)).child(muted(grantor)))
            .into_any_element()
        })
        .collect();
    let empty = body.is_empty();
    let add = add_button(edit, "db-priv-add", "Grant", DialogKind::Grant, cx);
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.))
        .children(add.map(|add| bar().child(add)))
        .when(several_grantors, |this| {
            this.child(note_strip(
                "db-priv-grantors",
                theme::text_muted(),
                "A role holds grants from more than one grantor. A revoke removes only the \
                 grants of the role that runs it."
                    .to_string(),
            ))
        })
        .child(crate::ui::kit::scroll_area(
            div()
                .id(eid("db-tbl-privileges", edit.key))
                .flex()
                .flex_col()
                .flex_1()
                .min_h(px(0.))
                .overflow_y_scroll()
                .child(header)
                .children(body)
                .when(empty, |this| this.child(note("None", theme::text_faint()))),
        ))
        .into_any_element()
}

/// A size as `412 MB`.
pub(super) fn bytes(size: i64) -> String {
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

/// The reverse-engineered DDL, with Copy and *Open in SQL editor*.
pub(super) fn sql(ddl: &str, key: &str, cx: &mut Context<AppState>) -> AnyElement {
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
    let longest = ddl.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(longest.max(2) + 1);
    let source = format!("{fence}sql\n{ddl}\n{fence}\n");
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
                .when(ddl.is_empty(), |this| {
                    this.child(note("No DDL", theme::text_faint()))
                })
                .when(!ddl.is_empty(), |this| {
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
