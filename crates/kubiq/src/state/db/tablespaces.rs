//! The Tablespaces panel of an advanced PostgreSQL connection: every tablespace the host read
//! (`DbTablespaces`), the list's filter and selection, and the pending batch of tablespace changes.
//!
//! **One panel per connection**, keyed `dbtablespaces:<conn>`. Every edit is a [`PgChange`] in the
//! panel's [`ChangeBatch`], as in the Roles panel: an edit back to the original value removes the
//! change. A new tablespace is a pending `CreateTablespace`. It shows in the list as "not created
//! yet", and its owner edit changes the `CreateTablespace` itself. `CREATE TABLESPACE` and
//! `DROP TABLESPACE` cannot run inside a transaction, so each must be alone in its batch: the
//! batch's render error says so and Apply waits.
//!
//! The built-in `pg_default` and `pg_global` are listed and never edited.

use std::any::Any;

use kubiq_db::pg::change::PgChange;
use kubiq_db::pg::{PgTablespace, PgTablespaces};
use kubiq_proto::ids::{DbConnId, DbQueryId};

use super::changes::{ChangeBatch, Slot};
use super::roles::RolesReply;
use super::table::describe_failure;

/// What every Tablespaces panel key starts with.
const PREFIX: &str = "dbtablespaces:";

/// The panel key of one connection's Tablespaces panel: `dbtablespaces:<conn>`.
pub fn db_tablespaces_key(conn: DbConnId) -> String {
    format!("{PREFIX}{conn}")
}

/// The connection a Tablespaces panel key names.
pub fn db_tablespaces_from_key(key: &str) -> Option<DbConnId> {
    key.strip_prefix(PREFIX)?.parse::<DbConnId>().ok()
}

/// A tablespace as the list and the detail show it: from the host, or a pending
/// `CreateTablespace`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TablespaceEntry {
    pub space: PgTablespace,
    /// A pending `CreateTablespace`, not on the server yet.
    pub new: bool,
}

/// The New tablespace dialog's own values. Its text fields are widgets, in the interface's box.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TablespaceDialog {
    pub error: Option<String>,
}

/// One connection's Tablespaces panel.
pub struct DbTablespacesTab {
    pub key: String,
    pub conn: DbConnId,
    /// The `DbTablespaces` whose reply is still wanted.
    pub request: Option<DbQueryId>,
    /// Whether the list was asked for at all. A restored panel asks once the connections arrive.
    pub requested: bool,
    /// The tablespaces and the role names, or why they could not be read.
    pub list: Option<Result<PgTablespaces, String>>,
    /// The list's filter, lowercase-matched against the name, the owner and the location.
    pub filter: String,
    /// The selected tablespace, by its original name (a new one by its pending name).
    pub selected: Option<String>,
    pub batch: ChangeBatch,
    /// The `DbAdminApply` whose reply is still wanted; `Some` while the batch runs.
    pub admin_request: Option<DbQueryId>,
    pub batch_error: Option<String>,
    /// The destructive-batch question is up.
    pub confirm_apply: bool,
    /// The detail's text fields are built again from the tablespace as it will be.
    pub refill: bool,
    /// The Owner choice list is open.
    pub owner_menu: bool,
    pub dialog: Option<TablespaceDialog>,
    /// The widgets this panel owns, built in `render`. Opaque here.
    pub widgets: Option<Box<dyn Any>>,
}

impl DbTablespacesTab {
    pub fn new(conn: DbConnId) -> Self {
        Self {
            key: db_tablespaces_key(conn),
            conn,
            request: None,
            requested: false,
            list: None,
            filter: String::new(),
            selected: None,
            batch: ChangeBatch::default(),
            admin_request: None,
            batch_error: None,
            confirm_apply: false,
            refill: true,
            owner_menu: false,
            dialog: None,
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

    /// Take a `DbTablespacesResult`. A reply naming any other request is stale.
    pub fn accept(
        &mut self,
        request: DbQueryId,
        result: Result<PgTablespaces, kubiq_proto::db::DbFailure>,
    ) -> bool {
        if self.request != Some(request) {
            return false;
        }
        self.request = None;
        self.list = Some(result.map_err(|failure| describe_failure(&failure)));
        if let Some(selected) = &self.selected
            && self.entry(selected).is_none()
        {
            self.selected = None;
        }
        if self.selected.is_none() {
            self.selected = self.listed().first().map(|e| e.space.name.clone());
        }
        self.refill = true;
        true
    }

    /// Take a `DbAdminApplied`. Success clears the batch and follows a rename. Failure keeps the
    /// batch and names the failing statement.
    pub fn accept_admin(
        &mut self,
        request: DbQueryId,
        result: Result<u32, kubiq_proto::db::DbEditFailure>,
    ) -> Option<RolesReply> {
        if self.admin_request != Some(request) {
            return None;
        }
        self.admin_request = None;
        match result {
            Ok(_) => {
                let n = self.batch.len();
                let renamed = self.batch.changes().iter().find_map(|c| match c {
                    PgChange::RenameTablespace { from, to }
                        if self.selected.as_ref() == Some(from) =>
                    {
                        Some(to.clone())
                    }
                    _ => None,
                });
                if renamed.is_some() {
                    self.selected = renamed;
                }
                self.batch.clear();
                self.batch_error = None;
                self.refill = true;
                Some(RolesReply::Applied(n))
            }
            Err(failure) => {
                let preview = self.batch.preview_at(failure.index as usize);
                let tail = if self.batch.transactional() {
                    "rolled back"
                } else {
                    "the statements before it ran"
                };
                self.batch_error = Some(format!(
                    "Change {} failed, {tail}: {}\n{preview}",
                    failure.index + 1,
                    describe_failure(&failure.failure),
                ));
                Some(RolesReply::Failed)
            }
        }
    }

    /// Every role name the host read, for the Owner choice.
    pub fn roles(&self) -> Vec<String> {
        match &self.list {
            Some(Ok(list)) => list.roles.clone(),
            _ => Vec::new(),
        }
    }

    /// Every tablespace the host read, then the pending new ones.
    pub fn entries(&self) -> Vec<TablespaceEntry> {
        let mut out: Vec<TablespaceEntry> = match &self.list {
            Some(Ok(list)) => list
                .tablespaces
                .iter()
                .map(|space| TablespaceEntry {
                    space: space.clone(),
                    new: false,
                })
                .collect(),
            _ => Vec::new(),
        };
        out.extend(self.batch.changes().iter().filter_map(|c| match c {
            PgChange::CreateTablespace {
                name,
                owner,
                location,
                options,
            } => Some(TablespaceEntry {
                space: PgTablespace {
                    name: name.clone(),
                    owner: owner.clone().unwrap_or_default(),
                    location: location.clone(),
                    options: options.clone(),
                    ..PgTablespace::default()
                },
                new: true,
            }),
            _ => None,
        }));
        out
    }

    pub fn entry(&self, name: &str) -> Option<TablespaceEntry> {
        self.entries().into_iter().find(|e| e.space.name == name)
    }

    /// The list as drawn, after the filter.
    pub fn listed(&self) -> Vec<TablespaceEntry> {
        let needle = self.filter.trim().to_lowercase();
        self.entries()
            .into_iter()
            .filter(|e| {
                needle.is_empty()
                    || [&e.space.name, &e.space.owner, &e.space.location]
                        .iter()
                        .any(|t| t.to_lowercase().contains(&needle))
            })
            .collect()
    }

    pub fn selected_entry(&self) -> Option<TablespaceEntry> {
        self.entry(self.selected.as_deref()?)
    }

    /// Every tablespace name, read and pending.
    pub fn names(&self) -> Vec<String> {
        self.entries().into_iter().map(|e| e.space.name).collect()
    }

    /// Why a new tablespace cannot take `name`: the `pg_` prefix is the server's own, or a
    /// tablespace has the name, now or after a pending rename. `None`: the name is free.
    pub fn new_name_error(&self, name: &str) -> Option<String> {
        if name.starts_with("pg_") {
            return Some("A tablespace name cannot start with pg_.".to_string());
        }
        let taken = self
            .entries()
            .iter()
            .any(|e| e.space.name == name || name_view(&self.batch, e) == name);
        taken.then(|| format!("A tablespace named {name} exists."))
    }
}

// ── The edits, on a panel's batch ───────────────────────────────────

/// The name `entry` will have.
pub fn name_view(batch: &ChangeBatch, entry: &TablespaceEntry) -> String {
    match batch.get(&Slot::TablespaceName(entry.space.name.clone())) {
        Some(PgChange::RenameTablespace { to, .. }) => to.clone(),
        _ => entry.space.name.clone(),
    }
}

/// Rename an existing tablespace. A new one keeps the name it was created with.
pub fn set_name(batch: &mut ChangeBatch, entry: &TablespaceEntry, to: String) {
    if entry.new {
        return;
    }
    let from = entry.space.name.clone();
    batch.put(
        Slot::TablespaceName(from.clone()),
        (!to.is_empty() && to != from).then_some(PgChange::RenameTablespace { from, to }),
    );
}

/// The owner `entry` will have.
pub fn owner_view(batch: &ChangeBatch, entry: &TablespaceEntry) -> String {
    match batch.get(&Slot::TablespaceOwner(entry.space.name.clone())) {
        Some(PgChange::SetTablespaceOwner { owner, .. }) => owner.clone(),
        _ => entry.space.owner.clone(),
    }
}

/// Give `entry` to `owner`. A new tablespace's `CreateTablespace` is changed in place.
pub fn set_owner(batch: &mut ChangeBatch, entry: &TablespaceEntry, owner: String) {
    let name = entry.space.name.clone();
    if entry.new {
        if let Some(PgChange::CreateTablespace {
            location, options, ..
        }) = batch.get(&Slot::CreateTablespace(name.clone())).cloned()
        {
            batch.set(PgChange::CreateTablespace {
                name,
                owner: Some(owner),
                location,
                options,
            });
        }
        return;
    }
    batch.put(
        Slot::TablespaceOwner(name.clone()),
        (owner != entry.space.owner).then_some(PgChange::SetTablespaceOwner { name, owner }),
    );
}

/// The comment `entry` will have.
pub fn comment_view(batch: &ChangeBatch, entry: &TablespaceEntry) -> Option<String> {
    match batch.get(&Slot::TablespaceComment(entry.space.name.clone())) {
        Some(PgChange::SetTablespaceComment { comment, .. }) => comment.clone(),
        _ => entry.space.comment.clone(),
    }
}

/// Set the comment of an existing tablespace. A new one takes its comment once it exists:
/// `CREATE TABLESPACE` runs alone in its batch.
pub fn set_comment(batch: &mut ChangeBatch, entry: &TablespaceEntry, comment: Option<String>) {
    if entry.new {
        return;
    }
    let name = entry.space.name.clone();
    batch.put(
        Slot::TablespaceComment(name.clone()),
        (comment != entry.space.comment)
            .then_some(PgChange::SetTablespaceComment { name, comment }),
    );
}

/// Drop `entry`, or take a pending drop back. A drop takes the tablespace's other pending changes
/// with it. A new tablespace's drop is the removal of its `CreateTablespace`.
pub fn toggle_drop(batch: &mut ChangeBatch, entry: &TablespaceEntry) {
    let name = entry.space.name.clone();
    let slot = Slot::DropTablespace(name.clone());
    if batch.has(&slot) {
        batch.unset(&slot);
        return;
    }
    for slot in [
        Slot::CreateTablespace(name.clone()),
        Slot::TablespaceName(name.clone()),
        Slot::TablespaceOwner(name.clone()),
        Slot::TablespaceComment(name.clone()),
    ] {
        batch.unset(&slot);
    }
    if !entry.new {
        batch.set(PgChange::DropTablespace { name });
    }
}

pub fn drop_pending(batch: &ChangeBatch, entry: &TablespaceEntry) -> bool {
    batch.has(&Slot::DropTablespace(entry.space.name.clone()))
}

/// Whether any pending change edits `entry` (the list's dirty mark).
pub fn dirty(batch: &ChangeBatch, entry: &TablespaceEntry) -> bool {
    let name = &entry.space.name;
    [
        Slot::CreateTablespace(name.clone()),
        Slot::TablespaceName(name.clone()),
        Slot::TablespaceOwner(name.clone()),
        Slot::TablespaceComment(name.clone()),
        Slot::DropTablespace(name.clone()),
    ]
    .iter()
    .any(|slot| batch.has(slot))
}

/// A size as the list writes it: `8.0 kB`, `1.2 GB`. `None` is a dash.
pub fn size_text(bytes: Option<i64>) -> String {
    let Some(bytes) = bytes else {
        return "\u{2014}".to_string();
    };
    let units = ["B", "kB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < units.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", units[unit])
    }
}

/// The tablespace's DDL: `CREATE TABLESPACE` with its owner, location and options, then its
/// comment, rendered as the preview renders.
pub fn ddl(space: &PgTablespace) -> String {
    let mut changes = vec![PgChange::CreateTablespace {
        name: space.name.clone(),
        owner: (!space.owner.is_empty()).then(|| space.owner.clone()),
        location: space.location.clone(),
        options: space.options.clone(),
    }];
    if space.comment.is_some() {
        changes.push(PgChange::SetTablespaceComment {
            name: space.name.clone(),
            comment: space.comment.clone(),
        });
    }
    changes
        .iter()
        .flat_map(|c| {
            match kubiq_db::pg::change::render(c, kubiq_db::pg::change::Render::Preview) {
                Ok(stmts) => stmts.into_iter().map(|s| format!("{s};")).collect(),
                Err(error) => vec![format!("-- {error}")],
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn held(name: &str) -> TablespaceEntry {
        TablespaceEntry {
            space: PgTablespace {
                name: name.into(),
                owner: "postgres".into(),
                location: "/mnt/fast".into(),
                ..PgTablespace::default()
            },
            new: false,
        }
    }

    #[test]
    fn a_key_reads_back_to_its_connection() {
        let conn = DbConnId::generate();
        assert_eq!(
            db_tablespaces_from_key(&db_tablespaces_key(conn)),
            Some(conn)
        );
        assert_eq!(db_tablespaces_from_key("dbroles:x"), None);
    }

    #[test]
    fn edits_come_and_go_and_a_drop_takes_the_rest() {
        let mut batch = ChangeBatch::default();
        let entry = held("fast");
        set_owner(&mut batch, &entry, "app".into());
        set_comment(&mut batch, &entry, Some("SSD".into()));
        set_name(&mut batch, &entry, "quick".into());
        assert_eq!(batch.len(), 3);
        assert_eq!(owner_view(&batch, &entry), "app");
        assert_eq!(name_view(&batch, &entry), "quick");
        assert!(dirty(&batch, &entry));
        set_owner(&mut batch, &entry, "postgres".into());
        assert_eq!(batch.len(), 2, "an edit back leaves nothing");
        // the rename runs after the comment, which names the old name
        let last = batch.batch().pop().unwrap();
        assert!(matches!(last, PgChange::RenameTablespace { .. }));
        toggle_drop(&mut batch, &entry);
        assert_eq!(
            batch.changes(),
            &[PgChange::DropTablespace {
                name: "fast".into()
            }]
        );
        assert_eq!(
            batch.destructive_targets(),
            vec!["tablespace fast".to_string()]
        );
        assert!(batch.render_error().is_none(), "a drop alone applies");
        toggle_drop(&mut batch, &entry);
        assert!(batch.is_empty());
    }

    #[test]
    fn a_new_tablespace_is_edited_in_its_create_and_runs_alone() {
        let mut tab = DbTablespacesTab::new(DbConnId::generate());
        tab.list = Some(Ok(PgTablespaces {
            tablespaces: vec![held("fast").space],
            roles: vec!["app".into()],
        }));
        tab.batch.set(PgChange::CreateTablespace {
            name: "cold".into(),
            owner: None,
            location: "/mnt/cold".into(),
            options: vec![],
        });
        let entry = tab.entry("cold").unwrap();
        assert!(entry.new);
        set_owner(&mut tab.batch, &entry, "app".into());
        set_comment(&mut tab.batch, &entry, Some("ignored".into()));
        assert_eq!(tab.batch.len(), 1);
        assert_eq!(tab.entry("cold").unwrap().space.owner, "app");
        assert!(!tab.batch.transactional());
        // anything else beside it blocks Apply, with the reason
        set_comment(&mut tab.batch, &held("fast"), Some("x".into()));
        assert!(
            tab.batch
                .render_error()
                .unwrap()
                .contains("CREATE TABLESPACE")
        );
        toggle_drop(&mut tab.batch, &entry);
        assert_eq!(tab.batch.len(), 1, "dropping a new one removes its create");
    }

    #[test]
    fn a_new_name_is_free_of_pg_and_of_every_name_now_or_after_a_rename() {
        let mut tab = DbTablespacesTab::new(DbConnId::generate());
        tab.list = Some(Ok(PgTablespaces {
            tablespaces: vec![held("fast").space],
            roles: vec![],
        }));
        assert!(tab.new_name_error("pg_mine").unwrap().contains("pg_"));
        assert!(tab.new_name_error("fast").is_some());
        assert!(tab.new_name_error("quick").is_none());
        set_name(&mut tab.batch, &held("fast"), "quick".into());
        assert!(tab.new_name_error("quick").is_some());
        assert!(tab.new_name_error("cold").is_none());
    }

    #[test]
    fn the_filter_and_the_size() {
        let mut tab = DbTablespacesTab::new(DbConnId::generate());
        tab.list = Some(Ok(PgTablespaces {
            tablespaces: vec![held("fast"), held("slow")]
                .into_iter()
                .map(|e| e.space)
                .collect(),
            roles: vec![],
        }));
        tab.filter = "SLO".into();
        assert_eq!(tab.listed().len(), 1);
        assert_eq!(size_text(None), "\u{2014}");
        assert_eq!(size_text(Some(512)), "512 B");
        assert_eq!(size_text(Some(8192)), "8.0 kB");
        assert_eq!(size_text(Some(3 * 1024 * 1024 * 1024)), "3.0 GB");
    }

    #[test]
    fn the_ddl_names_owner_location_and_comment() {
        let mut space = held("fast").space;
        space.comment = Some("SSD".into());
        space.options = vec!["seq_page_cost=1.1".into()];
        assert_eq!(
            ddl(&space),
            "CREATE TABLESPACE fast OWNER postgres LOCATION '/mnt/fast' WITH (seq_page_cost = '1.1');\nCOMMENT ON TABLESPACE fast IS 'SSD';"
        );
    }
}
