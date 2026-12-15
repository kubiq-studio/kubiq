//! Query files (`inbox-unified-explorer` §7.2, §7.3): the query store, the query facet's SQL tab
//! behind an item tab, the connection picker and its cache, and the move of the old `DbSql`
//! drafts into the store.
//!
//! **A query file is drawn by a [`DbSqlTab`] whose `file` is its address.** The tab runs, stops and
//! explains as any SQL tab does. A store file's tab owns its editor and writes the store on the
//! draft debounce. A project file's tab shares the editor of the file's own buffer, so the file
//! saves the way every file saves.

use super::*;
use crate::state::db::DbSqlTab;
use crate::state::db::queries::QueryPicker;
use crate::state::item::{ItemKey, query_tab_key};

impl AppState {
    /// Ask for the store and its cache, once per project.
    pub(super) fn ask_query_files_once(&mut self, project: ProjectId) {
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        if open.db.queries.asked {
            return;
        }
        open.db.queries.asked = true;
        self.bus.send(crate::state::db::queries::ask(project));
    }

    /// Open the store file at `path` as an item tab, or show the one that is open.
    pub fn open_query_file(&mut self, path: &str, cx: &mut Context<Self>) {
        let kind = PanelKind::item(query_tab_key(path));
        self.pending_panels.push(PanelEdit::Open(kind.clone()));
        self.pending_panels.push(PanelEdit::Reveal(kind));
        cx.notify();
    }

    /// A new query, in the store (§7.2): a file named after its connection, its tab open on it.
    /// `conn` `None` leaves the tab unpicked. Returns the tab's session.
    pub fn new_query_file(
        &mut self,
        conn: Option<DbConnId>,
        database: Option<String>,
        text: String,
        cx: &mut Context<Self>,
    ) -> Option<DbSessionId> {
        let project = self.project(cx)?;
        let open = self.projects.get_mut(&project)?;
        let stem = conn
            .and_then(|conn| open.db.connection(conn))
            .map(|c| c.config.name.clone())
            .unwrap_or_else(|| "query".to_string());
        let path = open.db.queries.free_name(&stem);
        let address = crate::state::db::queries_address(&path);
        open.db.queries.add(&path);
        let placeholder = conn
            .or_else(|| open.db.connections.first().map(|c| c.id))
            .unwrap_or_else(DbConnId::generate);
        let mut tab = DbSqlTab::for_file(address.clone(), conn, placeholder, text.clone());
        tab.database = database;
        let session = tab.session;
        open.db.sqls.push(tab);
        if let Some(conn) = conn {
            open.db.queries.connections.insert(address.clone(), conn);
            self.bus.send(Message::SetQueryConnection {
                project_id: project,
                address,
                conn: Some(conn),
            });
        }
        self.bus.send(Message::WriteQueryFile {
            project_id: project,
            path: path.clone(),
            text,
            create: true,
        });
        self.open_query_file(&path, cx);
        Some(session)
    }

    /// Give every query item tab its SQL tab: each store file's, and each project query file's
    /// that is on the Query facet. Waits for the cache, so a file with an entry is never shown as
    /// unpicked. A store file's text is asked for. A project file waits for its buffer.
    pub(super) fn ensure_query_tabs(&mut self, project: ProjectId) {
        let items: Vec<ItemKey> = self
            .panels
            .keys()
            .filter_map(|kind| kind.item_key())
            .filter(|item| {
                item.is_store_query()
                    || (item.is_query_file()
                        && self.item_facets.get(*item) == Some(&crate::ext::ids::FACET_QUERY))
            })
            .cloned()
            .collect();
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        if !open.db.queries.loaded {
            return;
        }
        let mut reads = Vec::new();
        for item in items {
            let Some(address) = item.query_address() else {
                continue;
            };
            if open.db.query_tab(&address).is_some() {
                continue;
            }
            let conn = open
                .db
                .queries
                .connections
                .get(&address)
                .copied()
                .filter(|conn| open.db.connection(*conn).is_some());
            let placeholder = conn
                .or_else(|| open.db.connections.first().map(|c| c.id))
                .unwrap_or_else(DbConnId::generate);
            match item.store_query() {
                Some(path) => {
                    let mut tab = DbSqlTab::for_file(address, conn, placeholder, String::new());
                    tab.loaded = false;
                    open.db.sqls.push(tab);
                    reads.push(path.to_string());
                }
                None => {
                    // The file's own buffer is the text. Until it has arrived there is nothing
                    // to share.
                    let Some(text) =
                        open.editor
                            .find_key(&item.tab)
                            .and_then(|file| match &file.body {
                                crate::state::editor::FileBody::Text { baseline, .. } => {
                                    Some(baseline.clone())
                                }
                                _ => None,
                            })
                    else {
                        continue;
                    };
                    open.db
                        .sqls
                        .push(DbSqlTab::for_file(address, conn, placeholder, text));
                }
            }
        }
        for path in reads {
            self.bus.send(Message::ReadQueryFile {
                project_id: project,
                path,
            });
        }
    }

    /// The editor a project query file's tab shares: the buffer of the file's own tab.
    pub(super) fn query_file_editor(
        &self,
        project: ProjectId,
        address: &str,
    ) -> Option<Entity<gpui_component::input::EditorState>> {
        let rel = address.strip_prefix("files/")?;
        let open = self.projects.get(&project)?;
        match &open.editor.find_key(rel)?.body {
            crate::state::editor::FileBody::Text { state, .. } => Some(state.clone()),
            _ => None,
        }
    }

    /// Write a store file's text, when it has arrived and differs from what the store holds. A
    /// project file is saved with its own buffer, so nothing goes out for it.
    pub(super) fn save_query_file(&mut self, project: ProjectId, session: DbSessionId) {
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        let Some(tab) = open.db.sql_by_session(session) else {
            return;
        };
        let Some(path) = tab.store_path().map(str::to_string) else {
            return;
        };
        if !tab.loaded || tab.text == tab.saved_text {
            return;
        }
        tab.saved_text = tab.text.clone();
        let text = tab.text.clone();
        self.bus.send(Message::WriteQueryFile {
            project_id: project,
            path,
            text,
            create: false,
        });
    }

    // ── The connection picker ───────────────────────────────────────

    /// Open the connection picker of a query tab at the press's point.
    pub fn open_query_picker(
        &mut self,
        session: DbSessionId,
        x: f32,
        y: f32,
        cx: &mut Context<Self>,
    ) {
        let Some(db) = self.db_mut(cx) else {
            return;
        };
        db.queries.picker = Some(QueryPicker { session, x, y });
        self.workbench.open_menu = Some(crate::state::MenuId::DbSql);
        cx.notify();
    }

    /// Close the connection picker.
    pub fn dismiss_query_picker(&mut self, cx: &mut Context<Self>) {
        if let Some(db) = self.db_mut(cx) {
            db.queries.picker = None;
        }
        if self.workbench.open_menu == Some(crate::state::MenuId::DbSql) {
            self.workbench.open_menu = None;
        }
        cx.notify();
    }

    /// Run a query tab on `conn` from now on (§7.3): the change applies at once and updates the
    /// cache. A tab that was on another connection has its host session closed: the next run opens
    /// one on the new connection under the same id.
    pub fn pick_query_connection(
        &mut self,
        session: DbSessionId,
        conn: DbConnId,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        open.db.queries.picker = None;
        let Some(tab) = open.db.sql_by_session(session) else {
            return;
        };
        if tab.is_running() {
            return;
        }
        let Some(address) = tab.file.clone() else {
            return;
        };
        let old = (tab.conn != conn).then_some(tab.session);
        tab.conn = conn;
        tab.unpicked = false;
        tab.notice = None;
        if old.is_some() {
            tab.database = None;
        }
        open.db.queries.connections.insert(address.clone(), conn);
        if self.workbench.open_menu == Some(crate::state::MenuId::DbSql) {
            self.workbench.open_menu = None;
        }
        if let Some(old) = old {
            self.close_db_session(project, old);
        }
        self.bus.send(Message::SetQueryConnection {
            project_id: project,
            address,
            conn: Some(conn),
        });
        cx.notify();
    }

    // ── Rename, delete, close ───────────────────────────────────────

    /// Rename a store file. Its open tab follows, and the host carries its cache entry.
    pub fn rename_query_file(&mut self, from: &str, to: &str, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        let (old, new) = (
            crate::state::db::queries_address(from),
            crate::state::db::queries_address(to),
        );
        open.db.queries.rekey(&old, &new);
        if let Some(tab) = open.db.query_tab_mut(&old) {
            tab.file = Some(new);
        }
        let (was, now) = (
            PanelKind::item(query_tab_key(from)),
            PanelKind::item(query_tab_key(to)),
        );
        if self.panels.contains_key(&was) {
            self.pending_panels.push(PanelEdit::Close(was));
            self.pending_panels.push(PanelEdit::Open(now));
        }
        self.bus.send(Message::EditQueryFile {
            project_id: project,
            path: from.to_string(),
            to: Some(to.to_string()),
        });
        cx.notify();
    }

    /// Delete a store file. Its open tab closes, and the host drops its cache entry.
    pub fn delete_query_file(&mut self, path: &str, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let address = crate::state::db::queries_address(path);
        let session = self.projects.get_mut(&project).and_then(|open| {
            open.db.queries.connections.remove(&address);
            open.db.queries.files.retain(|file| file != path);
            let at = open
                .db
                .sqls
                .iter()
                .position(|tab| tab.file.as_deref() == Some(address.as_str()))?;
            Some(open.db.sqls.remove(at).session)
        });
        if let Some(session) = session {
            self.close_db_session(project, session);
        }
        self.pending_panels
            .push(PanelEdit::Close(PanelKind::item(query_tab_key(path))));
        self.bus.send(Message::EditQueryFile {
            project_id: project,
            path: path.to_string(),
            to: None,
        });
        cx.notify();
    }

    /// A query item's tab closed: write what the store has not seen, then drop its SQL tab and
    /// its session.
    pub(crate) fn closed_query_item(&mut self, item: &ItemKey, cx: &mut Context<Self>) {
        if item.is_store_query() {
            self.panels.remove(&PanelKind::Item(item.clone()));
            cx.notify();
        }
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(address) = item.query_address() else {
            return;
        };
        let Some(session) = self
            .projects
            .get(&project)
            .and_then(|open| open.db.query_tab(&address))
            .map(|tab| tab.session)
        else {
            return;
        };
        // The editor holds what typing has not yet handed to the tab.
        let typed = self
            .projects
            .get(&project)
            .and_then(|open| open.db.query_tab(&address))
            .and_then(|tab| tab.editor.clone())
            .map(|editor| editor.read(cx).value().to_string());
        if let (Some(text), Some(tab)) = (
            typed,
            self.projects
                .get_mut(&project)
                .and_then(|open| open.db.query_tab_mut(&address)),
        ) {
            tab.text = text;
        }
        self.save_query_file(project, session);
        if let Some(open) = self.projects.get_mut(&project) {
            open.db.sqls.retain(|tab| tab.session != session);
        }
        self.close_db_session(project, session);
    }

    /// A project path moved inside Kubiq: the cache entries of the query files at or under it
    /// move along, in the window and in the host, and an open query tab follows.
    pub(crate) fn moved_project_query_path(&mut self, project: ProjectId, from: &str, to: &str) {
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        let (old, new) = (format!("files/{from}"), format!("files/{to}"));
        open.db.queries.rekey(&old, &new);
        let folder = format!("{old}/");
        for tab in &mut open.db.sqls {
            let Some(file) = tab.file.as_deref() else {
                continue;
            };
            if file == old {
                tab.file = Some(new.clone());
            } else if let Some(rest) = file.strip_prefix(&folder) {
                tab.file = Some(format!("{new}/{rest}"));
            }
        }
        self.bus.send(Message::RekeyQueryConnections {
            project_id: project,
            from: old,
            to: new,
        });
    }

    // ── The old SQL tabs ────────────────────────────────────────────

    /// Move the `DbSql` drafts of the view blob into the store, once (§7.2): one file each, named
    /// after its connection, its cache entry the draft's connection. A draft's open tab closes and
    /// the file opens as an item tab in its place. The drafts are then dropped from the blob.
    pub(super) fn migrate_db_sql_drafts(&mut self, project: ProjectId) {
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        if open.db.queries.migrated || !open.db.queries.loaded || !open.db.loaded {
            return;
        }
        open.db.queries.migrated = true;
        let drafts = std::mem::take(&mut open.prefs.db_sql_drafts);
        if drafts.is_empty() {
            return;
        }
        let mut writes = Vec::new();
        let mut opens = Vec::new();
        for draft in drafts {
            let conn = draft
                .conn
                .parse::<DbConnId>()
                .ok()
                .filter(|conn| open.db.connection(*conn).is_some());
            let stem = conn
                .and_then(|conn| open.db.connection(conn))
                .map(|c| c.config.name.clone())
                .unwrap_or_else(|| "query".to_string());
            let path = open.db.queries.free_name(&stem);
            open.db.queries.add(&path);
            let address = crate::state::db::queries_address(&path);
            if let Some(conn) = conn {
                open.db.queries.connections.insert(address.clone(), conn);
            }
            // A tab brought back from the draft before the store answered goes with it.
            if let Some(session) = db_sql_from_key(&draft.key) {
                open.db.sqls.retain(|tab| tab.session != session);
            }
            writes.push((path.clone(), address, conn, draft.text));
            let old = PanelKind::DbSql(draft.key);
            if self.panels.contains_key(&old) {
                opens.push((old, path));
            }
        }
        self.store_prefs(project);
        for (path, address, conn, text) in writes {
            self.bus.send(Message::WriteQueryFile {
                project_id: project,
                path,
                text,
                create: true,
            });
            if let Some(conn) = conn {
                self.bus.send(Message::SetQueryConnection {
                    project_id: project,
                    address,
                    conn: Some(conn),
                });
            }
        }
        for (old, path) in opens {
            self.pending_panels.push(PanelEdit::Close(old));
            self.pending_panels
                .push(PanelEdit::Open(PanelKind::item(query_tab_key(&path))));
        }
    }

    // ── Replies ─────────────────────────────────────────────────────

    /// The query store's replies. Answers with the message when it belongs to another family.
    pub(super) fn receive_queries(
        &mut self,
        message: Message,
        cx: &mut Context<Self>,
    ) -> Option<Message> {
        match message {
            Message::QueryFilesListed {
                project_id,
                files,
                connections,
            } => {
                let open = self.projects.get_mut(&project_id)?;
                open.db
                    .queries
                    .accept(files, connections.into_iter().collect());
                self.migrate_db_sql_drafts(project_id);
                cx.notify();
            }
            Message::QueryFileText {
                project_id,
                path,
                text,
            } => {
                let open = self.projects.get_mut(&project_id)?;
                let address = crate::state::db::queries_address(&path);
                let tab = open.db.query_tab_mut(&address)?;
                tab.loaded = true;
                tab.saved_text = text.clone();
                tab.text = text.clone();
                // Without a widget yet the text seeds it; with one, `build_db_sql_widgets` sets it.
                if tab.editor.is_some() {
                    tab.pending_text = Some(text);
                }
                cx.notify();
            }
            Message::QueryFileFailed {
                project_id,
                path,
                message,
            } => {
                if !self.projects.contains_key(&project_id) {
                    return None;
                }
                tracing::warn!(path = %path, "query store: {message}");
                self.toast(crate::state::settings::Status::Error, &message, cx);
            }
            other => return Some(other),
        }
        None
    }
}
