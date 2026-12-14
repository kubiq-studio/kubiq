//! The pending batch of a SQL Server table tab and of the Logins and users panel: each edit is
//! one [`MsChange`] in a [`ChangeBatch<MsChange>`], keyed by its [`MsSlot`], exactly as a
//! PostgreSQL edit is a `PgChange` keyed by its `Slot` ([`super::changes`]). An edit back to the
//! original value removes the change.
//!
//! **Order.** The host runs a batch in [`kubiq_db::mssql::change::run_order`]: principals first,
//! then the table changes in the order given, then permissions, then the principal drops. The
//! phase here ([`AdminChange::phase`]) keeps that order and orders the table changes inside it:
//! drops, column renames, column adds and alters, constraint and index adds, descriptions, the
//! table rename, the owner. The host's stable sort leaves that order as it is, so the preview
//! shows the batch in the order it runs. A change that runs after a rename is rewritten at that
//! time to name the new name.
//!
//! **Companions.** A SQL Server default is a named constraint: a column with a default is
//! dropped after a `SetColumnDefault` that drops its constraint ([`drop_column`]), and a changed
//! default drops the old constraint and adds the new one. A revoke or a deny of a permission held
//! `WITH GRANT OPTION` cascades ([`set_permission`]).

use kubiq_db::mssql::change::{
    ColumnDef, MsChange, Render, TableTarget, batch_is_transactional, carries_secret, render,
    render_batch,
};
use kubiq_db::mssql::{MsColumn, MsGrantState, TableProps};

use super::changes::{AdminChange, ChangeBatch};

/// What one pending SQL Server change edits. Two changes with the same slot cannot both be
/// pending. Table changes name the table's columns, constraints and indexes by their original
/// names; principal changes name their principal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MsSlot {
    TableName,
    Owner,
    TableComment,
    AddColumn(String),
    DropColumn(String),
    ColumnName(String),
    /// `ALTER COLUMN`: the type, the nullability and the collation together.
    ColumnType(String),
    ColumnDefault(String),
    ColumnComment(String),
    AddConstraint(String),
    DropConstraint(String),
    CheckConstraint(String),
    CreateIndex(String),
    DropIndex(String),
    IndexName(String),
    /// One permission of one principal on the table: a grant, a deny or a revoke.
    Permission(String, String),
    // ── Principals ──
    CreateLogin(String),
    /// An `AlterLogin` of the options, without a password.
    LoginOptions(String),
    /// An `AlterLogin` that sets the password and nothing else.
    LoginPassword(String),
    LoginName(String),
    LoginEnabled(String),
    DropLogin(String),
    CreateServerRole(String),
    DropServerRole(String),
    /// An add or a drop of one server role membership: the role, then the member.
    ServerMember(String, String),
    CreateUser(String),
    UserAttrs(String),
    DropUser(String),
    CreateRole(String),
    DropRole(String),
    /// An add or a drop of one database role membership: the role, then the member.
    RoleMember(String, String),
}

impl MsSlot {
    /// The original column this slot edits, if it edits one.
    fn column(&self) -> Option<&str> {
        match self {
            MsSlot::DropColumn(name)
            | MsSlot::ColumnName(name)
            | MsSlot::ColumnType(name)
            | MsSlot::ColumnDefault(name)
            | MsSlot::ColumnComment(name) => Some(name),
            _ => None,
        }
    }
}

/// The slot of a change.
pub fn slot(change: &MsChange) -> MsSlot {
    use MsChange::*;
    match change {
        RenameTable { .. } => MsSlot::TableName,
        SetOwner { .. } => MsSlot::Owner,
        SetTableComment { .. } => MsSlot::TableComment,
        AddColumn { column, .. } => MsSlot::AddColumn(column.name.clone()),
        DropColumn { name, .. } => MsSlot::DropColumn(name.clone()),
        RenameColumn { from, .. } => MsSlot::ColumnName(from.clone()),
        AlterColumn { name, .. } => MsSlot::ColumnType(name.clone()),
        SetColumnDefault { column, .. } => MsSlot::ColumnDefault(column.clone()),
        SetColumnComment { name, .. } => MsSlot::ColumnComment(name.clone()),
        AddConstraint {
            name, definition, ..
        } => MsSlot::AddConstraint(name.clone().unwrap_or_else(|| definition.clone())),
        DropConstraint { name, .. } => MsSlot::DropConstraint(name.clone()),
        CheckConstraint { name, .. } => MsSlot::CheckConstraint(name.clone()),
        CreateIndex { index, .. } => MsSlot::CreateIndex(index.name.clone()),
        DropIndex { name, .. } => MsSlot::DropIndex(name.clone()),
        RenameIndex { from, .. } => MsSlot::IndexName(from.clone()),
        Grant {
            grantee,
            permissions,
            ..
        }
        | Deny {
            grantee,
            permissions,
            ..
        }
        | Revoke {
            grantee,
            permissions,
            ..
        } => MsSlot::Permission(grantee.clone(), permissions.join(", ")),
        CreateLogin { name, .. } => MsSlot::CreateLogin(name.clone()),
        AlterLogin {
            name,
            password: Some(_),
            ..
        } => MsSlot::LoginPassword(name.clone()),
        AlterLogin { name, .. } => MsSlot::LoginOptions(name.clone()),
        RenameLogin { from, .. } => MsSlot::LoginName(from.clone()),
        SetLoginEnabled { name, .. } => MsSlot::LoginEnabled(name.clone()),
        DropLogin { name } => MsSlot::DropLogin(name.clone()),
        CreateServerRole { name, .. } => MsSlot::CreateServerRole(name.clone()),
        DropServerRole { name } => MsSlot::DropServerRole(name.clone()),
        AddServerRoleMember { role, member } | DropServerRoleMember { role, member } => {
            MsSlot::ServerMember(role.clone(), member.clone())
        }
        CreateUser { name, .. } => MsSlot::CreateUser(name.clone()),
        AlterUser { name, .. } => MsSlot::UserAttrs(name.clone()),
        DropUser { name, .. } => MsSlot::DropUser(name.clone()),
        CreateRole { name, .. } => MsSlot::CreateRole(name.clone()),
        DropRole { name, .. } => MsSlot::DropRole(name.clone()),
        AddRoleMember { role, member, .. } | DropRoleMember { role, member, .. } => {
            MsSlot::RoleMember(role.clone(), member.clone())
        }
    }
}

/// The phase of `run_order`: the host sorts by it, stable inside a phase.
fn host_phase(change: &MsChange) -> u8 {
    use MsChange::*;
    match change {
        CreateLogin { .. }
        | AlterLogin { .. }
        | RenameLogin { .. }
        | SetLoginEnabled { .. }
        | CreateServerRole { .. } => 0,
        AddServerRoleMember { .. } => 1,
        CreateUser { .. } | AlterUser { .. } | CreateRole { .. } => 2,
        AddRoleMember { .. } => 3,
        Grant { .. } | Deny { .. } | Revoke { .. } => 5,
        DropRoleMember { .. } => 6,
        DropRole { .. } => 7,
        DropUser { .. } => 8,
        DropServerRoleMember { .. } => 9,
        DropServerRole { .. } => 10,
        DropLogin { .. } => 11,
        _ => 4,
    }
}

/// The order of the table changes inside the host's table phase: 0 the constraint, index and
/// default drops, 1 the column drops, 2 the column and index renames, 3 the column adds and
/// alters and the new defaults, 4 the constraint and index adds, 5 the descriptions, 6 the
/// table rename, 7 the owner.
fn table_step(change: &MsChange) -> u8 {
    use MsChange::*;
    match change {
        DropConstraint { .. } | DropIndex { .. } | SetColumnDefault { default: None, .. } => 0,
        DropColumn { .. } => 1,
        RenameColumn { .. } | RenameIndex { .. } => 2,
        AddColumn { .. } | AlterColumn { .. } | SetColumnDefault { .. } => 3,
        AddConstraint { .. } | CreateIndex { .. } | CheckConstraint { .. } => 4,
        SetTableComment { .. } | SetColumnComment { .. } => 5,
        RenameTable { .. } => 6,
        SetOwner { .. } => 7,
        _ => 0,
    }
}

impl AdminChange for MsChange {
    type Slot = MsSlot;

    fn slot(&self) -> MsSlot {
        slot(self)
    }

    fn is_other(_: &MsSlot) -> bool {
        false
    }

    fn phase(&self) -> u8 {
        host_phase(self) * 10 + table_step(self)
    }

    /// A column change that runs after the column's rename names the new column name. The owner
    /// and the permissions run after the table rename and name the new table name.
    fn prepared(&self, all: &[Self]) -> Self {
        let mut change = self.clone();
        let renamed_column = |name: &str| {
            all.iter().find_map(|c| match c {
                MsChange::RenameColumn { from, to, .. } if from == name => Some(to.clone()),
                _ => None,
            })
        };
        let table_renamed = all.iter().find_map(AdminChange::renames_table);
        match &mut change {
            MsChange::AlterColumn { name, .. }
            | MsChange::SetColumnComment { name, .. }
            | MsChange::SetColumnDefault { column: name, .. } => {
                if let Some(to) = renamed_column(name) {
                    *name = to;
                }
            }
            MsChange::SetOwner { table, .. }
            | MsChange::Grant { table, .. }
            | MsChange::Deny { table, .. }
            | MsChange::Revoke { table, .. } => {
                if let Some(to) = table_renamed {
                    table.name = to.to_string();
                }
            }
            _ => {}
        }
        change
    }

    fn target(&self) -> Option<String> {
        use MsChange::*;
        Some(match self {
            DropColumn { name, .. } => format!("column {name}"),
            DropConstraint { name, .. } => format!("constraint {name}"),
            DropIndex { name, .. } => format!("index {name}"),
            AlterColumn { name, .. } => format!("the type of column {name}"),
            Deny {
                grantee,
                permissions,
                ..
            } => format!("{} from {grantee} (deny)", permissions.join(", ")),
            Revoke {
                grantee,
                permissions,
                ..
            } => format!("{} from {grantee}", permissions.join(", ")),
            DropLogin { name } => format!("login {name}"),
            SetLoginEnabled {
                name,
                enabled: false,
            } => format!("the connections of login {name}"),
            DropServerRole { name } => format!("server role {name}"),
            DropServerRoleMember { role, member } => format!("{member} from {role}"),
            DropUser { name, .. } => format!("user {name}"),
            DropRole { name, .. } => format!("role {name}"),
            DropRoleMember { role, member, .. } => format!("{member} from {role}"),
            _ => return None,
        })
    }

    fn render(&self, mode: Render) -> Result<Vec<String>, String> {
        render(self, mode)
    }

    fn carries_secret(&self) -> bool {
        carries_secret(self)
    }

    fn secret_comment(&self) -> String {
        let (verb, name) = match self {
            MsChange::CreateLogin { name, .. } => ("CREATE", name.as_str()),
            MsChange::AlterLogin { name, .. } => ("ALTER", name.as_str()),
            _ => ("ALTER", ""),
        };
        format!(
            "-- {verb} LOGIN [{name}] with a password: runs only through Apply in the Logins and users panel."
        )
    }

    fn render_batch(changes: &[Self], mode: Render) -> Result<Vec<String>, String> {
        render_batch(changes, mode)
    }

    fn transactional(changes: &[Self]) -> bool {
        batch_is_transactional(changes)
    }

    fn wire(changes: Vec<Self>) -> kubiq_db::admin::AdminBatch {
        kubiq_db::admin::AdminBatch::Ms(changes)
    }

    fn renames_table(&self) -> Option<&str> {
        match self {
            MsChange::RenameTable { to, .. } => Some(to.as_str()),
            _ => None,
        }
    }

    fn touches_columns(&self) -> bool {
        matches!(
            self,
            MsChange::AddColumn { .. }
                | MsChange::DropColumn { .. }
                | MsChange::RenameColumn { .. }
                | MsChange::AlterColumn { .. }
                | MsChange::RenameTable { .. }
        )
    }
}

/// The table every change of a SQL Server tab names: its catalog database, schema and name.
pub fn target(props: &TableProps) -> TableTarget {
    TableTarget {
        database: props.general.database.clone(),
        schema: props.general.schema.clone(),
        name: props.general.name.clone(),
    }
}

// ── Columns ─────────────────────────────────────────────────────────

/// What the column editor edits of an existing column.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MsColumnForm {
    pub name: String,
    pub data_type: String,
    pub not_null: bool,
    pub collation: Option<String>,
    /// The default's expression.
    pub default: Option<String>,
    pub comment: Option<String>,
}

impl MsColumnForm {
    pub fn of(column: &MsColumn) -> Self {
        Self {
            name: column.name.clone(),
            data_type: column.data_type.clone(),
            not_null: column.not_null,
            collation: column.collation.clone(),
            default: column.default.clone(),
            comment: column.comment.clone(),
        }
    }
}

/// Whether anything is pending on the original column `name`.
pub fn column_dirty(batch: &ChangeBatch<MsChange>, name: &str) -> bool {
    batch
        .changes()
        .iter()
        .any(|c| slot(c).column() == Some(name))
}

/// The column as it will be: `original` with the pending changes on it.
pub fn column_view(batch: &ChangeBatch<MsChange>, original: &MsColumn) -> MsColumnForm {
    let mut view = MsColumnForm::of(original);
    let own = |name: &str| name == original.name;
    for change in batch.changes() {
        match change {
            MsChange::RenameColumn { from, to, .. } if own(from) => view.name = to.clone(),
            MsChange::AlterColumn {
                name,
                data_type,
                not_null,
                collation,
                ..
            } if own(name) => {
                view.data_type = data_type.clone();
                view.not_null = *not_null;
                view.collation = collation.clone();
            }
            MsChange::SetColumnDefault {
                column, default, ..
            } if own(column) => view.default = default.clone(),
            MsChange::SetColumnComment { name, comment, .. } if own(name) => {
                view.comment = comment.clone()
            }
            _ => {}
        }
    }
    view
}

/// Make the column `original` read as `wanted`: one change per thing that differs, none for a
/// thing back to its original. A pending drop of the column is taken back. A computed column
/// keeps its type and has no default. A changed default drops the old default constraint and
/// adds the new one, named `DF_<table>_<column>`.
pub fn edit_column(
    batch: &mut ChangeBatch<MsChange>,
    table: &TableTarget,
    original: &MsColumn,
    wanted: &MsColumnForm,
) {
    let was = MsColumnForm::of(original);
    let name = original.name.clone();
    let t = || table.clone();
    batch.unset(&MsSlot::DropColumn(name.clone()));
    // the companion of a drop goes with it
    if matches!(
        batch.get(&MsSlot::ColumnDefault(name.clone())),
        Some(MsChange::SetColumnDefault { default: None, .. })
    ) {
        batch.unset(&MsSlot::ColumnDefault(name.clone()));
    }
    let computed = original.computed.is_some();
    let altered = !computed
        && (wanted.data_type != was.data_type
            || wanted.not_null != was.not_null
            || wanted.collation != was.collation);
    batch.put(
        MsSlot::ColumnType(name.clone()),
        altered.then(|| MsChange::AlterColumn {
            table: t(),
            name: name.clone(),
            data_type: wanted.data_type.clone(),
            not_null: wanted.not_null,
            collation: wanted.collation.clone(),
        }),
    );
    let defaulted = !computed && wanted.default != was.default;
    batch.put(
        MsSlot::ColumnDefault(name.clone()),
        defaulted.then(|| MsChange::SetColumnDefault {
            table: t(),
            column: name.clone(),
            drop: original.default.as_ref().and(original.default_name.clone()),
            default: wanted.default.clone(),
            name: None,
        }),
    );
    batch.put(
        MsSlot::ColumnComment(name.clone()),
        (wanted.comment != was.comment).then(|| MsChange::SetColumnComment {
            table: t(),
            name: name.clone(),
            comment: wanted.comment.clone(),
        }),
    );
    batch.put(
        MsSlot::ColumnName(name.clone()),
        (wanted.name != was.name).then(|| MsChange::RenameColumn {
            table: t(),
            from: name.clone(),
            to: wanted.name.clone(),
        }),
    );
}

/// Drop the original column, or take a pending drop back. Its other pending changes go, since
/// they would act on a column that is gone. A column with a default first drops its default
/// constraint: SQL Server refuses to drop a column a constraint depends on.
pub fn toggle_drop_column(
    batch: &mut ChangeBatch<MsChange>,
    table: &TableTarget,
    original: &MsColumn,
) {
    let name = original.name.as_str();
    if batch.has(&MsSlot::DropColumn(name.to_string())) {
        batch.unset(&MsSlot::DropColumn(name.to_string()));
        batch.unset(&MsSlot::ColumnDefault(name.to_string()));
        return;
    }
    batch.retain(|c| slot(c).column() != Some(name));
    if let (Some(_), Some(constraint)) = (&original.default, &original.default_name) {
        batch.set(MsChange::SetColumnDefault {
            table: table.clone(),
            column: name.to_string(),
            drop: Some(constraint.clone()),
            default: None,
            name: None,
        });
    }
    batch.set(MsChange::DropColumn {
        table: table.clone(),
        name: name.to_string(),
    });
}

/// The new columns, in the order they were added.
pub fn added_columns(batch: &ChangeBatch<MsChange>) -> Vec<&ColumnDef> {
    batch
        .changes()
        .iter()
        .filter_map(|c| match c {
            MsChange::AddColumn { column, .. } => Some(column),
            _ => None,
        })
        .collect()
}

/// Whether `name` is taken for a column other than the one edited, as
/// [`ChangeBatch::column_taken`] answers for PostgreSQL: a column takes its original name and its
/// new name, and a column with a pending drop takes none.
pub fn column_taken(
    batch: &ChangeBatch<MsChange>,
    originals: &[&str],
    editing: Option<&str>,
    editing_new: Option<&str>,
    name: &str,
) -> bool {
    let renamed = |from: &str| {
        batch.changes().iter().find_map(|c| match c {
            MsChange::RenameColumn { from: f, to, .. } if f == from => Some(to.as_str()),
            _ => None,
        })
    };
    // SQL Server compares column names without case under the usual collations
    let same = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
    let by_original = originals.iter().any(|c| {
        Some(*c) != editing
            && !batch.has(&MsSlot::DropColumn(c.to_string()))
            && (same(c, name) || renamed(c).is_some_and(|r| same(r, name)))
    });
    let by_added = added_columns(batch)
        .iter()
        .any(|c| Some(c.name.as_str()) != editing_new && same(&c.name, name));
    by_original || by_added
}

/// Replace the pending new column `old` with `column`.
pub fn replace_added_column(
    batch: &mut ChangeBatch<MsChange>,
    table: &TableTarget,
    old: &str,
    column: ColumnDef,
) {
    batch.unset(&MsSlot::AddColumn(old.to_string()));
    batch.set(MsChange::AddColumn {
        table: table.clone(),
        column,
    });
}

// ── Permissions ─────────────────────────────────────────────────────

/// Every grantee of a table permission, once each, in catalog order.
pub fn grantees(props: &TableProps) -> Vec<&str> {
    let mut out: Vec<&str> = Vec::new();
    for p in props.permissions.iter().filter(|p| p.column.is_none()) {
        if !out.contains(&p.grantee.as_str()) {
            out.push(p.grantee.as_str());
        }
    }
    out
}

/// What `grantee` holds of `permission` on the table now. `None`: no row.
pub fn held_permission(
    props: &TableProps,
    grantee: &str,
    permission: &str,
) -> Option<MsGrantState> {
    props
        .permissions
        .iter()
        .find(|p| p.column.is_none() && p.grantee == grantee && p.permission == permission)
        .map(|p| p.state)
}

/// What `grantee` will hold of `permission`: the pending change, else what it holds now.
pub fn permission_view(
    batch: &ChangeBatch<MsChange>,
    held: Option<MsGrantState>,
    grantee: &str,
    permission: &str,
) -> Option<MsGrantState> {
    match batch.get(&MsSlot::Permission(grantee.into(), permission.into())) {
        Some(MsChange::Grant {
            with_grant: true, ..
        }) => Some(MsGrantState::GrantWithGrant),
        Some(MsChange::Grant { .. }) => Some(MsGrantState::Grant),
        Some(MsChange::Deny { .. }) => Some(MsGrantState::Deny),
        Some(MsChange::Revoke {
            grant_option_only: true,
            ..
        }) => Some(MsGrantState::Grant),
        Some(MsChange::Revoke { .. }) => None,
        _ => held,
    }
}

/// The state a Permissions cell goes to on a click: none, Grant, With grant, Deny, none.
pub fn next_state(state: Option<MsGrantState>) -> Option<MsGrantState> {
    match state {
        None => Some(MsGrantState::Grant),
        Some(MsGrantState::Grant) => Some(MsGrantState::GrantWithGrant),
        Some(MsGrantState::GrantWithGrant) => Some(MsGrantState::Deny),
        Some(MsGrantState::Deny) => None,
    }
}

/// Make `grantee` hold `wanted` of `permission`, from `held`: a GRANT (a GRANT also removes a
/// DENY), a GRANT WITH GRANT OPTION, a DENY, a REVOKE, or a REVOKE GRANT OPTION FOR that keeps
/// the grant. A deny or a revoke of a permission held with the grant option cascades to what the
/// grantee granted on, which SQL Server requires. Back to `held` removes the change.
pub fn set_permission(
    batch: &mut ChangeBatch<MsChange>,
    table: &TableTarget,
    grantee: &str,
    permission: &str,
    held: Option<MsGrantState>,
    wanted: Option<MsGrantState>,
) {
    let slot = MsSlot::Permission(grantee.into(), permission.into());
    let cascade = held == Some(MsGrantState::GrantWithGrant);
    let (table, grantee, permissions) =
        (table.clone(), grantee.to_string(), vec![permission.into()]);
    let change = (wanted != held).then(|| match wanted {
        None => MsChange::Revoke {
            table,
            grantee,
            permissions,
            columns: Vec::new(),
            grant_option_only: false,
            cascade,
        },
        Some(MsGrantState::Grant) if cascade => MsChange::Revoke {
            table,
            grantee,
            permissions,
            columns: Vec::new(),
            grant_option_only: true,
            cascade: true,
        },
        Some(MsGrantState::Grant) | Some(MsGrantState::GrantWithGrant) => MsChange::Grant {
            table,
            grantee,
            permissions,
            columns: Vec::new(),
            with_grant: wanted == Some(MsGrantState::GrantWithGrant),
        },
        Some(MsGrantState::Deny) => MsChange::Deny {
            table,
            grantee,
            permissions,
            columns: Vec::new(),
            cascade,
        },
    });
    batch.put(slot, change);
}

/// The grantees with a pending permission change and no table permission now, in the order they
/// were added.
pub fn new_grantees(batch: &ChangeBatch<MsChange>, held: &[&str]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for c in batch.changes() {
        if let MsSlot::Permission(grantee, _) = slot(c)
            && !held.contains(&grantee.as_str())
            && !out.contains(&grantee)
        {
            out.push(grantee);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use kubiq_db::mssql::change::IndexDef;

    fn table() -> TableTarget {
        TableTarget {
            database: "shop".into(),
            schema: "dbo".into(),
            name: "orders".into(),
        }
    }

    fn qty() -> MsColumn {
        MsColumn {
            name: "qty".into(),
            data_type: "int".into(),
            not_null: true,
            default: Some("((0))".into()),
            default_name: Some("DF_orders_qty".into()),
            ..MsColumn::default()
        }
    }

    #[test]
    fn a_column_with_a_default_drops_its_constraint_first() {
        let mut batch = ChangeBatch::<MsChange>::default();
        batch.set(MsChange::SetColumnComment {
            table: table(),
            name: "qty".into(),
            comment: Some("n".into()),
        });
        toggle_drop_column(&mut batch, &table(), &qty());
        assert_eq!(batch.len(), 2, "the comment goes, the companion comes");
        let sql = batch.preview_sql();
        let drop_default = sql.find("DROP CONSTRAINT [DF_orders_qty]").unwrap();
        let drop_column = sql.find("DROP COLUMN [qty]").unwrap();
        assert!(drop_default < drop_column, "{sql}");
        assert_eq!(batch.destructive_targets(), ["column qty"]);
        toggle_drop_column(&mut batch, &table(), &qty());
        assert!(batch.is_empty(), "the undo takes the companion too");
    }

    #[test]
    fn a_column_edit_is_one_change_per_thing_and_back_is_none() {
        let mut batch = ChangeBatch::<MsChange>::default();
        let mut wanted = MsColumnForm::of(&qty());
        wanted.name = "quantity".into();
        wanted.not_null = false;
        wanted.default = Some("1".into());
        edit_column(&mut batch, &table(), &qty(), &wanted);
        assert_eq!(batch.len(), 3);
        assert_eq!(column_view(&batch, &qty()), wanted);
        assert!(column_dirty(&batch, "qty"));
        // the rename runs before the alter and the default, which name the new name
        let sql = batch.preview_sql();
        let rename = sql.find("sp_rename").unwrap();
        let alter = sql.find("ALTER COLUMN [quantity] int NULL").unwrap();
        let default = sql
            .find("ADD CONSTRAINT [DF_orders_quantity] DEFAULT (1) FOR [quantity]")
            .unwrap();
        assert!(rename < alter && rename < default, "{sql}");
        assert!(sql.contains("DROP CONSTRAINT [DF_orders_qty]"), "{sql}");
        edit_column(&mut batch, &table(), &qty(), &MsColumnForm::of(&qty()));
        assert!(batch.is_empty());
    }

    #[test]
    fn the_owner_and_the_permissions_name_the_renamed_table() {
        let mut batch = ChangeBatch::<MsChange>::default();
        set_permission(
            &mut batch,
            &table(),
            "app",
            "SELECT",
            None,
            Some(MsGrantState::Grant),
        );
        batch.set(MsChange::SetOwner {
            table: table(),
            owner: Some("app".into()),
        });
        batch.set(MsChange::RenameTable {
            table: table(),
            to: "orders2".into(),
        });
        let sent = batch.batch();
        assert!(matches!(sent[0], MsChange::RenameTable { .. }));
        assert!(matches!(&sent[1], MsChange::SetOwner { table, .. } if table.name == "orders2"));
        assert!(matches!(&sent[2], MsChange::Grant { table, .. } if table.name == "orders2"));
        // the host's run order leaves the batch as it is
        assert_eq!(kubiq_db::mssql::change::run_order(&sent), [0, 1, 2]);
        assert!(matches!(batch.wire(), kubiq_db::admin::AdminBatch::Ms(c) if c.len() == 3));
    }

    #[test]
    fn a_permission_cycles_through_its_three_states() {
        let mut batch = ChangeBatch::<MsChange>::default();
        let t = table();
        let mut state = None;
        let mut seen = Vec::new();
        for _ in 0..4 {
            state = next_state(state);
            set_permission(&mut batch, &t, "app", "SELECT", None, state);
            assert_eq!(permission_view(&batch, None, "app", "SELECT"), state);
            seen.push(batch.preview_sql());
        }
        assert!(seen[0].contains("GRANT SELECT ON OBJECT::[dbo].[orders] TO [app]"));
        assert!(seen[1].contains("WITH GRANT OPTION"));
        assert!(seen[2].contains("DENY SELECT"));
        assert!(batch.is_empty(), "back to none is no change");
        assert_eq!(new_grantees(&batch, &[]), Vec::<String>::new());
    }

    #[test]
    fn a_permission_held_with_the_grant_option_cascades() {
        let mut batch = ChangeBatch::<MsChange>::default();
        let held = Some(MsGrantState::GrantWithGrant);
        set_permission(&mut batch, &table(), "app", "SELECT", held, None);
        let sql = batch.preview_sql();
        assert!(
            sql.contains("REVOKE SELECT") && sql.contains("CASCADE"),
            "{sql}"
        );
        assert_eq!(batch.destructive_targets(), ["SELECT from app"]);
        set_permission(
            &mut batch,
            &table(),
            "app",
            "SELECT",
            held,
            Some(MsGrantState::Grant),
        );
        assert!(batch.preview_sql().contains("GRANT OPTION FOR SELECT"));
        assert_eq!(
            permission_view(&batch, held, "app", "SELECT"),
            Some(MsGrantState::Grant)
        );
        assert_eq!(new_grantees(&batch, &[]), ["app"]);
        assert!(new_grantees(&batch, &["app"]).is_empty());
    }

    #[test]
    fn new_columns_and_names_are_checked_without_case() {
        let mut batch = ChangeBatch::<MsChange>::default();
        batch.set(MsChange::AddColumn {
            table: table(),
            column: ColumnDef {
                name: "note".into(),
                data_type: "nvarchar(40)".into(),
                ..ColumnDef::default()
            },
        });
        assert!(column_taken(&batch, &["qty"], None, None, "NOTE"));
        assert!(column_taken(&batch, &["qty"], None, None, "Qty"));
        assert!(!column_taken(&batch, &["qty"], Some("qty"), None, "qty"));
        replace_added_column(
            &mut batch,
            &table(),
            "note",
            ColumnDef {
                name: "memo".into(),
                data_type: "nvarchar(40)".into(),
                ..ColumnDef::default()
            },
        );
        assert_eq!(added_columns(&batch)[0].name, "memo");
        assert!(batch.touches_columns() && batch.len() == 1);
    }

    #[test]
    fn drops_run_before_adds_and_a_resumable_index_runs_alone() {
        let mut batch = ChangeBatch::<MsChange>::default();
        batch.set(MsChange::CreateIndex {
            table: table(),
            index: IndexDef {
                name: "ix".into(),
                columns: vec!["qty".into()],
                ..IndexDef::default()
            },
        });
        batch.set(MsChange::DropIndex {
            table: table(),
            name: "ix".into(),
        });
        assert!(matches!(batch.batch()[0], MsChange::DropIndex { .. }));
        assert!(batch.render_error().is_none() && batch.transactional());
        batch.set(MsChange::CreateIndex {
            table: table(),
            index: IndexDef {
                name: "ix2".into(),
                columns: vec!["qty".into()],
                online: true,
                resumable: true,
                ..IndexDef::default()
            },
        });
        assert!(batch.render_error().is_some() && !batch.transactional());
    }
}
