//! The property views' edits on a SQL Server table: every gesture that makes, replaces or drops
//! a pending [`MsChange`] in the tab's SQL Server batch, and the add and edit dialogs. The
//! Pending strip, Apply and its reply are the engine-neutral ones of `app/db/table_props.rs`.
//!
//! An edit names the table by its catalog database, schema and name
//! ([`ms_changes::target`]), and its columns, constraints and indexes by their original names.
//! The companion changes SQL Server needs come from [`crate::state::db::ms_changes`].

use super::*;
use crate::state::db::changes::ChangeBatch;
use crate::state::db::ms_changes::{self, MsColumnForm, MsSlot};
use crate::state::db::table::{DialogKind, PropsDialog};
use crate::ui::db::table::{GeneralInputs, TableWidgets};
use gpui::{Entity, Window};
use gpui_component::input::{InputEvent, InputState};
use kubiq_db::mssql::change::{ColumnDef, IdentitySpec, IndexDef, MsChange, TableTarget};
use kubiq_db::mssql::{TABLE_PERMISSIONS, TableProps};

/// An empty text is `None`.
fn optional(text: String) -> Option<String> {
    (!text.is_empty()).then_some(text)
}

/// `seed, increment` or `seed` (increment 1). Empty: no identity.
fn identity(text: &str) -> Result<Option<IdentitySpec>, String> {
    if text.is_empty() {
        return Ok(None);
    }
    let mut parts = text.split(',').map(str::trim);
    let number = |part: Option<&str>, default: i64| match part {
        None | Some("") => Ok(default),
        Some(n) => n
            .parse::<i64>()
            .map_err(|_| format!("Identity: {n} is not a whole number.")),
    };
    let seed = number(parts.next(), 1)?;
    let increment = number(parts.next(), 1)?;
    if increment == 0 {
        return Err("Identity: the increment is 0.".into());
    }
    Ok(Some(IdentitySpec { seed, increment }))
}

/// A comma-separated list, trimmed, empty items left out.
fn list(text: &str) -> Vec<String> {
    text.split(',')
        .map(|c| c.trim().to_string())
        .filter(|c| !c.is_empty())
        .collect()
}

impl AppState {
    /// Run `f` on the tab's SQL Server batch with its properties, if the tab can edit and they
    /// have arrived.
    fn db_ms_props_edit(
        &mut self,
        key: &str,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut ChangeBatch<MsChange>, &TableTarget, &TableProps),
    ) {
        if self.db_tab_read_only(key, cx) || !self.db_tab_advanced(key, cx) {
            return;
        }
        let Some(tab) = self.db_tab_mut(key, cx) else {
            return;
        };
        if tab.batch_applying() {
            return;
        }
        // the field itself, not `ms_props`: the batch is borrowed apart from it
        let Some(props) = tab.props.as_ref().and_then(|p| p.as_ref().ok()?.as_ms()) else {
            return;
        };
        let Some(batch) = tab.batch.ms_mut() else {
            return;
        };
        f(batch, &ms_changes::target(props), props);
        tab.batch_error = None;
        cx.notify();
    }

    // ── General ─────────────────────────────────────────────────────

    /// Build the Name and Description fields from the properties, with any pending value in them.
    pub(super) fn refill_db_ms_general(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((name, comment)) = self.db_tab_mut(key, cx).and_then(|tab| {
            tab.props_refill = false;
            let g = &tab.ms_props()?.general;
            let name = tab.batch.ms().renamed_to().unwrap_or(&g.name).to_string();
            let comment = match tab.batch.ms().get(&MsSlot::TableComment) {
                Some(MsChange::SetTableComment { comment, .. }) => comment.clone(),
                _ => g.comment.clone(),
            };
            Some((name, comment.unwrap_or_default()))
        }) else {
            return;
        };
        let field = |value: String, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| InputState::new(window, cx).default_value(value))
        };
        let name_input = field(name, window, cx);
        let comment_input = field(comment, window, cx);
        let mut subscriptions = Vec::new();
        for (input, comment) in [(&name_input, false), (&comment_input, true)] {
            let tab_key = key.to_string();
            subscriptions.push(cx.subscribe_in(
                input,
                window,
                move |this, input, event: &InputEvent, _, cx| {
                    if matches!(event, InputEvent::Change) {
                        let text = input.read(cx).value().trim().to_string();
                        this.db_ms_props_general_text(&tab_key, comment, text, cx);
                    }
                },
            ));
        }
        if let Some(widgets) = self.db_tab_mut(key, cx).and_then(TableWidgets::of_mut) {
            widgets.general = Some(GeneralInputs {
                name: name_input,
                comment: comment_input,
                _subscriptions: subscriptions,
            });
        }
        cx.notify();
    }

    /// The Name or Description field changed.
    fn db_ms_props_general_text(
        &mut self,
        key: &str,
        comment: bool,
        text: String,
        cx: &mut Context<Self>,
    ) {
        self.db_ms_props_edit(key, cx, |batch, table, props| {
            let g = &props.general;
            if comment {
                let comment = optional(text);
                let change = (comment != g.comment).then(|| MsChange::SetTableComment {
                    table: table.clone(),
                    comment,
                });
                batch.put(MsSlot::TableComment, change);
            } else {
                let change = (!text.is_empty() && text != g.name).then(|| MsChange::RenameTable {
                    table: table.clone(),
                    to: text,
                });
                batch.put(MsSlot::TableName, change);
            }
        });
    }

    /// A pick in the Owner list: item 0 is the schema's owner (no explicit owner), then every
    /// principal.
    pub(super) fn db_ms_props_pick_owner(
        &mut self,
        key: &str,
        index: usize,
        cx: &mut Context<Self>,
    ) {
        self.db_ms_props_edit(key, cx, |batch, table, props| {
            let g = &props.general;
            let owner = match index {
                0 => None,
                n => match g.principals.get(n - 1) {
                    Some(name) => Some(name.clone()),
                    None => return,
                },
            };
            let change = (owner != g.owner).then(|| MsChange::SetOwner {
                table: table.clone(),
                owner,
            });
            batch.put(MsSlot::Owner, change);
        });
    }

    // ── Columns, constraints, indexes, permissions ─────────────────

    /// The column row's drop: a pending drop is taken back, otherwise the column is marked to
    /// drop, after its default constraint.
    pub(crate) fn db_ms_props_toggle_drop_column(
        &mut self,
        key: &str,
        name: &str,
        cx: &mut Context<Self>,
    ) {
        self.db_ms_props_edit(key, cx, |batch, table, props| {
            if let Some(column) = props.columns.iter().find(|c| c.name == name) {
                ms_changes::toggle_drop_column(batch, table, column);
            }
        });
    }

    pub(crate) fn db_ms_props_toggle_drop_constraint(
        &mut self,
        key: &str,
        name: &str,
        cx: &mut Context<Self>,
    ) {
        self.db_ms_props_edit(key, cx, |batch, table, props| {
            ms_changes::toggle_drop_constraint(batch, table, props, name);
        });
    }

    /// An untrusted constraint's Check: `WITH CHECK CHECK CONSTRAINT`, or its undo.
    pub(crate) fn db_ms_props_toggle_check_constraint(
        &mut self,
        key: &str,
        name: &str,
        cx: &mut Context<Self>,
    ) {
        self.db_ms_props_edit(key, cx, |batch, table, _| {
            let slot = MsSlot::CheckConstraint(name.to_string());
            if batch.has(&slot) {
                batch.unset(&slot);
            } else {
                batch.set(MsChange::CheckConstraint {
                    table: table.clone(),
                    name: name.to_string(),
                });
            }
        });
    }

    pub(crate) fn db_ms_props_toggle_drop_index(
        &mut self,
        key: &str,
        name: &str,
        cx: &mut Context<Self>,
    ) {
        self.db_ms_props_edit(key, cx, |batch, table, _| {
            let slot = MsSlot::DropIndex(name.to_string());
            if batch.has(&slot) {
                batch.unset(&slot);
            } else {
                batch.unset(&MsSlot::IndexName(name.to_string()));
                batch.set(MsChange::DropIndex {
                    table: table.clone(),
                    name: name.to_string(),
                });
            }
        });
    }

    /// A Permissions cell: the next state of none, Grant, With grant, Deny.
    pub(crate) fn db_ms_props_cycle_permission(
        &mut self,
        key: &str,
        grantee: &str,
        permission: &str,
        cx: &mut Context<Self>,
    ) {
        self.db_ms_props_edit(key, cx, |batch, table, props| {
            let held = ms_changes::held_permission(props, grantee, permission);
            let now = ms_changes::permission_view(batch, held, grantee, permission);
            let next = ms_changes::next_state(now);
            ms_changes::set_permission(batch, table, grantee, permission, held, next);
        });
    }

    /// Drop a pending new column, constraint or index (the row's × on a row the batch adds).
    pub(crate) fn db_ms_props_remove_slot(
        &mut self,
        key: &str,
        slot: MsSlot,
        cx: &mut Context<Self>,
    ) {
        self.db_ms_props_edit(key, cx, |batch, _, _| batch.unset(&slot));
    }

    // ── The add and edit dialogs ────────────────────────────────────

    /// Open a dialog on a SQL Server table, its fields filled from what it edits.
    pub(super) fn db_ms_props_open_dialog(
        &mut self,
        key: &str,
        kind: DialogKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((_, tab)) = self.db_tab_with_db(key, cx) else {
            return;
        };
        let Some(props) = tab.ms_props() else {
            return;
        };
        let batch = tab.batch.ms();
        let mut dialog = PropsDialog::new(kind.clone());
        let (values, placeholders): (Vec<String>, Vec<&str>) = match &kind {
            DialogKind::AddColumn | DialogKind::EditColumn(_) | DialogKind::EditNewColumn(_) => {
                let column = match &kind {
                    DialogKind::EditColumn(name) => {
                        props.columns.iter().find(|c| c.name == *name).map(|c| {
                            let view = ms_changes::column_view(batch, c);
                            ColumnDef {
                                name: view.name,
                                data_type: view.data_type,
                                not_null: view.not_null,
                                default: view.default,
                                collation: view.collation,
                                comment: view.comment,
                                ..ColumnDef::default()
                            }
                        })
                    }
                    DialogKind::EditNewColumn(name) => ms_changes::added_columns(batch)
                        .into_iter()
                        .find(|c| c.name == *name)
                        .cloned(),
                    _ => None,
                }
                .unwrap_or_default();
                dialog.flags = [column.not_null, column.persisted, column.sparse];
                (
                    vec![
                        column.name,
                        column.data_type,
                        column.default.unwrap_or_default(),
                        column.collation.unwrap_or_default(),
                        column.comment.unwrap_or_default(),
                        column
                            .identity
                            .map(|i| format!("{}, {}", i.seed, i.increment))
                            .unwrap_or_default(),
                        column.computed.unwrap_or_default(),
                    ],
                    vec![
                        "e.g.  shipped_at",
                        "e.g.  datetime2(3)",
                        "e.g.  sysutcdatetime()",
                        "e.g.  Latin1_General_100_CI_AS",
                        "",
                        "e.g.  1, 1",
                        "e.g.  [qty] * [price]",
                    ],
                )
            }
            DialogKind::AddConstraint => (
                vec![String::new(); 2],
                vec!["e.g.  CK_orders_qty", "e.g.  CHECK ([qty] > 0)"],
            ),
            DialogKind::AddIndex => (
                vec![String::new(); 5],
                vec![
                    "e.g.  IX_orders_customer",
                    "e.g.  customer_id, created_at DESC",
                    "e.g.  total, status",
                    "e.g.  [status] = 'open'",
                    "1 to 100",
                ],
            ),
            DialogKind::Grant => (vec![String::new()], vec!["User or role name"]),
            DialogKind::RenameIndex(name) => {
                let current = match batch.get(&MsSlot::IndexName(name.clone())) {
                    Some(MsChange::RenameIndex { to, .. }) => to.clone(),
                    _ => name.clone(),
                };
                (vec![current], vec!["e.g.  IX_orders_customer"])
            }
        };
        let inputs: Vec<Entity<InputState>> = values
            .into_iter()
            .zip(placeholders)
            .map(|(value, placeholder)| {
                cx.new(|cx| {
                    InputState::new(window, cx)
                        .placeholder(placeholder)
                        .default_value(value)
                })
            })
            .collect();
        if let Some(first) = inputs.first() {
            first.update(cx, |input, cx| input.focus(window, cx));
        }
        if let Some(tab) = self.db_tab_mut(key, cx) {
            tab.props_dialog = Some(dialog);
            if let Some(widgets) = TableWidgets::of_mut(tab) {
                widgets.dialog = inputs;
            }
        }
        cx.notify();
    }

    /// Save on a SQL Server table: the dialog's values become pending changes, or the dialog says
    /// what is missing.
    pub(super) fn db_ms_props_dialog_save(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some((_, tab)) = self.db_tab_with_db(key, cx) else {
            return;
        };
        let (Some(dialog), Some(widgets)) = (tab.props_dialog.clone(), TableWidgets::of(tab))
        else {
            return;
        };
        let text: Vec<String> = widgets
            .dialog
            .iter()
            .map(|input| input.read(cx).value().trim().to_string())
            .collect();
        let at = |i: usize| text.get(i).cloned().unwrap_or_default();
        let mut error = if tab.batch_applying() {
            Some("Cannot save: the batch is running.".to_string())
        } else if !self.db_tab_advanced(key, cx) {
            Some("Cannot save: the advanced mode is off for this connection.".to_string())
        } else {
            None
        };
        self.db_ms_props_edit(key, cx, |batch, table, props| {
            if error.is_some() {
                return;
            }
            let originals: Vec<&str> = props.columns.iter().map(|c| c.name.as_str()).collect();
            let taken = |batch: &ChangeBatch<MsChange>,
                         editing: Option<&str>,
                         editing_new: Option<&str>,
                         name: &str| {
                ms_changes::column_taken(batch, &originals, editing, editing_new, name)
                    .then(|| format!("A column named {name} exists."))
            };
            match &dialog.kind {
                DialogKind::EditColumn(original) => {
                    let Some(found) = props.columns.iter().find(|c| c.name == *original) else {
                        return;
                    };
                    let form = MsColumnForm {
                        name: at(0),
                        data_type: at(1),
                        not_null: dialog.flags[0],
                        default: optional(at(2)),
                        collation: optional(at(3)),
                        comment: optional(at(4)),
                    };
                    if form.name.is_empty() || form.data_type.is_empty() {
                        error = Some("A column needs a name and a type.".to_string());
                        return;
                    }
                    error = taken(batch, Some(original.as_str()), None, &form.name);
                    if error.is_none() {
                        ms_changes::edit_column(batch, table, found, &form);
                    }
                }
                DialogKind::AddColumn | DialogKind::EditNewColumn(_) => {
                    let identity = match identity(&at(5)) {
                        Ok(identity) => identity,
                        Err(e) => {
                            error = Some(e);
                            return;
                        }
                    };
                    // a collation belongs to a character type only
                    let collation = optional(at(3))
                        .filter(|_| at(6).is_empty() && ms_changes::takes_collation(&at(1)));
                    let column = ColumnDef {
                        name: at(0),
                        data_type: at(1),
                        not_null: dialog.flags[0],
                        default: optional(at(2)),
                        default_name: None,
                        identity,
                        computed: optional(at(6)),
                        persisted: dialog.flags[1],
                        collation,
                        sparse: dialog.flags[2],
                        comment: optional(at(4)),
                    };
                    if column.name.is_empty()
                        || (column.data_type.is_empty() && column.computed.is_none())
                    {
                        error = Some("A column needs a name and a type or an expression.".into());
                        return;
                    }
                    match &dialog.kind {
                        DialogKind::EditNewColumn(old) => {
                            error = taken(batch, None, Some(old.as_str()), &column.name);
                            if error.is_none() {
                                ms_changes::replace_added_column(batch, table, old, column);
                            }
                        }
                        _ => {
                            error = taken(batch, None, None, &column.name);
                            if error.is_none() {
                                batch.set(MsChange::AddColumn {
                                    table: table.clone(),
                                    column,
                                });
                            }
                        }
                    }
                }
                DialogKind::AddConstraint => {
                    if at(1).is_empty() {
                        error = Some("A constraint needs a definition.".to_string());
                        return;
                    }
                    batch.set(MsChange::AddConstraint {
                        table: table.clone(),
                        name: optional(at(0)),
                        definition: at(1),
                        nocheck: dialog.flags[0],
                    });
                }
                DialogKind::AddIndex if props.general.memory_optimized => {
                    error = Some("Cannot add the index: the table is memory-optimized.".into());
                }
                DialogKind::AddIndex => {
                    let columns = list(&at(1));
                    if at(0).is_empty() || columns.is_empty() {
                        error = Some("An index needs a name and at least one column.".to_string());
                        return;
                    }
                    let fill_factor = match at(4).as_str() {
                        "" => None,
                        n => match n.parse::<u8>() {
                            Ok(f) if (1..=100).contains(&f) => Some(f),
                            _ => {
                                error = Some("Fill factor: a number from 1 to 100.".to_string());
                                return;
                            }
                        },
                    };
                    batch.set(MsChange::CreateIndex {
                        table: table.clone(),
                        index: IndexDef {
                            name: at(0),
                            unique: dialog.flags[0],
                            clustered: dialog.flags[1],
                            columns,
                            include: list(&at(2)),
                            filter: optional(at(3)),
                            fill_factor,
                            online: dialog.flags[2],
                            resumable: false,
                        },
                    });
                }
                DialogKind::Grant => {
                    let grantee = at(0);
                    let ticked: Vec<&str> = TABLE_PERMISSIONS
                        .iter()
                        .zip(dialog.privileges)
                        .filter(|(_, on)| *on)
                        .map(|(k, _)| *k)
                        .collect();
                    if grantee.is_empty() || ticked.is_empty() {
                        error = Some("A grant needs a principal and a permission.".to_string());
                        return;
                    }
                    // a grant only adds: what the grantee holds already stays
                    for permission in ticked {
                        ms_changes::grant_permission(
                            batch,
                            table,
                            props,
                            &grantee,
                            permission,
                            dialog.flags[0],
                        );
                    }
                }
                DialogKind::RenameIndex(original) => {
                    let to = at(0);
                    if to.is_empty() {
                        error = Some("An index needs a name.".to_string());
                        return;
                    }
                    batch.put(
                        MsSlot::IndexName(original.clone()),
                        (to != *original).then(|| MsChange::RenameIndex {
                            table: table.clone(),
                            from: original.clone(),
                            to,
                        }),
                    );
                }
            }
        });
        match error {
            Some(error) => {
                if let Some(dialog) = self
                    .db_tab_mut(key, cx)
                    .and_then(|tab| tab.props_dialog.as_mut())
                {
                    dialog.error = Some(error);
                }
                cx.notify();
            }
            None => self.db_props_close_dialog(key, cx),
        }
    }
}
