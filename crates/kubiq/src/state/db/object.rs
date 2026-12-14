//! The object panel of an advanced PostgreSQL connection: one database, schema, view,
//! materialized view, sequence or function, as one `DbObjectProps` read it, and the pending batch
//! of its changes.
//!
//! **One panel per object**, keyed `dbobject:<conn>:<kind>:<database>:<label>`. Its views are
//! General, Definition (a view or a function), Privileges and SQL. Every edit is a [`PgChange`] in
//! the panel's [`ChangeBatch`], as in the Tablespaces panel: an edit back to the original value
//! removes the change. The panel edits one object, so every change has a [`Slot::Object`] key, and
//! a grant or a revoke has the grantee's [`Slot::Grant`] or [`Slot::Revoke`].
//!
//! A database's changes run in the maintenance database ([`maintenance_database`]): a database
//! cannot be renamed or dropped from inside itself. The other kinds run in the database they live
//! in.

use std::any::Any;

use kubiq_db::pg::acl::rank_in;
use kubiq_db::pg::change::{Grantee, PgChange, TableTarget};
use kubiq_db::pg::objects::{
    DROP_DATABASE_FORCE, DatabaseOptions, GrantTarget, KeptGrant, MatviewKeep, OwnedBy, PgObject,
    PgObjectProps, PgObjectRef, SECURITY_INVOKER, SequenceOptions, maintenance_database, pg_bool,
};
use kubiq_proto::db::{DbEditFailure, DbFailure};
use kubiq_proto::ids::{DbConnId, DbQueryId};

use super::changes::{ChangeBatch, Slot};
use super::table::describe_failure;

/// What every object panel key starts with.
const PREFIX: &str = "dbobject:";

/// The panel key of one object: `dbobject:<conn>:<kind>:<database>:<label>`.
pub fn db_object_key(conn: DbConnId, object: &PgObjectRef) -> String {
    format!(
        "{PREFIX}{conn}:{}:{}:{}",
        object.kind_word(),
        object.database().unwrap_or(""),
        object.label()
    )
}

/// The connection an object panel key names.
pub fn db_object_from_key(key: &str) -> Option<DbConnId> {
    key.strip_prefix(PREFIX)?
        .split(':')
        .next()?
        .parse::<DbConnId>()
        .ok()
}

/// The object an explorer row stands for in the object panel: a database, a schema, a view, a
/// materialized view, a sequence or a function. A table is the table tab's, so `None`.
pub fn object_ref(node: &super::tree::Node) -> Option<PgObjectRef> {
    use super::tree::NodeKind;
    use kubiq_proto::db::ObjectKind;
    match &node.kind {
        NodeKind::Database(name) => Some(PgObjectRef::Database { name: name.clone() }),
        NodeKind::Schema { database, schema } => Some(PgObjectRef::Schema {
            database: Some(database.clone()),
            name: schema.clone(),
        }),
        NodeKind::Object(obj) => {
            let (database, name) = (obj.database.clone(), obj.name.clone());
            let schema = obj.schema.clone().unwrap_or_else(|| "public".into());
            match obj.kind {
                ObjectKind::View | ObjectKind::MaterializedView => Some(PgObjectRef::View {
                    database,
                    schema,
                    name,
                }),
                ObjectKind::Sequence => Some(PgObjectRef::Sequence {
                    database,
                    schema,
                    name,
                }),
                ObjectKind::Function => Some(PgObjectRef::Function {
                    database,
                    schema,
                    name,
                    args: obj.args.clone(),
                }),
                _ => None,
            }
        }
        _ => None,
    }
}

/// Whether `inner` is inside the database or the schema `outer` names: its panel closes when
/// `outer` is dropped.
pub fn is_inside(inner: &PgObjectRef, outer: &PgObjectRef) -> bool {
    match (outer, inner) {
        (PgObjectRef::Database { name }, _) => inner.database() == Some(name.as_str()),
        (
            PgObjectRef::Schema { database, name },
            PgObjectRef::View {
                database: d,
                schema,
                ..
            }
            | PgObjectRef::Sequence {
                database: d,
                schema,
                ..
            }
            | PgObjectRef::Function {
                database: d,
                schema,
                ..
            },
        ) => d == database && schema == name,
        _ => false,
    }
}

/// `inner` as it is named after its database or schema `before` became `after`. `None` when
/// `inner` is not inside `before`.
pub fn moved_inside(
    inner: &PgObjectRef,
    before: &PgObjectRef,
    after: &PgObjectRef,
) -> Option<PgObjectRef> {
    if !is_inside(inner, before) {
        return None;
    }
    let mut moved = inner.clone();
    match (after, &mut moved) {
        (
            PgObjectRef::Database { name },
            PgObjectRef::Schema { database, .. }
            | PgObjectRef::View { database, .. }
            | PgObjectRef::Sequence { database, .. }
            | PgObjectRef::Function { database, .. },
        ) => *database = Some(name.clone()),
        (
            PgObjectRef::Schema { name, .. },
            PgObjectRef::View { schema, .. }
            | PgObjectRef::Sequence { schema, .. }
            | PgObjectRef::Function { schema, .. },
        ) => *schema = name.clone(),
        _ => return None,
    }
    Some(moved)
}

/// Whether the table a table tab shows is inside the database or the schema `outer` names. A
/// table tab with no database names the connection's own, which cannot be matched here.
pub fn table_inside(table: &kubiq_db::TableRef, outer: &PgObjectRef) -> bool {
    match outer {
        PgObjectRef::Database { name } => table.database.as_deref() == Some(name.as_str()),
        PgObjectRef::Schema { database, name } => {
            table.database == *database && table.schema.as_deref() == Some(name.as_str())
        }
        _ => false,
    }
}

/// `table` as it is named after its database or schema `before` became `after`. `None` when
/// `table` is not inside `before`.
pub fn moved_table(
    table: &kubiq_db::TableRef,
    before: &PgObjectRef,
    after: &PgObjectRef,
) -> Option<kubiq_db::TableRef> {
    if !table_inside(table, before) {
        return None;
    }
    let mut moved = table.clone();
    match after {
        PgObjectRef::Database { name } => moved.database = Some(name.clone()),
        PgObjectRef::Schema { name, .. } => moved.schema = Some(name.clone()),
        _ => return None,
    }
    Some(moved)
}

/// Whether the batch renames or drops a database or a schema: the panels and the table tabs
/// inside it then lose their names.
pub fn moves_container(changes: &[PgChange]) -> bool {
    changes.iter().any(|c| {
        matches!(
            c,
            PgChange::RenameDatabase { .. }
                | PgChange::DropDatabase { .. }
                | PgChange::RenameSchema { .. }
                | PgChange::DropSchema { .. }
        )
    })
}

/// One view of the panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObjectView {
    General,
    Definition,
    Privileges,
    Sql,
}

impl ObjectView {
    pub fn label(self) -> &'static str {
        match self {
            ObjectView::General => "General",
            ObjectView::Definition => "Definition",
            ObjectView::Privileges => "Privileges",
            ObjectView::Sql => "SQL",
        }
    }
}

/// A text field of the panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ObjectField {
    Name,
    Comment,
    ConnLimit,
    Increment,
    Min,
    Max,
    Cache,
    Value,
    Definition,
    /// A sequence's `RESTART WITH`: empty is no restart.
    Restart,
    /// A sequence's owning column, `table.column` in its schema: empty is `OWNED BY NONE`.
    OwnedBy,
}

/// The sequence types `ALTER SEQUENCE … AS` takes.
pub const SEQUENCE_TYPES: [&str; 3] = ["smallint", "integer", "bigint"];

/// A yes/no option of the panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObjectFlag {
    IsTemplate,
    AllowConnections,
    Cycle,
    SecurityBarrier,
    SecurityInvoker,
}

/// What a `DbAdminApplied` did to the panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObjectReply {
    Applied(usize),
    /// The batch dropped the object: the panel closes.
    Dropped,
    Failed,
}

/// One object panel.
pub struct DbObjectTab {
    pub key: String,
    pub conn: DbConnId,
    /// The object, as the last read named it. A rename that Apply ran follows here.
    pub object: PgObjectRef,
    /// The `DbObjectProps` whose reply is still wanted.
    pub request: Option<DbQueryId>,
    pub props: Option<Result<Box<PgObjectProps>, String>>,
    pub view: ObjectView,
    pub batch: ChangeBatch,
    /// The `DbAdminApply` whose reply is still wanted; `Some` while the batch runs.
    pub admin_request: Option<DbQueryId>,
    pub batch_error: Option<String>,
    /// The last failure said other sessions use the database: the strip offers Activity.
    pub busy_hint: bool,
    /// The destructive-batch question is up.
    pub confirm_apply: bool,
    /// The text fields are built again from the object as it will be.
    pub refill: bool,
    /// The Owner choice list is open.
    pub owner_menu: bool,
    /// The Add grantee choice list is open.
    pub grantee_menu: bool,
    /// The Tablespace choice list of a database is open.
    pub tablespace_menu: bool,
    /// The Type choice list of a sequence is open.
    pub type_menu: bool,
    /// The `DbActivity` read that lists the sessions *Terminate the sessions* ends.
    pub terminate_request: Option<DbQueryId>,
    /// The other sessions on the database, as pid and `backend_start`: the confirm is up while
    /// it is `Some`.
    pub terminate_targets: Option<Vec<(i32, Option<String>)>>,
    /// Grantees the user added that hold nothing yet, in the order they were added.
    pub added_grantees: Vec<String>,
    /// The text fields that hold a value that is not a number.
    pub invalid: Vec<ObjectField>,
    /// The widgets this panel owns, built in `render`. Opaque here.
    pub widgets: Option<Box<dyn Any>>,
}

impl DbObjectTab {
    pub fn new(conn: DbConnId, object: PgObjectRef) -> Self {
        Self {
            key: db_object_key(conn, &object),
            conn,
            object,
            request: None,
            props: None,
            view: ObjectView::General,
            batch: ChangeBatch::default(),
            admin_request: None,
            batch_error: None,
            busy_hint: false,
            confirm_apply: false,
            refill: true,
            owner_menu: false,
            grantee_menu: false,
            tablespace_menu: false,
            type_menu: false,
            terminate_request: None,
            terminate_targets: None,
            added_grantees: Vec::new(),
            invalid: Vec::new(),
            widgets: None,
        }
    }

    pub fn loading(&self) -> bool {
        self.request.is_some()
    }

    pub fn applying(&self) -> bool {
        self.admin_request.is_some()
    }

    /// Closing the panel loses the pending batch.
    pub fn close_blocked(&self) -> bool {
        !self.batch.is_empty()
    }

    /// The object as the host read it.
    pub fn read(&self) -> Option<&PgObjectProps> {
        match &self.props {
            Some(Ok(props)) => Some(props),
            _ => None,
        }
    }

    fn object(&self) -> Option<&PgObject> {
        self.read().map(|props| &props.object)
    }

    /// The views the object has: Definition only for a view and a function.
    pub fn views(&self) -> Vec<ObjectView> {
        let mut out = vec![ObjectView::General];
        if matches!(
            self.object,
            PgObjectRef::View { .. } | PgObjectRef::Function { .. }
        ) {
            out.push(ObjectView::Definition);
        }
        out.extend([ObjectView::Privileges, ObjectView::Sql]);
        out
    }

    /// The database a batch runs in.
    pub fn apply_database(&self) -> Option<String> {
        match &self.object {
            PgObjectRef::Database { name } => Some(maintenance_database(name).to_string()),
            other => other.database().map(str::to_string),
        }
    }

    /// Take a `DbObjectPropsResult`. A reply naming any other request is stale.
    pub fn accept(
        &mut self,
        request: DbQueryId,
        result: Result<Box<PgObjectProps>, DbFailure>,
    ) -> bool {
        if self.request != Some(request) {
            return false;
        }
        self.request = None;
        self.props = Some(result.map_err(|failure| describe_failure(&failure)));
        if !self.views().contains(&self.view) {
            self.view = ObjectView::General;
        }
        self.refill = true;
        true
    }

    /// Take a `DbAdminApplied`. Success clears the batch and follows a rename. Failure keeps the
    /// batch and names the failing statement.
    pub fn accept_admin(
        &mut self,
        request: DbQueryId,
        result: Result<u32, DbEditFailure>,
    ) -> Option<ObjectReply> {
        if self.admin_request != Some(request) {
            return None;
        }
        self.admin_request = None;
        match result {
            Ok(_) => {
                let n = self.batch.len();
                if self.batch.has(&Slot::Object("drop".into())) {
                    self.batch.clear();
                    return Some(ObjectReply::Dropped);
                }
                if let Some(to) = self
                    .batch
                    .get(&Slot::Object("name".into()))
                    .and_then(new_name)
                {
                    rename(&mut self.object, to);
                }
                self.batch.clear();
                self.added_grantees.clear();
                self.batch_error = None;
                self.busy_hint = false;
                self.refill = true;
                Some(ObjectReply::Applied(n))
            }
            Err(failure) => {
                let preview = self.batch.preview_at(failure.index as usize);
                let tail = if self.batch.transactional() {
                    "rolled back"
                } else {
                    "the statements before it ran"
                };
                let cause = describe_failure(&failure.failure);
                self.busy_hint = cause.contains("Activity panel");
                self.batch_error = Some(format!(
                    "Change {} failed, {tail}: {cause}\n{preview}",
                    failure.index + 1,
                ));
                Some(ObjectReply::Failed)
            }
        }
    }

    // ── What each field shows ───────────────────────────────────────

    /// The value a text field shows: the pending value, else the original.
    pub fn field_value(&self, field: ObjectField) -> String {
        let Some(object) = self.object() else {
            return String::new();
        };
        let slot = |key: &str| self.batch.get(&Slot::Object(key.into()));
        match field {
            ObjectField::Name => slot("name")
                .and_then(new_name)
                .unwrap_or(object.name())
                .to_string(),
            ObjectField::Comment => match slot("comment") {
                Some(change) => new_comment(change).unwrap_or_default().to_string(),
                None => object.comment().unwrap_or_default().to_string(),
            },
            ObjectField::Definition => match slot("definition") {
                Some(PgChange::ReplaceView { definition, .. })
                | Some(PgChange::ReplaceMaterializedView { definition, .. })
                | Some(PgChange::ReplaceFunction { definition, .. }) => definition.clone(),
                _ => original_definition(object),
            },
            ObjectField::Restart => self
                .sequence_view()
                .restart
                .map(|n| n.to_string())
                .unwrap_or_default(),
            ObjectField::OwnedBy => self
                .sequence_view()
                .owned_by
                .map(|o| format!("{}.{}", owned_by_part(&o.table), owned_by_part(&o.column)))
                .unwrap_or_default(),
            ObjectField::ConnLimit => self.db_options_view().0.to_string(),
            ObjectField::Value => match (slot("value"), object) {
                (Some(PgChange::SetSequenceValue { value, .. }), _) => value.to_string(),
                (_, PgObject::Sequence(s)) => {
                    s.last_value.map(|n| n.to_string()).unwrap_or_default()
                }
                _ => String::new(),
            },
            ObjectField::Increment | ObjectField::Min | ObjectField::Max | ObjectField::Cache => {
                let v = self.sequence_view();
                match field {
                    ObjectField::Increment => v.increment,
                    ObjectField::Min => v.min,
                    ObjectField::Max => v.max,
                    _ => v.cache,
                }
                .to_string()
            }
        }
    }

    /// Whether a text field holds a pending value.
    pub fn field_dirty(&self, field: ObjectField) -> bool {
        let key = match field {
            ObjectField::Name => "name",
            ObjectField::Comment => "comment",
            ObjectField::Definition => "definition",
            ObjectField::ConnLimit => "options",
            ObjectField::Value => "value",
            _ => "sequence",
        };
        match self.batch.get(&Slot::Object(key.into())) {
            Some(PgChange::AlterSequence { options, .. }) => match field {
                ObjectField::Increment => options.increment.is_some(),
                ObjectField::Min => options.min.is_some(),
                ObjectField::Max => options.max.is_some(),
                ObjectField::Cache => options.cache.is_some(),
                ObjectField::Restart => options.restart.is_some(),
                ObjectField::OwnedBy => options.owned_by.is_some(),
                _ => false,
            },
            Some(PgChange::SetDatabaseOptions { options, .. }) => {
                options.connection_limit.is_some()
            }
            Some(_) => true,
            None => false,
        }
    }

    /// The value of a yes/no option: the pending value, else the original.
    pub fn flag(&self, flag: ObjectFlag) -> bool {
        match flag {
            ObjectFlag::IsTemplate => self.db_options_view().1,
            ObjectFlag::AllowConnections => self.db_options_view().2,
            ObjectFlag::Cycle => self.sequence_view().cycle,
            ObjectFlag::SecurityBarrier | ObjectFlag::SecurityInvoker => {
                let name = view_option(flag);
                match self.batch.get(&Slot::Object(format!("option:{name}"))) {
                    Some(PgChange::SetViewOption { value, .. }) => value.is_some(),
                    _ => self.view_option_on(name),
                }
            }
        }
    }

    /// The yes/no options the object offers on this server.
    pub fn flags(&self) -> Vec<ObjectFlag> {
        let Some(props) = self.read() else {
            return Vec::new();
        };
        match &props.object {
            PgObject::Database(_) => vec![ObjectFlag::AllowConnections, ObjectFlag::IsTemplate],
            PgObject::Sequence(_) => vec![ObjectFlag::Cycle],
            PgObject::View(v) if v.general.relkind == 'v' => {
                let mut out = vec![ObjectFlag::SecurityBarrier];
                if props.version >= SECURITY_INVOKER {
                    out.push(ObjectFlag::SecurityInvoker);
                }
                out
            }
            _ => Vec::new(),
        }
    }

    /// The text fields the General view shows, after Name and Comment.
    pub fn extra_fields(&self) -> Vec<ObjectField> {
        match self.object() {
            Some(PgObject::Database(_)) => vec![ObjectField::ConnLimit],
            Some(PgObject::Sequence(s)) => {
                let mut out = vec![
                    ObjectField::Increment,
                    ObjectField::Min,
                    ObjectField::Max,
                    ObjectField::Cache,
                    ObjectField::Value,
                    ObjectField::Restart,
                ];
                // an identity sequence belongs to its column for good
                if !s.identity {
                    out.push(ObjectField::OwnedBy);
                }
                out
            }
            _ => Vec::new(),
        }
    }

    /// A sequence's type as it will be.
    pub fn sequence_type(&self) -> String {
        self.sequence_view().data_type
    }

    /// Change a sequence's type (`ALTER SEQUENCE … AS`).
    pub fn set_sequence_type(&mut self, data_type: String) {
        let mut v = self.sequence_view();
        v.data_type = data_type;
        self.set_sequence(v);
        self.type_menu = false;
        self.batch_error = None;
    }

    /// A database's tablespace as it will be. `None` for any other kind.
    pub fn tablespace_view(&self) -> Option<String> {
        let Some(PgObject::Database(d)) = self.object() else {
            return None;
        };
        Some(match self.batch.get(&Slot::Object("tablespace".into())) {
            Some(PgChange::SetDatabaseTablespace { tablespace, .. }) => tablespace.clone(),
            _ => d.tablespace.clone(),
        })
    }

    /// Move a database to another tablespace (`ALTER DATABASE … SET TABLESPACE`). It runs
    /// alone: the batch says so while other changes are pending.
    pub fn set_tablespace(&mut self, tablespace: String) {
        let Some(PgObject::Database(d)) = self.object() else {
            return;
        };
        let change = (tablespace != d.tablespace).then(|| PgChange::SetDatabaseTablespace {
            name: d.name.clone(),
            tablespace,
        });
        self.batch.put(Slot::Object("tablespace".into()), change);
        self.tablespace_menu = false;
        self.batch_error = None;
    }

    /// The owner as it will be.
    pub fn owner_view(&self) -> String {
        match self.batch.get(&Slot::Object("owner".into())) {
            Some(change) => new_owner(change).unwrap_or_default().to_string(),
            None => self
                .object()
                .map(|o| o.owner().to_string())
                .unwrap_or_default(),
        }
    }

    /// Whether the Owner edits here. A sequence linked to a column (`serial`, identity) takes
    /// its table's owner, and the server refuses to change it alone.
    pub fn owner_editable(&self) -> bool {
        !matches!(self.object(), Some(PgObject::Sequence(s)) if s.owned_by.is_some())
    }

    /// Whether the object is a materialized view.
    pub fn materialized(&self) -> bool {
        matches!(self.object(), Some(PgObject::View(v)) if v.general.relkind == 'm')
    }

    /// Whether the definition edits here: a view's, a materialized view's (a drop and a create)
    /// and a function's, not an aggregate's.
    pub fn definition_editable(&self) -> bool {
        match self.object() {
            Some(PgObject::View(v)) => matches!(v.general.relkind, 'v' | 'm'),
            Some(PgObject::Function(f)) => !f.definition.is_empty(),
            _ => false,
        }
    }

    // ── The edits ───────────────────────────────────────────────────

    /// A text field changed. A number field that does not parse leaves its change as it was and
    /// is marked invalid.
    pub fn edit_text(&mut self, field: ObjectField, text: &str) {
        let Some(object) = self.object().cloned() else {
            return;
        };
        let trimmed = text.trim();
        self.invalid.retain(|f| *f != field);
        let number = |text: &str| text.parse::<i64>().ok();
        match field {
            ObjectField::Name => {
                let change = (trimmed != object.name() && !trimmed.is_empty())
                    .then(|| name_change(&object, trimmed));
                self.batch.put(Slot::Object("name".into()), change);
            }
            ObjectField::Comment => {
                let wanted = (!trimmed.is_empty()).then(|| trimmed.to_string());
                let change = (wanted.as_deref() != object.comment())
                    .then(|| comment_change(&object, wanted));
                self.batch.put(Slot::Object("comment".into()), change);
            }
            ObjectField::Definition => {
                let original = original_definition(&object);
                let same = strip_end(text) == strip_end(&original);
                let change = (!same && self.definition_editable())
                    .then(|| definition_change(&object, text.trim()))
                    .flatten();
                self.batch.put(Slot::Object("definition".into()), change);
            }
            ObjectField::ConnLimit => match trimmed.parse::<i32>() {
                Ok(limit) => {
                    let (_, template, allow) = self.db_options_view();
                    self.set_db_options(limit, template, allow);
                }
                Err(_) => self.invalid.push(field),
            },
            ObjectField::Value => match (number(trimmed), &object) {
                (Some(value), PgObject::Sequence(s)) => {
                    let change =
                        (s.last_value != Some(value)).then(|| PgChange::SetSequenceValue {
                            sequence: seq_target(s),
                            value,
                            is_called: true,
                        });
                    self.batch.put(Slot::Object("value".into()), change);
                }
                _ => self.invalid.push(field),
            },
            ObjectField::Restart => {
                let mut v = self.sequence_view();
                if trimmed.is_empty() {
                    v.restart = None;
                    self.set_sequence(v);
                } else if let Some(n) = number(trimmed) {
                    v.restart = Some(n);
                    self.set_sequence(v);
                } else {
                    self.invalid.push(field);
                }
            }
            ObjectField::OwnedBy => {
                let mut v = self.sequence_view();
                if trimmed.is_empty() {
                    v.owned_by = None;
                    self.set_sequence(v);
                } else if let Some((table, column)) = owned_by_parts(trimmed) {
                    v.owned_by = Some(OwnedBy { table, column });
                    self.set_sequence(v);
                } else {
                    self.invalid.push(field);
                }
            }
            ObjectField::Increment | ObjectField::Min | ObjectField::Max | ObjectField::Cache => {
                match number(trimmed) {
                    Some(n) => {
                        let mut v = self.sequence_view();
                        match field {
                            ObjectField::Increment => v.increment = n,
                            ObjectField::Min => v.min = n,
                            ObjectField::Max => v.max = n,
                            _ => v.cache = n,
                        }
                        self.set_sequence(v);
                    }
                    None => self.invalid.push(field),
                }
            }
        }
        self.batch_error = None;
    }

    pub fn toggle_flag(&mut self, flag: ObjectFlag) {
        let wanted = !self.flag(flag);
        match flag {
            ObjectFlag::IsTemplate | ObjectFlag::AllowConnections => {
                let (limit, mut template, mut allow) = self.db_options_view();
                if flag == ObjectFlag::IsTemplate {
                    template = wanted;
                } else {
                    allow = wanted;
                }
                self.set_db_options(limit, template, allow);
            }
            ObjectFlag::Cycle => {
                let mut v = self.sequence_view();
                v.cycle = wanted;
                self.set_sequence(v);
            }
            ObjectFlag::SecurityBarrier | ObjectFlag::SecurityInvoker => {
                let Some(PgObject::View(v)) = self.object() else {
                    return;
                };
                let name = view_option(flag);
                let change =
                    (wanted != self.view_option_on(name)).then(|| PgChange::SetViewOption {
                        view: TableTarget {
                            schema: v.general.schema.clone(),
                            name: v.general.name.clone(),
                        },
                        name: name.to_string(),
                        value: wanted.then(|| "true".to_string()),
                    });
                self.batch
                    .put(Slot::Object(format!("option:{name}")), change);
            }
        }
        self.batch_error = None;
    }

    pub fn set_owner(&mut self, owner: String) {
        let Some(object) = self.object().cloned() else {
            return;
        };
        let change = (owner != object.owner()).then(|| owner_change(&object, owner));
        self.batch.put(Slot::Object("owner".into()), change);
        self.batch_error = None;
    }

    /// Refresh, or Refresh concurrently, of a materialized view: a second press of the same
    /// takes it back.
    pub fn toggle_refresh(&mut self, concurrently: bool) {
        let Some(PgObject::View(v)) = self.object() else {
            return;
        };
        let slot = Slot::Object("refresh".into());
        let same = matches!(
            self.batch.get(&slot),
            Some(PgChange::RefreshMaterializedView { concurrently: c, .. }) if *c == concurrently
        );
        let change = (!same).then(|| PgChange::RefreshMaterializedView {
            view: TableTarget {
                schema: v.general.schema.clone(),
                name: v.general.name.clone(),
            },
            concurrently,
            with_data: true,
        });
        self.batch.put(slot, change);
        self.batch_error = None;
    }

    /// Whether the object offers Drop here: a database or a schema.
    pub fn droppable(&self) -> bool {
        matches!(
            self.object(),
            Some(PgObject::Database(_) | PgObject::Schema(_))
        )
    }

    pub fn drop_pending(&self) -> bool {
        self.batch.has(&Slot::Object("drop".into()))
    }

    /// Drop, or Keep for a pending drop.
    pub fn toggle_drop(&mut self) {
        let change = match self.object() {
            _ if self.drop_pending() => None,
            Some(PgObject::Database(d)) => Some(PgChange::DropDatabase {
                name: d.name.clone(),
                force: false,
            }),
            Some(PgObject::Schema(s)) => Some(PgChange::DropSchema {
                name: s.name.clone(),
                cascade: false,
            }),
            _ => return,
        };
        self.batch.put(Slot::Object("drop".into()), change);
        self.batch_error = None;
    }

    /// The option of a pending drop, as its check box names it, and whether it is on: `FORCE`
    /// of a database (PostgreSQL 13), `CASCADE` of a schema. `None` with no pending drop, or on
    /// a server without it.
    pub fn drop_option(&self) -> Option<(&'static str, bool)> {
        match self.batch.get(&Slot::Object("drop".into()))? {
            PgChange::DropDatabase { force, .. }
                if self
                    .read()
                    .is_some_and(|p| p.version >= DROP_DATABASE_FORCE) =>
            {
                Some(("Force: end the other sessions first", *force))
            }
            PgChange::DropSchema { cascade, .. } => {
                Some(("Cascade: drop every object in the schema", *cascade))
            }
            _ => None,
        }
    }

    /// Turn the pending drop's option on or off.
    pub fn toggle_drop_option(&mut self) {
        let change = match self.batch.get(&Slot::Object("drop".into())) {
            Some(PgChange::DropDatabase { name, force }) => PgChange::DropDatabase {
                name: name.clone(),
                force: !force,
            },
            Some(PgChange::DropSchema { name, cascade }) => PgChange::DropSchema {
                name: name.clone(),
                cascade: !cascade,
            },
            _ => return,
        };
        self.batch.set(change);
        self.batch_error = None;
    }

    /// The database whose other sessions *Terminate the sessions* ends: the panel's database.
    pub fn busy_database(&self) -> Option<&str> {
        match &self.object {
            PgObjectRef::Database { name } => Some(name),
            _ => None,
        }
    }

    /// Take the `DbActivity` read of *Terminate the sessions*: the other client sessions on the
    /// database become the confirm's targets. Kubiq's own reading session is left out; the host
    /// refuses to signal it in any case. Answers whether it was the wanted read.
    pub fn accept_terminate_read(
        &mut self,
        request: DbQueryId,
        result: Result<Box<kubiq_db::pg::activity::PgActivity>, DbFailure>,
    ) -> bool {
        if self.terminate_request != Some(request) {
            return false;
        }
        self.terminate_request = None;
        match result {
            Ok(activity) => {
                let database = self.busy_database().map(str::to_string);
                let targets: Vec<(i32, Option<String>)> = activity
                    .sessions
                    .iter()
                    .filter(|s| !s.own && s.database == database)
                    .map(|s| (s.pid, s.backend_start.clone()))
                    .collect();
                if targets.is_empty() {
                    self.batch_error = Some(
                        "No other session is connected to the database now. Apply again.".into(),
                    );
                } else {
                    self.terminate_targets = Some(targets);
                }
            }
            Err(failure) => {
                self.batch_error = Some(format!(
                    "Cannot list the sessions: {}",
                    describe_failure(&failure)
                ));
            }
        }
        true
    }

    // ── Privileges ──────────────────────────────────────────────────

    /// Every grantee the view lists: those that hold something, then the ones added here.
    pub fn grantees(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for row in self.object().map(|o| o.privileges()).unwrap_or_default() {
            if !out.contains(&row.grantee) {
                out.push(row.grantee.clone());
            }
        }
        for grantee in &self.added_grantees {
            if !out.contains(grantee) {
                out.push(grantee.clone());
            }
        }
        out
    }

    /// What `grantee` holds now, in the kind's order.
    fn held(&self, grantee: &str) -> Vec<String> {
        let Some(object) = self.object() else {
            return Vec::new();
        };
        let mut out: Vec<String> = Vec::new();
        for row in object.privileges().iter().filter(|p| p.grantee == grantee) {
            for p in &row.privileges {
                if !out.contains(p) {
                    out.push(p.clone());
                }
            }
        }
        out.sort_by_key(|p| rank_in(object.privilege_set(), p));
        out
    }

    /// What `grantee` will hold, after the pending grant and revoke.
    pub fn privileges_view(&self, grantee: &str) -> Vec<String> {
        let mut view = self.held(grantee);
        if let Some(change) = self.batch.get(&Slot::Revoke(grantee.to_string())) {
            let gone = change_privileges(change);
            view.retain(|p| !gone.contains(p));
        }
        if let Some(change) = self.batch.get(&Slot::Grant(grantee.to_string())) {
            for p in change_privileges(change) {
                if !view.contains(p) {
                    view.push(p.clone());
                }
            }
        }
        if let Some(object) = self.object() {
            view.sort_by_key(|p| rank_in(object.privilege_set(), p));
        }
        view
    }

    /// Give `grantee` the privilege, or take it away.
    pub fn toggle_privilege(&mut self, grantee: &str, privilege: &str) {
        let mut wanted = self.privileges_view(grantee);
        if let Some(at) = wanted.iter().position(|p| p == privilege) {
            wanted.remove(at);
        } else {
            wanted.push(privilege.to_string());
        }
        let option = self.pending_option(grantee);
        self.set_grants(grantee, &wanted, option);
    }

    /// The privileges `grantee` holds with the grant option now.
    fn held_grantable(&self, grantee: &str) -> Vec<String> {
        let Some(object) = self.object() else {
            return Vec::new();
        };
        let mut out: Vec<String> = Vec::new();
        for row in object.privileges().iter().filter(|p| p.grantee == grantee) {
            for p in &row.grantable {
                if !out.contains(p) {
                    out.push(p.clone());
                }
            }
        }
        out
    }

    /// Whether the pending grant to `grantee` carries the grant option.
    fn pending_option(&self, grantee: &str) -> bool {
        matches!(
            self.batch.get(&Slot::Grant(grantee.to_string())),
            Some(
                PgChange::GrantOn {
                    with_grant: true,
                    ..
                } | PgChange::Grant {
                    with_grant: true,
                    ..
                }
            )
        )
    }

    /// Whether the Grant option box of `grantee` is on: every privilege it will hold carries the
    /// option, now or by the pending grant.
    pub fn grant_option_view(&self, grantee: &str) -> bool {
        let view = self.privileges_view(grantee);
        if view.is_empty() {
            return false;
        }
        self.pending_option(grantee) || {
            let grantable = self.held_grantable(grantee);
            view.iter().all(|p| grantable.contains(p))
        }
    }

    /// Turn the grant option of `grantee` on: a grant `WITH GRANT OPTION` of every privilege it
    /// will hold that does not carry it yet. Off takes back only a pending option: the option the
    /// grantee holds now needs `REVOKE GRANT OPTION FOR`, in a SQL tab. `PUBLIC` takes no grant
    /// option: the server refuses it.
    pub fn toggle_grant_option(&mut self, grantee: &str) {
        if grantee.eq_ignore_ascii_case("public") {
            return;
        }
        let wanted = self.privileges_view(grantee);
        let option = !self.pending_option(grantee);
        self.set_grants(grantee, &wanted, option);
    }

    /// Make `grantee` hold `wanted`: a revoke of what it loses, a grant of what it gains. With
    /// `with_grant` the grant names every wanted privilege that does not carry the option yet.
    fn set_grants(&mut self, grantee: &str, wanted: &[String], with_grant: bool) {
        let Some(object) = self.object().cloned() else {
            return;
        };
        let held = self.held(grantee);
        let grantable = self.held_grantable(grantee);
        let ordered = |list: Vec<&String>| {
            object
                .privilege_set()
                .iter()
                .filter(|k| list.iter().any(|p| p == *k))
                .map(|k| k.to_string())
                .collect::<Vec<_>>()
        };
        let removed = ordered(held.iter().filter(|p| !wanted.contains(p)).collect());
        let granted = if with_grant {
            ordered(wanted.iter().filter(|p| !grantable.contains(p)).collect())
        } else {
            ordered(wanted.iter().filter(|p| !held.contains(p)).collect())
        };
        self.batch.put(
            Slot::Revoke(grantee.to_string()),
            (!removed.is_empty()).then(|| grant_change(&object, grantee, removed, false, false)),
        );
        self.batch.put(
            Slot::Grant(grantee.to_string()),
            (!granted.is_empty())
                .then(|| grant_change(&object, grantee, granted, true, with_grant)),
        );
        self.batch_error = None;
    }

    /// List a grantee that holds nothing yet, so its privileges can be granted.
    pub fn add_grantee(&mut self, grantee: String) {
        if !self.grantees().contains(&grantee) {
            self.added_grantees.push(grantee);
        }
        self.grantee_menu = false;
    }

    /// The roles the Add grantee list offers: `PUBLIC` and every role, less the listed ones.
    pub fn grantee_choices(&self) -> Vec<String> {
        let listed = self.grantees();
        let roles = self.read().map(|p| p.roles.clone()).unwrap_or_default();
        std::iter::once("PUBLIC".to_string())
            .chain(roles)
            .filter(|r| !listed.contains(r))
            .collect()
    }

    // ── Inside ──────────────────────────────────────────────────────

    /// A database's connection limit, template flag and allow-connections flag as they will be.
    fn db_options_view(&self) -> (i32, bool, bool) {
        let Some(PgObject::Database(d)) = self.object() else {
            return (-1, false, true);
        };
        let mut out = (d.connection_limit, d.is_template, d.allow_connections);
        if let Some(PgChange::SetDatabaseOptions { options, .. }) =
            self.batch.get(&Slot::Object("options".into()))
        {
            out.0 = options.connection_limit.unwrap_or(out.0);
            out.1 = options.is_template.unwrap_or(out.1);
            out.2 = options.allow_connections.unwrap_or(out.2);
        }
        out
    }

    fn set_db_options(&mut self, limit: i32, template: bool, allow: bool) {
        let Some(PgObject::Database(d)) = self.object() else {
            return;
        };
        let options = DatabaseOptions {
            connection_limit: (limit != d.connection_limit).then_some(limit),
            is_template: (template != d.is_template).then_some(template),
            allow_connections: (allow != d.allow_connections).then_some(allow),
        };
        let change =
            (options != DatabaseOptions::default()).then(|| PgChange::SetDatabaseOptions {
                name: d.name.clone(),
                options,
            });
        self.batch.put(Slot::Object("options".into()), change);
    }

    /// A sequence's options as they will be.
    fn sequence_view(&self) -> SeqView {
        let Some(PgObject::Sequence(s)) = self.object() else {
            return SeqView::default();
        };
        let mut v = SeqView {
            increment: s.increment,
            min: s.min,
            max: s.max,
            cache: s.cache,
            cycle: s.cycle,
            data_type: s.data_type.clone(),
            restart: None,
            owned_by: s.owned_by.clone(),
        };
        if let Some(PgChange::AlterSequence { options, .. }) =
            self.batch.get(&Slot::Object("sequence".into()))
        {
            v.increment = options.increment.unwrap_or(v.increment);
            v.min = options.min.flatten().unwrap_or(v.min);
            v.max = options.max.flatten().unwrap_or(v.max);
            v.cache = options.cache.unwrap_or(v.cache);
            v.cycle = options.cycle.unwrap_or(v.cycle);
            if let Some(t) = &options.data_type {
                v.data_type = t.clone();
            }
            v.restart = options.restart.flatten();
            if let Some(by) = &options.owned_by {
                v.owned_by = by.clone();
            }
        }
        v
    }

    fn set_sequence(&mut self, v: SeqView) {
        let Some(PgObject::Sequence(s)) = self.object() else {
            return;
        };
        let options = SequenceOptions {
            increment: (v.increment != s.increment).then_some(v.increment),
            min: (v.min != s.min).then_some(Some(v.min)),
            max: (v.max != s.max).then_some(Some(v.max)),
            cache: (v.cache != s.cache).then_some(v.cache),
            cycle: (v.cycle != s.cycle).then_some(v.cycle),
            data_type: (v.data_type != s.data_type).then_some(v.data_type),
            restart: v.restart.map(Some),
            owned_by: (v.owned_by != s.owned_by && !s.identity).then_some(v.owned_by),
            ..SequenceOptions::default()
        };
        let change = (options != SequenceOptions::default()).then(|| PgChange::AlterSequence {
            sequence: seq_target(s),
            options,
        });
        self.batch.put(Slot::Object("sequence".into()), change);
    }

    /// Whether the view's `reloptions` turn `name` on.
    fn view_option_on(&self, name: &str) -> bool {
        let Some(PgObject::View(v)) = self.object() else {
            return false;
        };
        v.general.options.iter().any(|o| {
            o.split_once('=')
                .is_some_and(|(k, value)| k.trim() == name && pg_bool(value) == Some(true))
        })
    }
}

/// A sequence's editable options.
#[derive(Clone, Debug, Default)]
struct SeqView {
    increment: i64,
    min: i64,
    max: i64,
    cache: i64,
    cycle: bool,
    data_type: String,
    /// `RESTART WITH`: an action, not a state, so `None` is no restart.
    restart: Option<i64>,
    owned_by: Option<OwnedBy>,
}

fn view_option(flag: ObjectFlag) -> &'static str {
    match flag {
        ObjectFlag::SecurityInvoker => "security_invoker",
        _ => "security_barrier",
    }
}

fn strip_end(text: &str) -> &str {
    text.trim().trim_end_matches(';').trim_end()
}

fn seq_target(s: &kubiq_db::pg::objects::PgSequence) -> TableTarget {
    TableTarget {
        schema: s.schema.clone(),
        name: s.name.clone(),
    }
}

fn view_target(v: &kubiq_db::pg::TableProps) -> (TableTarget, bool) {
    (
        TableTarget {
            schema: v.general.schema.clone(),
            name: v.general.name.clone(),
        },
        v.general.relkind == 'm',
    )
}

/// The definition the Definition view starts from.
fn original_definition(object: &PgObject) -> String {
    match object {
        PgObject::View(v) => v
            .general
            .view_definition
            .clone()
            .unwrap_or_default()
            .trim()
            .to_string(),
        PgObject::Function(f) => f.definition.trim().to_string(),
        _ => String::new(),
    }
}

fn name_change(object: &PgObject, to: &str) -> PgChange {
    let to = to.to_string();
    match object {
        PgObject::Database(d) => PgChange::RenameDatabase {
            from: d.name.clone(),
            to,
        },
        PgObject::Schema(s) => PgChange::RenameSchema {
            from: s.name.clone(),
            to,
        },
        PgObject::View(v) => {
            let (view, materialized) = view_target(v);
            PgChange::RenameView {
                view,
                materialized,
                to,
            }
        }
        PgObject::Sequence(s) => PgChange::RenameSequence {
            sequence: seq_target(s),
            to,
        },
        PgObject::Function(f) => PgChange::RenameFunction {
            function: f.target(),
            to,
        },
    }
}

fn owner_change(object: &PgObject, owner: String) -> PgChange {
    match object {
        PgObject::Database(d) => PgChange::SetDatabaseOwner {
            name: d.name.clone(),
            owner,
        },
        PgObject::Schema(s) => PgChange::SetSchemaOwner {
            name: s.name.clone(),
            owner,
        },
        PgObject::View(v) => {
            let (view, materialized) = view_target(v);
            PgChange::SetViewOwner {
                view,
                materialized,
                owner,
            }
        }
        PgObject::Sequence(s) => PgChange::SetSequenceOwner {
            sequence: seq_target(s),
            owner,
        },
        PgObject::Function(f) => PgChange::SetFunctionOwner {
            function: f.target(),
            owner,
        },
    }
}

fn comment_change(object: &PgObject, comment: Option<String>) -> PgChange {
    match object {
        PgObject::Database(d) => PgChange::SetDatabaseComment {
            name: d.name.clone(),
            comment,
        },
        PgObject::Schema(s) => PgChange::SetSchemaComment {
            name: s.name.clone(),
            comment,
        },
        PgObject::View(v) => {
            let (view, materialized) = view_target(v);
            PgChange::SetViewComment {
                view,
                materialized,
                comment,
            }
        }
        PgObject::Sequence(s) => PgChange::SetSequenceComment {
            sequence: seq_target(s),
            comment,
        },
        PgObject::Function(f) => PgChange::SetFunctionComment {
            function: f.target(),
            comment,
        },
    }
}

/// The *Owned by* field's text as table and column names. The last `.` outside double quotes
/// splits them. A part in double quotes is that name (`""` is one `"`), so a table name with a
/// `.` is written `"my.table".id`.
fn owned_by_parts(text: &str) -> Option<(String, String)> {
    let mut quoted = false;
    let mut split = None;
    for (i, c) in text.char_indices() {
        match c {
            '"' => quoted = !quoted,
            '.' if !quoted => split = Some(i),
            _ => {}
        }
    }
    if quoted {
        return None;
    }
    let name = |part: &str| -> Option<String> {
        let part = part.trim();
        let name = match part.strip_prefix('"').and_then(|p| p.strip_suffix('"')) {
            Some(inner) if !inner.replace("\"\"", "").contains('"') => inner.replace("\"\"", "\""),
            Some(_) => return None,
            None if part.contains('"') => return None,
            None => part.to_string(),
        };
        (!name.is_empty()).then_some(name)
    };
    let at = split?;
    Some((name(&text[..at])?, name(&text[at + 1..])?))
}

/// One name of the *Owned by* field as [`owned_by_parts`] reads it back: in double quotes when it
/// holds a `.` or a `"`.
fn owned_by_part(name: &str) -> String {
    if name.contains(['.', '"']) {
        format!("\"{}\"", name.replace('"', "\"\""))
    } else {
        name.to_string()
    }
}

fn definition_change(object: &PgObject, definition: &str) -> Option<PgChange> {
    match object {
        PgObject::View(v) if v.general.relkind == 'm' => Some(PgChange::ReplaceMaterializedView {
            view: view_target(v).0,
            definition: definition.to_string(),
            keep: MatviewKeep {
                lost: v.general.rebuild_loses.clone(),
                tablespace: v.general.tablespace.clone(),
                options: v.general.options.clone(),
                with_data: v.general.populated.unwrap_or(true),
                indexes: v
                    .indexes
                    .iter()
                    .filter(|i| !i.constraint)
                    .map(|i| i.definition.clone())
                    .collect(),
                owner: v.general.owner.clone(),
                comment: v.general.comment.clone(),
                grants: v
                    .privileges
                    .iter()
                    .filter(|p| p.grantee != v.general.owner)
                    .map(|p| KeptGrant {
                        grantee: p.grantee.clone(),
                        privileges: p.privileges.clone(),
                        grantable: p.grantable.clone(),
                    })
                    .collect(),
                maintain: v.general.maintain,
            },
        }),
        PgObject::View(v) => Some(PgChange::ReplaceView {
            view: view_target(v).0,
            definition: definition.to_string(),
            options: v.general.options.clone(),
        }),
        PgObject::Function(f) => Some(PgChange::ReplaceFunction {
            function: f.target(),
            definition: definition.to_string(),
        }),
        _ => None,
    }
}

/// A grant (`grant`) or a revoke of `privileges` on the object. A view takes the table form.
fn grant_change(
    object: &PgObject,
    grantee: &str,
    privileges: Vec<String>,
    grant: bool,
    with_grant: bool,
) -> PgChange {
    let grantee = Grantee::from_listed(grantee);
    let target = match object {
        PgObject::View(v) => {
            let table = view_target(v).0;
            return if grant {
                PgChange::Grant {
                    table,
                    grantee,
                    privileges,
                    with_grant,
                }
            } else {
                PgChange::Revoke {
                    table,
                    grantee,
                    privileges,
                }
            };
        }
        PgObject::Database(d) => GrantTarget::Database {
            name: d.name.clone(),
        },
        PgObject::Schema(s) => GrantTarget::Schema {
            name: s.name.clone(),
        },
        PgObject::Sequence(s) => GrantTarget::Sequence(seq_target(s)),
        PgObject::Function(f) => GrantTarget::Function(f.target()),
    };
    if grant {
        PgChange::GrantOn {
            object: target,
            grantee,
            privileges,
            with_grant,
        }
    } else {
        PgChange::RevokeOn {
            object: target,
            grantee,
            privileges,
        }
    }
}

fn change_privileges(change: &PgChange) -> &[String] {
    match change {
        PgChange::Grant { privileges, .. }
        | PgChange::Revoke { privileges, .. }
        | PgChange::GrantOn { privileges, .. }
        | PgChange::RevokeOn { privileges, .. } => privileges,
        _ => &[],
    }
}

fn new_name(change: &PgChange) -> Option<&str> {
    match change {
        PgChange::RenameDatabase { to, .. } | PgChange::RenameSchema { to, .. } => Some(to),
        PgChange::RenameView { to, .. }
        | PgChange::RenameSequence { to, .. }
        | PgChange::RenameFunction { to, .. } => Some(to),
        _ => None,
    }
}

fn new_owner(change: &PgChange) -> Option<&str> {
    match change {
        PgChange::SetDatabaseOwner { owner, .. }
        | PgChange::SetSchemaOwner { owner, .. }
        | PgChange::SetViewOwner { owner, .. }
        | PgChange::SetSequenceOwner { owner, .. }
        | PgChange::SetFunctionOwner { owner, .. } => Some(owner),
        _ => None,
    }
}

fn new_comment(change: &PgChange) -> Option<&str> {
    match change {
        PgChange::SetDatabaseComment { comment, .. }
        | PgChange::SetSchemaComment { comment, .. }
        | PgChange::SetViewComment { comment, .. }
        | PgChange::SetSequenceComment { comment, .. }
        | PgChange::SetFunctionComment { comment, .. } => comment.as_deref(),
        _ => None,
    }
}

/// Follow a rename that Apply ran.
fn rename(object: &mut PgObjectRef, to: &str) {
    match object {
        PgObjectRef::Database { name }
        | PgObjectRef::Schema { name, .. }
        | PgObjectRef::View { name, .. }
        | PgObjectRef::Sequence { name, .. }
        | PgObjectRef::Function { name, .. } => *name = to.to_string(),
    }
}

/// The read-only facts the General view lists, as label and value.
pub fn facts(object: &PgObject) -> Vec<(&'static str, String)> {
    let yes = |b: bool| if b { "yes" } else { "no" }.to_string();
    match object {
        PgObject::Database(d) => {
            let mut out = vec![
                ("Encoding", d.encoding.clone()),
                ("Collate", d.collate.clone()),
                ("Ctype", d.ctype.clone()),
            ];
            if let Some(provider) = &d.locale_provider {
                out.push(("Locale provider", provider.clone()));
            }
            if let Some(locale) = &d.locale {
                out.push(("Locale", locale.clone()));
            }
            out.push(("Tablespace", d.tablespace.clone()));
            out.push((
                "Size",
                d.size_bytes
                    .map(|bytes| super::tablespaces::size_text(Some(bytes)))
                    .unwrap_or_else(|| "(no CONNECT privilege)".into()),
            ));
            out
        }
        PgObject::Schema(s) => s
            .counts
            .iter()
            .map(|stat| (count_label(&stat.label), stat.value.clone()))
            .collect(),
        PgObject::View(v) => {
            let mut out = vec![(
                "Kind",
                if v.general.relkind == 'm' {
                    "materialized view"
                } else {
                    "view"
                }
                .to_string(),
            )];
            if let Some(populated) = v.general.populated {
                out.push(("Populated", yes(populated)));
            }
            if v.general.relkind == 'm' {
                out.push((
                    "Tablespace",
                    v.general
                        .tablespace
                        .clone()
                        .unwrap_or_else(|| "(database default)".into()),
                ));
                out.push(("Indexes", v.indexes.len().to_string()));
            }
            let check = v.general.options.iter().find_map(|o| {
                o.strip_prefix("check_option=")
                    .map(|value| value.to_string())
            });
            if let Some(check) = check {
                out.push(("Check option", check));
            }
            out.push(("Columns", v.columns.len().to_string()));
            out
        }
        PgObject::Sequence(s) => {
            let mut out = vec![
                ("Type", s.data_type.clone()),
                ("Start", s.start.to_string()),
            ];
            out.push((
                "Owned by",
                s.owned_by
                    .as_ref()
                    .map(|o| format!("{}.{}", o.table, o.column))
                    .unwrap_or_else(|| "none".into()),
            ));
            out
        }
        PgObject::Function(f) => {
            let volatility = match f.volatility {
                'i' => "immutable",
                's' => "stable",
                _ => "volatile",
            };
            let parallel = match f.parallel {
                's' => "safe",
                'r' => "restricted",
                _ => "unsafe",
            };
            let kind = match f.kind {
                'p' => "procedure",
                'a' => "aggregate",
                'w' => "window function",
                _ => "function",
            };
            let mut out = vec![
                ("Kind", kind.to_string()),
                ("Arguments", f.arguments.clone()),
            ];
            if let Some(result) = &f.result {
                out.push(("Returns", result.clone()));
            }
            out.extend([
                ("Language", f.language.clone()),
                ("Volatility", volatility.to_string()),
                ("Strict", yes(f.strict)),
                ("Security definer", yes(f.security_definer)),
                ("Parallel", parallel.to_string()),
                ("Cost", f.cost.clone()),
            ]);
            if f.rows != "0" && !f.rows.is_empty() {
                out.push(("Rows", f.rows.clone()));
            }
            if !f.config.is_empty() {
                out.push(("Configuration", f.config.join(", ")));
            }
            out
        }
    }
}

/// A schema count's label, as a `'static` label of [`facts`].
fn count_label(label: &str) -> &'static str {
    match label {
        "Tables" => "Tables",
        "Views" => "Views",
        "Materialized views" => "Materialized views",
        "Sequences" => "Sequences",
        "Foreign tables" => "Foreign tables",
        "Functions" => "Functions",
        "Types" => "Types",
        "Domains" => "Domains",
        _ => "Objects",
    }
}

// ── New database, New schema ────────────────────────────────────────

/// What the explorer's *New database…* or *New schema…* makes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CreateKind {
    Database,
    Schema,
}

/// The name question of *New database…* or *New schema…*. Create sends one `DbAdminApply`;
/// success opens the new object's panel.
pub struct DbCreatePrompt {
    pub conn: DbConnId,
    pub kind: CreateKind,
    /// The database a new schema goes in. `None` is the connection's own.
    pub database: Option<String>,
    /// The explorer row the question was raised on: success fetches it again.
    pub node: String,
    pub input: gpui::Entity<gpui_component::input::InputState>,
    /// The `DbAdminApply` whose reply is still wanted.
    pub request: Option<DbQueryId>,
    pub error: Option<String>,
    pub _subscription: gpui::Subscription,
}

impl DbCreatePrompt {
    /// The change for `name`, the database it runs in, and the object it makes. `None` for a
    /// blank name.
    pub fn plan(&self, name: &str) -> Option<(PgChange, Option<String>, PgObjectRef)> {
        create_plan(self.kind, self.database.as_deref(), name)
    }
}

fn create_plan(
    kind: CreateKind,
    database: Option<&str>,
    name: &str,
) -> Option<(PgChange, Option<String>, PgObjectRef)> {
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    Some(match kind {
        CreateKind::Database => (
            PgChange::CreateDatabase {
                name: name.to_string(),
                options: Default::default(),
            },
            Some(maintenance_database(name).to_string()),
            PgObjectRef::Database {
                name: name.to_string(),
            },
        ),
        CreateKind::Schema => (
            PgChange::CreateSchema {
                name: name.to_string(),
                owner: None,
            },
            database.map(str::to_string),
            PgObjectRef::Schema {
                database: database.map(str::to_string),
                name: name.to_string(),
            },
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use kubiq_db::pg::PgPrivilege;
    use kubiq_db::pg::objects::{PgDatabase, PgFunction, PgSequence};
    use kubiq_db::pg::version::PgVersion;

    fn tab(object: PgObject) -> DbObjectTab {
        let conn = DbConnId::generate();
        let reference = match &object {
            PgObject::Database(d) => PgObjectRef::Database {
                name: d.name.clone(),
            },
            PgObject::Sequence(s) => PgObjectRef::Sequence {
                database: None,
                schema: s.schema.clone(),
                name: s.name.clone(),
            },
            PgObject::Function(f) => PgObjectRef::Function {
                database: None,
                schema: f.schema.clone(),
                name: f.name.clone(),
                args: Some(f.identity_arguments.clone()),
            },
            PgObject::View(v) => PgObjectRef::View {
                database: None,
                schema: v.general.schema.clone(),
                name: v.general.name.clone(),
            },
            _ => unreachable!(),
        };
        let mut tab = DbObjectTab::new(conn, reference);
        tab.props = Some(Ok(Box::new(PgObjectProps {
            version: PgVersion::major(16),
            roles: vec!["app".into(), "reader".into()],
            tablespaces: vec!["pg_default".into()],
            object,
            ddl: String::new(),
        })));
        tab
    }

    fn database() -> PgDatabase {
        PgDatabase {
            name: "shop".into(),
            owner: "postgres".into(),
            connection_limit: -1,
            allow_connections: true,
            privileges: vec![PgPrivilege {
                grantee: "PUBLIC".into(),
                grantor: "postgres".into(),
                privileges: vec!["CONNECT".into(), "TEMPORARY".into()],
                grantable: Vec::new(),
            }],
            ..PgDatabase::default()
        }
    }

    #[test]
    fn a_key_reads_back_to_its_connection() {
        let conn = DbConnId::generate();
        let key = db_object_key(
            conn,
            &PgObjectRef::Function {
                database: Some("shop".into()),
                schema: "app".into(),
                name: "add".into(),
                args: Some("integer, integer".into()),
            },
        );
        assert_eq!(db_object_from_key(&key), Some(conn));
        assert!(db_object_from_key("dbplan:x").is_none());
    }

    #[test]
    fn a_database_edit_back_to_the_original_leaves_nothing_pending() {
        let mut tab = tab(PgObject::Database(database()));
        tab.edit_text(ObjectField::Name, "store");
        tab.edit_text(ObjectField::ConnLimit, "5");
        tab.toggle_flag(ObjectFlag::AllowConnections);
        assert_eq!(tab.batch.len(), 2);
        assert_eq!(tab.field_value(ObjectField::Name), "store");
        assert!(!tab.flag(ObjectFlag::AllowConnections));
        assert_eq!(
            tab.batch.get(&Slot::Object("options".into())),
            Some(&PgChange::SetDatabaseOptions {
                name: "shop".into(),
                options: DatabaseOptions {
                    connection_limit: Some(5),
                    is_template: None,
                    allow_connections: Some(false),
                },
            })
        );
        tab.edit_text(ObjectField::ConnLimit, "-1");
        tab.toggle_flag(ObjectFlag::AllowConnections);
        tab.edit_text(ObjectField::Name, "shop");
        assert!(tab.batch.is_empty());
        tab.edit_text(ObjectField::ConnLimit, "many");
        assert_eq!(tab.invalid, vec![ObjectField::ConnLimit]);
        assert!(tab.batch.is_empty());
    }

    #[test]
    fn a_database_runs_in_the_maintenance_database_and_its_owner_runs_after_the_rename() {
        let mut tab = tab(PgObject::Database(database()));
        assert_eq!(tab.apply_database().as_deref(), Some("postgres"));
        tab.set_owner("app".into());
        tab.edit_text(ObjectField::Name, "store");
        tab.edit_text(ObjectField::Comment, "the shop");
        let order: Vec<_> = tab.batch.batch();
        assert!(matches!(order[0], PgChange::SetDatabaseComment { .. }));
        assert!(matches!(order[1], PgChange::RenameDatabase { .. }));
        // the owner change names the new name
        assert!(matches!(&order[2], PgChange::SetDatabaseOwner { name, .. } if name == "store"));
    }

    #[test]
    fn a_function_owner_change_follows_the_rename() {
        let mut tab = tab(PgObject::Function(PgFunction {
            schema: "public".into(),
            name: "add".into(),
            identity_arguments: "a integer".into(),
            owner: "postgres".into(),
            ..PgFunction::default()
        }));
        tab.set_owner("app".into());
        tab.edit_text(ObjectField::Name, "plus");
        let preview: Vec<String> = tab
            .batch
            .preview()
            .into_iter()
            .flat_map(|(_, lines)| lines.expect("renders"))
            .collect();
        assert_eq!(
            preview,
            [
                "ALTER FUNCTION public.add(a integer) RENAME TO plus;",
                "ALTER FUNCTION public.plus(a integer) OWNER TO app;",
            ]
        );
    }

    #[test]
    fn a_view_replace_keeps_a_pending_option_change() {
        let mut props = kubiq_db::pg::TableProps::default();
        props.general.schema = "public".into();
        props.general.name = "v".into();
        props.general.relkind = 'v';
        props.general.view_definition = Some("SELECT 1".into());
        props.general.options = vec!["security_barrier=1".into()];
        // the option toggles first, the definition changes after: both orders keep it
        for option_first in [true, false] {
            let mut tab = tab(PgObject::View(Box::new(props.clone())));
            assert!(tab.flag(ObjectFlag::SecurityBarrier), "1 is on");
            if option_first {
                tab.toggle_flag(ObjectFlag::SecurityInvoker);
            }
            tab.edit_text(ObjectField::Definition, "SELECT 2");
            if !option_first {
                tab.toggle_flag(ObjectFlag::SecurityInvoker);
            }
            let replace = tab
                .batch
                .batch()
                .into_iter()
                .find_map(|c| match c {
                    PgChange::ReplaceView { options, .. } => Some(options),
                    _ => None,
                })
                .expect("a replace");
            assert_eq!(
                replace,
                vec![
                    "security_barrier=1".to_string(),
                    "security_invoker=true".into()
                ]
            );
        }
    }

    #[test]
    fn a_privilege_toggle_grants_and_revokes_against_what_is_held() {
        let mut tab = tab(PgObject::Database(database()));
        tab.toggle_privilege("PUBLIC", "TEMPORARY");
        assert_eq!(tab.privileges_view("PUBLIC"), vec!["CONNECT".to_string()]);
        assert!(matches!(
            tab.batch.get(&Slot::Revoke("PUBLIC".into())),
            Some(PgChange::RevokeOn { privileges, .. }) if privileges == &vec!["TEMPORARY".to_string()]
        ));
        assert_eq!(
            tab.batch.destructive_targets(),
            vec!["TEMPORARY from PUBLIC"]
        );
        tab.toggle_privilege("PUBLIC", "TEMPORARY");
        assert!(tab.batch.is_empty());
        tab.add_grantee("app".into());
        tab.toggle_privilege("app", "CREATE");
        assert!(matches!(
            tab.batch.get(&Slot::Grant("app".into())),
            Some(PgChange::GrantOn {
                object: GrantTarget::Database { .. },
                ..
            })
        ));
        assert_eq!(tab.grantee_choices(), vec!["reader".to_string()]);
    }

    #[test]
    fn sequence_options_gather_in_one_alter() {
        let mut tab = tab(PgObject::Sequence(PgSequence {
            schema: "app".into(),
            name: "s".into(),
            increment: 1,
            min: 1,
            max: 100,
            cache: 1,
            last_value: Some(4),
            ..PgSequence::default()
        }));
        tab.edit_text(ObjectField::Increment, "2");
        tab.toggle_flag(ObjectFlag::Cycle);
        tab.edit_text(ObjectField::Value, "50");
        assert_eq!(tab.batch.len(), 2);
        assert!(tab.field_dirty(ObjectField::Increment));
        assert!(!tab.field_dirty(ObjectField::Max));
        let Some(PgChange::AlterSequence { options, .. }) =
            tab.batch.get(&Slot::Object("sequence".into()))
        else {
            panic!("no AlterSequence");
        };
        assert_eq!(options.increment, Some(2));
        assert_eq!(options.cycle, Some(true));
        assert_eq!(options.max, None);
    }

    #[test]
    fn a_function_definition_edit_replaces_it() {
        let mut tab = tab(PgObject::Function(PgFunction {
            schema: "app".into(),
            name: "one".into(),
            kind: 'f',
            definition: "CREATE OR REPLACE FUNCTION app.one()\n RETURNS integer\n LANGUAGE sql\nAS $$select 1$$\n".into(),
            ..PgFunction::default()
        }));
        assert!(tab.views().contains(&ObjectView::Definition));
        let original = tab.field_value(ObjectField::Definition);
        tab.edit_text(ObjectField::Definition, &format!("{original};"));
        assert!(tab.batch.is_empty());
        tab.edit_text(
            ObjectField::Definition,
            &original.replace("select 1", "select 2"),
        );
        assert!(matches!(
            tab.batch.get(&Slot::Object("definition".into())),
            Some(PgChange::ReplaceFunction { .. })
        ));
    }

    #[test]
    fn a_materialized_view_edit_keeps_what_the_drop_takes() {
        let mut props = kubiq_db::pg::TableProps::default();
        props.general.schema = "public".into();
        props.general.name = "mv".into();
        props.general.owner = "app".into();
        props.general.relkind = 'm';
        props.general.view_definition = Some("SELECT 1".into());
        props.general.comment = Some("totals".into());
        props.general.populated = Some(false);
        props.indexes = vec![
            kubiq_db::pg::PgIndex {
                name: "mv_x".into(),
                definition: "CREATE INDEX mv_x ON public.mv USING btree (x)".into(),
                ..Default::default()
            },
            kubiq_db::pg::PgIndex {
                name: "mv_pk".into(),
                definition: "CREATE UNIQUE INDEX mv_pk ON public.mv USING btree (id)".into(),
                constraint: true,
                ..Default::default()
            },
        ];
        props.privileges = vec![
            PgPrivilege {
                grantee: "app".into(),
                privileges: vec!["SELECT".into()],
                ..Default::default()
            },
            PgPrivilege {
                grantee: "reader".into(),
                privileges: vec!["SELECT".into()],
                grantable: vec!["SELECT".into()],
                ..Default::default()
            },
        ];
        let mut tab = tab(PgObject::View(Box::new(props)));
        assert!(tab.definition_editable());
        tab.edit_text(ObjectField::Definition, "SELECT 2");
        let Some(PgChange::ReplaceMaterializedView { keep, .. }) =
            tab.batch.get(&Slot::Object("definition".into()))
        else {
            panic!("no ReplaceMaterializedView");
        };
        assert!(!keep.with_data);
        assert_eq!(
            keep.indexes,
            vec!["CREATE INDEX mv_x ON public.mv USING btree (x)"]
        );
        assert_eq!(keep.comment.as_deref(), Some("totals"));
        assert_eq!(
            keep.grants,
            vec![KeptGrant {
                grantee: "reader".into(),
                privileges: vec!["SELECT".into()],
                grantable: vec!["SELECT".into()],
            }],
            "the owner's own grants come back with the owner"
        );
        assert!(!tab.batch.destructive_targets().is_empty());
    }

    #[test]
    fn a_drop_takes_its_option() {
        let mut t = tab(PgObject::Database(database()));
        assert_eq!(t.drop_option(), None);
        t.toggle_drop();
        assert_eq!(t.drop_option().map(|(_, on)| on), Some(false));
        t.toggle_drop_option();
        assert!(matches!(
            t.batch.get(&Slot::Object("drop".into())),
            Some(PgChange::DropDatabase { force: true, .. })
        ));
        assert_eq!(t.busy_database(), Some("shop"));
        let mut t = tab(PgObject::Database(database()));
        if let Some(Ok(props)) = t.props.as_mut() {
            props.version = PgVersion::major(12);
        }
        t.toggle_drop();
        assert_eq!(t.drop_option(), None, "FORCE needs 13");
    }

    #[test]
    fn the_grant_option_grants_what_lacks_it() {
        let mut d = database();
        d.privileges.push(PgPrivilege {
            grantee: "app".into(),
            grantor: "postgres".into(),
            privileges: vec!["CONNECT".into(), "CREATE".into()],
            grantable: vec!["CONNECT".into()],
        });
        let mut t = tab(PgObject::Database(d));
        t.toggle_grant_option("PUBLIC");
        assert!(t.batch.is_empty(), "PUBLIC takes no grant option");
        assert!(!t.grant_option_view("app"));
        t.toggle_grant_option("app");
        assert!(t.grant_option_view("app"));
        assert!(matches!(
            t.batch.get(&Slot::Grant("app".into())),
            Some(PgChange::GrantOn { with_grant: true, privileges, .. })
                if privileges == &vec!["CREATE".to_string()]
        ));
        t.toggle_grant_option("app");
        assert!(t.batch.is_empty());
    }

    #[test]
    fn a_sequence_takes_its_type_restart_and_owner_column() {
        let mut t = tab(PgObject::Sequence(PgSequence {
            schema: "app".into(),
            name: "s".into(),
            data_type: "bigint".into(),
            increment: 1,
            min: 1,
            max: 100,
            cache: 1,
            ..PgSequence::default()
        }));
        assert!(t.extra_fields().contains(&ObjectField::OwnedBy));
        t.set_sequence_type("integer".into());
        t.edit_text(ObjectField::Restart, "10");
        t.edit_text(ObjectField::OwnedBy, "orders.id");
        let Some(PgChange::AlterSequence { options, .. }) =
            t.batch.get(&Slot::Object("sequence".into()))
        else {
            panic!("no AlterSequence");
        };
        assert_eq!(options.data_type.as_deref(), Some("integer"));
        assert_eq!(options.restart, Some(Some(10)));
        assert_eq!(
            options.owned_by,
            Some(Some(OwnedBy {
                table: "orders".into(),
                column: "id".into(),
            }))
        );
        t.edit_text(ObjectField::OwnedBy, "orders");
        assert!(t.invalid.contains(&ObjectField::OwnedBy));
        // a table name with a `.` is quoted, and reads back the same way
        let parts = |s: &str| owned_by_parts(s).map(|(t, c)| format!("{t}|{c}"));
        assert_eq!(parts(r#""my.orders".id"#).as_deref(), Some("my.orders|id"));
        assert_eq!(parts(r#""a""b"."x.y""#).as_deref(), Some(r#"a"b|x.y"#));
        assert_eq!(parts("my.orders.id").as_deref(), Some("my.orders|id"));
        assert_eq!(parts(r#""open.id"#), None);
        assert_eq!(owned_by_part("my.orders"), r#""my.orders""#);
        t.set_sequence_type("bigint".into());
        t.edit_text(ObjectField::Restart, "");
        t.edit_text(ObjectField::OwnedBy, "");
        assert!(t.batch.is_empty());
    }

    #[test]
    fn a_database_moves_to_another_tablespace() {
        let mut d = database();
        d.tablespace = "pg_default".into();
        let mut t = tab(PgObject::Database(d));
        assert_eq!(t.tablespace_view().as_deref(), Some("pg_default"));
        t.set_tablespace("fast".into());
        assert_eq!(t.tablespace_view().as_deref(), Some("fast"));
        t.set_tablespace("pg_default".into());
        assert!(t.batch.is_empty());
    }

    #[test]
    fn terminate_lists_the_other_sessions_of_the_database() {
        use kubiq_db::pg::activity::{PgActivity, PgSession};
        let mut t = tab(PgObject::Database(database()));
        let request = DbQueryId::generate();
        let session = |pid: i32, db: &str, own: bool| PgSession {
            pid,
            database: Some(db.into()),
            own,
            backend_start: Some(format!("t{pid}")),
            ..PgSession::default()
        };
        let activity = Box::new(PgActivity {
            sessions: vec![
                session(1, "shop", false),
                session(2, "shop", true),
                session(3, "other", false),
            ],
            ..PgActivity::default()
        });
        assert!(
            !t.accept_terminate_read(request, Ok(activity.clone())),
            "not asked"
        );
        t.terminate_request = Some(request);
        assert!(t.accept_terminate_read(request, Ok(activity)));
        assert_eq!(t.terminate_targets, Some(vec![(1, Some("t1".into()))]));
        t.terminate_request = Some(request);
        assert!(t.accept_terminate_read(request, Ok(Box::default())));
        assert!(t.batch_error.is_some(), "no session left to end");
    }

    #[test]
    fn an_inner_panel_follows_a_rename() {
        let view = PgObjectRef::View {
            database: Some("shop".into()),
            schema: "app".into(),
            name: "v".into(),
        };
        let moved = moved_inside(
            &view,
            &PgObjectRef::Database {
                name: "shop".into(),
            },
            &PgObjectRef::Database {
                name: "store".into(),
            },
        );
        assert!(matches!(moved, Some(PgObjectRef::View { database: Some(d), .. }) if d == "store"));
        let moved = moved_inside(
            &view,
            &PgObjectRef::Schema {
                database: Some("shop".into()),
                name: "app".into(),
            },
            &PgObjectRef::Schema {
                database: Some("shop".into()),
                name: "core".into(),
            },
        );
        assert!(matches!(moved, Some(PgObjectRef::View { schema, .. }) if schema == "core"));
        let other = PgObjectRef::Schema {
            database: Some("shop".into()),
            name: "else".into(),
        };
        assert_eq!(moved_inside(&view, &other, &other), None);
        // a table tab follows too
        let table = kubiq_db::TableRef::new(Some("shop"), Some("app"), "orders");
        let schema = PgObjectRef::Schema {
            database: Some("shop".into()),
            name: "app".into(),
        };
        let renamed = PgObjectRef::Schema {
            database: Some("shop".into()),
            name: "core".into(),
        };
        assert_eq!(
            moved_table(&table, &schema, &renamed),
            Some(kubiq_db::TableRef::new(
                Some("shop"),
                Some("core"),
                "orders"
            ))
        );
        assert!(!table_inside(&table, &other));
        assert!(!table_inside(
            &kubiq_db::TableRef::new(None, Some("app"), "orders"),
            &PgObjectRef::Database {
                name: "shop".into()
            }
        ));
        assert!(moves_container(&[PgChange::RenameSchema {
            from: "app".into(),
            to: "core".into()
        }]));
        assert!(!moves_container(&[PgChange::SetSchemaComment {
            name: "app".into(),
            comment: None
        }]));
    }

    #[test]
    fn a_create_names_its_statement_and_its_database() {
        assert!(create_plan(CreateKind::Schema, Some("shop"), "  ").is_none());
        let (change, database, object) =
            create_plan(CreateKind::Schema, Some("shop"), " sales ").unwrap();
        assert!(matches!(change, PgChange::CreateSchema { name, owner: None } if name == "sales"));
        assert_eq!(database.as_deref(), Some("shop"));
        assert!(matches!(object, PgObjectRef::Schema { name, .. } if name == "sales"));
        let (_, database, _) = create_plan(CreateKind::Database, Some("shop"), "new").unwrap();
        assert_eq!(database.as_deref(), Some("postgres"));
    }

    #[test]
    fn a_schema_counts_types_and_domains() {
        assert_eq!(count_label("Types"), "Types");
        assert_eq!(count_label("Domains"), "Domains");
    }
}
