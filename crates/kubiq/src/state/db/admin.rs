//! The admin tab of an advanced connection (`inbox-unified-explorer` §7.1): one tab per
//! connection, with a subtab for each admin page the connection's engine serves.
//!
//! **The pages are the base's seeded `D265` entries** (`ext::db_admin`): Activity, Roles (Logins
//! and users on SQL Server), Tablespaces and Settings. An edition's entries open their own panel
//! and are not subtabs. Each page keeps its own state under its own key (`dbroles:<conn>`, …), and
//! its renderer reads that state unchanged. The tab adds only the active page.
//!
//! **The page is not part of the tab key.** The dock keys its panels by kind, so a page in the key
//! would re-key the panel on every subtab press. [`DbAdminTab::page`] holds it instead.

use kubiq_proto::db::{AdminFeature, DbKind};
use kubiq_proto::ids::DbConnId;

use super::{
    db_activity_from_key, db_activity_key, db_roles_from_key, db_roles_key, db_settings_from_key,
    db_settings_key, db_tablespaces_from_key, db_tablespaces_key,
};
use crate::ext::{SlotId, ids};

/// What every admin tab key starts with.
const PREFIX: &str = "dbadmin:";

/// The tab key for one connection's admin tab: `dbadmin:<conn>`.
pub fn db_admin_key(conn: DbConnId) -> String {
    format!("{PREFIX}{conn}")
}

/// The connection an admin tab key names.
pub fn db_admin_from_key(key: &str) -> Option<DbConnId> {
    key.strip_prefix(PREFIX)?.parse::<DbConnId>().ok()
}

/// One page of the admin tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AdminPage {
    Activity,
    /// The principals page: PostgreSQL roles, SQL Server logins and users.
    Roles,
    Tablespaces,
    Settings,
}

impl AdminPage {
    pub const ALL: [AdminPage; 4] = [
        AdminPage::Activity,
        AdminPage::Roles,
        AdminPage::Tablespaces,
        AdminPage::Settings,
    ];

    /// The page an `ext::db_admin` entry draws, for one of the base's seeded entries. An
    /// edition's entry draws no page.
    pub fn of_entry(id: SlotId) -> Option<Self> {
        match id {
            ids::DB_ADMIN_ACTIVITY => Some(AdminPage::Activity),
            ids::DB_ADMIN_ROLES | ids::DB_ADMIN_LOGINS => Some(AdminPage::Roles),
            ids::DB_ADMIN_TABLESPACES => Some(AdminPage::Tablespaces),
            ids::DB_ADMIN_SETTINGS => Some(AdminPage::Settings),
            _ => None,
        }
    }

    /// The key of the page's own state: the key its renderer reads.
    pub fn key(self, conn: DbConnId) -> String {
        match self {
            AdminPage::Activity => db_activity_key(conn),
            AdminPage::Roles => db_roles_key(conn),
            AdminPage::Tablespaces => db_tablespaces_key(conn),
            AdminPage::Settings => db_settings_key(conn),
        }
    }

    /// The connection and the page a page key names. A saved layout from before the admin tab
    /// named each page's panel by this key.
    pub fn from_key(key: &str) -> Option<(DbConnId, Self)> {
        db_activity_from_key(key)
            .map(|conn| (conn, AdminPage::Activity))
            .or_else(|| db_roles_from_key(key).map(|conn| (conn, AdminPage::Roles)))
            .or_else(|| db_tablespaces_from_key(key).map(|conn| (conn, AdminPage::Tablespaces)))
            .or_else(|| db_settings_from_key(key).map(|conn| (conn, AdminPage::Settings)))
    }

    /// The capability the page needs from its connection.
    pub fn feature(self) -> AdminFeature {
        match self {
            AdminPage::Activity => AdminFeature::Activity,
            AdminPage::Roles => AdminFeature::Principals,
            AdminPage::Tablespaces => AdminFeature::Tablespaces,
            AdminPage::Settings => AdminFeature::Settings,
        }
    }

    /// The page's subtab label when no entry names it.
    pub fn label(self, kind: Option<DbKind>) -> &'static str {
        match self {
            AdminPage::Activity => "Activity",
            AdminPage::Roles if kind == Some(DbKind::MsSql) => "Logins and users",
            AdminPage::Roles => "Roles",
            AdminPage::Tablespaces => "Tablespaces",
            AdminPage::Settings => "Settings",
        }
    }
}

/// The subtabs of an advanced connection of `kind`: the `ext::db_admin` Admin entries that draw a
/// page, in draw order, each with its label. An entry an edition removed is not here.
pub fn pages(kind: DbKind) -> Vec<(&'static str, AdminPage)> {
    crate::ext::db_admin::group_entries(kind)
        .filter_map(|spec| AdminPage::of_entry(spec.id).map(|page| (spec.label, page)))
        .collect()
}

/// One connection's admin tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DbAdminTab {
    /// `dbadmin:<conn>`.
    pub key: String,
    pub conn: DbConnId,
    /// The subtab on screen.
    pub page: AdminPage,
}

impl DbAdminTab {
    pub fn new(conn: DbConnId, page: AdminPage) -> Self {
        Self {
            key: db_admin_key(conn),
            conn,
            page,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_admin_key_reads_back_to_its_connection() {
        let conn = DbConnId::generate();
        assert_eq!(db_admin_from_key(&db_admin_key(conn)), Some(conn));
        assert_eq!(db_admin_from_key(&db_roles_key(conn)), None);
    }

    #[test]
    fn each_page_key_reads_back_to_its_page() {
        let conn = DbConnId::generate();
        for page in AdminPage::ALL {
            assert_eq!(AdminPage::from_key(&page.key(conn)), Some((conn, page)));
        }
        assert_eq!(AdminPage::from_key(&db_admin_key(conn)), None);
    }

    /// The subtabs are the seeded entries the engine serves, under each engine's own name.
    #[test]
    fn the_pages_are_the_entries_the_engine_serves() {
        let labels = |kind| pages(kind).into_iter().map(|(l, _)| l).collect::<Vec<_>>();
        assert_eq!(
            labels(DbKind::Postgres),
            ["Activity", "Roles", "Tablespaces", "Settings"]
        );
        assert_eq!(labels(DbKind::MsSql), ["Activity", "Logins and users"]);
        assert_eq!(pages(DbKind::MsSql)[0].1, AdminPage::Activity);
        assert_eq!(pages(DbKind::MsSql)[1].1, AdminPage::Roles);
        assert!(pages(DbKind::Sqlite).is_empty());
    }
}
