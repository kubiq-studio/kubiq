//! The pending batch of a SQL Server table tab and of the Logins and users panel: each edit is
//! one [`MsChange`] in a [`ChangeBatch<MsChange>`], keyed by its [`MsSlot`], exactly as a
//! PostgreSQL edit is a `PgChange` keyed by its `Slot` ([`super::changes`]). An edit back to the
//! original value removes the change.
//!
//! **Order.** The host runs a batch in [`kubiq_db::mssql::change::run_order`], by the phase of
//! [`kubiq_db::mssql::change::phase`]: revokes and principal drops first, then the principal
//! creates, then the table changes in the order given, then grants and denies, then the renames.
//! The phase here ([`AdminChange::phase`]) is the host's, and orders the table changes inside it:
//! drops, column adds and alters, new defaults, constraint and index adds, descriptions, the
//! owner. The host's stable sort leaves that order as it is, so the preview shows the batch in the
//! order it runs. Every change names the table, its columns and the principals by their names
//! before the batch: the renames run last.
//!
//! **Companions.** A SQL Server default is a named constraint: a column with a default is
//! dropped after a `SetColumnDefault` that drops its constraint ([`toggle_drop_column`]), and a
//! changed default drops the old constraint and adds the new one under the old name. A type
//! change of a column with a default drops the default before the `ALTER COLUMN` and adds it back
//! after it ([`edit_column`]). The Pending strip removes a companion with its change
//! ([`AdminChange::companions`]). A revoke or a deny of a permission held `WITH GRANT OPTION`
//! cascades ([`set_permission`]).

use kubiq_db::mssql::change::{
    ColumnDef, MsChange, Render, TableTarget, batch_is_transactional, carries_secret,
    phase as host_phase, render, render_batch,
};
use kubiq_db::mssql::{MsColumn, MsConstraintKind, MsGrantState, TableProps};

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
    /// A default set, changed or dropped with its drop and add in one change.
    ColumnDefault(String),
    /// The drop of a column's default constraint alone: the companion of a column drop or of a
    /// type change.
    ColumnDefaultDrop(String),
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
            | MsSlot::ColumnDefaultDrop(name)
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
        SetColumnDefault {
            column,
            drop: Some(_),
            default: None,
            ..
        } => MsSlot::ColumnDefaultDrop(column.clone()),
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

/// The order of the changes inside the host's table phase (11), which keeps the order given: 0
/// the constraint, index and default drops, 1 the column drops, 3 the column adds and alters, 4
/// the new defaults and the constraint and index adds, 5 the descriptions, 7 the owner. A new
/// default runs after the `ALTER COLUMN` its drop made possible. 0 for every other phase.
fn table_step(change: &MsChange) -> u8 {
    use MsChange::*;
    match change {
        DropConstraint { .. } | DropIndex { .. } | SetColumnDefault { default: None, .. } => 0,
        DropColumn { .. } => 1,
        AddColumn { .. } | AlterColumn { .. } => 3,
        SetColumnDefault { .. }
        | AddConstraint { .. }
        | CreateIndex { .. }
        | CheckConstraint { .. } => 4,
        SetTableComment { .. } | SetColumnComment { .. } => 5,
        SetOwner { .. } => 7,
        _ => 0,
    }
}

/// The column a batch renames to `name`, by its original name: changes name a column by its name
/// before the batch.
fn renamed_from<'a>(all: &'a [MsChange], name: &str) -> Option<&'a str> {
    all.iter().find_map(|c| match c {
        MsChange::RenameColumn { from, to, .. } if to == name => Some(from.as_str()),
        _ => None,
    })
}

impl AdminChange for MsChange {
    type Slot = MsSlot;

    fn slot(&self) -> MsSlot {
        slot(self)
    }

    fn is_other(_: &MsSlot) -> bool {
        false
    }

    /// The host's phase ([`kubiq_db::mssql::change::phase`]) and the order inside the table
    /// phase ([`table_step`]). The host's sort is stable, so it runs the batch in this order.
    fn phase(&self) -> u8 {
        let host = u8::try_from(host_phase(self)).unwrap_or(u8::MAX / 10);
        host * 10 + table_step(self)
    }

    /// Every change names the table and its columns by their names before the batch, and the
    /// renames run last, so a change runs as it is made. A new index's columns are typed: one
    /// typed by the new name of a renamed column is named by its original name.
    fn prepared(&self, all: &[Self]) -> Self {
        let mut change = self.clone();
        if let MsChange::CreateIndex { index, .. } = &mut change {
            for column in index.columns.iter_mut().chain(index.include.iter_mut()) {
                let (name, order) = match column.split_once(' ') {
                    Some((name, order)) => (name.to_string(), format!(" {order}")),
                    None => (column.clone(), String::new()),
                };
                if let Some(from) = renamed_from(all, &name) {
                    *column = format!("{from}{order}");
                }
            }
        }
        change
    }

    /// A column drop and the drop of its default constraint are one edit. So are a type change,
    /// the drop of the column's default before it, and the default's re-add after it.
    fn companions(&self, all: &[Self]) -> Vec<MsSlot> {
        let has = |s: &MsSlot| all.iter().any(|c| slot(c) == *s);
        let column = match slot(self) {
            MsSlot::DropColumn(c) => return vec![MsSlot::ColumnDefaultDrop(c)],
            MsSlot::ColumnDefaultDrop(c) | MsSlot::ColumnType(c) => c,
            MsSlot::ColumnDefault(c) if has(&MsSlot::ColumnDefaultDrop(c.clone())) => c,
            _ => return Vec::new(),
        };
        if has(&MsSlot::DropColumn(column.clone())) {
            return vec![MsSlot::DropColumn(column)];
        }
        // the type change's trio: only when it holds the drop of the default
        if !has(&MsSlot::ColumnType(column.clone()))
            || !has(&MsSlot::ColumnDefaultDrop(column.clone()))
        {
            return Vec::new();
        }
        vec![
            MsSlot::ColumnDefaultDrop(column.clone()),
            MsSlot::ColumnDefault(column.clone()),
            MsSlot::ColumnType(column),
        ]
    }

    fn target(&self) -> Option<String> {
        use MsChange::*;
        Some(match self {
            DropColumn { name, .. } => format!("column {name}"),
            DropConstraint { name, .. } => format!("constraint {name}"),
            DropIndex { name, .. } => format!("index {name}"),
            // ALTER COLUMN restates all three, whichever of them changed
            AlterColumn {
                name,
                data_type,
                not_null,
                collation,
                ..
            } => format!(
                "column {name}, restated as {data_type} {}{}",
                if *not_null { "NOT NULL" } else { "NULL" },
                collation
                    .as_ref()
                    .map(|c| format!(" COLLATE {c}"))
                    .unwrap_or_default()
            ),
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
            MsChange::SetColumnComment { name, comment, .. } if own(name) => {
                view.comment = comment.clone()
            }
            _ => {}
        }
    }
    // a re-add or a new default wins over the drop before it
    match batch.get(&MsSlot::ColumnDefault(original.name.clone())) {
        Some(MsChange::SetColumnDefault { default, .. }) => view.default = default.clone(),
        _ if batch.has(&MsSlot::ColumnDefaultDrop(original.name.clone())) => view.default = None,
        _ => {}
    }
    view
}

/// Whether a type takes a collation: the character types do. A schema-qualified alias type
/// (`dbo.Phone`) may be one, so it keeps its collation and the server decides.
pub fn takes_collation(data_type: &str) -> bool {
    let base = data_type
        .split('(')
        .next()
        .unwrap_or_default()
        .trim()
        .trim_matches(['[', ']'])
        .to_ascii_lowercase();
    base.contains('.')
        || matches!(
            base.as_str(),
            "char" | "varchar" | "nchar" | "nvarchar" | "text" | "ntext"
        )
}

/// The type text without its spaces and in lower case, to compare two type texts.
fn same_type(a: &str, b: &str) -> bool {
    let norm = |t: &str| {
        t.chars()
            .filter(|c| !c.is_whitespace())
            .collect::<String>()
            .to_ascii_lowercase()
    };
    norm(a) == norm(b)
}

/// Make the column `original` read as `wanted`: one change per thing that differs, none for a
/// thing back to its original. A pending drop of the column is taken back. A computed column
/// keeps its type and has no default. A type change to a type that is not a character type
/// clears the collation.
///
/// A changed default drops the old default constraint and adds the new one under the old name
/// (`DF_<table>_<column>` when there was none). SQL Server refuses `ALTER COLUMN` of the type
/// while a default is bound: a type change of a column with a default drops the default before
/// the `ALTER COLUMN` and adds it back after it, as two changes ([`MsSlot::ColumnDefaultDrop`]
/// and [`MsSlot::ColumnDefault`]).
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
    let computed = original.computed.is_some();
    let type_changed = !computed && !same_type(&wanted.data_type, &was.data_type);
    let collation = if type_changed && !takes_collation(&wanted.data_type) {
        None
    } else {
        wanted.collation.clone()
    };
    let altered = !computed
        && (type_changed || wanted.not_null != was.not_null || collation != was.collation);
    batch.put(
        MsSlot::ColumnType(name.clone()),
        altered.then(|| MsChange::AlterColumn {
            table: t(),
            name: name.clone(),
            data_type: wanted.data_type.clone(),
            not_null: wanted.not_null,
            collation: collation.clone(),
        }),
    );
    let bound = original.default.as_ref().and(original.default_name.clone());
    let default = |drop: Option<String>, default: Option<String>| MsChange::SetColumnDefault {
        table: t(),
        column: name.clone(),
        drop,
        name: default.as_ref().and(bound.clone()),
        default,
    };
    let defaulted = !computed && wanted.default != was.default;
    let changes = if altered && type_changed && bound.is_some() {
        // the drop before the ALTER COLUMN, the re-add after it
        vec![
            Some(default(bound.clone(), None)),
            wanted.default.clone().map(|d| default(None, Some(d))),
        ]
    } else if defaulted {
        vec![Some(default(bound.clone(), wanted.default.clone()))]
    } else {
        Vec::new()
    };
    batch.unset(&MsSlot::ColumnDefaultDrop(name.clone()));
    batch.unset(&MsSlot::ColumnDefault(name.clone()));
    for change in changes.into_iter().flatten() {
        batch.set(change);
    }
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
        batch.unset(&MsSlot::ColumnDefaultDrop(name.to_string()));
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

/// The Grant dialog: make `grantee` hold `permission` granted, with the grant option when
/// `with_grant`. A grant only adds: a permission the grantee will hold at or above the wanted
/// state is left as it is, so the dialog never takes a grant option away.
pub fn grant_permission(
    batch: &mut ChangeBatch<MsChange>,
    table: &TableTarget,
    props: &TableProps,
    grantee: &str,
    permission: &str,
    with_grant: bool,
) {
    let held = held_permission(props, grantee, permission);
    let rank = |s: Option<MsGrantState>| match s {
        Some(MsGrantState::Grant) => 1,
        Some(MsGrantState::GrantWithGrant) => 2,
        None | Some(MsGrantState::Deny) => 0,
    };
    let wanted = if with_grant {
        MsGrantState::GrantWithGrant
    } else {
        MsGrantState::Grant
    };
    if rank(permission_view(batch, held, grantee, permission)) >= rank(Some(wanted)) {
        return;
    }
    set_permission(batch, table, grantee, permission, held, Some(wanted));
}

// ── Constraints and dependents ──────────────────────────────────────

/// A constraint row's drop, or its undo. A DEFAULT constraint is edited through its column (its
/// drop is the column's default set to none), so it has no drop here.
pub fn toggle_drop_constraint(
    batch: &mut ChangeBatch<MsChange>,
    table: &TableTarget,
    props: &TableProps,
    name: &str,
) {
    let default = props
        .constraints
        .iter()
        .any(|c| c.name == name && c.kind == MsConstraintKind::Default);
    let slot = MsSlot::DropConstraint(name.to_string());
    if batch.has(&slot) {
        batch.unset(&slot);
    } else if !default {
        batch.unset(&MsSlot::CheckConstraint(name.to_string()));
        batch.set(MsChange::DropConstraint {
            table: table.clone(),
            name: name.to_string(),
        });
    }
}

/// The indexes and constraints that name the column `column` (quoted `[column]` in their
/// definition), by their kind and name. A DEFAULT constraint and an index a constraint owns are
/// left out: the column's edit carries the first, the constraint names the second.
fn dependents_of(props: &TableProps, column: &str) -> Vec<String> {
    let quoted = format!("[{}]", column.replace(']', "]]"));
    let names = |text: &str| text.contains(&quoted);
    let mut out: Vec<String> = props
        .indexes
        .iter()
        .filter(|i| !i.constraint())
        .filter(|i| {
            i.key_columns.iter().chain(&i.included).any(|c| names(c))
                || i.filter.as_deref().is_some_and(names)
        })
        .map(|i| format!("index {}", i.name))
        .collect();
    out.extend(
        props
            .constraints
            .iter()
            .filter(|c| c.kind != MsConstraintKind::Default && names(&c.definition))
            .map(|c| format!("constraint {}", c.name)),
    );
    out
}

/// What the confirm warns of: each column the batch drops or alters that an index or a
/// constraint depends on, with those dependents, unless the batch drops them too. SQL Server
/// refuses the drop or the alter while they stay.
pub fn dependents(props: &TableProps, batch: &ChangeBatch<MsChange>) -> Vec<String> {
    let dropped = |what: &str| {
        let (kind, name) = what.split_once(' ').unwrap_or_default();
        match kind {
            "index" => batch.has(&MsSlot::DropIndex(name.to_string())),
            _ => batch.has(&MsSlot::DropConstraint(name.to_string())),
        }
    };
    batch
        .changes()
        .iter()
        .filter_map(|c| match c {
            MsChange::DropColumn { name, .. } | MsChange::AlterColumn { name, .. } => Some(name),
            _ => None,
        })
        .filter_map(|column| {
            let left: Vec<String> = dependents_of(props, column)
                .into_iter()
                .filter(|d| !dropped(d))
                .collect();
            (!left.is_empty()).then(|| format!("column {column} is used by {}", left.join(", ")))
        })
        .collect()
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
        // every change names the old name, the rename runs last, the default keeps its name
        let sql = batch.preview_sql();
        let rename = sql.find("sp_rename").unwrap();
        let alter = sql.find("ALTER COLUMN [qty] int NULL").unwrap();
        let default = sql
            .find("ADD CONSTRAINT [DF_orders_qty] DEFAULT (1) FOR [qty]")
            .unwrap();
        assert!(alter < rename && default < rename, "{sql}");
        assert!(sql.contains("DROP CONSTRAINT [DF_orders_qty]"), "{sql}");
        edit_column(&mut batch, &table(), &qty(), &MsColumnForm::of(&qty()));
        assert!(batch.is_empty());
    }

    #[test]
    fn the_owner_and_the_permissions_name_the_table_before_its_rename() {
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
        assert!(matches!(&sent[0], MsChange::SetOwner { table, .. } if table.name == "orders"));
        assert!(matches!(&sent[1], MsChange::Grant { table, .. } if table.name == "orders"));
        assert!(matches!(sent[2], MsChange::RenameTable { .. }));
        // the host's run order leaves the batch as it is
        assert_eq!(kubiq_db::mssql::change::run_order(&sent), [0, 1, 2]);
        assert!(matches!(batch.wire(), kubiq_db::admin::AdminBatch::Ms(c) if c.len() == 3));
    }

    #[test]
    fn the_preview_order_is_the_hosts_run_order() {
        use kubiq_db::mssql::change::{LoginOptions, LoginSource, UserSource};
        let t = table();
        let mut batch = ChangeBatch::<MsChange>::default();
        let changes = vec![
            MsChange::RenameTable {
                table: t.clone(),
                to: "o2".into(),
            },
            MsChange::Grant {
                table: t.clone(),
                grantee: "app".into(),
                permissions: vec!["SELECT".into()],
                columns: vec![],
                with_grant: false,
            },
            MsChange::RenameColumn {
                table: t.clone(),
                from: "qty".into(),
                to: "n".into(),
            },
            MsChange::SetOwner {
                table: t.clone(),
                owner: None,
            },
            MsChange::AddColumn {
                table: t.clone(),
                column: ColumnDef {
                    name: "x".into(),
                    data_type: "int".into(),
                    ..ColumnDef::default()
                },
            },
            MsChange::DropIndex {
                table: t.clone(),
                name: "ix".into(),
            },
            MsChange::CreateLogin {
                name: "l".into(),
                source: LoginSource::Windows,
                options: LoginOptions::default(),
            },
            MsChange::CreateUser {
                database: "shop".into(),
                name: "u".into(),
                source: UserSource::WithoutLogin,
                default_schema: None,
            },
            MsChange::DropUser {
                database: "shop".into(),
                name: "old".into(),
            },
            MsChange::Revoke {
                table: t.clone(),
                grantee: "x".into(),
                permissions: vec!["DELETE".into()],
                columns: vec![],
                grant_option_only: false,
                cascade: false,
            },
            MsChange::RenameLogin {
                from: "a".into(),
                to: "b".into(),
            },
            MsChange::DropColumn {
                table: t.clone(),
                name: "gone".into(),
            },
        ];
        for change in changes {
            batch.set(change);
        }
        let sent = batch.batch();
        let order = kubiq_db::mssql::change::run_order(&sent);
        assert_eq!(order, (0..sent.len()).collect::<Vec<_>>(), "{sent:#?}");
        // and inside the table phase: drops, then adds, then the owner
        let at = |f: fn(&MsChange) -> bool| sent.iter().position(f).unwrap();
        assert!(
            at(|c| matches!(c, MsChange::DropIndex { .. }))
                < at(|c| matches!(c, MsChange::DropColumn { .. }))
        );
        assert!(
            at(|c| matches!(c, MsChange::DropColumn { .. }))
                < at(|c| matches!(c, MsChange::AddColumn { .. }))
        );
        assert!(
            at(|c| matches!(c, MsChange::AddColumn { .. }))
                < at(|c| matches!(c, MsChange::SetOwner { .. }))
        );
    }

    #[test]
    fn a_type_change_drops_the_default_before_and_adds_it_back_after() {
        let mut batch = ChangeBatch::<MsChange>::default();
        let mut qty = qty();
        qty.default_name = Some("my_default".into());
        qty.collation = None;
        let mut wanted = MsColumnForm::of(&qty);
        wanted.data_type = "bigint".into();
        edit_column(&mut batch, &table(), &qty, &wanted);
        assert_eq!(batch.len(), 3);
        assert_eq!(column_view(&batch, &qty), wanted);
        let sql = batch.preview_sql();
        let drop = sql.find("DROP CONSTRAINT [my_default]").unwrap();
        let alter = sql.find("ALTER COLUMN [qty] bigint NOT NULL").unwrap();
        let add = sql
            .find("ADD CONSTRAINT [my_default] DEFAULT (((0))) FOR [qty]")
            .unwrap();
        assert!(drop < alter && alter < add, "{sql}");
        // the confirm names the column as it is restated
        assert_eq!(
            batch.destructive_targets(),
            ["column qty, restated as bigint NOT NULL"]
        );
        // the three are one edit in the Pending strip
        let at = batch
            .changes()
            .iter()
            .position(|c| matches!(c, MsChange::AlterColumn { .. }))
            .unwrap();
        batch.remove(at);
        assert!(batch.is_empty(), "{:?}", batch.changes());
        // a changed default alone keeps the constraint's name
        wanted.data_type = "int".into();
        wanted.default = Some("1".into());
        edit_column(&mut batch, &table(), &qty, &wanted);
        assert_eq!(batch.len(), 1);
        let sql = batch.preview_sql();
        assert!(sql.contains("DROP CONSTRAINT [my_default]"), "{sql}");
        assert!(
            sql.contains("ADD CONSTRAINT [my_default] DEFAULT (1)"),
            "{sql}"
        );
        // a nullability change alone leaves the default bound
        let mut wanted = MsColumnForm::of(&qty);
        wanted.not_null = false;
        edit_column(&mut batch, &table(), &qty, &wanted);
        assert_eq!(batch.len(), 1);
        assert_eq!(
            batch.destructive_targets(),
            ["column qty, restated as int NULL"]
        );
    }

    #[test]
    fn a_type_change_to_a_type_without_a_collation_clears_it() {
        let mut batch = ChangeBatch::<MsChange>::default();
        let note = MsColumn {
            name: "note".into(),
            data_type: "nvarchar(40)".into(),
            collation: Some("Latin1_General_CI_AS".into()),
            ..MsColumn::default()
        };
        let mut wanted = MsColumnForm::of(&note);
        wanted.data_type = "int".into();
        edit_column(&mut batch, &table(), &note, &wanted);
        let sql = batch.preview_sql();
        assert!(
            sql.contains("ALTER COLUMN [note] int NULL") && !sql.contains("COLLATE"),
            "{sql}"
        );
        // a character type keeps it
        wanted.data_type = "varchar(80)".into();
        edit_column(&mut batch, &table(), &note, &wanted);
        assert!(batch.preview_sql().contains("COLLATE Latin1_General_CI_AS"));
        assert!(takes_collation("NVARCHAR(MAX)") && !takes_collation("datetime2(3)"));
    }

    #[test]
    fn a_column_drop_and_its_default_drop_go_together_from_the_strip() {
        for which in [0, 1] {
            let mut batch = ChangeBatch::<MsChange>::default();
            toggle_drop_column(&mut batch, &table(), &qty());
            assert_eq!(batch.len(), 2);
            batch.remove(which);
            assert!(
                batch.is_empty(),
                "removing change {which} leaves {:?}",
                batch.changes()
            );
        }
    }

    #[test]
    fn a_default_constraint_has_no_drop_of_its_own() {
        use kubiq_db::mssql::MsConstraint;
        let props = TableProps {
            constraints: vec![
                MsConstraint {
                    name: "DF_orders_qty".into(),
                    kind: MsConstraintKind::Default,
                    ..MsConstraint::default()
                },
                MsConstraint {
                    name: "CK_qty".into(),
                    kind: MsConstraintKind::Check,
                    ..MsConstraint::default()
                },
            ],
            ..TableProps::default()
        };
        let mut batch = ChangeBatch::<MsChange>::default();
        toggle_drop_constraint(&mut batch, &table(), &props, "DF_orders_qty");
        assert!(batch.is_empty());
        toggle_drop_constraint(&mut batch, &table(), &props, "CK_qty");
        assert_eq!(batch.destructive_targets(), ["constraint CK_qty"]);
        toggle_drop_constraint(&mut batch, &table(), &props, "CK_qty");
        assert!(batch.is_empty());
    }

    #[test]
    fn the_confirm_names_the_dependents_of_a_dropped_or_altered_column() {
        use kubiq_db::mssql::{MsConstraint, MsIndex};
        let props = TableProps {
            columns: vec![qty()],
            indexes: vec![
                MsIndex {
                    name: "IX_qty".into(),
                    key_columns: vec!["[qty] ASC".into()],
                    ..MsIndex::default()
                },
                MsIndex {
                    name: "PK_orders".into(),
                    primary: true,
                    key_columns: vec!["[qty] ASC".into()],
                    ..MsIndex::default()
                },
            ],
            constraints: vec![
                MsConstraint {
                    name: "CK_qty".into(),
                    kind: MsConstraintKind::Check,
                    definition: "CHECK ([qty]>(0))".into(),
                    ..MsConstraint::default()
                },
                MsConstraint {
                    name: "DF_orders_qty".into(),
                    kind: MsConstraintKind::Default,
                    definition: "DEFAULT ((0)) FOR [qty]".into(),
                    ..MsConstraint::default()
                },
            ],
            ..TableProps::default()
        };
        let mut batch = ChangeBatch::<MsChange>::default();
        toggle_drop_column(&mut batch, &table(), &qty());
        assert_eq!(
            dependents(&props, &batch),
            ["column qty is used by index IX_qty, constraint CK_qty"]
        );
        batch.set(MsChange::DropIndex {
            table: table(),
            name: "IX_qty".into(),
        });
        assert_eq!(
            dependents(&props, &batch),
            ["column qty is used by constraint CK_qty"]
        );
    }

    #[test]
    fn the_grant_dialog_never_takes_a_grant_option_away() {
        use kubiq_db::mssql::MsPermission;
        let props = TableProps {
            permissions: vec![MsPermission {
                grantee: "app".into(),
                permission: "SELECT".into(),
                state: MsGrantState::GrantWithGrant,
                ..MsPermission::default()
            }],
            ..TableProps::default()
        };
        let mut batch = ChangeBatch::<MsChange>::default();
        grant_permission(&mut batch, &table(), &props, "app", "SELECT", false);
        assert!(batch.is_empty(), "{}", batch.preview_sql());
        grant_permission(&mut batch, &table(), &props, "app", "INSERT", false);
        assert!(batch.preview_sql().contains("GRANT INSERT"));
        // a grant without the option is raised to it
        grant_permission(&mut batch, &table(), &props, "app", "INSERT", true);
        assert!(batch.preview_sql().contains("WITH GRANT OPTION"));
        assert!(!batch.preview_sql().contains("REVOKE"));
    }

    #[test]
    fn an_index_column_typed_by_its_new_name_names_the_old_one() {
        let mut batch = ChangeBatch::<MsChange>::default();
        batch.set(MsChange::RenameColumn {
            table: table(),
            from: "qty".into(),
            to: "n".into(),
        });
        batch.set(MsChange::CreateIndex {
            table: table(),
            index: IndexDef {
                name: "ix".into(),
                columns: vec!["n DESC".into()],
                include: vec!["n".into()],
                ..IndexDef::default()
            },
        });
        let sent = batch.batch();
        assert!(matches!(&sent[0], MsChange::CreateIndex { index, .. }
            if index.columns == ["qty DESC"] && index.include == ["qty"]));
        assert!(matches!(sent[1], MsChange::RenameColumn { .. }));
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
