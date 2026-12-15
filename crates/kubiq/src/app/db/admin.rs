//! The admin tab's handlers (`PanelKind::DbAdmin`): opening it on a page, the subtab press, its
//! restore from a saved layout, and the upkeep that closes it when no page is left.
//!
//! Each page keeps its own state and handlers (`activity.rs`, `roles.rs`, `tablespaces.rs`,
//! `pg_settings.rs`). The tab holds only the connection and the active page.

use super::*;
use crate::state::db::admin::{AdminPage, DbAdminTab, db_admin_from_key, db_admin_key};

impl AppState {
    /// Open a connection's admin tab on `page`, or bring the open one forward on it. The page gets
    /// its state if it has none, and asks the host for its data when its widgets are built.
    pub fn open_db_admin(&mut self, conn: DbConnId, page: AdminPage, cx: &mut Context<Self>) {
        let Some(db) = self.db_mut(cx) else {
            return;
        };
        let key = db_admin_key(conn);
        db.ensure_admin_page(conn, page);
        match db.admin_tab_mut(&key) {
            Some(tab) => tab.page = page,
            None => {
                db.admins.push(DbAdminTab::new(conn, page));
                self.pending_panels
                    .push(PanelEdit::Open(PanelKind::DbAdmin(key.clone())));
            }
        }
        self.pending_panels
            .push(PanelEdit::Reveal(PanelKind::DbAdmin(key)));
        cx.notify();
    }

    /// Square the admin tabs with the page states after pages were dropped: a tab with no page
    /// left closes, and a tab whose active page went shows the first page still there.
    pub(super) fn settle_db_admin(&mut self, project: ProjectId) {
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        let mut gone = Vec::new();
        let db = &mut open.db;
        let held: Vec<(String, Option<AdminPage>, bool)> = db
            .admins
            .iter()
            .map(|tab| {
                let first = AdminPage::ALL
                    .into_iter()
                    .find(|page| db.has_admin_page(tab.conn, *page));
                (
                    tab.key.clone(),
                    first,
                    db.has_admin_page(tab.conn, tab.page),
                )
            })
            .collect();
        for (key, first, active_held) in held {
            match first {
                None => gone.push(key),
                Some(first) if !active_held => {
                    if let Some(tab) = db.admin_tab_mut(&key) {
                        tab.page = first;
                    }
                }
                Some(_) => {}
            }
        }
        db.admins.retain(|tab| !gone.contains(&tab.key));
        for key in gone {
            self.pending_panels
                .push(PanelEdit::Close(PanelKind::DbAdmin(key)));
        }
    }

    /// A saved layout names admin tabs this process has no state for: give each its state once the
    /// connection list is known, on the page the layout named, or else on the first page the
    /// connection serves. A tab whose connection serves no page stays hidden.
    pub(super) fn restore_db_admin(&mut self, project: ProjectId) {
        let Some(open) = self.projects.get(&project) else {
            return;
        };
        if !open.db.loaded {
            return;
        }
        let restored: Vec<(String, DbConnId)> = self
            .panels
            .keys()
            .filter_map(|kind| match kind {
                PanelKind::DbAdmin(key) if open.db.admin_tab(key).is_none() => {
                    db_admin_from_key(key).map(|conn| (key.clone(), conn))
                }
                _ => None,
            })
            .collect();
        for (key, conn) in restored {
            let Some(open) = self.projects.get_mut(&project) else {
                return;
            };
            let Some(connection) = open.db.connection(conn) else {
                continue;
            };
            let served = |page: &AdminPage| connection.serves(page.feature());
            let hint = self.db_admin_pages.remove(&key).filter(served);
            let first = crate::state::db::admin::pages(connection.config.kind)
                .into_iter()
                .map(|(_, page)| page)
                .find(served);
            let Some(page) = hint.or(first) else {
                continue;
            };
            open.db.ensure_admin_page(conn, page);
            open.db.admins.push(DbAdminTab::new(conn, page));
        }
    }
}
