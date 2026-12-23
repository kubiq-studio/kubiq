//! The databases a project keeps, as the window holds them: the saved connections, where each
//! stands, the structure tree, and the table and SQL tabs open over them.
//!
//! **State only.** Nothing here renders, opens a connection or names a driver — `kubiq-db` is
//! linked here with its default features, the pure half, and a connection is the host's. A
//! connection arrives as a [`DbConnection`] whose password is only ever a [`PasswordState`]; the
//! interface never receives a decrypted one.
//!
//! The pieces are split by who owns them: [`tree`] the explorer's rows and filter, [`table`] one
//! table tab, [`pending`] the pure edit buffer a table tab keeps, [`changes`] the pending batch of
//! its property views, [`roles`] the Roles panel of an advanced connection, [`sql`] one SQL tab, [`form`] the
//! connection form, [`open_file`] a project file opened as SQLite from the IDE explorer. This file
//! holds what they share — the list, the keystore, the connection
//! states, the open tabs and the password prompt — and the two tab-key spellings.
//!
//! **A tab is a session.** Each table or SQL tab mints a [`DbSessionId`] when it opens and sends it
//! on every request, so a reply for a tab the user has since closed is discarded by id rather than
//! drawn (`receive_db`).

use std::collections::HashMap;

use kubiq_proto::db::{DbConnState, DbConnection, DbFailure, DbKeystore, PasswordState, TableRef};
use kubiq_proto::ids::{DbConnId, DbExportId, DbProbeId, DbSessionId};

pub mod activity;
pub mod admin;
pub mod analyzer;
pub mod changes;
pub mod copy;
pub mod docs;
pub mod form;
pub mod item;
pub mod jobs;
pub mod maintenance;
pub mod ms_changes;
pub mod ms_principals;
pub mod object;
pub mod open_file;
pub mod pending;
pub mod pg_settings;
pub mod queries;
pub mod roles;
pub mod sql;
pub mod table;
pub mod tablespaces;
pub mod tree;
pub mod utility;

pub use activity::{DbActivityTab, db_activity_from_key, db_activity_key};
pub use admin::{AdminPage, DbAdminTab, db_admin_from_key, db_admin_key};
pub use docs::{DbDocsTab, db_docs_from_key, db_docs_key};
pub use form::DbConnForm;
pub use open_file::{SqliteOpen, SqliteStage, SqliteStep};
pub use pg_settings::{DbSettingsTab, db_settings_from_key, db_settings_key};
pub use roles::{DbRolesTab, db_roles_from_key, db_roles_key};
pub use sql::{AgentMark, DbSqlTab};
pub use table::DbTableTab;
pub use tablespaces::{DbTablespacesTab, db_tablespaces_from_key, db_tablespaces_key};
pub use tree::{DbMenu, DbTreeState};

/// What every table tab key starts with.
const TABLE_PREFIX: &str = "db:";
/// What every SQL tab key starts with.
const SQL_PREFIX: &str = "dbsql:";

/// The tab key for one table: `db:<conn>:<database>:<schema>:<name>`, an absent level written as
/// empty. **The one convention** — the panel's payload and the dock's saved layout read it here.
pub fn db_table_key(conn: DbConnId, table: &TableRef) -> String {
    format!(
        "{TABLE_PREFIX}{conn}:{}:{}:{}",
        table.database.as_deref().unwrap_or(""),
        table.schema.as_deref().unwrap_or(""),
        table.name
    )
}

/// The same key read back, or nothing for a key that names no table. The name may itself hold a
/// `:`, which is why it is the last field and the split stops there.
pub fn db_table_from_key(key: &str) -> Option<(DbConnId, TableRef)> {
    let mut parts = key.strip_prefix(TABLE_PREFIX)?.splitn(4, ':');
    let conn = parts.next()?.parse::<DbConnId>().ok()?;
    let database = parts.next()?;
    let schema = parts.next()?;
    let name = parts.next()?;
    fn level(part: &str) -> Option<&str> {
        (!part.is_empty()).then_some(part)
    }
    Some((conn, TableRef::new(level(database), level(schema), name)))
}

/// The tab key for one SQL tab: `dbsql:<session id>`.
pub fn db_sql_key(session: DbSessionId) -> String {
    format!("{SQL_PREFIX}{session}")
}

/// The session a SQL tab key names.
pub fn db_sql_from_key(key: &str) -> Option<DbSessionId> {
    key.strip_prefix(SQL_PREFIX)?.parse::<DbSessionId>().ok()
}

/// What a tab is called when its state has gone: the table's name, `Roles`, or `SQL`.
pub fn db_tab_label(key: &str) -> String {
    if let Some((_, coll)) = db_docs_from_key(key) {
        return coll.collection;
    }
    match db_table_from_key(key) {
        Some((_, table)) => table.name,
        None if db_roles_from_key(key).is_some() => "Roles".to_string(),
        None if db_activity_from_key(key).is_some() => "Activity".to_string(),
        None if db_tablespaces_from_key(key).is_some() => "Tablespaces".to_string(),
        None if db_settings_from_key(key).is_some() => "Settings".to_string(),
        None if db_admin_from_key(key).is_some() => "Admin".to_string(),
        None if object::db_object_from_key(key).is_some() => "Properties".to_string(),
        None => "SQL".to_string(),
    }
}

/// The address of the query store file at `path`: the key of its connection cache entry.
pub fn queries_address(path: &str) -> String {
    format!("queries/{path}")
}

/// The databases of the project on screen.
#[derive(Default)]
pub struct DbState {
    /// The saved connections, as the host last listed them.
    pub connections: Vec<DbConnection>,
    /// Whether the host has answered the list at all — `loaded` is not `!connections.is_empty()`,
    /// for [`crate::state::KbState`]'s reason: a list that has not arrived draws as waiting, not
    /// as "no connections".
    pub loaded: bool,
    /// Whether this install can seal a password. `None` until the list arrives.
    pub keystore: Option<DbKeystore>,
    /// Where each connection stands, as the host last said. Absent is `Idle`.
    pub states: HashMap<DbConnId, DbConnState>,
    /// The structure tree and its filter.
    pub tree: DbTreeState,
    /// The explorer's right-click menu, while one is up.
    pub menu: Option<DbMenu>,
    /// The right-click menu of a table tab's row, while one is up.
    pub row_menu: Option<table::RowMenu>,
    /// The table tabs open, in the order they were opened.
    pub tables: Vec<DbTableTab>,
    /// The SQL tabs open, in the order they were opened.
    pub sqls: Vec<DbSqlTab>,
    /// The document tabs open (MongoDB, Cosmos DB), in the order they were opened.
    pub docs: Vec<DbDocsTab>,
    /// The admin tabs open, one per connection at most. Each draws the state of its active page
    /// from the four page lists below.
    pub admins: Vec<DbAdminTab>,
    /// The Roles pages open, one per connection at most.
    pub roles: Vec<DbRolesTab>,
    /// The Activity panels open, one per connection at most.
    pub activity: Vec<DbActivityTab>,
    /// The Tablespaces panels open, one per connection at most.
    pub tablespaces: Vec<DbTablespacesTab>,
    /// The Settings panels open, one per connection at most.
    pub settings: Vec<DbSettingsTab>,
    /// The plan analyzer tabs open, in the order they were opened.
    pub plans: Vec<analyzer::DbPlanTab>,
    /// The agents' plans whose tab the user closed in this window. An agent's note or proposal
    /// does not open them again. Only `show_plan` does.
    pub dismissed_plans: std::collections::HashSet<kubiq_proto::ids::DbPlanId>,
    /// The object panels open, in the order they were opened.
    pub objects: Vec<object::DbObjectTab>,
    /// The maintenance jobs this window started, for the Jobs panel. In memory only.
    pub jobs: jobs::DbJobs,
    /// The Maintenance dialog, while it is up.
    pub maintenance: Option<maintenance::MaintenanceDialog>,
    /// The Import / Export dialog, while it is up.
    pub copy: Option<copy::CopyDialog>,
    /// The Backup or Restore dialog, while it is up.
    pub utility: Option<utility::UtilityDialog>,
    /// The "Analyze a plan" dialog, while it is up.
    pub plan_dialog: Option<analyzer::AnalyzeDialog>,
    /// The name question of *New database…* or *New schema…*, while it is up.
    pub create: Option<object::DbCreatePrompt>,
    /// The `DbTableProps` asked by the explorer's *Copy DDL*: the reply goes to the clipboard.
    pub ddl_copies: Vec<kubiq_proto::ids::DbQueryId>,
    /// The prompt a connection raised by answering `NeedsPassword`, while it is up.
    pub password_prompt: Option<DbPasswordPrompt>,
    /// The connection form, while the modal is up.
    pub form: Option<DbConnForm>,
    /// The answers to Test, by probe. Absent means the probe is still running or was never sent.
    pub probes: HashMap<DbProbeId, Result<String, DbFailure>>,
    /// Stamped onto each menu as it opens, so the outside click that dismisses the old one cannot
    /// shut the new one raised by the same event — [`crate::state::KbState`]'s reasoning.
    pub menu_epoch: u64,
    /// Whether `DbEditors` has been asked, once the connections loaded — the shared editors an
    /// agent opened before this window looked.
    pub editors_asked: bool,
    /// DBML exports asked for and not yet answered, by request: what to do with the text, and the
    /// file name it takes if it is opened.
    pub dbml_pending: HashMap<DbExportId, (DbmlSink, String)>,
    /// A file the IDE explorer is opening as SQLite, until its connection is revealed. One at a
    /// time: a second gesture replaces the first.
    pub sqlite_open: Option<SqliteOpen>,
    /// The query store and the connection cache (`queries`).
    pub queries: queries::QueryStore,
}

/// What a DBML export's text is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DbmlSink {
    Copy,
    Open,
}

/// The password a connection asked for, and what the person has chosen about keeping it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DbPasswordPrompt {
    pub conn: DbConnId,
    /// Whether to seal it under this install's key. Off when the keystore is unavailable.
    pub remember: bool,
}

impl DbState {
    /// Take the host's list. A connection that is gone takes its state, its tree and its tabs'
    /// right to be drawn with it; the tabs themselves close on the window's side.
    pub fn accept(&mut self, connections: Vec<DbConnection>, keystore: DbKeystore) {
        self.states
            .retain(|conn, _| connections.iter().any(|known| known.id == *conn));
        if self
            .password_prompt
            .as_ref()
            .is_some_and(|prompt| !connections.iter().any(|known| known.id == prompt.conn))
        {
            self.password_prompt = None;
        }
        self.connections = connections;
        self.tree.sync(&self.connections);
        self.keystore = Some(keystore);
        self.loaded = true;
    }

    pub fn connection(&self, id: DbConnId) -> Option<&DbConnection> {
        self.connections.iter().find(|conn| conn.id == id)
    }

    /// Where a connection stands; `Idle` for one nobody has touched.
    pub fn state_of(&self, id: DbConnId) -> &DbConnState {
        self.states.get(&id).unwrap_or(&DbConnState::Idle)
    }

    /// Whether a connection cannot write, whatever a tab says: the connection's own setting.
    pub fn is_read_only(&self, id: DbConnId) -> bool {
        self.connection(id)
            .is_some_and(|conn| conn.config.read_only)
    }

    /// Record a connection's new state. `NeedsPassword` raises the prompt; reaching `Connected`
    /// takes it down. The prompt offers *Remember* only while the keystore can seal.
    pub fn set_state(&mut self, conn: DbConnId, state: DbConnState) {
        match &state {
            DbConnState::NeedsPassword => {
                let remember = !matches!(self.keystore, Some(DbKeystore::Unavailable(_)));
                self.password_prompt = Some(DbPasswordPrompt { conn, remember });
            }
            DbConnState::Connected { .. }
                if self
                    .password_prompt
                    .as_ref()
                    .is_some_and(|prompt| prompt.conn == conn) =>
            {
                self.password_prompt = None;
            }
            _ => {}
        }
        match &state {
            DbConnState::Connected { .. } => self.tree.set_up(conn, true),
            // A tab dials a session of its own while the tree's may be up.
            DbConnState::Connecting => {}
            DbConnState::Idle | DbConnState::NeedsPassword | DbConnState::Failed(_) => {
                self.tree.set_up(conn, false)
            }
        }
        self.states.insert(conn, state);
    }

    /// How a connection's password stands, for the settings rows and the form.
    pub fn password_of(&self, id: DbConnId) -> PasswordState {
        self.connection(id)
            .map(|conn| conn.password)
            .unwrap_or_default()
    }

    // ── The open tabs ───────────────────────────────────────────────

    pub fn table_tab(&self, key: &str) -> Option<&DbTableTab> {
        self.tables.iter().find(|tab| tab.key == key)
    }

    pub fn table_tab_mut(&mut self, key: &str) -> Option<&mut DbTableTab> {
        self.tables.iter_mut().find(|tab| tab.key == key)
    }

    pub fn table_by_session(&mut self, session: DbSessionId) -> Option<&mut DbTableTab> {
        self.tables.iter_mut().find(|tab| tab.session == session)
    }

    pub fn sql_tab(&self, key: &str) -> Option<&DbSqlTab> {
        self.sqls.iter().find(|tab| tab.key() == key)
    }

    pub fn sql_tab_mut(&mut self, key: &str) -> Option<&mut DbSqlTab> {
        self.sqls.iter_mut().find(|tab| tab.key() == key)
    }

    pub fn sql_by_session(&mut self, session: DbSessionId) -> Option<&mut DbSqlTab> {
        self.sqls.iter_mut().find(|tab| tab.session == session)
    }

    /// The SQL tab of the query file at `address` (`ItemKey::query_address`).
    pub fn query_tab(&self, address: &str) -> Option<&DbSqlTab> {
        self.sqls
            .iter()
            .find(|tab| tab.file.as_deref() == Some(address))
    }

    pub fn query_tab_mut(&mut self, address: &str) -> Option<&mut DbSqlTab> {
        self.sqls
            .iter_mut()
            .find(|tab| tab.file.as_deref() == Some(address))
    }

    pub fn docs_tab(&self, key: &str) -> Option<&DbDocsTab> {
        self.docs.iter().find(|tab| tab.key == key)
    }

    pub fn docs_tab_mut(&mut self, key: &str) -> Option<&mut DbDocsTab> {
        self.docs.iter_mut().find(|tab| tab.key == key)
    }

    pub fn docs_by_session(&mut self, session: DbSessionId) -> Option<&mut DbDocsTab> {
        self.docs.iter_mut().find(|tab| tab.session == session)
    }

    pub fn admin_tab(&self, key: &str) -> Option<&DbAdminTab> {
        self.admins.iter().find(|tab| tab.key == key)
    }

    pub fn admin_tab_mut(&mut self, key: &str) -> Option<&mut DbAdminTab> {
        self.admins.iter_mut().find(|tab| tab.key == key)
    }

    /// Whether the page of `conn` has its state.
    pub fn has_admin_page(&self, conn: DbConnId, page: AdminPage) -> bool {
        let key = page.key(conn);
        match page {
            AdminPage::Activity => self.activity_tab(&key).is_some(),
            AdminPage::Roles => self.roles_tab(&key).is_some(),
            AdminPage::Tablespaces => self.tablespaces_tab(&key).is_some(),
            AdminPage::Settings => self.settings_tab(&key).is_some(),
        }
    }

    /// Give the page of `conn` its state, unless it has one. A new state asks the host for its
    /// data when its widgets are built.
    pub fn ensure_admin_page(&mut self, conn: DbConnId, page: AdminPage) {
        if self.has_admin_page(conn, page) {
            return;
        }
        match page {
            AdminPage::Activity => {
                let mut tab = DbActivityTab::new(conn);
                if let Some(c) = self.connection(conn) {
                    tab.engine = c.config.kind;
                }
                self.activity.push(tab);
            }
            AdminPage::Roles => self.roles.push(DbRolesTab::new(conn)),
            AdminPage::Tablespaces => self.tablespaces.push(DbTablespacesTab::new(conn)),
            AdminPage::Settings => self.settings.push(DbSettingsTab::new(conn)),
        }
    }

    /// Drop the state of every page of `conn`.
    pub fn drop_admin_pages(&mut self, conn: DbConnId) {
        self.activity.retain(|tab| tab.conn != conn);
        self.roles.retain(|tab| tab.conn != conn);
        self.tablespaces.retain(|tab| tab.conn != conn);
        self.settings.retain(|tab| tab.conn != conn);
    }

    /// Whether the object tab `key` holds changes a close would lose: pending rows or a pending
    /// property batch of a table, or a pending batch of an object.
    pub fn item_close_blocked(&self, key: &str) -> bool {
        self.table_tab(key).is_some_and(|tab| tab.close_blocked())
            || self.object_tab(key).is_some_and(|tab| tab.close_blocked())
    }

    /// Whether the document tab `key` holds an unsaved edit a close would lose.
    pub fn docs_close_blocked(&self, key: &str) -> bool {
        self.docs_tab(key).is_some_and(|tab| tab.close_blocked())
    }

    /// Whether a tab `key` of any database kind holds changes a close would lose.
    pub fn close_blocked(&self, key: &str) -> bool {
        self.item_close_blocked(key)
            || self.admin_close_blocked(key)
            || self.docs_close_blocked(key)
    }

    /// Whether a page of the admin tab `key` holds changes a close would lose.
    pub fn admin_close_blocked(&self, key: &str) -> bool {
        let Some(conn) = db_admin_from_key(key) else {
            return false;
        };
        self.roles_tab(&AdminPage::Roles.key(conn))
            .is_some_and(|tab| tab.close_blocked())
            || self
                .tablespaces_tab(&AdminPage::Tablespaces.key(conn))
                .is_some_and(|tab| tab.close_blocked())
    }

    pub fn roles_tab(&self, key: &str) -> Option<&DbRolesTab> {
        self.roles.iter().find(|tab| tab.key == key)
    }

    pub fn roles_tab_mut(&mut self, key: &str) -> Option<&mut DbRolesTab> {
        self.roles.iter_mut().find(|tab| tab.key == key)
    }

    pub fn activity_tab(&self, key: &str) -> Option<&DbActivityTab> {
        self.activity.iter().find(|tab| tab.key == key)
    }

    pub fn activity_tab_mut(&mut self, key: &str) -> Option<&mut DbActivityTab> {
        self.activity.iter_mut().find(|tab| tab.key == key)
    }

    pub fn tablespaces_tab(&self, key: &str) -> Option<&DbTablespacesTab> {
        self.tablespaces.iter().find(|tab| tab.key == key)
    }

    pub fn tablespaces_tab_mut(&mut self, key: &str) -> Option<&mut DbTablespacesTab> {
        self.tablespaces.iter_mut().find(|tab| tab.key == key)
    }

    pub fn settings_tab(&self, key: &str) -> Option<&DbSettingsTab> {
        self.settings.iter().find(|tab| tab.key == key)
    }

    pub fn settings_tab_mut(&mut self, key: &str) -> Option<&mut DbSettingsTab> {
        self.settings.iter_mut().find(|tab| tab.key == key)
    }

    pub fn plan_tab(&self, key: &str) -> Option<&analyzer::DbPlanTab> {
        self.plans.iter().find(|tab| tab.key == key)
    }

    pub fn plan_tab_mut(&mut self, key: &str) -> Option<&mut analyzer::DbPlanTab> {
        self.plans.iter_mut().find(|tab| tab.key == key)
    }

    pub fn object_tab(&self, key: &str) -> Option<&object::DbObjectTab> {
        self.objects.iter().find(|tab| tab.key == key)
    }

    pub fn object_tab_mut(&mut self, key: &str) -> Option<&mut object::DbObjectTab> {
        self.objects.iter_mut().find(|tab| tab.key == key)
    }

    /// Whether a panel key names a tab this project has open — the dock's `file_open` answer for
    /// the database kinds.
    pub fn holds_tab(&self, key: &str) -> bool {
        self.table_tab(key).is_some()
            || self.sql_tab(key).is_some()
            || self.admin_tab(key).is_some()
            || self.roles_tab(key).is_some()
            || self.activity_tab(key).is_some()
            || self.tablespaces_tab(key).is_some()
            || self.settings_tab(key).is_some()
            || self.plan_tab(key).is_some()
            || self.object_tab(key).is_some()
            || self.docs_tab(key).is_some()
    }

    /// Every open tab's key, tables first.
    pub fn tab_keys(&self) -> Vec<String> {
        self.tables
            .iter()
            .map(|tab| tab.key.clone())
            .chain(self.sqls.iter().map(|tab| tab.key()))
            .collect()
    }

    /// Whether a table tab or a Roles panel is open — what the centre page steps aside for.
    pub fn any_table_open(&self) -> bool {
        !self.tables.is_empty()
            || !self.admins.is_empty()
            || !self.roles.is_empty()
            || !self.tablespaces.is_empty()
            || !self.settings.is_empty()
            || !self.plans.is_empty()
            || !self.objects.is_empty()
            || !self.docs.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_table_key_reads_back_to_the_table_it_named() {
        let conn = DbConnId::generate();
        let table = TableRef::new(Some("orders"), None, "line:items");
        let key = db_table_key(conn, &table);
        assert_eq!(db_table_from_key(&key), Some((conn, table)));
        assert_eq!(db_tab_label(&key), "line:items");
    }

    #[test]
    fn a_sql_key_reads_back_to_its_session() {
        let session = DbSessionId::generate();
        assert_eq!(db_sql_from_key(&db_sql_key(session)), Some(session));
        assert_eq!(db_table_from_key(&db_sql_key(session)), None);
    }

    #[test]
    fn a_document_tab_with_an_unsaved_edit_blocks_its_close() {
        use crate::state::db::docs::{DbDocsTab, Editing};
        let mut db = DbState::default();
        let coll = kubiq_proto::db::CollRef::new("shop", "orders");
        let tab = DbDocsTab::new(DbConnId::generate(), coll, kubiq_proto::db::DbKind::Cosmos);
        let key = tab.key.clone();
        db.docs.push(tab);
        assert!(!db.close_blocked(&key));
        let tab = db.docs_tab_mut(&key).unwrap();
        tab.begin_edit(Editing::Insert, "{}".into());
        assert!(!db.close_blocked(&key), "an edit with no change is clean");
        db.docs_tab_mut(&key).unwrap().note_edit_text("{\"a\": 1}");
        assert!(db.docs_close_blocked(&key) && db.close_blocked(&key));
        assert!(!db.item_close_blocked(&key));
        db.docs_tab_mut(&key).unwrap().editing = None;
        assert!(!db.close_blocked(&key));
    }

    #[test]
    fn needing_a_password_raises_the_prompt_and_connecting_takes_it_down() {
        let mut db = DbState::default();
        let conn = DbConnId::generate();
        db.set_state(conn, DbConnState::NeedsPassword);
        assert_eq!(db.password_prompt.as_ref().map(|p| p.conn), Some(conn));
        db.set_state(
            conn,
            DbConnState::Connected {
                server: "3.45".into(),
            },
        );
        assert!(db.password_prompt.is_none());
    }
}
