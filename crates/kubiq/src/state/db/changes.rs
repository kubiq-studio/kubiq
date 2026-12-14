//! The pending batch of a table tab's property views and of the Roles panel (PostgreSQL advanced
//! mode). The Roles panel's own edits (attributes, memberships, parameters) are in [`super::roles`].
//!
//! Each edit in General, Columns, Constraints, Indexes or Privileges is one [`PgChange`] held here,
//! not run. A change has a [`Slot`]: what it edits. A later edit to the same slot replaces the
//! earlier change in place, and an edit back to the original value removes it. Apply sends the
//! whole batch as one `DbAdminApply`, in [`ChangeBatch::order`]. Copy SQL and *Open in SQL
//! editor* take [`ChangeBatch::preview_sql`], where a statement with a password is a comment.
//!
//! Every pending change names the table and its columns by their **original** names, so a slot
//! stays the same while the user edits. [`ChangeBatch::batch`] runs the changes in phases
//! ([`phase`]): drops, column renames, column adds and alters, constraint and index adds,
//! privileges and comments, the table rename, and the owner and tablespace last. A change that
//! runs after a rename is rewritten at that time to name the new name. A constraint or an index
//! names its columns as the Columns view shows them, that is by their new names, so it runs after
//! the column renames.

use kubiq_db::mssql::change::MsChange;
use kubiq_db::pg::acl::{TABLE_PRIVILEGES_17, rank};
use kubiq_db::pg::change::{
    ColumnDef, Grantee, PgChange, Render, TableTarget, batch_is_transactional, carries_secret,
    render, render_batch,
};
use kubiq_db::pg::{PgColumn, TableProps};
use kubiq_proto::db::{DbEditFailure, DbFailureKind};

use super::table::describe_failure;

/// What one pending change edits. Two changes with the same slot cannot both be pending.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Slot {
    TableName,
    Owner,
    Tablespace,
    TableComment,
    AddColumn(String),
    DropColumn(String),
    ColumnName(String),
    ColumnType(String),
    ColumnNotNull(String),
    ColumnDefault(String),
    ColumnComment(String),
    AddConstraint(String),
    DropConstraint(String),
    CreateIndex(String),
    DropIndex(String),
    Grant(String),
    Revoke(String),
    // ── Roles (the Roles panel), each by the role's original name ──
    CreateRole(String),
    /// Every attribute but the password, in one `AlterRole`.
    RoleAttrs(String),
    /// An `AlterRole` that sets the password and nothing else.
    RolePassword(String),
    RoleName(String),
    RoleComment(String),
    DropRole(String),
    /// A grant or a revoke of one membership: the group, then the member.
    Membership(String, String),
    /// A revoke of one membership's admin option: the group, then the member. Its own slot, so
    /// a revoke of the whole membership and its undo leave it as it was.
    AdminOption(String, String),
    /// One `ALTER ROLE … [IN DATABASE …] SET`: the role, the parameter, the database.
    RoleParameter(String, String, Option<String>),
    // ── Tablespaces (the Tablespaces panel), each by the original name ──
    CreateTablespace(String),
    TablespaceName(String),
    TablespaceOwner(String),
    TablespaceComment(String),
    DropTablespace(String),
    /// One edit of the object panel (`super::object`): `name`, `owner`, `comment`,
    /// `definition`, `option:<name>`, `options`, `tablespace`, `sequence`, `value`, `refresh`,
    /// `create`, `drop`. The panel edits one object, so the key alone is enough.
    Object(String),
    /// A change no view makes. Never replaced.
    Other,
}

impl Slot {
    /// The original column this slot edits, if it edits one.
    fn column(&self) -> Option<&str> {
        match self {
            Slot::DropColumn(name)
            | Slot::ColumnName(name)
            | Slot::ColumnType(name)
            | Slot::ColumnNotNull(name)
            | Slot::ColumnDefault(name)
            | Slot::ColumnComment(name) => Some(name),
            _ => None,
        }
    }
}

/// The slot of a change.
pub fn slot(change: &PgChange) -> Slot {
    match change {
        PgChange::RenameTable { .. } => Slot::TableName,
        PgChange::SetOwner { .. } => Slot::Owner,
        PgChange::SetTablespace { .. } => Slot::Tablespace,
        PgChange::SetTableComment { .. } => Slot::TableComment,
        PgChange::AddColumn { column, .. } => Slot::AddColumn(column.name.clone()),
        PgChange::DropColumn { name, .. } => Slot::DropColumn(name.clone()),
        PgChange::RenameColumn { from, .. } => Slot::ColumnName(from.clone()),
        PgChange::SetColumnType { name, .. } => Slot::ColumnType(name.clone()),
        PgChange::SetNotNull { name, .. } => Slot::ColumnNotNull(name.clone()),
        PgChange::SetColumnDefault { name, .. } => Slot::ColumnDefault(name.clone()),
        PgChange::SetColumnComment { name, .. } => Slot::ColumnComment(name.clone()),
        PgChange::AddConstraint {
            name, definition, ..
        } => Slot::AddConstraint(name.clone().unwrap_or_else(|| definition.clone())),
        PgChange::DropConstraint { name, .. } => Slot::DropConstraint(name.clone()),
        PgChange::CreateIndex { index, .. } => Slot::CreateIndex(
            index
                .name
                .clone()
                .unwrap_or_else(|| index.columns.join(", ")),
        ),
        PgChange::DropIndex { name, .. } => Slot::DropIndex(name.clone()),
        PgChange::Grant { grantee, .. } => Slot::Grant(grantee.to_string()),
        PgChange::Revoke { grantee, .. } => Slot::Revoke(grantee.to_string()),
        PgChange::CreateRole { name, .. } => Slot::CreateRole(name.clone()),
        PgChange::AlterRole { name, attrs } if attrs.password.is_some() => {
            Slot::RolePassword(name.clone())
        }
        PgChange::AlterRole { name, .. } => Slot::RoleAttrs(name.clone()),
        PgChange::RenameRole { from, .. } => Slot::RoleName(from.clone()),
        PgChange::SetRoleComment { name, .. } => Slot::RoleComment(name.clone()),
        PgChange::DropRole { name } => Slot::DropRole(name.clone()),
        PgChange::GrantMembership { role, member, .. }
        | PgChange::RevokeMembership { role, member, .. } => {
            Slot::Membership(role.clone(), member.clone())
        }
        PgChange::RevokeAdminOption { role, member, .. } => {
            Slot::AdminOption(role.clone(), member.clone())
        }
        PgChange::SetRoleParameter {
            role,
            name,
            database,
            ..
        } => Slot::RoleParameter(role.clone(), name.clone(), database.clone()),
        PgChange::CreateTablespace { name, .. } => Slot::CreateTablespace(name.clone()),
        PgChange::RenameTablespace { from, .. } => Slot::TablespaceName(from.clone()),
        PgChange::SetTablespaceOwner { name, .. } => Slot::TablespaceOwner(name.clone()),
        PgChange::SetTablespaceComment { name, .. } => Slot::TablespaceComment(name.clone()),
        PgChange::DropTablespace { name } => Slot::DropTablespace(name.clone()),
        PgChange::GrantOn { grantee, .. } => Slot::Grant(grantee.to_string()),
        PgChange::RevokeOn { grantee, .. } => Slot::Revoke(grantee.to_string()),
        PgChange::SetViewOption { name, .. } => Slot::Object(format!("option:{name}")),
        other => Slot::Object(object_key(other).to_string()),
    }
}

/// The [`Slot::Object`] key of an object panel's change.
fn object_key(change: &PgChange) -> &'static str {
    match change {
        PgChange::RenameDatabase { .. }
        | PgChange::RenameSchema { .. }
        | PgChange::RenameView { .. }
        | PgChange::RenameSequence { .. }
        | PgChange::RenameFunction { .. } => "name",
        PgChange::SetDatabaseOwner { .. }
        | PgChange::SetSchemaOwner { .. }
        | PgChange::SetViewOwner { .. }
        | PgChange::SetSequenceOwner { .. }
        | PgChange::SetFunctionOwner { .. } => "owner",
        PgChange::SetDatabaseComment { .. }
        | PgChange::SetSchemaComment { .. }
        | PgChange::SetViewComment { .. }
        | PgChange::SetSequenceComment { .. }
        | PgChange::SetFunctionComment { .. } => "comment",
        PgChange::ReplaceView { .. }
        | PgChange::ReplaceFunction { .. }
        | PgChange::ReplaceMaterializedView { .. } => "definition",
        PgChange::SetDatabaseOptions { .. } => "options",
        PgChange::SetDatabaseTablespace { .. } => "tablespace",
        PgChange::AlterSequence { .. } => "sequence",
        PgChange::SetSequenceValue { .. } => "value",
        PgChange::RefreshMaterializedView { .. } => "refresh",
        PgChange::CreateDatabase { .. } | PgChange::CreateSchema { .. } => "create",
        PgChange::DropDatabase { .. } | PgChange::DropSchema { .. } => "drop",
        _ => "other",
    }
}

/// Whether a change loses something that Apply cannot give back: a drop, a revoke, a column type
/// change, a role that loses SUPERUSER or LOGIN, a database that refuses connections, a sequence
/// value or range change, a refresh WITH NO DATA, or a replaced view or function definition.
pub fn is_destructive(change: &PgChange) -> bool {
    target(change).is_some()
}

/// The target of a destructive change, as the confirm names it. `None`: the change is not
/// destructive.
fn target(change: &PgChange) -> Option<String> {
    Some(match change {
        PgChange::DropColumn { name, .. } => format!("column {name}"),
        PgChange::DropConstraint { name, .. } => format!("constraint {name}"),
        PgChange::DropIndex { name, .. } => format!("index {name}"),
        PgChange::SetColumnType { name, .. } => format!("the type of column {name}"),
        PgChange::Revoke {
            grantee,
            privileges,
            ..
        } => format!("{} from {grantee}", privileges.join(", ")),
        PgChange::DropRole { name } => format!("role {name}"),
        PgChange::RevokeMembership { role, member, .. } => format!("{member} from {role}"),
        PgChange::RevokeAdminOption { role, member, .. } => {
            format!("the admin option of {member} in {role}")
        }
        PgChange::DropTablespace { name } => format!("tablespace {name}"),
        PgChange::DropDatabase { name, .. } => format!("database {name}"),
        PgChange::DropSchema { name, .. } => format!("schema {name}"),
        PgChange::SetDatabaseOptions { name, options }
            if options.allow_connections == Some(false) =>
        {
            format!("the connections to database {name}")
        }
        PgChange::SetSequenceValue { sequence, .. } => {
            format!("the current value of sequence {}", sequence.name)
        }
        PgChange::AlterSequence { sequence, options }
            if options.restart.is_some() || options.min.is_some() || options.max.is_some() =>
        {
            format!("the value range of sequence {}", sequence.name)
        }
        PgChange::RefreshMaterializedView {
            view,
            with_data: false,
            ..
        } => format!("the rows of materialized view {}", view.name),
        PgChange::ReplaceView { view, .. } => format!("the definition of view {}", view.name),
        PgChange::ReplaceMaterializedView { view, .. } => format!(
            "materialized view {} (dropped and made again with the new query)",
            view.name
        ),
        PgChange::ReplaceFunction { function, .. } => {
            format!("the definition of function {}", function.name)
        }
        PgChange::RevokeOn {
            grantee,
            privileges,
            ..
        } => format!("{} from {grantee}", privileges.join(", ")),
        PgChange::AlterRole { name, attrs } => {
            let lost: Vec<&str> = [(attrs.superuser, "SUPERUSER"), (attrs.login, "LOGIN")]
                .into_iter()
                .filter(|(on, _)| *on == Some(false))
                .map(|(_, keyword)| keyword)
                .collect();
            if lost.is_empty() {
                return None;
            }
            format!("{} from role {name}", lost.join(", "))
        }
        _ => return None,
    })
}

/// The phase a change runs in. Lower runs first. Inside a phase the changes keep the order they
/// were made in.
///
/// 0 drops, 1 column renames, 2 column adds and alters, 3 constraint and index adds, 4 privileges,
/// comments and role changes, 5 the table, role and object renames, 6 the owner and the
/// tablespace. The owner runs last: a role that gives the object away loses the right to alter
/// it.
pub fn phase(change: &PgChange) -> u8 {
    match change {
        PgChange::DropConstraint { .. }
        | PgChange::DropIndex { .. }
        | PgChange::DropColumn { .. } => 0,
        PgChange::RenameColumn { .. } => 1,
        PgChange::AddColumn { .. }
        | PgChange::SetColumnType { .. }
        | PgChange::SetNotNull { .. }
        | PgChange::SetColumnDefault { .. } => 2,
        // the drop and the create come before the object panel's other changes, which then
        // apply to the view made again
        PgChange::ReplaceMaterializedView { .. } => 2,
        PgChange::AddConstraint { .. } | PgChange::CreateIndex { .. } => 3,
        PgChange::RenameTable { .. }
        | PgChange::RenameRole { .. }
        | PgChange::RenameTablespace { .. } => 5,
        PgChange::SetOwner { .. } | PgChange::SetTablespace { .. } => 6,
        // The object panel: every other change names the object by its original name and runs
        // before the rename. The owner runs after it and names the new name.
        change if slot(change) == Slot::Object("name".into()) => 5,
        change if slot(change) == Slot::Object("owner".into()) => 6,
        _ => 4,
    }
}

/// What every grant to one grantee adds up to, over all its grantors.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Held {
    /// The privileges, in [`TABLE_PRIVILEGES_17`] order.
    pub privileges: Vec<String>,
    /// The privileges that some grantor gave with the grant option.
    pub grantable: Vec<String>,
    /// Every grantor of a grant to the grantee.
    pub grantors: Vec<String>,
}

impl Held {
    /// Whether every privilege the grantee holds carries the grant option.
    pub fn option_all(&self) -> bool {
        !self.privileges.is_empty() && self.privileges.iter().all(|p| self.grantable.contains(p))
    }
}

/// What a grantee holds now, over every grantor.
pub fn held(props: &TableProps, grantee: &str) -> Held {
    let mut out = Held::default();
    for row in props.privileges.iter().filter(|p| p.grantee == grantee) {
        for p in &row.privileges {
            if !out.privileges.contains(p) {
                out.privileges.push(p.clone());
            }
        }
        for p in &row.grantable {
            if !out.grantable.contains(p) {
                out.grantable.push(p.clone());
            }
        }
        if !out.grantors.contains(&row.grantor) {
            out.grantors.push(row.grantor.clone());
        }
    }
    out.privileges.sort_by_key(|p| rank(p));
    out.grantable.sort_by_key(|p| rank(p));
    out
}

/// Every grantee of the table, once each, in catalog order.
pub fn grantees(props: &TableProps) -> Vec<&str> {
    let mut out: Vec<&str> = Vec::new();
    for row in &props.privileges {
        if !out.contains(&row.grantee.as_str()) {
            out.push(row.grantee.as_str());
        }
    }
    out
}

/// The grantee as PostgreSQL reads it: `public` in any case is the keyword `PUBLIC`.
pub fn grantee_name(text: &str) -> String {
    if text.eq_ignore_ascii_case("public") {
        "PUBLIC".to_string()
    } else {
        text.to_string()
    }
}

/// A catalog column as the batch compares it.
pub fn column_def(column: &PgColumn) -> ColumnDef {
    ColumnDef {
        name: column.name.clone(),
        data_type: column.data_type.clone(),
        not_null: column.not_null,
        default: column.default.clone(),
        comment: column.comment.clone(),
    }
}

/// One engine's change, as a pending batch holds it. [`PgChange`] and
/// [`kubiq_db::mssql::change::MsChange`] implement it, so one [`ChangeBatch`] serves both engines.
pub trait AdminChange: Clone + std::fmt::Debug + PartialEq + Eq {
    /// What the change edits. Two changes with the same slot cannot both be pending.
    type Slot: Clone + std::fmt::Debug + PartialEq + Eq;
    fn slot(&self) -> Self::Slot;
    /// A slot no view makes: its change is never replaced.
    fn is_other(slot: &Self::Slot) -> bool;
    /// The phase the change runs in. Lower runs first; a phase keeps the order of its changes.
    fn phase(&self) -> u8;
    /// Whether the change has no effect of its own, given every pending change. It stays pending
    /// but does not run.
    fn shadowed(&self, _all: &[Self]) -> bool {
        false
    }
    /// The change as it runs, given every pending change: a rename that runs first renames what
    /// it names.
    fn prepared(&self, all: &[Self]) -> Self;
    /// The slots of the pending changes that are one edit with this one, given every pending
    /// change: removing either from the Pending strip removes both ([`ChangeBatch::remove`]).
    fn companions(&self, _all: &[Self]) -> Vec<Self::Slot> {
        Vec::new()
    }
    /// What a destructive change loses, as the confirm names it. `None`: not destructive.
    fn target(&self) -> Option<String>;
    fn render(&self, mode: Render) -> Result<Vec<String>, String>;
    fn carries_secret(&self) -> bool;
    /// The `--` comment that stands for a change with a password in the copied SQL.
    fn secret_comment(&self) -> String;
    fn render_batch(changes: &[Self], mode: Render) -> Result<Vec<String>, String>;
    fn transactional(changes: &[Self]) -> bool;
    /// The batch on the wire.
    fn wire(changes: Vec<Self>) -> kubiq_db::admin::AdminBatch;
    /// The new name of a table rename.
    fn renames_table(&self) -> Option<&str>;
    /// Whether the change alters the table's columns, so the data page must be read again.
    fn touches_columns(&self) -> bool;
}

impl AdminChange for PgChange {
    type Slot = Slot;

    fn slot(&self) -> Slot {
        slot(self)
    }

    fn is_other(slot: &Slot) -> bool {
        *slot == Slot::Other
    }

    fn phase(&self) -> u8 {
        phase(self)
    }

    /// A revoke of the admin option while the whole membership is revoked too. It stays pending,
    /// so the membership revoke's undo gives it back.
    fn shadowed(&self, all: &[Self]) -> bool {
        match self {
            PgChange::RevokeAdminOption { role, member, .. } => all.iter().any(|c| {
                matches!(c, PgChange::RevokeMembership { role: r, member: m, .. }
                    if r == role && m == member)
            }),
            _ => false,
        }
    }

    /// A column change that runs after the column's rename names the new column name. The owner
    /// and tablespace changes run after the table rename and name the new table name. An object
    /// panel's owner change names the object's new name too. A view's `CREATE OR REPLACE`
    /// carries the pending view option changes.
    fn prepared(&self, all: &[Self]) -> Self {
        let mut change = self.clone();
        let renamed_column = |name: &str| {
            all.iter().find_map(|c| match c {
                PgChange::RenameColumn { from, to, .. } if from == name => Some(to.clone()),
                _ => None,
            })
        };
        let table_renamed = all.iter().find_map(AdminChange::renames_table);
        let object_renamed = all.iter().find_map(|c| match c {
            PgChange::RenameDatabase { to, .. }
            | PgChange::RenameSchema { to, .. }
            | PgChange::RenameView { to, .. }
            | PgChange::RenameSequence { to, .. }
            | PgChange::RenameFunction { to, .. } => Some(to.as_str()),
            _ => None,
        });
        match &mut change {
            PgChange::SetColumnType { name, .. }
            | PgChange::SetNotNull { name, .. }
            | PgChange::SetColumnDefault { name, .. }
            | PgChange::SetColumnComment { name, .. } => {
                if let Some(to) = renamed_column(name) {
                    *name = to;
                }
            }
            PgChange::SetOwner { table, .. } | PgChange::SetTablespace { table, .. } => {
                if let Some(to) = table_renamed {
                    table.name = to.to_string();
                }
            }
            PgChange::SetDatabaseOwner { name, .. } | PgChange::SetSchemaOwner { name, .. } => {
                if let Some(to) = object_renamed {
                    *name = to.to_string();
                }
            }
            PgChange::SetViewOwner { view: t, .. }
            | PgChange::SetSequenceOwner { sequence: t, .. } => {
                if let Some(to) = object_renamed {
                    t.name = to.to_string();
                }
            }
            PgChange::SetFunctionOwner { function, .. } => {
                if let Some(to) = object_renamed {
                    function.name = to.to_string();
                }
            }
            // CREATE OR REPLACE VIEW sets every option: it carries the pending option changes,
            // or it would undo the ones that ran before it
            PgChange::ReplaceView { options, .. } => {
                for c in all {
                    if let PgChange::SetViewOption { name, value, .. } = c {
                        options.retain(|o| {
                            o.split_once('=')
                                .is_none_or(|(k, _)| !k.trim().eq_ignore_ascii_case(name))
                        });
                        if let Some(v) = value {
                            options.push(format!("{name}={v}"));
                        }
                    }
                }
            }
            _ => {}
        }
        change
    }

    fn target(&self) -> Option<String> {
        target(self)
    }

    fn render(&self, mode: Render) -> Result<Vec<String>, String> {
        render(self, mode)
    }

    fn carries_secret(&self) -> bool {
        carries_secret(self)
    }

    fn secret_comment(&self) -> String {
        let (verb, name) = match self {
            PgChange::CreateRole { name, .. } => ("CREATE", name.as_str()),
            PgChange::AlterRole { name, .. } => ("ALTER", name.as_str()),
            _ => ("ALTER", ""),
        };
        format!(
            "-- {verb} ROLE {name} with a password: runs only through Apply in the Roles panel."
        )
    }

    fn render_batch(changes: &[Self], mode: Render) -> Result<Vec<String>, String> {
        render_batch(changes, mode)
    }

    fn transactional(changes: &[Self]) -> bool {
        batch_is_transactional(changes)
    }

    fn wire(changes: Vec<Self>) -> kubiq_db::admin::AdminBatch {
        kubiq_db::admin::AdminBatch::Pg(changes)
    }

    fn renames_table(&self) -> Option<&str> {
        match self {
            PgChange::RenameTable { to, .. } => Some(to.as_str()),
            _ => None,
        }
    }

    fn touches_columns(&self) -> bool {
        matches!(
            self,
            PgChange::AddColumn { .. }
                | PgChange::DropColumn { .. }
                | PgChange::RenameColumn { .. }
                | PgChange::SetColumnType { .. }
                | PgChange::RenameTable { .. }
        )
    }
}

/// The pending changes of one table tab or panel, one engine's, in the order they were first
/// made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangeBatch<C = PgChange> {
    changes: Vec<C>,
}

impl<C> Default for ChangeBatch<C> {
    fn default() -> Self {
        Self {
            changes: Vec::new(),
        }
    }
}

impl<C: AdminChange> ChangeBatch<C> {
    pub fn is_empty(&self) -> bool {
        self.changes.is_empty()
    }

    pub fn len(&self) -> usize {
        self.changes.len()
    }

    pub fn clear(&mut self) {
        self.changes.clear();
    }

    /// The pending change of a slot.
    pub fn get(&self, slot: &C::Slot) -> Option<&C> {
        self.changes.iter().find(|c| c.slot() == *slot)
    }

    pub fn has(&self, slot: &C::Slot) -> bool {
        self.get(slot).is_some()
    }

    /// Make `change` pending. One already pending for the same slot is replaced in place.
    pub fn set(&mut self, change: C) {
        let slot = change.slot();
        if !C::is_other(&slot)
            && let Some(at) = self.changes.iter().position(|c| c.slot() == slot)
        {
            self.changes[at] = change;
            return;
        }
        self.changes.push(change);
    }

    /// Drop the pending change of a slot, if there is one.
    pub fn unset(&mut self, slot: &C::Slot) {
        self.changes.retain(|c| c.slot() != *slot);
    }

    /// `Some` makes the change pending, `None` drops the slot's: an edit back to the original.
    pub fn put(&mut self, slot: C::Slot, change: Option<C>) {
        match change {
            Some(change) => self.set(change),
            None => self.unset(&slot),
        }
    }

    /// Drop the change at `index` of [`Self::changes`], with its companions
    /// ([`AdminChange::companions`]).
    pub fn remove(&mut self, index: usize) {
        if index < self.changes.len() {
            let companions = self.changes[index].companions(&self.changes);
            self.changes.remove(index);
            self.changes.retain(|c| !companions.contains(&c.slot()));
        }
    }

    /// Keep only the changes `keep` answers true for.
    pub fn retain(&mut self, keep: impl FnMut(&C) -> bool) {
        self.changes.retain(keep);
    }

    /// The changes in the order they were first made.
    pub fn changes(&self) -> &[C] {
        &self.changes
    }

    /// The order the batch runs in, as indices into [`Self::changes`]: by phase, and inside a
    /// phase in the order the changes were made. A shadowed change does not run.
    pub fn order(&self) -> Vec<usize> {
        let mut order: Vec<usize> = (0..self.changes.len())
            .filter(|&i| !self.changes[i].shadowed(&self.changes))
            .collect();
        order.sort_by_key(|&i| self.changes[i].phase());
        order
    }

    /// The batch as it is sent: [`Self::changes`] in [`Self::order`], each as it runs.
    pub fn batch(&self) -> Vec<C> {
        self.order()
            .into_iter()
            .map(|i| self.changes[i].prepared(&self.changes))
            .collect()
    }

    /// The preview, in run order: each change's index in [`Self::changes`] and its statements
    /// (each with its `;`), or why it does not render.
    pub fn preview(&self) -> Vec<(usize, Result<Vec<String>, String>)> {
        self.order()
            .into_iter()
            .map(|i| {
                let lines = self.changes[i]
                    .prepared(&self.changes)
                    .render(Render::Preview)
                    .map(|stmts| stmts.into_iter().map(|s| format!("{s};")).collect());
                (i, lines)
            })
            .collect()
    }

    /// The preview text of the change at `position` in [`Self::batch`]: the change a failure of
    /// the host names.
    pub fn preview_at(&self, position: usize) -> String {
        let Some(change) = self.batch().into_iter().nth(position) else {
            return String::new();
        };
        match change.render(Render::Preview) {
            Ok(stmts) => stmts
                .into_iter()
                .map(|s| format!("{s};"))
                .collect::<Vec<_>>()
                .join("\n"),
            Err(error) => format!("-- {error}"),
        }
    }

    /// The batch as one SQL text for Copy SQL and *Open in SQL editor*. A render error is a `--`
    /// comment in its place. A change that sets a password is a `--` comment too: a password
    /// is set only through Apply, so the text never holds a statement that sets a mask as the
    /// password.
    pub fn preview_sql(&self) -> String {
        let mut out = Vec::new();
        for (change, (_, lines)) in self.batch().iter().zip(self.preview()) {
            if change.carries_secret() {
                out.push(change.secret_comment());
                continue;
            }
            match lines {
                Ok(lines) => out.extend(lines),
                Err(error) => out.push(format!("-- {error}")),
            }
        }
        out.join("\n")
    }

    /// Why the batch cannot be sent: the first change that does not render.
    pub fn render_error(&self) -> Option<String> {
        C::render_batch(&self.batch(), Render::Preview).err()
    }

    /// Whether the batch runs as one transaction.
    pub fn transactional(&self) -> bool {
        C::transactional(&self.changes)
    }

    /// What the destructive changes act on, for the confirm. Empty: nothing to ask.
    pub fn destructive_targets(&self) -> Vec<String> {
        self.changes
            .iter()
            .filter(|c| !c.shadowed(&self.changes))
            .filter_map(AdminChange::target)
            .collect()
    }

    /// Whether the batch changes the table's columns, so the data page must be read again.
    pub fn touches_columns(&self) -> bool {
        self.changes.iter().any(AdminChange::touches_columns)
    }

    /// The new name of the table, if a rename is pending.
    pub fn renamed_to(&self) -> Option<&str> {
        self.changes.iter().find_map(AdminChange::renames_table)
    }

    /// The batch on the wire, as [`Self::batch`] sends it.
    pub fn wire(&self) -> kubiq_db::admin::AdminBatch {
        C::wire(self.batch())
    }
}

/// What a tab or panel's Pending strip, Apply and its reply need of a batch, whatever its
/// engine. A tab holds one [`TabBatch`] and answers through [`TabBatch::pending`].
pub trait PendingBatch {
    fn len(&self) -> usize;
    fn is_empty(&self) -> bool;
    fn clear(&mut self);
    fn remove(&mut self, index: usize);
    fn preview(&self) -> Vec<(usize, Result<Vec<String>, String>)>;
    fn preview_at(&self, position: usize) -> String;
    fn preview_sql(&self) -> String;
    fn render_error(&self) -> Option<String>;
    fn transactional(&self) -> bool;
    fn destructive_targets(&self) -> Vec<String>;
    fn touches_columns(&self) -> bool;
    fn renamed_to(&self) -> Option<&str>;
    fn wire(&self) -> kubiq_db::admin::AdminBatch;
}

impl<C: AdminChange> PendingBatch for ChangeBatch<C> {
    fn len(&self) -> usize {
        ChangeBatch::len(self)
    }
    fn is_empty(&self) -> bool {
        ChangeBatch::is_empty(self)
    }
    fn clear(&mut self) {
        ChangeBatch::clear(self)
    }
    fn remove(&mut self, index: usize) {
        ChangeBatch::remove(self, index)
    }
    fn preview(&self) -> Vec<(usize, Result<Vec<String>, String>)> {
        ChangeBatch::preview(self)
    }
    fn preview_at(&self, position: usize) -> String {
        ChangeBatch::preview_at(self, position)
    }
    fn preview_sql(&self) -> String {
        ChangeBatch::preview_sql(self)
    }
    fn render_error(&self) -> Option<String> {
        ChangeBatch::render_error(self)
    }
    fn transactional(&self) -> bool {
        ChangeBatch::transactional(self)
    }
    fn destructive_targets(&self) -> Vec<String> {
        ChangeBatch::destructive_targets(self)
    }
    fn touches_columns(&self) -> bool {
        ChangeBatch::touches_columns(self)
    }
    fn renamed_to(&self) -> Option<&str> {
        ChangeBatch::renamed_to(self)
    }
    fn wire(&self) -> kubiq_db::admin::AdminBatch {
        ChangeBatch::wire(self)
    }
}

/// An empty batch of each engine, for a read of the other engine's batch.
static NO_PG: ChangeBatch<PgChange> = ChangeBatch {
    changes: Vec::new(),
};
static NO_MS: ChangeBatch<MsChange> = ChangeBatch {
    changes: Vec::new(),
};

/// The pending batch of a table tab or of the principals panel: one engine's. A tab starts as
/// PostgreSQL's and takes its engine from the properties or the principals the host sends
/// ([`Self::engine`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TabBatch {
    Pg(ChangeBatch<PgChange>),
    Ms(ChangeBatch<MsChange>),
}

impl Default for TabBatch {
    fn default() -> Self {
        TabBatch::Pg(ChangeBatch::default())
    }
}

impl TabBatch {
    /// Make the batch SQL Server's (`ms`) or PostgreSQL's. A batch of the other engine is
    /// dropped: it acts on objects the tab no longer shows.
    pub fn engine(&mut self, ms: bool) {
        match (ms, &*self) {
            (true, TabBatch::Pg(_)) => *self = TabBatch::Ms(ChangeBatch::default()),
            (false, TabBatch::Ms(_)) => *self = TabBatch::Pg(ChangeBatch::default()),
            _ => {}
        }
    }

    pub fn pending(&self) -> &dyn PendingBatch {
        match self {
            TabBatch::Pg(b) => b,
            TabBatch::Ms(b) => b,
        }
    }

    pub fn pending_mut(&mut self) -> &mut dyn PendingBatch {
        match self {
            TabBatch::Pg(b) => b,
            TabBatch::Ms(b) => b,
        }
    }

    /// The PostgreSQL batch. A SQL Server tab reads an empty one.
    pub fn pg(&self) -> &ChangeBatch<PgChange> {
        match self {
            TabBatch::Pg(b) => b,
            TabBatch::Ms(_) => &NO_PG,
        }
    }

    /// The SQL Server batch. A PostgreSQL tab reads an empty one.
    pub fn ms(&self) -> &ChangeBatch<MsChange> {
        match self {
            TabBatch::Ms(b) => b,
            TabBatch::Pg(_) => &NO_MS,
        }
    }

    /// The PostgreSQL batch to edit. `None` on a SQL Server tab.
    pub fn pg_mut(&mut self) -> Option<&mut ChangeBatch<PgChange>> {
        match self {
            TabBatch::Pg(b) => Some(b),
            TabBatch::Ms(_) => None,
        }
    }

    /// The SQL Server batch to edit. `None` on a PostgreSQL tab.
    pub fn ms_mut(&mut self) -> Option<&mut ChangeBatch<MsChange>> {
        match self {
            TabBatch::Ms(b) => Some(b),
            TabBatch::Pg(_) => None,
        }
    }
}

/// The text of a failure that names no change of the batch, or `None` when it names one: a
/// failure at `COMMIT`, or one before any change ran (index `u32::MAX`). A `COMMIT` that timed
/// out, was cancelled or lost the connection has an unknown outcome: the text never says
/// "rolled back" then.
pub fn batch_failure(failure: &DbEditFailure) -> Option<String> {
    let cause = describe_failure(&failure.failure);
    if failure.statement == "COMMIT" {
        let unknown = matches!(
            failure.failure.kind,
            DbFailureKind::Timeout | DbFailureKind::Cancelled | DbFailureKind::Disconnected
        );
        return Some(if unknown {
            format!("Batch failed at COMMIT, outcome unknown: {cause}")
        } else {
            let cause = cause
                .strip_prefix("COMMIT failed, and the batch was rolled back: ")
                .unwrap_or(&cause);
            format!("Batch failed at COMMIT, rolled back: {cause}")
        });
    }
    (failure.index == u32::MAX).then(|| format!("Batch failed before any change ran: {cause}"))
}

/// The text of a failed Apply: [`batch_failure`], else the failing change by its place in the
/// batch as sent, `tail` (what became of the other changes) and its `preview` text.
pub fn apply_failure(
    failure: &DbEditFailure,
    transactional: bool,
    preview: impl FnOnce(usize) -> String,
) -> String {
    if let Some(text) = batch_failure(failure) {
        return text;
    }
    let tail = if transactional {
        "rolled back"
    } else {
        "the statements before it ran"
    };
    format!(
        "Change {} failed, {tail}: {}\n{}",
        failure.index + 1,
        describe_failure(&failure.failure),
        preview(failure.index as usize)
    )
}

impl ChangeBatch<PgChange> {
    // ── Columns ─────────────────────────────────────────────────────

    /// Whether anything is pending on the original column `name`.
    pub fn column_dirty(&self, name: &str) -> bool {
        self.changes.iter().any(|c| slot(c).column() == Some(name))
    }

    /// The column as it will be: `original` with the pending changes on it.
    pub fn column_view(&self, original: &ColumnDef) -> ColumnDef {
        let mut view = original.clone();
        for change in &self.changes {
            match change {
                PgChange::RenameColumn { from, to, .. } if *from == original.name => {
                    view.name = to.clone()
                }
                PgChange::SetColumnType {
                    name, data_type, ..
                } if *name == original.name => view.data_type = data_type.clone(),
                PgChange::SetNotNull { name, not_null, .. } if *name == original.name => {
                    view.not_null = *not_null
                }
                PgChange::SetColumnDefault { name, default, .. } if *name == original.name => {
                    view.default = default.clone()
                }
                PgChange::SetColumnComment { name, comment, .. } if *name == original.name => {
                    view.comment = comment.clone()
                }
                _ => {}
            }
        }
        view
    }

    /// Whether `name` is taken for a column other than the one edited. `originals` are the
    /// catalog's column names. `editing` is the original column that is renamed, `editing_new` the
    /// pending new column that is edited. A column takes its original name and its new name, so
    /// the renames of one batch never depend on their order. A column with a pending drop takes
    /// no name, since the drops run first.
    pub fn column_taken(
        &self,
        originals: &[&str],
        editing: Option<&str>,
        editing_new: Option<&str>,
        name: &str,
    ) -> bool {
        let renamed = |from: &str| {
            self.changes.iter().find_map(|c| match c {
                PgChange::RenameColumn { from: f, to, .. } if f == from => Some(to.as_str()),
                _ => None,
            })
        };
        let by_original = originals.iter().any(|c| {
            Some(*c) != editing
                && !self.has(&Slot::DropColumn(c.to_string()))
                && (*c == name || renamed(c) == Some(name))
        });
        let by_added = self
            .added_columns()
            .iter()
            .any(|c| Some(c.name.as_str()) != editing_new && c.name == name);
        by_original || by_added
    }

    /// Make the column `original` read as `wanted`: one change per field that differs, none for a
    /// field back to its original. A pending drop of the column is taken back.
    pub fn edit_column(&mut self, table: &TableTarget, original: &ColumnDef, wanted: &ColumnDef) {
        let name = original.name.clone();
        let t = || table.clone();
        self.unset(&Slot::DropColumn(name.clone()));
        self.put(
            Slot::ColumnType(name.clone()),
            (wanted.data_type != original.data_type).then(|| PgChange::SetColumnType {
                table: t(),
                name: name.clone(),
                data_type: wanted.data_type.clone(),
                using: None,
            }),
        );
        self.put(
            Slot::ColumnNotNull(name.clone()),
            (wanted.not_null != original.not_null).then(|| PgChange::SetNotNull {
                table: t(),
                name: name.clone(),
                not_null: wanted.not_null,
            }),
        );
        self.put(
            Slot::ColumnDefault(name.clone()),
            (wanted.default != original.default).then(|| PgChange::SetColumnDefault {
                table: t(),
                name: name.clone(),
                default: wanted.default.clone(),
            }),
        );
        self.put(
            Slot::ColumnComment(name.clone()),
            (wanted.comment != original.comment).then(|| PgChange::SetColumnComment {
                table: t(),
                name: name.clone(),
                comment: wanted.comment.clone(),
            }),
        );
        self.put(
            Slot::ColumnName(name.clone()),
            (wanted.name != original.name).then(|| PgChange::RenameColumn {
                table: t(),
                from: name.clone(),
                to: wanted.name.clone(),
            }),
        );
    }

    /// Drop the original column `name`: its other pending changes go, since they would act on a
    /// column that is gone.
    pub fn drop_column(&mut self, table: &TableTarget, name: &str, cascade: bool) {
        self.changes.retain(|c| slot(c).column() != Some(name));
        self.set(PgChange::DropColumn {
            table: table.clone(),
            name: name.to_string(),
            cascade,
        });
    }

    /// Replace the pending new column `old` (by name) with `column`, keeping its place.
    pub fn replace_added_column(&mut self, table: &TableTarget, old: &str, column: ColumnDef) {
        let change = PgChange::AddColumn {
            table: table.clone(),
            column,
        };
        match self
            .changes
            .iter()
            .position(|c| slot(c) == Slot::AddColumn(old.to_string()))
        {
            Some(at) => {
                // A new name may match another pending new column: this one replaces it.
                let new_slot = slot(&change);
                self.changes[at] = change;
                let mut index = 0;
                self.changes.retain(|c| {
                    let keep = index == at || slot(c) != new_slot;
                    index += 1;
                    keep
                });
            }
            None => self.set(change),
        }
    }

    /// The new columns, in the order they were added.
    pub fn added_columns(&self) -> Vec<&ColumnDef> {
        self.changes
            .iter()
            .filter_map(|c| match c {
                PgChange::AddColumn { column, .. } => Some(column),
                _ => None,
            })
            .collect()
    }

    // ── Privileges ──────────────────────────────────────────────────

    /// The privileges `grantee` will hold, from what it holds now (`held`) and the pending grant
    /// and revoke, and whether the pending grant carries the grant option. Only the user turns
    /// the option on: with no pending grant, it is off.
    pub fn privileges_view(&self, grantee: &str, held: &[String]) -> (Vec<String>, bool) {
        let mut view: Vec<String> = held.to_vec();
        let mut option = false;
        if let Some(PgChange::Revoke { privileges, .. }) =
            self.get(&Slot::Revoke(grantee.to_string()))
        {
            view.retain(|p| !privileges.contains(p));
        }
        if let Some(PgChange::Grant {
            privileges,
            with_grant,
            ..
        }) = self.get(&Slot::Grant(grantee.to_string()))
        {
            for p in privileges {
                if !view.contains(p) {
                    view.push(p.clone());
                }
            }
            option = *with_grant;
        }
        view.sort_by_key(|p| rank(p));
        (view, option)
    }

    /// Make `grantee` hold `wanted`: a revoke of what it loses, a grant of what it gains. With
    /// `with_grant` the grant names every wanted privilege that does not carry the option yet, so
    /// they all carry it. The option cannot be taken off here: that needs a revoke.
    pub fn set_privileges(
        &mut self,
        table: &TableTarget,
        grantee: &str,
        held: &Held,
        wanted: &[String],
        with_grant: bool,
    ) {
        let (held, grantable) = (&held.privileges, &held.grantable);
        let ordered = |list: Vec<String>| {
            TABLE_PRIVILEGES_17
                .iter()
                .filter(|k| list.iter().any(|p| p == *k))
                .map(|k| k.to_string())
                .collect::<Vec<_>>()
        };
        let removed = ordered(
            held.iter()
                .filter(|p| !wanted.contains(p))
                .cloned()
                .collect(),
        );
        let granted = if with_grant {
            ordered(
                wanted
                    .iter()
                    .filter(|p| !grantable.contains(p))
                    .cloned()
                    .collect(),
            )
        } else {
            ordered(
                wanted
                    .iter()
                    .filter(|p| !held.contains(p))
                    .cloned()
                    .collect(),
            )
        };
        self.put(
            Slot::Revoke(grantee.to_string()),
            (!removed.is_empty()).then(|| PgChange::Revoke {
                table: table.clone(),
                grantee: Grantee::from_listed(grantee),
                privileges: removed,
            }),
        );
        self.put(
            Slot::Grant(grantee.to_string()),
            (!granted.is_empty()).then(|| PgChange::Grant {
                table: table.clone(),
                grantee: Grantee::from_listed(grantee),
                privileges: granted,
                with_grant,
            }),
        );
    }

    /// The grantees with a pending grant and no privileges now, in the order they were added.
    pub fn new_grantees<'a>(&'a self, held: &[&str]) -> Vec<&'a str> {
        self.changes
            .iter()
            .filter_map(|c| match c {
                PgChange::Grant { grantee, .. } if !held.contains(&grantee.listed()) => {
                    Some(grantee.listed())
                }
                _ => None,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kubiq_db::pg::change::IndexDef;

    fn table() -> TableTarget {
        TableTarget {
            schema: "public".into(),
            name: "orders".into(),
        }
    }

    fn column(name: &str) -> ColumnDef {
        ColumnDef {
            name: name.into(),
            data_type: "text".into(),
            ..ColumnDef::default()
        }
    }

    #[test]
    fn a_failure_that_names_no_change_says_so_and_an_unknown_commit_is_never_rolled_back() {
        use kubiq_proto::db::DbFailure;
        let fail =
            |index: u32, statement: &str, kind: DbFailureKind, message: &str| DbEditFailure {
                index,
                statement: statement.into(),
                failure: DbFailure::new(kind, message),
            };
        let preview = |at: usize| format!("preview {at}");
        // before any change ran
        let text = apply_failure(
            &fail(u32::MAX, "", DbFailureKind::Query, "no permission"),
            true,
            preview,
        );
        assert_eq!(text, "Batch failed before any change ran: no permission");
        assert!(!text.contains("4294967296"));
        // a COMMIT with no answer: the outcome is unknown, whatever the index
        for index in [u32::MAX, 3] {
            let text = apply_failure(
                &fail(
                    index,
                    "COMMIT",
                    DbFailureKind::Timeout,
                    "COMMIT did not answer",
                ),
                true,
                preview,
            );
            assert!(
                text.contains("outcome unknown") && !text.contains("rolled back"),
                "{text}"
            );
        }
        for kind in [DbFailureKind::Cancelled, DbFailureKind::Disconnected] {
            let text = batch_failure(&fail(u32::MAX, "COMMIT", kind, "gone")).unwrap();
            assert!(text.contains("outcome unknown"), "{text}");
        }
        // a COMMIT the server refused was rolled back
        let text = apply_failure(
            &fail(
                u32::MAX,
                "COMMIT",
                DbFailureKind::Query,
                "COMMIT failed, and the batch was rolled back: deadlock",
            ),
            true,
            preview,
        );
        assert_eq!(text, "Batch failed at COMMIT, rolled back: deadlock");
        // a change's failure names the change
        let text = apply_failure(&fail(1, "x", DbFailureKind::Query, "bad"), false, preview);
        assert_eq!(
            text,
            "Change 2 failed, the statements before it ran: bad\npreview 1"
        );
    }

    #[test]
    fn a_tab_batch_takes_its_engine_from_what_arrives() {
        let mut batch = TabBatch::default();
        batch.pg_mut().unwrap().set(PgChange::SetOwner {
            table: table(),
            owner: "app".into(),
        });
        assert_eq!(batch.pending().len(), 1);
        assert!(batch.ms().is_empty() && batch.ms_mut().is_none());
        batch.engine(false);
        assert_eq!(batch.pending().len(), 1, "the same engine keeps the batch");
        batch.engine(true);
        assert!(batch.pending().is_empty() && batch.pg_mut().is_none());
        assert!(batch.pg().is_empty() && batch.ms_mut().is_some());
        assert!(matches!(
            batch.pending().wire(),
            kubiq_db::admin::AdminBatch::Ms(_)
        ));
    }

    #[test]
    fn a_later_edit_to_the_same_field_replaces_the_earlier_one() {
        let mut batch = ChangeBatch::default();
        batch.set(PgChange::SetOwner {
            table: table(),
            owner: "app".into(),
        });
        batch.set(PgChange::SetTableComment {
            table: table(),
            comment: Some("a".into()),
        });
        batch.set(PgChange::SetOwner {
            table: table(),
            owner: "admin".into(),
        });
        assert_eq!(batch.len(), 2);
        assert_eq!(
            batch.changes()[0],
            PgChange::SetOwner {
                table: table(),
                owner: "admin".into()
            },
            "replaced in place"
        );
        batch.put(Slot::Owner, None);
        assert_eq!(batch.len(), 1);
        batch.remove(0);
        assert!(batch.is_empty());
    }

    #[test]
    fn a_column_edit_back_to_the_original_leaves_nothing_pending() {
        let mut batch = ChangeBatch::default();
        let original = column("note");
        let mut wanted = original.clone();
        wanted.name = "remark".into();
        wanted.not_null = true;
        batch.edit_column(&table(), &original, &wanted);
        assert_eq!(batch.len(), 2);
        assert!(batch.column_dirty("note"));
        assert_eq!(batch.column_view(&original), wanted);
        batch.edit_column(&table(), &original, &original);
        assert!(batch.is_empty());
        assert!(!batch.column_dirty("note"));
    }

    #[test]
    fn a_drop_takes_the_columns_other_changes_with_it() {
        let mut batch = ChangeBatch::default();
        let original = column("note");
        let mut wanted = original.clone();
        wanted.data_type = "varchar(20)".into();
        batch.edit_column(&table(), &original, &wanted);
        batch.drop_column(&table(), "note", false);
        assert_eq!(batch.len(), 1);
        assert!(batch.has(&Slot::DropColumn("note".into())));
        assert_eq!(batch.destructive_targets(), vec!["column note".to_string()]);
        // Editing the column again takes the drop back.
        batch.edit_column(&table(), &original, &wanted);
        assert!(!batch.has(&Slot::DropColumn("note".into())));
        assert_eq!(
            batch.destructive_targets(),
            vec!["the type of column note".to_string()]
        );
    }

    #[test]
    fn the_batch_runs_in_phases_and_names_the_new_names_after_a_rename() {
        let mut batch = ChangeBatch::default();
        batch.set(PgChange::SetOwner {
            table: table(),
            owner: "app".into(),
        });
        batch.set(PgChange::RenameTable {
            table: table(),
            to: "purchases".into(),
        });
        batch.set(PgChange::CreateIndex {
            table: table(),
            index: IndexDef {
                name: Some("orders_remark_idx".into()),
                columns: vec!["remark".into()],
                ..IndexDef::default()
            },
        });
        let original = column("note");
        let mut wanted = original.clone();
        wanted.name = "remark".into();
        wanted.comment = Some("free text".into());
        wanted.not_null = true;
        batch.edit_column(&table(), &original, &wanted);
        batch.set(PgChange::DropConstraint {
            table: table(),
            name: "orders_key".into(),
            cascade: false,
        });
        let kinds: Vec<Slot> = batch.batch().iter().map(slot).collect();
        assert_eq!(
            kinds,
            vec![
                Slot::DropConstraint("orders_key".into()),
                Slot::ColumnName("note".into()),
                Slot::ColumnNotNull("remark".into()),
                Slot::CreateIndex("orders_remark_idx".into()),
                Slot::ColumnComment("remark".into()),
                Slot::TableName,
                Slot::Owner,
            ],
            "a later change names the new column name"
        );
        let sent = batch.batch();
        assert_eq!(
            sent.last(),
            Some(&PgChange::SetOwner {
                table: TableTarget {
                    schema: "public".into(),
                    name: "purchases".into(),
                },
                owner: "app".into(),
            }),
            "the owner runs last, on the new table name"
        );
        // The pending slots keep the original names.
        assert!(batch.has(&Slot::ColumnComment("note".into())));
        assert!(batch.touches_columns());
        assert_eq!(batch.renamed_to(), Some("purchases"));
        assert!(batch.preview_at(1).contains("RENAME COLUMN note TO remark"));
    }

    #[test]
    fn a_drop_runs_before_an_add_of_the_same_name() {
        let mut batch = ChangeBatch::default();
        batch.set(PgChange::AddConstraint {
            table: table(),
            name: Some("orders_qty_check".into()),
            definition: "CHECK (qty > 0)".into(),
        });
        batch.set(PgChange::CreateIndex {
            table: table(),
            index: IndexDef {
                name: Some("orders_idx".into()),
                columns: vec!["qty".into()],
                ..IndexDef::default()
            },
        });
        batch.set(PgChange::DropIndex {
            schema: "public".into(),
            name: "orders_idx".into(),
            concurrently: false,
        });
        batch.set(PgChange::DropConstraint {
            table: table(),
            name: "orders_qty_check".into(),
            cascade: false,
        });
        let kinds: Vec<Slot> = batch.batch().iter().map(slot).collect();
        assert_eq!(
            kinds,
            vec![
                Slot::DropIndex("orders_idx".into()),
                Slot::DropConstraint("orders_qty_check".into()),
                Slot::AddConstraint("orders_qty_check".into()),
                Slot::CreateIndex("orders_idx".into()),
            ]
        );
    }

    #[test]
    fn a_column_name_that_clashes_is_taken() {
        let mut batch = ChangeBatch::default();
        let originals = ["id", "note", "qty"];
        // An existing name, and the column's own name.
        assert!(batch.column_taken(&originals, Some("note"), None, "qty"));
        assert!(!batch.column_taken(&originals, Some("note"), None, "note"));
        assert!(!batch.column_taken(&originals, Some("note"), None, "remark"));
        // A pending new name, and a swap.
        let original = column("note");
        let mut wanted = original.clone();
        wanted.name = "remark".into();
        batch.edit_column(&table(), &original, &wanted);
        assert!(batch.column_taken(&originals, Some("qty"), None, "remark"));
        assert!(
            batch.column_taken(&originals, Some("qty"), None, "note"),
            "a renamed column keeps its original name until Apply"
        );
        assert!(batch.column_taken(&originals, None, None, "remark"));
        // A pending new column.
        batch.set(PgChange::AddColumn {
            table: table(),
            column: column("shipped_at"),
        });
        assert!(batch.column_taken(&originals, Some("qty"), None, "shipped_at"));
        assert!(!batch.column_taken(&originals, None, Some("shipped_at"), "shipped_at"));
        // A dropped column frees its name: the drop runs first.
        batch.drop_column(&table(), "qty", false);
        assert!(!batch.column_taken(&originals, None, None, "qty"));
    }

    #[test]
    fn a_password_never_reaches_the_copied_sql() {
        use kubiq_db::pg::change::{RoleAttrs, RolePassword};
        let mut batch = ChangeBatch::default();
        batch.set(PgChange::AlterRole {
            name: "app".into(),
            attrs: RoleAttrs {
                password: Some(RolePassword("s3cret".into())),
                ..RoleAttrs::default()
            },
        });
        batch.set(PgChange::SetRoleComment {
            name: "app".into(),
            comment: Some("the API".into()),
        });
        let sql = batch.preview_sql();
        assert!(!sql.contains("PASSWORD"), "{sql}");
        assert!(!sql.contains("s3cret"));
        assert!(sql.starts_with("-- ALTER ROLE app with a password: runs only through Apply"));
        assert!(sql.contains("COMMENT ON ROLE app"));
        // The on-screen preview stays masked.
        let shown = batch.preview()[0].1.clone().unwrap().join("\n");
        assert!(shown.contains("PASSWORD 'xxxxxx'"));
    }

    #[test]
    fn a_type_change_and_a_lost_superuser_or_login_ask_first() {
        use kubiq_db::pg::change::RoleAttrs;
        let mut batch = ChangeBatch::default();
        batch.set(PgChange::SetColumnType {
            table: table(),
            name: "qty".into(),
            data_type: "bigint".into(),
            using: None,
        });
        batch.set(PgChange::AlterRole {
            name: "app".into(),
            attrs: RoleAttrs {
                superuser: Some(false),
                login: Some(false),
                createdb: Some(false),
                ..RoleAttrs::default()
            },
        });
        assert_eq!(
            batch.destructive_targets(),
            vec![
                "the type of column qty".to_string(),
                "SUPERUSER, LOGIN from role app".to_string(),
            ]
        );
        assert!(!is_destructive(&PgChange::AlterRole {
            name: "app".into(),
            attrs: RoleAttrs {
                createdb: Some(false),
                login: Some(true),
                ..RoleAttrs::default()
            },
        }));
    }

    fn grant(
        grantee: &str,
        grantor: &str,
        privileges: &[&str],
        grantable: &[&str],
    ) -> kubiq_db::pg::PgPrivilege {
        let list = |l: &[&str]| l.iter().map(|s| s.to_string()).collect();
        kubiq_db::pg::PgPrivilege {
            grantee: grantee.to_string(),
            grantor: grantor.to_string(),
            privileges: list(privileges),
            grantable: list(grantable),
        }
    }

    fn props_with(privileges: Vec<kubiq_db::pg::PgPrivilege>) -> TableProps {
        TableProps {
            privileges,
            ..TableProps::default()
        }
    }

    #[test]
    fn privileges_become_one_grant_and_one_revoke_per_grantee() {
        let mut batch = ChangeBatch::default();
        let props = props_with(vec![grant("app", "owner", &["SELECT", "INSERT"], &[])]);
        let have = held(&props, "app");
        let wanted = vec!["SELECT".to_string(), "UPDATE".to_string()];
        batch.set_privileges(&table(), "app", &have, &wanted, false);
        assert_eq!(batch.len(), 2);
        assert_eq!(
            batch.get(&Slot::Revoke("app".into())),
            Some(&PgChange::Revoke {
                table: table(),
                grantee: Grantee::Role("app".into()),
                privileges: vec!["INSERT".into()],
            })
        );
        assert_eq!(
            batch.privileges_view("app", &have.privileges),
            (wanted, false)
        );
        // Back to what it holds: nothing pending.
        batch.set_privileges(&table(), "app", &have, &have.privileges, false);
        assert!(batch.is_empty());
        // The grant option on names every privilege that lacks it.
        batch.set_privileges(&table(), "app", &have, &have.privileges, true);
        assert_eq!(
            batch.get(&Slot::Grant("app".into())),
            Some(&PgChange::Grant {
                table: table(),
                grantee: Grantee::Role("app".into()),
                privileges: have.privileges.clone(),
                with_grant: true,
            })
        );
        assert!(batch.destructive_targets().is_empty());
        // A grantee that holds nothing yet.
        batch.set_privileges(
            &table(),
            "reporter",
            &Held::default(),
            &["SELECT".into()],
            false,
        );
        assert_eq!(batch.new_grantees(&["app"]), vec!["reporter"]);
    }

    #[test]
    fn grants_from_several_grantors_add_up_and_the_option_is_per_privilege() {
        let props = props_with(vec![
            grant("app", "owner", &["SELECT"], &["SELECT"]),
            grant("app", "admin", &["INSERT"], &[]),
            grant("PUBLIC", "owner", &["SELECT"], &[]),
        ]);
        assert_eq!(grantees(&props), vec!["app", "PUBLIC"]);
        let have = held(&props, "app");
        assert_eq!(have.privileges, vec!["SELECT", "INSERT"]);
        assert_eq!(have.grantable, vec!["SELECT"]);
        assert_eq!(have.grantors, vec!["owner", "admin"]);
        assert!(!have.option_all());
        // A new tick does not take the grant option of another privilege.
        let mut batch = ChangeBatch::default();
        let (mut wanted, with_grant) = batch.privileges_view("app", &have.privileges);
        assert!(!with_grant);
        wanted.push("UPDATE".into());
        batch.set_privileges(&table(), "app", &have, &wanted, with_grant);
        assert_eq!(
            batch.get(&Slot::Grant("app".into())),
            Some(&PgChange::Grant {
                table: table(),
                grantee: Grantee::Role("app".into()),
                privileges: vec!["UPDATE".into()],
                with_grant: false,
            })
        );
        // The option set by the user names what lacks it, and stays on for a later tick.
        batch.set_privileges(&table(), "app", &have, &wanted, true);
        let (mut wanted, with_grant) = batch.privileges_view("app", &have.privileges);
        assert!(with_grant);
        wanted.push("DELETE".into());
        batch.set_privileges(&table(), "app", &have, &wanted, with_grant);
        assert_eq!(
            batch.get(&Slot::Grant("app".into())),
            Some(&PgChange::Grant {
                table: table(),
                grantee: Grantee::Role("app".into()),
                privileges: vec!["INSERT".into(), "UPDATE".into(), "DELETE".into()],
                with_grant: true,
            })
        );
        assert_eq!(grantee_name("public"), "PUBLIC");
        assert_eq!(grantee_name("app"), "app");
    }

    #[test]
    fn a_new_column_edited_keeps_its_place() {
        let mut batch = ChangeBatch::default();
        batch.set(PgChange::AddColumn {
            table: table(),
            column: column("a"),
        });
        batch.set(PgChange::SetOwner {
            table: table(),
            owner: "app".into(),
        });
        batch.replace_added_column(&table(), "a", column("b"));
        assert_eq!(batch.len(), 2);
        assert_eq!(batch.added_columns()[0].name, "b");
        assert!(matches!(batch.changes()[0], PgChange::AddColumn { .. }));
    }
}
