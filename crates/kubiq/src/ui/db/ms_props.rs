//! The property views of a SQL Server table tab: the SQL Server fields of each view, drawn with
//! the PostgreSQL views' kit ([`super::table_props`]).
//!
//! General shows the schema, the name, the owner, the filegroup or partition scheme, the
//! description and the table's facts (temporal, memory-optimized, graph, compression, lock
//! escalation, dates). Columns shows the type, the nullability, the default and the details
//! (identity, computed, persisted, collation, sparse, masking, period). Constraints marks an
//! untrusted or disabled constraint and offers Check. Indexes shows the key and included columns,
//! the filter, the pages and the usage counts. Permissions is a grid of principals by
//! permissions: a cell cycles none, Grant, With grant, Deny. Statistics shows the space and rows,
//! then the statistics objects. SQL is the scripted DDL.
//!
//! On a tab that can edit, the Name, Owner and Description edit in place, the rows carry Edit,
//! Rename and Drop, each list has its Add, and a Permissions cell edits on a click. Every edit is
//! a pending [`MsChange`] of the tab's SQL Server batch; every gesture is a method of
//! [`AppState`] in `app/db/ms_props.rs`.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Context, Div, ElementId, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, div, px,
};
use gpui_component::IconName;
use kubiq_db::mssql::change::MsChange;
use kubiq_db::mssql::{MsConstraintKind, MsGrantState, TABLE_PERMISSIONS, TableProps};

use crate::app::AppState;
use crate::state::db::ms_changes::{self, MsSlot};
use crate::state::db::pending::RowMark;
use crate::state::db::table::{DialogKind, PropsMenu, TableView};
use crate::theme::{self, Family, Role};
use crate::ui::indexed;
use crate::ui::kit::{
    Picker, PickerStyle, RowAction, elided, icon_button_if, mono, row_action, section_label,
};
use crate::ui::viewer::note;

use super::table_props::{
    Edit, FORM_MAX, GridRow, PRIV_WIDTH, ROW_HEIGHT, add_button, bytes, drop_actions, grid,
    labelled, named, scroller, sql, text_box, value_box,
};
use super::{TableWidgets, bar, eid, muted, strip as note_strip};

/// The body of a property view of a SQL Server table.
pub(super) fn render(
    props: &TableProps,
    edit: &Edit,
    widgets: &TableWidgets,
    view: TableView,
    cx: &mut Context<AppState>,
) -> AnyElement {
    match view {
        TableView::Data | TableView::General => {
            scroller(edit.key, general(props, edit, widgets, cx))
        }
        TableView::Columns => columns(props, edit, cx),
        TableView::Constraints => constraints(props, edit, cx),
        TableView::Indexes => indexes(props, edit, cx),
        TableView::Privileges => permissions(props, edit, cx),
        TableView::Statistics => statistics(props, edit.key),
        TableView::Sql => sql(&props.ddl, edit.key, cx),
    }
}

/// The × of a row the batch adds: it takes the pending change back.
fn remove_new(
    edit: &Edit,
    id: &'static str,
    slot: MsSlot,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let key = edit.key.to_string();
    icon_button_if(
        ElementId::Name(format!("{id}-remove:{key}:{slot:?}").into()),
        IconName::Close,
        "Remove the pending addition",
        edit.can_edit,
        cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
            this.db_ms_props_remove_slot(&key, slot.clone(), cx)
        }),
    )
    .into_any_element()
}

/// A row's Edit (or Rename) that opens a dialog.
fn edit_action(
    edit: &Edit,
    id: String,
    tip: &'static str,
    kind: DialogKind,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let key = edit.key.to_string();
    row_action(
        ElementId::Name(id.into()),
        RowAction::Edit,
        cx.listener(move |this, _: &gpui::ClickEvent, window, cx| {
            this.db_props_open_dialog(&key, kind.clone(), window, cx)
        }),
    )
    .tip(tip)
    .enabled(edit.can_edit)
    .into_any_element()
}

// ── General ─────────────────────────────────────────────────────────

fn general(
    props: &TableProps,
    edit: &Edit,
    widgets: &TableWidgets,
    cx: &mut Context<AppState>,
) -> Div {
    let g = &props.general;
    let batch = edit.tab.batch.ms();
    let key = edit.key;
    let schema_owner = format!("Schema owner ({})", g.schema_owner);
    let owner = match batch.get(&MsSlot::Owner) {
        Some(MsChange::SetOwner { owner, .. }) => owner.clone(),
        _ => g.owner.clone(),
    };
    let owner_label = owner.clone().unwrap_or_else(|| schema_owner.clone());

    let mut rows: Vec<AnyElement> = Vec::new();
    let inputs = widgets.general.as_ref().filter(|_| edit.can_edit);
    rows.push(labelled(
        "Name",
        match inputs {
            Some(inputs) => text_box(&inputs.name, batch.has(&MsSlot::TableName)),
            None => value_box(
                "db-ms-general-name".into(),
                batch.renamed_to().unwrap_or(&g.name).to_string(),
                batch.has(&MsSlot::TableName),
            )
            .into_any_element(),
        },
    ));
    rows.push(labelled(
        "Schema",
        value_box("db-ms-general-schema".into(), g.schema.clone(), false).into_any_element(),
    ));
    // Owner: item 0 is the schema's owner, then every principal
    let mut items = vec![schema_owner];
    items.extend(g.principals.iter().cloned());
    let dirty = batch.has(&MsSlot::Owner);
    let owner_control = if edit.can_edit {
        let entity = cx.entity();
        let (toggle, pick, dismiss) = (key.to_string(), key.to_string(), key.to_string());
        let selected = owner
            .as_ref()
            .and_then(|o| g.principals.iter().position(|p| p == o).map(|at| at + 1))
            .unwrap_or(0);
        let picker = Picker::new(eid("db-ms-general-owner", key), owner_label)
            .style(PickerStyle::Field)
            .items(items.iter())
            .selected(selected)
            .open(edit.tab.props_menu == Some(PropsMenu::Owner))
            .on_toggle(crate::ui::handler(&entity, move |this, _, cx| {
                this.db_props_toggle_menu(&toggle, PropsMenu::Owner, cx)
            }))
            .on_pick(indexed(&entity, move |this, index, _, cx| {
                this.db_props_pick(&pick, PropsMenu::Owner, index, cx)
            }))
            .on_dismiss(crate::ui::handler(&entity, move |this, _, cx| {
                this.db_props_close_menu(&dismiss, cx)
            }));
        div()
            .when(dirty, |this| {
                this.font_weight(FontWeight::BOLD)
                    .border_l(px(theme::accent_edge()))
                    .border_color(theme::accent())
            })
            .child(picker)
            .into_any_element()
    } else {
        value_box("db-ms-general-owner".into(), owner_label, dirty).into_any_element()
    };
    rows.push(labelled("Owner", owner_control));
    let storage = match (&g.filegroup, &g.partition_scheme) {
        (_, Some(scheme)) => match &g.partition_column {
            Some(column) => format!("{scheme} ({column})"),
            None => scheme.clone(),
        },
        (Some(filegroup), None) => filegroup.clone(),
        (None, None) => String::new(),
    };
    rows.push(labelled(
        if g.partition_scheme.is_some() {
            "Partition scheme"
        } else {
            "Filegroup"
        },
        value_box("db-ms-general-storage".into(), storage, false).into_any_element(),
    ));
    rows.push(labelled(
        "Description",
        match inputs {
            Some(inputs) => text_box(&inputs.comment, batch.has(&MsSlot::TableComment)),
            None => value_box(
                "db-ms-general-comment".into(),
                g.comment.clone().unwrap_or_default(),
                false,
            )
            .into_any_element(),
        },
    ));

    let mut facts: Vec<(&'static str, String)> = vec![("Database", g.database.clone())];
    match g.temporal_type {
        2 => facts.push((
            "Temporal",
            match &g.history_table {
                Some(history) => format!("System-versioned, history in {history}"),
                None => "System-versioned".into(),
            },
        )),
        1 => facts.push(("Temporal", "History table".into())),
        _ => {}
    }
    if let Some((start, end)) = &g.period {
        facts.push(("Period", format!("{start}, {end}")));
    }
    if g.memory_optimized {
        let durability = g.durability.clone().unwrap_or_default();
        facts.push(("Memory-optimized", durability));
    }
    if g.is_node {
        facts.push(("Graph", "Node table".into()));
    }
    if g.is_edge {
        facts.push(("Graph", "Edge table".into()));
    }
    if let Some(lob) = &g.lob_filegroup {
        facts.push(("LOB filegroup", lob.clone()));
    }
    if let Some(compression) = &g.compression {
        facts.push(("Compression", compression.clone()));
    }
    facts.push(("Lock escalation", g.lock_escalation.clone()));
    facts.push(("Created", g.created.clone()));
    facts.push(("Modified", g.modified.clone()));
    for (ix, (label, value)) in facts.into_iter().enumerate() {
        rows.push(labelled(
            label,
            value_box(("db-ms-general", ix).into(), value, false).into_any_element(),
        ));
    }
    div()
        .flex()
        .flex_col()
        .gap_2()
        .max_w(px(theme::scaled(FORM_MAX)))
        .children(rows)
}

// ── Columns ─────────────────────────────────────────────────────────

/// The details cell of a column: identity, computed, collation and the other flags.
fn details(
    identity: Option<String>,
    computed: Option<(&str, bool)>,
    collation: Option<&str>,
    sparse: bool,
    extra: &[&str],
) -> String {
    let mut out: Vec<String> = Vec::new();
    if let Some(identity) = identity {
        out.push(format!("IDENTITY({identity})"));
    }
    if let Some((expression, persisted)) = computed {
        out.push(format!(
            "AS {expression}{}",
            if persisted { " PERSISTED" } else { "" }
        ));
    }
    if let Some(collation) = collation {
        out.push(format!("COLLATE {collation}"));
    }
    if sparse {
        out.push("SPARSE".into());
    }
    out.extend(extra.iter().map(|e| e.to_string()));
    out.join(", ")
}

fn columns(props: &TableProps, edit: &Edit, cx: &mut Context<AppState>) -> AnyElement {
    let batch = edit.tab.batch.ms();
    let mut rows: Vec<GridRow> = props
        .columns
        .iter()
        .map(|column| {
            let original = ms_changes::MsColumnForm::of(column);
            let view = ms_changes::column_view(batch, column);
            let dropped = batch
                .has(&MsSlot::DropColumn(column.name.clone()))
                .then_some(false);
            let mut name = view.name.clone();
            if column.primary_key {
                name.push_str(" (PK)");
            }
            let mut extra: Vec<&str> = Vec::new();
            if column.rowguid {
                extra.push("ROWGUIDCOL");
            }
            if let Some(masking) = &column.masking {
                extra.push(masking.as_str());
            }
            if let Some(period) = &column.generated_always {
                extra.push(period.as_str());
            }
            if column.hidden {
                extra.push("HIDDEN");
            }
            let identity = column
                .identity
                .as_ref()
                .map(|i| format!("{},{}", i.seed, i.increment));
            let computed = column.computed.as_deref().map(|c| (c, column.persisted));
            let dirty = vec![
                view.name != original.name,
                view.data_type != original.data_type,
                view.not_null != original.not_null,
                view.default != original.default,
                view.collation != original.collation,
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
                actions.push(edit_action(
                    edit,
                    format!("db-ms-col-edit:{}:{}", edit.key, column.name),
                    "Edit the column",
                    DialogKind::EditColumn(column.name.clone()),
                    cx,
                ));
            }
            actions.extend(drop_actions(
                edit,
                "db-ms-col",
                &column.name,
                "column",
                dropped,
                None,
                |this, key, name, _, cx| this.db_ms_props_toggle_drop_column(key, name, cx),
                cx,
            ));
            GridRow {
                cells: vec![
                    name,
                    view.data_type.clone(),
                    if view.not_null { "not null" } else { "null" }.to_string(),
                    view.default.clone().unwrap_or_default(),
                    details(
                        identity,
                        computed,
                        view.collation.as_deref(),
                        column.sparse,
                        &extra,
                    ),
                    view.comment.clone().unwrap_or_default(),
                ],
                dirty,
                mark,
                actions,
            }
        })
        .collect();
    for column in ms_changes::added_columns(batch) {
        let identity = column
            .identity
            .map(|i| format!("{},{}", i.seed, i.increment));
        let computed = column.computed.as_deref().map(|c| (c, column.persisted));
        let cells = vec![
            column.name.clone(),
            column.data_type.clone(),
            if column.not_null { "not null" } else { "null" }.to_string(),
            column.default.clone().unwrap_or_default(),
            details(
                identity,
                computed,
                column.collation.as_deref(),
                column.sparse,
                &[],
            ),
            column.comment.clone().unwrap_or_default(),
        ];
        rows.push(GridRow {
            dirty: vec![true; cells.len()],
            cells,
            mark: RowMark::Inserted,
            actions: vec![
                edit_action(
                    edit,
                    format!("db-ms-col-edit-new:{}:{}", edit.key, column.name),
                    "Edit the new column",
                    DialogKind::EditNewColumn(column.name.clone()),
                    cx,
                ),
                remove_new(
                    edit,
                    "db-ms-col",
                    MsSlot::AddColumn(column.name.clone()),
                    cx,
                ),
            ],
        });
    }
    let add = add_button(
        edit,
        "db-ms-col-add",
        "Add column",
        DialogKind::AddColumn,
        cx,
    );
    grid(
        "db-ms-columns",
        edit.key,
        &[
            ("Name", Some(150.)),
            ("Type", Some(130.)),
            ("Nullable", Some(70.)),
            ("Default", Some(140.)),
            ("Details", Some(200.)),
            ("Description", None),
        ],
        rows,
        add,
    )
}

// ── Constraints ─────────────────────────────────────────────────────

fn constraint_kind(kind: MsConstraintKind) -> &'static str {
    match kind {
        MsConstraintKind::PrimaryKey => "PRIMARY KEY",
        MsConstraintKind::Unique => "UNIQUE",
        MsConstraintKind::ForeignKey => "FOREIGN KEY",
        MsConstraintKind::Check => "CHECK",
        MsConstraintKind::Default => "DEFAULT",
    }
}

fn constraints(props: &TableProps, edit: &Edit, cx: &mut Context<AppState>) -> AnyElement {
    let batch = edit.tab.batch.ms();
    let mut rows: Vec<GridRow> = props
        .constraints
        .iter()
        .map(|constraint| {
            let checking = batch.has(&MsSlot::CheckConstraint(constraint.name.clone()));
            let mut kind = constraint_kind(constraint.kind).to_string();
            if !constraint.enabled {
                kind.push_str(" (disabled)");
            } else if !constraint.trusted && !checking {
                kind.push_str(" (not trusted)");
            }
            let dropped = batch
                .has(&MsSlot::DropConstraint(constraint.name.clone()))
                .then_some(false);
            let mut row = GridRow::plain(vec![
                constraint.name.clone(),
                kind,
                constraint.definition.clone(),
            ]);
            if dropped.is_some() {
                row.mark = RowMark::Deleted;
            } else if checking {
                row.mark = RowMark::Edited;
                row.dirty[1] = true;
            }
            // an untrusted check or foreign key: validate the rows and trust it
            if !constraint.trusted && constraint.enabled && dropped.is_none() {
                row.actions.push(
                    icon_button_if(
                        ElementId::Name(
                            format!("db-ms-con-check:{}:{}", edit.key, constraint.name).into(),
                        ),
                        if checking {
                            IconName::Undo
                        } else {
                            IconName::Check
                        },
                        if checking {
                            "Keep the constraint untrusted"
                        } else {
                            "Check the rows and trust the constraint"
                        },
                        edit.can_edit,
                        named(cx, edit.key, &constraint.name, |this, key, name, _, cx| {
                            this.db_ms_props_toggle_check_constraint(key, name, cx)
                        }),
                    )
                    .into_any_element(),
                );
            }
            // a DEFAULT constraint is edited through its column's default, never dropped here
            if constraint.kind != MsConstraintKind::Default {
                row.actions.extend(drop_actions(
                    edit,
                    "db-ms-con",
                    &constraint.name,
                    "constraint",
                    dropped,
                    None,
                    |this, key, name, _, cx| this.db_ms_props_toggle_drop_constraint(key, name, cx),
                    cx,
                ));
            }
            row
        })
        .collect();
    for change in batch.changes() {
        if let MsChange::AddConstraint {
            name,
            definition,
            nocheck,
            ..
        } = change
        {
            let mut row = GridRow::plain(vec![
                name.clone().unwrap_or_default(),
                if *nocheck { "new (not trusted)" } else { "new" }.to_string(),
                definition.clone(),
            ]);
            row.dirty = vec![true; 3];
            row.mark = RowMark::Inserted;
            row.actions = vec![remove_new(edit, "db-ms-con", ms_changes::slot(change), cx)];
            rows.push(row);
        }
    }
    let add = add_button(
        edit,
        "db-ms-con-add",
        "Add constraint",
        DialogKind::AddConstraint,
        cx,
    );
    grid(
        "db-ms-constraints",
        edit.key,
        &[
            ("Name", Some(200.)),
            ("Kind", Some(170.)),
            ("Definition", None),
        ],
        rows,
        add,
    )
}

// ── Indexes ─────────────────────────────────────────────────────────

/// The columns cell of an index: the keys, the included columns and the filter.
fn index_columns(keys: &[String], included: &[String], filter: Option<&str>) -> String {
    let mut out = format!("({})", keys.join(", "));
    if !included.is_empty() {
        out.push_str(&format!(" INCLUDE ({})", included.join(", ")));
    }
    if let Some(filter) = filter {
        out.push_str(&format!(" WHERE {filter}"));
    }
    out
}

fn count(n: Option<i64>) -> String {
    n.map(|n| n.to_string()).unwrap_or_default()
}

fn indexes(props: &TableProps, edit: &Edit, cx: &mut Context<AppState>) -> AnyElement {
    let batch = edit.tab.batch.ms();
    let mut rows: Vec<GridRow> = props
        .indexes
        .iter()
        .map(|index| {
            let mut kind = index.index_type.to_lowercase();
            if index.primary {
                kind.push_str(", primary");
            } else if index.unique {
                kind.push_str(", unique");
            }
            if index.disabled {
                kind.push_str(", disabled");
            }
            let dropped = batch
                .has(&MsSlot::DropIndex(index.name.clone()))
                .then_some(false);
            let renamed = match batch.get(&MsSlot::IndexName(index.name.clone())) {
                Some(MsChange::RenameIndex { to, .. }) => Some(to.clone()),
                _ => None,
            };
            let mut row = GridRow::plain(vec![
                renamed.clone().unwrap_or_else(|| index.name.clone()),
                kind,
                index_columns(&index.key_columns, &index.included, index.filter.as_deref()),
                index.pages.map(|p| bytes(p * 8192)).unwrap_or_default(),
                count(index.seeks),
                count(index.scans),
                count(index.lookups),
                count(index.updates),
            ]);
            if dropped.is_some() {
                row.mark = RowMark::Deleted;
            } else if renamed.is_some() {
                row.mark = RowMark::Edited;
                row.dirty[0] = true;
            }
            // An index a constraint owns goes with the constraint.
            if !index.constraint() {
                if dropped.is_none() {
                    row.actions.push(edit_action(
                        edit,
                        format!("db-ms-idx-rename:{}:{}", edit.key, index.name),
                        "Rename the index",
                        DialogKind::RenameIndex(index.name.clone()),
                        cx,
                    ));
                }
                row.actions.extend(drop_actions(
                    edit,
                    "db-ms-idx",
                    &index.name,
                    "index",
                    dropped,
                    None,
                    |this, key, name, _, cx| this.db_ms_props_toggle_drop_index(key, name, cx),
                    cx,
                ));
            }
            row
        })
        .collect();
    for change in batch.changes() {
        if let MsChange::CreateIndex { index, .. } = change {
            let mut kind = if index.clustered {
                "clustered"
            } else {
                "nonclustered"
            }
            .to_string();
            if index.unique {
                kind.push_str(", unique");
            }
            let mut row = GridRow::plain(vec![
                index.name.clone(),
                kind,
                index_columns(&index.columns, &index.include, index.filter.as_deref()),
                String::new(),
                String::new(),
                String::new(),
                String::new(),
                String::new(),
            ]);
            row.dirty = vec![true; 8];
            row.mark = RowMark::Inserted;
            row.actions = vec![remove_new(edit, "db-ms-idx", ms_changes::slot(change), cx)];
            rows.push(row);
        }
    }
    // a memory-optimized table takes no CREATE INDEX: its indexes are added by ALTER TABLE
    let add = if props.general.memory_optimized {
        edit.can_edit.then(|| {
            muted("Memory-optimized table: an index is added with ALTER TABLE \u{2026} ADD INDEX.")
                .into_any_element()
        })
    } else {
        add_button(edit, "db-ms-idx-add", "Add index", DialogKind::AddIndex, cx)
    };
    grid(
        "db-ms-indexes",
        edit.key,
        &[
            ("Name", Some(180.)),
            ("Type", Some(150.)),
            ("Columns", None),
            ("Size", Some(70.)),
            ("Seeks", Some(60.)),
            ("Scans", Some(60.)),
            ("Lookups", Some(60.)),
            ("Updates", Some(60.)),
        ],
        rows,
        add,
    )
}

// ── Permissions ─────────────────────────────────────────────────────

/// A cell's text and colour.
fn state_label(state: Option<MsGrantState>) -> (&'static str, gpui::Rgba) {
    match state {
        None => ("\u{b7}", theme::text_faint()),
        Some(MsGrantState::Grant) => ("Grant", theme::text()),
        Some(MsGrantState::GrantWithGrant) => ("With grant", theme::accent()),
        Some(MsGrantState::Deny) => ("Deny", theme::danger()),
    }
}

/// One row per principal, one cell per permission. A cell cycles none, Grant, With grant, Deny
/// on a click; a pending cell sits on the edited tint. The column permissions follow, read-only.
fn permissions(props: &TableProps, edit: &Edit, cx: &mut Context<AppState>) -> AnyElement {
    let batch = edit.tab.batch.ms();
    let held_names = ms_changes::grantees(props);
    let mut grantees: Vec<String> = held_names.iter().map(|g| g.to_string()).collect();
    grantees.extend(ms_changes::new_grantees(batch, &held_names));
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
    let header = line()
        .bg(theme::surface())
        .child(name_cell().child(section_label("Principal")))
        .children(
            TABLE_PERMISSIONS
                .iter()
                .map(|k| cell(PRIV_WIDTH).child(section_label(k))),
        );
    let body: Vec<AnyElement> = grantees
        .iter()
        .enumerate()
        .map(|(r, grantee)| {
            let mut changed_row = false;
            let mut any_held = false;
            let cells: Vec<AnyElement> = TABLE_PERMISSIONS
                .iter()
                .enumerate()
                .map(|(i, permission)| {
                    let held = ms_changes::held_permission(props, grantee, permission);
                    let now = ms_changes::permission_view(batch, held, grantee, permission);
                    let changed = now != held;
                    changed_row |= changed;
                    any_held |= held.is_some();
                    let (text, colour) = state_label(now);
                    let tip: SharedString = format!(
                        "{permission} for {grantee}: {}. A click goes to {}.",
                        state_label(now).0.replace('\u{b7}', "none"),
                        state_label(ms_changes::next_state(now))
                            .0
                            .replace('\u{b7}', "none")
                    )
                    .into();
                    let (key, g, p) = (
                        edit.key.to_string(),
                        grantee.clone(),
                        permission.to_string(),
                    );
                    cell(PRIV_WIDTH)
                        .id(ElementId::Name(
                            format!("db-ms-perm:{}:{r}:{i}", edit.key).into(),
                        ))
                        .when(changed, |this| this.bg(theme::db_row_edited()))
                        .text_size(theme::font(Family::Chrome, Role::Label))
                        .text_color(colour)
                        .when(changed, |this| this.font_weight(FontWeight::BOLD))
                        .child(text)
                        .when(edit.can_edit, |this| {
                            this.cursor_pointer()
                                .hover(|s| s.bg(theme::hover()))
                                .on_click(cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                                    this.db_ms_props_cycle_permission(&key, &g, &p, cx)
                                }))
                        })
                        .tooltip(move |window, cx| {
                            gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
                        })
                        .into_any_element()
                })
                .collect();
            let row = line();
            let row = if !any_held {
                row.bg(theme::db_row_inserted())
            } else {
                row
            };
            row.child(
                name_cell().child(
                    elided(
                        ElementId::Name(format!("db-ms-perm-who:{r}").into()),
                        grantee.clone(),
                        theme::text(),
                        theme::font(Family::Chrome, Role::Label),
                    )
                    .font_family(theme::MONO_FONT)
                    .when(changed_row, |this| this.font_weight(FontWeight::BOLD)),
                ),
            )
            .children(cells)
            .into_any_element()
        })
        .collect();
    let empty = body.is_empty();
    let column_rows: Vec<GridRow> = props
        .permissions
        .iter()
        .filter_map(|p| {
            let column = p.column.clone()?;
            Some(GridRow::plain(vec![
                p.grantee.clone(),
                p.permission.clone(),
                column,
                state_label(Some(p.state)).0.to_string(),
                p.grantor.clone(),
            ]))
        })
        .collect();
    let add = add_button(edit, "db-ms-perm-add", "Grant", DialogKind::Grant, cx);
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.))
        .children(add.map(|add| bar().child(add)))
        .child(crate::ui::kit::scroll_area(
            div()
                .id(eid("db-ms-permissions", edit.key))
                .flex()
                .flex_col()
                .flex_1()
                .min_h(px(0.))
                .overflow_scroll()
                .child(header)
                .children(body)
                .when(empty, |this| this.child(note("None", theme::text_faint())))
                .when(!column_rows.is_empty(), |this| {
                    this.child(note_strip(
                        "db-ms-perm-columns-note",
                        theme::text_muted(),
                        "Column permissions, read-only.".to_string(),
                    ))
                    .child(grid(
                        "db-ms-perm-columns",
                        edit.key,
                        &[
                            ("Principal", Some(160.)),
                            ("Permission", Some(130.)),
                            ("Column", Some(160.)),
                            ("State", Some(90.)),
                            ("Grantor", None),
                        ],
                        column_rows,
                        None,
                    ))
                }),
        ))
        .into_any_element()
}

// ── Statistics ──────────────────────────────────────────────────────

fn statistics(props: &TableProps, key: &str) -> AnyElement {
    let usage = div()
        .flex()
        .flex_col()
        .flex_none()
        .p_4()
        .max_w(px(theme::scaled(FORM_MAX)))
        .children(props.usage.iter().map(|stat| {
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
        }));
    let rows: Vec<GridRow> = props
        .statistics
        .iter()
        .map(|s| {
            let origin = if s.auto_created {
                "auto"
            } else if s.user_created {
                "user"
            } else {
                "index"
            };
            let mut columns = s.columns.join(", ");
            if let Some(filter) = &s.filter {
                columns.push_str(&format!(" WHERE {filter}"));
            }
            GridRow::plain(vec![
                s.name.clone(),
                columns,
                origin.to_string(),
                s.last_updated.clone().unwrap_or_default(),
                count(s.rows),
                count(s.modifications),
            ])
        })
        .collect();
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.))
        .child(usage)
        .child(bar().child(muted("Statistics objects").pl_2()))
        .child(grid(
            "db-ms-statistics",
            key,
            &[
                ("Name", Some(200.)),
                ("Columns", None),
                ("Origin", Some(60.)),
                ("Last updated", Some(150.)),
                ("Rows", Some(90.)),
                ("Modified", Some(80.)),
            ],
            rows,
            None,
        ))
        .into_any_element()
}
