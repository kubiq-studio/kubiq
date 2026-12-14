//! The property views' edits (PostgreSQL advanced mode): every gesture that makes, replaces or
//! drops a pending change, the add and edit dialogs, and Apply. The Pending strip's gestures and
//! Apply serve both engines through [`DbTableTab::pending`](crate::state::db::table::DbTableTab::pending);
//! SQL Server's own edits are in `app/db/ms_props.rs`.
//!
//! An edit is never run: it becomes a [`PgChange`] in the tab's [`ChangeBatch`], keyed by what it
//! edits ([`crate::state::db::changes::Slot`]), so a later edit of the same field replaces it.
//! Apply sends the batch as one `DbAdminApply`; the host renders and runs it. A batch with a drop
//! or a revoke asks first. Success clears the batch and reads the properties again.

use super::*;
use crate::state::db::changes::{ChangeBatch, column_def, grantee_name, held};
use crate::state::db::table::{AdminReply, DialogKind, PropsDialog, PropsMenu};
use crate::state::settings::Status;
use crate::ui::db::table::{GeneralInputs, TableWidgets};
use gpui::{App, Entity, Window};
use gpui_component::input::{InputEvent, InputState};
use kubiq_db::pg::TableProps;
use kubiq_db::pg::acl::table_privileges;
use kubiq_db::pg::change::{ColumnDef, IndexDef, PgChange, TableTarget};
use kubiq_proto::db::DbEditFailure;

/// An empty text is `None`.
fn optional(text: String) -> Option<String> {
    (!text.is_empty()).then_some(text)
}

/// The table every change of the tab names: its catalog schema and name.
fn target(props: &TableProps) -> TableTarget {
    TableTarget {
        schema: props.general.schema.clone(),
        name: props.general.name.clone(),
    }
}

impl AppState {
    /// Whether the tab's connection is in the advanced mode, so its batch can be edited and sent.
    /// A tab keeps its batch when the connection leaves the mode: it shows it and refuses Apply.
    pub(crate) fn db_tab_advanced(&self, key: &str, cx: &App) -> bool {
        self.db_tab_with_db(key, cx).is_some_and(|(db, tab)| {
            db.connection(tab.conn)
                .is_some_and(|conn| conn.serves(kubiq_proto::db::AdminFeature::TableProps))
        })
    }

    /// Run `f` on the tab's batch with its properties, if the tab can edit and they have arrived.
    fn db_props_edit(
        &mut self,
        key: &str,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut ChangeBatch, &TableTarget, &TableProps),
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
        // the field itself, not `pg_props`: the batch is borrowed apart from it
        let Some(props) = tab.props.as_ref().and_then(|p| p.as_ref().ok()?.as_pg()) else {
            return;
        };
        let Some(batch) = tab.batch.pg_mut() else {
            return;
        };
        f(batch, &target(props), props);
        tab.batch_error = None;
        cx.notify();
    }

    // ── General ─────────────────────────────────────────────────────

    /// Build the Name and Comment fields from the properties, with any pending value in them.
    pub(super) fn refill_db_props_general(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .db_tab_with_db(key, cx)
            .is_some_and(|(_, tab)| tab.ms_props().is_some())
        {
            return self.refill_db_ms_general(key, window, cx);
        }
        let Some((name, comment)) = self.db_tab_mut(key, cx).and_then(|tab| {
            tab.props_refill = false;
            let Some(props) = tab.pg_props() else {
                return None;
            };
            let g = &props.general;
            let name = tab.batch.pg().renamed_to().unwrap_or(&g.name).to_string();
            let comment = match tab
                .batch
                .pg()
                .get(&crate::state::db::changes::Slot::TableComment)
            {
                Some(PgChange::SetTableComment { comment, .. }) => comment.clone(),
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
                        this.db_props_general_text(&tab_key, comment, text, cx);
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

    /// The Name or Comment field changed.
    fn db_props_general_text(
        &mut self,
        key: &str,
        comment: bool,
        text: String,
        cx: &mut Context<Self>,
    ) {
        self.db_props_edit(key, cx, |batch, table, props| {
            let g = &props.general;
            if comment {
                let comment = optional(text);
                let change = (comment != g.comment).then(|| PgChange::SetTableComment {
                    table: table.clone(),
                    comment,
                });
                batch.put(crate::state::db::changes::Slot::TableComment, change);
            } else {
                let change = (!text.is_empty() && text != g.name).then(|| PgChange::RenameTable {
                    table: table.clone(),
                    to: text,
                });
                batch.put(crate::state::db::changes::Slot::TableName, change);
            }
        });
    }

    pub(crate) fn db_props_toggle_menu(
        &mut self,
        key: &str,
        menu: PropsMenu,
        cx: &mut Context<Self>,
    ) {
        if let Some(tab) = self.db_tab_mut(key, cx) {
            tab.props_menu = (tab.props_menu != Some(menu)).then_some(menu);
            cx.notify();
        }
    }

    pub(crate) fn db_props_close_menu(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(tab) = self.db_tab_mut(key, cx) {
            tab.props_menu = None;
            cx.notify();
        }
    }

    /// A pick in the Owner or Tablespace list. Tablespace item 0 is `pg_default`.
    pub(crate) fn db_props_pick(
        &mut self,
        key: &str,
        menu: PropsMenu,
        index: usize,
        cx: &mut Context<Self>,
    ) {
        if self
            .db_tab_with_db(key, cx)
            .is_some_and(|(_, tab)| tab.ms_props().is_some())
        {
            self.db_ms_props_pick_owner(key, index, cx);
            return self.db_props_close_menu(key, cx);
        }
        self.db_props_edit(key, cx, |batch, table, props| {
            let g = &props.general;
            match menu {
                PropsMenu::Owner => {
                    let Some(owner) = g.roles.get(index) else {
                        return;
                    };
                    let change = (*owner != g.owner).then(|| PgChange::SetOwner {
                        table: table.clone(),
                        owner: owner.clone(),
                    });
                    batch.put(crate::state::db::changes::Slot::Owner, change);
                }
                PropsMenu::Tablespace => {
                    let tablespace = match index {
                        0 => None,
                        n => match g.tablespaces.get(n - 1) {
                            Some(name) if name == "pg_default" => None,
                            Some(name) => Some(name.clone()),
                            None => return,
                        },
                    };
                    let change = (tablespace != g.tablespace).then(|| PgChange::SetTablespace {
                        table: table.clone(),
                        tablespace,
                    });
                    batch.put(crate::state::db::changes::Slot::Tablespace, change);
                }
            }
        });
        self.db_props_close_menu(key, cx);
    }

    // ── Columns, constraints, indexes ──────────────────────────────

    /// The row's drop: a pending drop is taken back, otherwise the column is marked to drop.
    pub(crate) fn db_props_toggle_drop_column(
        &mut self,
        key: &str,
        name: &str,
        cx: &mut Context<Self>,
    ) {
        self.db_props_edit(key, cx, |batch, table, _| {
            let slot = crate::state::db::changes::Slot::DropColumn(name.to_string());
            if batch.has(&slot) {
                batch.unset(&slot);
            } else {
                batch.drop_column(table, name, false);
            }
        });
    }

    pub(crate) fn db_props_toggle_drop_constraint(
        &mut self,
        key: &str,
        name: &str,
        cx: &mut Context<Self>,
    ) {
        self.db_props_edit(key, cx, |batch, table, _| {
            let slot = crate::state::db::changes::Slot::DropConstraint(name.to_string());
            if batch.has(&slot) {
                batch.unset(&slot);
            } else {
                batch.set(PgChange::DropConstraint {
                    table: table.clone(),
                    name: name.to_string(),
                    cascade: false,
                });
            }
        });
    }

    pub(crate) fn db_props_toggle_drop_index(
        &mut self,
        key: &str,
        name: &str,
        cx: &mut Context<Self>,
    ) {
        self.db_props_edit(key, cx, |batch, table, _| {
            let slot = crate::state::db::changes::Slot::DropIndex(name.to_string());
            if batch.has(&slot) {
                batch.unset(&slot);
            } else {
                batch.set(PgChange::DropIndex {
                    schema: table.schema.clone(),
                    name: name.to_string(),
                    concurrently: false,
                });
            }
        });
    }

    /// The Cascade box of a pending column or constraint drop.
    pub(crate) fn db_props_toggle_cascade(
        &mut self,
        key: &str,
        slot_name: (bool, String),
        cx: &mut Context<Self>,
    ) {
        let (column, name) = slot_name;
        self.db_props_edit(key, cx, |batch, _, _| {
            let slot = if column {
                crate::state::db::changes::Slot::DropColumn(name)
            } else {
                crate::state::db::changes::Slot::DropConstraint(name)
            };
            let mut change = batch.get(&slot).cloned();
            match &mut change {
                Some(PgChange::DropColumn { cascade, .. })
                | Some(PgChange::DropConstraint { cascade, .. }) => *cascade = !*cascade,
                _ => return,
            }
            batch.put(slot, change);
        });
    }

    // ── Privileges ──────────────────────────────────────────────────

    /// A privilege box of a grantee's row. `privilege` indexes [`table_privileges`]; `None` is the
    /// grant option.
    pub(crate) fn db_props_toggle_privilege(
        &mut self,
        key: &str,
        grantee: &str,
        privilege: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        self.db_props_edit(key, cx, |batch, table, props| {
            let have = held(props, grantee);
            let (mut wanted, mut with_grant) = batch.privileges_view(grantee, &have.privileges);
            match privilege.and_then(|i| table_privileges(props.general.maintain).get(i)) {
                Some(keyword) => match wanted.iter().position(|p| p == keyword) {
                    Some(at) => {
                        wanted.remove(at);
                    }
                    None => wanted.push(keyword.to_string()),
                },
                // The option the grantee holds on every privilege cannot be taken off here.
                None if have.option_all() => return,
                None => with_grant = !with_grant,
            }
            batch.set_privileges(table, grantee, &have, &wanted, with_grant);
        });
    }

    // ── The pending strip ───────────────────────────────────────────

    pub(crate) fn db_props_discard(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(tab) = self.db_tab_mut(key, cx)
            && !tab.batch_applying()
        {
            tab.pending_mut().clear();
            tab.batch_error = None;
            tab.props_refill = true;
            cx.notify();
        }
    }

    /// Drop one pending change, by its index in the batch.
    pub(crate) fn db_props_remove(&mut self, key: &str, index: usize, cx: &mut Context<Self>) {
        if let Some(tab) = self.db_tab_mut(key, cx)
            && !tab.batch_applying()
        {
            tab.pending_mut().remove(index);
            tab.batch_error = None;
            tab.props_refill = true;
            cx.notify();
        }
    }

    fn db_props_sql(&self, key: &str, cx: &App) -> Option<String> {
        let (_, tab) = self.db_tab_with_db(key, cx)?;
        (!tab.pending().is_empty()).then(|| tab.pending().preview_sql())
    }

    pub(crate) fn db_props_copy_sql(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(sql) = self.db_props_sql(key, cx) {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(sql));
            self.toast(Status::Ok, "SQL copied.", cx);
        }
    }

    /// Open the batch's SQL in a new SQL tab, to run there on its own. The batch stays pending.
    pub(crate) fn db_props_to_sql(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(sql) = self.db_props_sql(key, cx) else {
            return;
        };
        let Some((conn, database)) = self
            .db_tab_with_db(key, cx)
            .map(|(_, tab)| (tab.conn, tab.table.database.clone()))
        else {
            return;
        };
        self.open_db_sql_text(conn, database, sql, cx);
    }

    /// Apply: send the batch. A batch with a drop or a revoke asks first.
    pub(crate) fn db_props_apply(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some((_, tab)) = self.db_tab_with_db(key, cx) else {
            return;
        };
        if tab.pending().is_empty() || tab.batch_applying() {
            return;
        }
        let asks = !tab.pending().destructive_targets().is_empty();
        if asks {
            if let Some(tab) = self.db_tab_mut(key, cx) {
                tab.confirm_apply = true;
            }
            cx.notify();
            return;
        }
        self.db_props_send(key, cx);
    }

    /// The answer to the destructive-batch question.
    pub(crate) fn db_props_confirm(&mut self, key: &str, yes: bool, cx: &mut Context<Self>) {
        let mut applying = false;
        if let Some(tab) = self.db_tab_mut(key, cx) {
            tab.confirm_apply = false;
            applying = tab.batch_applying();
        }
        if yes && !applying {
            self.db_props_send(key, cx);
        }
        cx.notify();
    }

    fn db_props_send(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        if self.db_tab_read_only(key, cx) || !self.db_tab_advanced(key, cx) {
            return;
        }
        let Some((_, tab)) = self.db_tab_with_db(key, cx) else {
            return;
        };
        if tab.batch_applying() || tab.pending().is_empty() {
            return;
        }
        if let Some(error) = tab.pending().render_error() {
            if let Some(tab) = self.db_tab_mut(key, cx) {
                tab.batch_error = Some(format!("Cannot apply: {error}"));
            }
            cx.notify();
            return;
        }
        let changes = tab.pending().wire();
        let (conn, database) = (tab.conn, tab.table.database.clone());
        let request = self.apply_db_admin(project, conn, database, changes);
        if let Some(tab) = self.db_tab_mut(key, cx) {
            tab.admin_request = Some(request);
            tab.batch_error = None;
        }
        cx.notify();
    }

    /// A `DbAdminApplied`. Success: the batch goes, the properties are read again, and the data
    /// page too when the columns changed. Failure: the batch stays, with the failing statement.
    pub(super) fn on_db_admin_applied(
        &mut self,
        project: ProjectId,
        request: DbQueryId,
        result: Result<u32, DbEditFailure>,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.projects.get_mut(&project).and_then(|open| {
            open.db
                .tables
                .iter_mut()
                .find(|tab| tab.admin_request == Some(request))
        }) else {
            return;
        };
        let Some(reply) = tab.accept_admin(request, result) else {
            return;
        };
        let key = tab.key.clone();
        match reply {
            AdminReply::Failed => cx.notify(),
            AdminReply::Applied(applied) => {
                let n = applied.count;
                self.toast(
                    Status::Ok,
                    &format!("Applied {n} change{}.", if n == 1 { "" } else { "s" }),
                    cx,
                );
                let on_screen = self.project(cx) == Some(project);
                let Some(tab) = self
                    .projects
                    .get_mut(&project)
                    .and_then(|open| open.db.table_tab_mut(&key))
                else {
                    return;
                };
                let blocked = tab.leave_blocked();
                if let Some(to) = &applied.renamed_to {
                    tab.table.name = to.clone();
                    // The tab is opened again under the new name, so its key and the saved layout
                    // name the new table. A tab with pending row edits keeps its old key.
                    if !blocked && on_screen {
                        let (conn, table, view) = (tab.conn, tab.table.clone(), tab.view);
                        self.discard_db_tab(project, &key, cx);
                        self.open_db_table(conn, table.clone(), cx);
                        let new_key = crate::state::db::db_table_key(conn, &table);
                        if let Some(tab) = self.db_tab_mut(&new_key, cx) {
                            tab.view = view;
                        }
                        return;
                    }
                }
                self.db_table_props_reload_in(project, &key, cx);
                if applied.touches_columns && !blocked {
                    self.db_table_reload_in(project, &key, true, cx);
                }
            }
        }
    }

    // ── The add and edit dialogs ────────────────────────────────────

    /// Open a dialog, its fields filled from what it edits.
    pub(crate) fn db_props_open_dialog(
        &mut self,
        key: &str,
        kind: DialogKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.db_tab_read_only(key, cx) {
            return;
        }
        let Some((_, tab)) = self.db_tab_with_db(key, cx) else {
            return;
        };
        if tab.ms_props().is_some() {
            return self.db_ms_props_open_dialog(key, kind, window, cx);
        }
        let Some(props) = tab.pg_props() else {
            return;
        };
        let mut dialog = PropsDialog::new(kind.clone());
        let (values, placeholders): (Vec<String>, Vec<&str>) = match &kind {
            DialogKind::AddColumn | DialogKind::EditColumn(_) | DialogKind::EditNewColumn(_) => {
                let column = match &kind {
                    DialogKind::EditColumn(name) => props
                        .columns
                        .iter()
                        .find(|c| c.name == *name)
                        .map(|c| tab.batch.pg().column_view(&column_def(c))),
                    DialogKind::EditNewColumn(name) => tab
                        .batch
                        .pg()
                        .added_columns()
                        .into_iter()
                        .find(|c| c.name == *name)
                        .cloned(),
                    _ => None,
                }
                .unwrap_or_default();
                dialog.flags[0] = column.not_null;
                (
                    vec![
                        column.name,
                        column.data_type,
                        column.default.unwrap_or_default(),
                        column.comment.unwrap_or_default(),
                    ],
                    vec!["e.g.  shipped_at", "e.g.  timestamptz", "e.g.  now()", ""],
                )
            }
            DialogKind::AddConstraint => (
                vec![String::new(); 2],
                vec!["e.g.  orders_qty_check", "e.g.  CHECK (qty > 0)"],
            ),
            DialogKind::AddIndex => (
                vec![String::new(); 4],
                vec![
                    "e.g.  orders_customer_idx",
                    "e.g.  customer_id, created_at DESC",
                    "btree",
                    "e.g.  status = 'open'",
                ],
            ),
            DialogKind::Grant => (vec![String::new()], vec!["Role name or PUBLIC"]),
            // SQL Server's only
            DialogKind::RenameIndex(_) => return,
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

    pub(crate) fn db_props_close_dialog(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(tab) = self.db_tab_mut(key, cx) {
            tab.props_dialog = None;
            if let Some(widgets) = TableWidgets::of_mut(tab) {
                widgets.dialog.clear();
            }
            cx.notify();
        }
    }

    /// A check box of the dialog: `flag` indexes [`PropsDialog::flags`], or with `privilege` the
    /// privilege boxes.
    pub(crate) fn db_props_dialog_toggle(
        &mut self,
        key: &str,
        index: usize,
        privilege: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(dialog) = self
            .db_tab_mut(key, cx)
            .and_then(|tab| tab.props_dialog.as_mut())
        {
            let slot = if privilege {
                dialog.privileges.get_mut(index)
            } else {
                dialog.flags.get_mut(index)
            };
            if let Some(slot) = slot {
                *slot = !*slot;
            }
            cx.notify();
        }
    }

    /// Save: the dialog's values become pending changes, or the dialog says what is missing.
    pub(crate) fn db_props_dialog_save(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some((_, tab)) = self.db_tab_with_db(key, cx) else {
            return;
        };
        if tab.ms_props().is_some() {
            return self.db_ms_props_dialog_save(key, cx);
        }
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
        // A Save while the batch runs keeps the dialog and what was typed in it.
        let mut error = if tab.batch_applying() {
            Some("Cannot save: the batch is running.".to_string())
        } else if !self.db_tab_advanced(key, cx) {
            Some("Cannot save: the advanced mode is off for this connection.".to_string())
        } else {
            None
        };
        self.db_props_edit(key, cx, |batch, table, props| {
            if error.is_some() {
                return;
            }
            let originals: Vec<&str> = props.columns.iter().map(|c| c.name.as_str()).collect();
            match &dialog.kind {
                DialogKind::AddColumn
                | DialogKind::EditColumn(_)
                | DialogKind::EditNewColumn(_) => {
                    let column = ColumnDef {
                        name: at(0),
                        data_type: at(1),
                        not_null: dialog.flags[0],
                        default: optional(at(2)),
                        comment: optional(at(3)),
                    };
                    if column.name.is_empty() || column.data_type.is_empty() {
                        error = Some("A column needs a name and a type.".to_string());
                        return;
                    }
                    match &dialog.kind {
                        DialogKind::EditColumn(original) => {
                            let Some(found) = props.columns.iter().find(|c| c.name == *original)
                            else {
                                return;
                            };
                            if batch.column_taken(
                                &originals,
                                Some(original.as_str()),
                                None,
                                &column.name,
                            ) {
                                error = Some(format!("A column named {} exists.", column.name));
                                return;
                            }
                            batch.edit_column(table, &column_def(found), &column);
                        }
                        DialogKind::EditNewColumn(old) => {
                            if batch.column_taken(
                                &originals,
                                None,
                                Some(old.as_str()),
                                &column.name,
                            ) {
                                error = Some(format!("A column named {} exists.", column.name));
                                return;
                            }
                            batch.replace_added_column(table, old, column);
                        }
                        _ => {
                            if batch.column_taken(&originals, None, None, &column.name) {
                                error = Some(format!("A column named {} exists.", column.name));
                                return;
                            }
                            batch.set(PgChange::AddColumn {
                                table: table.clone(),
                                column,
                            });
                        }
                    }
                }
                DialogKind::AddConstraint => {
                    if at(1).is_empty() {
                        error = Some("A constraint needs a definition.".to_string());
                        return;
                    }
                    batch.set(PgChange::AddConstraint {
                        table: table.clone(),
                        name: optional(at(0)),
                        definition: at(1),
                    });
                }
                DialogKind::AddIndex => {
                    let columns: Vec<String> = at(1)
                        .split(',')
                        .map(|c| c.trim().to_string())
                        .filter(|c| !c.is_empty())
                        .collect();
                    if columns.is_empty() {
                        error = Some("An index needs at least one column.".to_string());
                        return;
                    }
                    batch.set(PgChange::CreateIndex {
                        table: table.clone(),
                        index: IndexDef {
                            name: optional(at(0)),
                            unique: dialog.flags[0],
                            method: optional(at(2)),
                            columns,
                            predicate: optional(at(3)),
                            concurrently: dialog.flags[1],
                        },
                    });
                }
                DialogKind::Grant => {
                    let grantee = grantee_name(&at(0));
                    let ticked: Vec<String> = table_privileges(props.general.maintain)
                        .iter()
                        .zip(dialog.privileges)
                        .filter(|(_, on)| *on)
                        .map(|(k, _)| k.to_string())
                        .collect();
                    if grantee.is_empty() || ticked.is_empty() {
                        error = Some("A grant needs a role and a privilege.".to_string());
                        return;
                    }
                    let have = held(props, &grantee);
                    let (mut wanted, with_grant) =
                        batch.privileges_view(&grantee, &have.privileges);
                    for p in ticked {
                        if !wanted.contains(&p) {
                            wanted.push(p);
                        }
                    }
                    // An option already set in the grid stays set.
                    let with_grant = with_grant || dialog.flags[0];
                    batch.set_privileges(table, &grantee, &have, &wanted, with_grant);
                }
                DialogKind::RenameIndex(_) => {}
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

    /// Drop a pending new column, constraint or index (the row's × on a row the batch adds).
    pub(crate) fn db_props_remove_slot(
        &mut self,
        key: &str,
        slot: crate::state::db::changes::Slot,
        cx: &mut Context<Self>,
    ) {
        self.db_props_edit(key, cx, |batch, _, _| batch.unset(&slot));
    }

    // ── The data view's SQL preview ─────────────────────────────────

    /// The pending row edits as SQL text, a render error as a comment.
    fn db_table_preview_sql(&self, key: &str, cx: &App) -> Option<String> {
        let (db, tab) = self.db_tab_with_db(key, cx)?;
        let kind = db.connection(tab.conn)?.config.kind;
        let edits = TableWidgets::of(tab)?.grid.read(cx).edits(cx);
        if edits.is_empty() {
            return None;
        }
        let lines: Vec<String> = edits
            .iter()
            .map(
                |edit| match kubiq_db::edit::render(kind, &tab.table, edit) {
                    Ok(sql) => format!("{sql};"),
                    Err(error) => format!("-- {error}"),
                },
            )
            .collect();
        Some(lines.join("\n"))
    }

    pub(crate) fn db_table_copy_preview(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(sql) = self.db_table_preview_sql(key, cx) {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(sql));
            self.toast(Status::Ok, "SQL copied.", cx);
        }
    }

    /// Open the pending row edits' SQL in a new SQL tab, to run there on its own.
    pub(crate) fn db_table_preview_to_sql(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(sql) = self.db_table_preview_sql(key, cx) else {
            return;
        };
        let Some((conn, database)) = self
            .db_tab_with_db(key, cx)
            .map(|(_, tab)| (tab.conn, tab.table.database.clone()))
        else {
            return;
        };
        self.open_db_sql_text(conn, database, sql, cx);
    }
}
