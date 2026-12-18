//! Query files (`inbox-unified-explorer` §7.2, §7.3): the query store, the query facet's SQL tab
//! behind an item tab, the connection picker and its cache, and the move of the old `DbSql`
//! drafts into the store.
//!
//! **A query file is drawn by a [`DbSqlTab`] whose `file` is its address.** The tab runs, stops and
//! explains as any SQL tab does. A store file's tab owns its editor and writes the store on the
//! draft debounce. A project file's tab shares the editor of the file's own buffer, so the file
//! saves the way every file saves.
//!
//! **The host owns the store.** It chooses the name of a new file, and a tab opens only on its
//! answer. A rename or a delete applies in the window only when the host confirms it. A save never
//! creates a file. Every window of the project gets the listings, the renames and the saved text.

use super::*;
use crate::state::FileDialog;
use crate::state::db::DbSqlTab;
use crate::state::db::queries::{
    Creating, QueryAction, QueryMenu, QueryPicker, listed_name, move_target, moved_path,
};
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

    /// Reveal the query store in the explorer: a lens that shows the Queries section comes up,
    /// and the section unfolds. The store is one flat list, so `path` only chooses the lens.
    pub fn reveal_query_file(&mut self, path: &str, cx: &mut Context<Self>) {
        let kind = PanelKind::item(query_tab_key(path));
        self.land_for(crate::state::node::RootKind::Queries, &kind, cx);
        let lens = crate::state::explorer::sections::lens_key(self.workbench.rail_mode);
        self.workbench
            .explorer_sections
            .unfold(lens, crate::state::node::RootKind::Queries);
        self.pending_panels
            .push(PanelEdit::Reveal(PanelKind::Explorer));
        cx.notify();
    }

    /// A new query, in the store (§7.2): the host creates a file named after its connection, and
    /// the tab opens on its answer. `conn` `None` leaves the tab unpicked. Returns the session the
    /// tab will have.
    pub fn new_query_file(
        &mut self,
        conn: Option<DbConnId>,
        database: Option<String>,
        text: String,
        cx: &mut Context<Self>,
    ) -> Option<DbSessionId> {
        self.new_query_file_in(String::new(), conn, database, text, cx)
    }

    /// [`Self::new_query_file`] in the store folder `folder`, empty for the top level.
    pub fn new_query_file_in(
        &mut self,
        folder: String,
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
        let session = DbSessionId::generate();
        let request = session.to_string();
        open.db.queries.creating.insert(
            request.clone(),
            Creating::Tab {
                session,
                conn,
                database: database.clone(),
                text: text.clone(),
            },
        );
        self.bus.send(Message::CreateQueryFile {
            project_id: project,
            request,
            stem,
            text,
            conn,
            database,
            folder,
        });
        Some(session)
    }

    /// The host answered a `CreateQueryFile`. A new query opens its tab on the file. A draft leaves
    /// the view blob, and its old tab is replaced by the file's. A failure keeps the draft.
    fn created_query_file(
        &mut self,
        project: ProjectId,
        request: String,
        result: Result<String, String>,
        cx: &mut Context<Self>,
    ) {
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        let Some(creating) = open.db.queries.creating.remove(&request) else {
            return;
        };
        let path = match result {
            Ok(path) => path,
            Err(message) => {
                tracing::warn!("query store: {message}");
                self.toast(crate::state::settings::Status::Error, &message, cx);
                return;
            }
        };
        let address = crate::state::db::queries_address(&path);
        if !open.db.queries.files.contains(&path) {
            open.db.queries.files.push(path.clone());
            open.db.queries.files.sort();
        }
        // The folders above the new file open, so the file shows.
        let mut at = 0;
        while let Some(slash) = path[at..].find('/') {
            open.db.queries.open.insert(path[..at + slash].to_string());
            at += slash + 1;
        }
        match creating {
            Creating::Tab {
                session,
                conn,
                database,
                text,
            } => {
                open.db.queries.remember(&address, conn, database.clone());
                let placeholder = conn
                    .or_else(|| open.db.connections.first().map(|c| c.id))
                    .unwrap_or_else(DbConnId::generate);
                let mut tab = DbSqlTab::for_file(address, conn, placeholder, text);
                tab.session = session;
                tab.database = database;
                open.db.sqls.push(tab);
                self.open_query_file(&path, cx);
            }
            Creating::Draft {
                key,
                conn,
                database,
            } => {
                open.db.queries.remember(&address, conn, database);
                open.prefs.db_sql_drafts.retain(|draft| draft.key != key);
                self.store_prefs(project);
                let old = PanelKind::DbSql(key);
                if self.panels.contains_key(&old) {
                    self.pending_panels.push(PanelEdit::Close(old));
                    self.pending_panels
                        .push(PanelEdit::Open(PanelKind::item(query_tab_key(&path))));
                }
                cx.notify();
            }
        }
    }

    /// Give every query item tab its SQL tab: each store file's, and each project query file's
    /// that is on the Query facet. Waits for the cache, so a file with an entry is never shown as
    /// unpicked. A store file's text is asked for, and its editor is read-only until it arrives.
    /// A project file waits for its buffer.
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
            let database = conn.and(open.db.queries.databases.get(&address).cloned());
            let placeholder = conn
                .or_else(|| open.db.connections.first().map(|c| c.id))
                .unwrap_or_else(DbConnId::generate);
            match item.store_query() {
                Some(path) => {
                    let mut tab = DbSqlTab::for_file(address, conn, placeholder, String::new());
                    tab.loaded = false;
                    tab.database = database;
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
                    let mut tab = DbSqlTab::for_file(address, conn, placeholder, text);
                    tab.database = database;
                    open.db.sqls.push(tab);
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

    /// Hand what the editor of the query tab at `address` holds to the tab: typing reaches the tab
    /// only when the analysis debounce runs out.
    fn take_typed_query(&mut self, project: ProjectId, address: &str, cx: &mut Context<Self>) {
        let typed = self
            .projects
            .get(&project)
            .and_then(|open| open.db.query_tab(address))
            .and_then(|tab| tab.editor.clone())
            .map(|editor| editor.read(cx).value().to_string());
        if let (Some(text), Some(tab)) = (
            typed,
            self.projects
                .get_mut(&project)
                .and_then(|open| open.db.query_tab_mut(address)),
        ) {
            tab.text = text;
        }
    }

    /// Write a store file's text, when it has arrived and differs from what the store holds. A
    /// file with a rename or a delete in flight waits for the host's answer. A project file is
    /// saved with its own buffer, so nothing goes out for it.
    pub(super) fn save_query_file(&mut self, project: ProjectId, session: DbSessionId) {
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        let editing = &open.db.queries.editing;
        let Some(tab) = open.db.sqls.iter_mut().find(|tab| tab.session == session) else {
            return;
        };
        let Some(path) = tab.store_path().map(str::to_string) else {
            return;
        };
        if !tab.loaded || tab.text == tab.saved_text || editing_under(editing, &path) {
            return;
        }
        tab.saved_text = tab.text.clone();
        let text = tab.text.clone();
        self.bus.send(Message::WriteQueryFile {
            project_id: project,
            path,
            text,
        });
    }

    /// [`Self::save_query_file`] for the tab at `address`, after its typing reaches it.
    fn flush_query_file(&mut self, project: ProjectId, address: &str, cx: &mut Context<Self>) {
        self.take_typed_query(project, address, cx);
        let session = self
            .projects
            .get(&project)
            .and_then(|open| open.db.query_tab(address))
            .map(|tab| tab.session);
        if let Some(session) = session {
            self.save_query_file(project, session);
        }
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
        let database = tab.database.clone();
        open.db
            .queries
            .remember(&address, Some(conn), database.clone());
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
            database,
        });
        cx.notify();
    }

    // ── Rename, delete, hide, close ─────────────────────────────────

    /// Rename or move a store file or folder. The window changes nothing until the host confirms
    /// it ([`Message::QueryFileEdited`]). What the tabs at or under it hold is written first, and
    /// they do not save again until the answer.
    pub fn rename_query_file(&mut self, from: &str, to: &str, cx: &mut Context<Self>) {
        self.edit_query_file(from, Some(to.to_string()), cx);
    }

    /// Ask for a store file's or folder's new name, seeded with its leaf name.
    pub fn ask_rename_query_file(
        &mut self,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let leaf = path.rsplit('/').next().unwrap_or(&path).to_string();
        self.open_file_dialog(FileDialog::QueryRename { path }, &leaf, window, cx);
    }

    /// Answer the rename question with what was typed. The new name stays in the same folder of
    /// the store. A file keeps the old extension when the typed name has none. A move to another
    /// folder is a drag, so a name with a `/` is refused.
    pub fn confirm_query_rename(&mut self, path: &str, typed: &str, cx: &mut Context<Self>) {
        let (dir, leaf) = match path.rsplit_once('/') {
            Some((dir, leaf)) => (Some(dir), leaf),
            None => (None, path),
        };
        if typed == leaf || !listed_name(typed) {
            return;
        }
        let folder = self.db(cx).is_some_and(|db| db.queries.is_folder(path));
        let name = match leaf.rsplit_once('.') {
            Some((_, ext)) if !folder && !typed.contains('.') => format!("{typed}.{ext}"),
            _ => typed.to_string(),
        };
        let to = match dir {
            Some(dir) => format!("{dir}/{name}"),
            None => name,
        };
        self.rename_query_file(path, &to, cx);
    }

    /// Ask for the name of a new store folder inside `parent`, empty for the top level.
    pub fn ask_new_query_folder(
        &mut self,
        parent: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_file_dialog(FileDialog::QueryNewFolder { parent }, "", window, cx);
    }

    /// Answer the new-folder question: the host makes the folder, and the parent opens so it
    /// shows. A name with a `/`, or one taken, sends nothing.
    pub fn confirm_query_folder(&mut self, parent: &str, typed: &str, cx: &mut Context<Self>) {
        let typed = typed.trim();
        if !listed_name(typed) {
            return;
        }
        let path = match parent {
            "" => typed.to_string(),
            parent => format!("{parent}/{typed}"),
        };
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        let queries = &mut open.db.queries;
        if queries.is_folder(&path) || queries.files.contains(&path) {
            return;
        }
        if !parent.is_empty() {
            queries.open.insert(parent.to_string());
        }
        self.bus.send(Message::CreateQueryFolder {
            project_id: project,
            path,
        });
        cx.notify();
    }

    /// Show or hide what the store folder at `path` holds.
    pub fn toggle_query_folder(&mut self, path: &str, cx: &mut Context<Self>) {
        let Some(db) = self.db_mut(cx) else {
            return;
        };
        if !db.queries.open.remove(path) {
            db.queries.open.insert(path.to_string());
        }
        cx.notify();
    }

    /// A dragged query row is over the folder `into` (empty for the top level), or over nothing.
    pub fn drag_query_over(&mut self, into: Option<String>, cx: &mut Context<Self>) {
        if let Some(db) = self.db_mut(cx)
            && db.queries.drop_onto != into
        {
            db.queries.drop_onto = into;
            cx.notify();
        }
    }

    /// A query row was dropped on the folder `into` (empty for the top level): it moves there. A
    /// drop where it is, or of a folder into itself, does nothing.
    pub fn drop_query_on(&mut self, path: &str, into: &str, cx: &mut Context<Self>) {
        self.drag_query_over(None, cx);
        if let Some(to) = move_target(path, into) {
            if let Some(db) = self.db_mut(cx)
                && !into.is_empty()
            {
                db.queries.open.insert(into.to_string());
            }
            self.rename_query_file(path, &to, cx);
        }
        cx.notify();
    }

    /// Open the Queries section's right-click menu on the store path `path`: a file, a folder
    /// (`dir`), or the top level (empty, `dir`).
    pub fn open_query_menu(
        &mut self,
        path: String,
        dir: bool,
        at: (f32, f32),
        cx: &mut Context<Self>,
    ) {
        let Some(db) = self.db_mut(cx) else {
            return;
        };
        let queries = &mut db.queries;
        queries.menu_epoch = queries.menu_epoch.wrapping_add(1);
        queries.menu = Some(QueryMenu {
            epoch: queries.menu_epoch,
            x: at.0,
            y: at.1,
            path,
            dir,
        });
        self.workbench.open_menu = Some(crate::state::MenuId::DbQuery);
        cx.notify();
    }

    /// Take the menu down with the window's own `close_menu`.
    pub(crate) fn drop_query_menu(&mut self, cx: &mut Context<Self>) {
        if let Some(db) = self.db_mut(cx) {
            db.queries.menu = None;
        }
    }

    /// The menu's own outside click. A dismiss for a menu already replaced does nothing.
    pub fn dismiss_query_menu(&mut self, epoch: u64, cx: &mut Context<Self>) {
        let gone = match self.db_mut(cx) {
            Some(db) => {
                if db
                    .queries
                    .menu
                    .as_ref()
                    .is_some_and(|menu| menu.epoch == epoch)
                {
                    db.queries.menu = None;
                }
                db.queries.menu.is_none()
            }
            None => false,
        };
        if gone && self.workbench.open_menu == Some(crate::state::MenuId::DbQuery) {
            self.workbench.open_menu = None;
        }
        cx.notify();
    }

    /// Act on the entry the menu drew at `index`, an index into [`QueryMenu::entries`].
    pub fn pick_query_action(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = self.db_mut(cx).and_then(|db| db.queries.menu.take()) else {
            return;
        };
        self.workbench.open_menu = None;
        match menu.entries().get(index) {
            Some(QueryAction::Open) => self.open_query_file(&menu.path, cx),
            Some(QueryAction::NewQuery) => {
                self.new_query_file_in(menu.path, None, None, String::new(), cx);
            }
            Some(QueryAction::NewFolder) => self.ask_new_query_folder(menu.path, window, cx),
            Some(QueryAction::Rename) => self.ask_rename_query_file(menu.path, window, cx),
            None => {}
        }
        cx.notify();
    }

    /// Delete a store file. Its tab closes when the host confirms it.
    pub fn delete_query_file(&mut self, path: &str, cx: &mut Context<Self>) {
        self.edit_query_file(path, None, cx);
    }

    fn edit_query_file(&mut self, path: &str, to: Option<String>, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        // Every tab at or under the path writes what it holds first: a folder carries its files.
        let address = crate::state::db::queries_address(path);
        let addresses: Vec<String> = self
            .projects
            .get(&project)
            .map(|open| {
                open.db
                    .sqls
                    .iter()
                    .filter_map(|tab| tab.file.clone())
                    .filter(|file| moved_path(file, &address, "").is_some())
                    .collect()
            })
            .unwrap_or_default();
        for address in addresses {
            self.flush_query_file(project, &address, cx);
        }
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        open.db.queries.editing.insert(path.to_string());
        self.bus.send(Message::EditQueryFile {
            project_id: project,
            path: path.to_string(),
            to,
        });
    }

    /// The host renamed a store file or folder, or deleted a file: every open tab at or under it
    /// follows the rename or closes, and the cache follows. Every window of the project hears it.
    fn edited_query_file(
        &mut self,
        project: ProjectId,
        path: String,
        to: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        open.db.queries.editing.remove(&path);
        let old = crate::state::db::queries_address(&path);
        let was = PanelKind::item(query_tab_key(&path));
        match to {
            Some(to) => {
                let new = crate::state::db::queries_address(&to);
                open.db.queries.rekey(&old, &new);
                open.db.queries.moved(&path, &to);
                let mut moved = Vec::new();
                for tab in &mut open.db.sqls {
                    if let Some(file) = tab.file.as_deref()
                        && let Some(file) = moved_path(file, &old, &new)
                    {
                        tab.file = Some(file.clone());
                        moved.push(file);
                    }
                }
                let panels: Vec<(String, String)> = self
                    .panels
                    .keys()
                    .filter_map(PanelKind::item_key)
                    .filter_map(|item| item.store_query())
                    .filter_map(|from| {
                        moved_path(from, &path, &to).map(|into| (from.to_string(), into))
                    })
                    .collect();
                for (from, into) in panels {
                    self.pending_panels
                        .push(PanelEdit::Close(PanelKind::item(query_tab_key(&from))));
                    self.pending_panels
                        .push(PanelEdit::Open(PanelKind::item(query_tab_key(&into))));
                }
                // Typing during the round trip goes to the new name.
                for new in moved {
                    self.flush_query_file(project, &new, cx);
                }
            }
            None => {
                open.db.queries.remember(&old, None, None);
                open.db.queries.files.retain(|file| *file != path);
                open.db.queries.folders.retain(|folder| *folder != path);
                let session = open
                    .db
                    .sqls
                    .iter()
                    .position(|tab| tab.file.as_deref() == Some(old.as_str()))
                    .map(|at| open.db.sqls.remove(at).session);
                if let Some(session) = session {
                    self.close_db_session(project, session);
                }
                if self.panels.contains_key(&was) {
                    self.pending_panels.push(PanelEdit::Close(was));
                }
            }
        }
        cx.notify();
    }

    /// Hide a query store file's tab: what it holds is written, the panel closes, and its SQL tab,
    /// its session and its results stay, so the file reopens on them.
    pub fn hide_query_item(&mut self, item: &ItemKey, cx: &mut Context<Self>) {
        if let (Some(project), Some(address)) = (self.project(cx), item.query_address()) {
            self.flush_query_file(project, &address, cx);
        }
        self.pending_panels
            .push(PanelEdit::Close(PanelKind::Item(item.clone())));
        cx.notify();
    }

    /// Close a query store file's tab from a menu or a key: its SQL tab goes, then its panel.
    pub fn close_query_item(&mut self, item: &ItemKey, cx: &mut Context<Self>) {
        self.drop_query_tab(item, cx);
        self.pending_panels
            .push(PanelEdit::Close(PanelKind::Item(item.clone())));
        cx.notify();
    }

    /// The dock closed a query item's tab (its ×): its SQL tab goes, and a store file's panel goes
    /// too.
    pub(crate) fn closed_query_item(&mut self, item: &ItemKey, cx: &mut Context<Self>) {
        if item.is_store_query() {
            self.panels.remove(&PanelKind::Item(item.clone()));
            cx.notify();
        }
        self.drop_query_tab(item, cx);
    }

    /// Write what a query tab holds and the store has not seen, then drop the SQL tab and its
    /// session.
    fn drop_query_tab(&mut self, item: &ItemKey, cx: &mut Context<Self>) {
        let (Some(project), Some(address)) = (self.project(cx), item.query_address()) else {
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
        self.flush_query_file(project, &address, cx);
        if let Some(open) = self.projects.get_mut(&project) {
            open.db.sqls.retain(|tab| tab.session != session);
        }
        self.close_db_session(project, session);
    }

    /// A project file's item tab closed. The file's own close runs first: a file with unsaved
    /// changes asks, and the file's SQL tab goes only when the close goes on.
    pub(crate) fn closed_project_item(&mut self, item: &ItemKey, cx: &mut Context<Self>) {
        // A tab that reads from another workspace goes alone. The file stays open in that
        // workspace's editor, unsaved typing included (§11).
        if item.is_foreign() {
            self.panels.remove(&PanelKind::Item(item.clone()));
            cx.notify();
            return;
        }
        self.closed_file_panel(&item.tab, cx);
        if !self.panels.contains_key(&PanelKind::Item(item.clone())) {
            self.closed_query_item(item, cx);
        }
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

    /// Move the `DbSql` drafts of the view blob into the store, once per window (§7.2): one file
    /// each, named after its connection by the host, with the draft's connection and database as
    /// its cache entry. Waits for the view blob, the connection list and the store listing. A
    /// draft stays in the blob until the host confirms its file ([`Self::created_query_file`]), so
    /// a failed create loses nothing and the next start tries again.
    pub(crate) fn migrate_db_sql_drafts(&mut self, project: ProjectId) {
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        if open.db.queries.migrated || !open.db.queries.loaded || !open.db.loaded || !open.restored
        {
            return;
        }
        open.db.queries.migrated = true;
        let mut creates = Vec::new();
        for draft in open.prefs.db_sql_drafts.clone() {
            let conn = draft
                .conn
                .parse::<DbConnId>()
                .ok()
                .filter(|conn| open.db.connection(*conn).is_some());
            let stem = conn
                .and_then(|conn| open.db.connection(conn))
                .map(|c| c.config.name.clone())
                .unwrap_or_else(|| "query".to_string());
            let database = conn.and(draft.database.clone());
            open.db.queries.creating.insert(
                draft.key.clone(),
                Creating::Draft {
                    key: draft.key.clone(),
                    conn,
                    database: database.clone(),
                },
            );
            creates.push(Message::CreateQueryFile {
                project_id: project,
                request: draft.key,
                stem,
                text: draft.text,
                conn,
                database,
                folder: String::new(),
            });
        }
        for create in creates {
            self.bus.send(create);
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
                folders,
                connections,
                databases,
            } => {
                let open = self.projects.get_mut(&project_id)?;
                open.db.queries.accept(
                    files,
                    folders,
                    connections.into_iter().collect(),
                    databases.into_iter().collect(),
                );
                self.migrate_db_sql_drafts(project_id);
                cx.notify();
            }
            Message::QueryFileCreated {
                project_id,
                request,
                result,
            } => self.created_query_file(project_id, request, result, cx),
            Message::QueryFileEdited {
                project_id,
                path,
                to,
            } => self.edited_query_file(project_id, path, to, cx),
            Message::QueryFileText {
                project_id,
                path,
                text,
            } => self.query_file_text(project_id, &path, text, cx),
            Message::QueryFileFailed {
                project_id,
                path,
                message,
            } => {
                let open = self.projects.get_mut(&project_id)?;
                tracing::warn!(path = %path, "query store: {message}");
                let address = crate::state::db::queries_address(&path);
                // A read that failed leaves the tab read-only, so no typing is lost.
                if let Some(tab) = open.db.query_tab_mut(&address)
                    && !tab.loaded
                {
                    tab.notice = Some(crate::state::db::sql::Note {
                        error: true,
                        text: format!("{message}. The editor is read-only.").into(),
                    });
                }
                // A rename or a delete that failed: every tab at or under it saves again, under its
                // old name. A folder holds back the tabs of all its files.
                if open.db.queries.editing.remove(&path) {
                    let held: Vec<String> = open
                        .db
                        .sqls
                        .iter()
                        .filter_map(|tab| tab.file.clone())
                        .filter(|file| moved_path(file, &address, "").is_some())
                        .collect();
                    for file in held {
                        self.flush_query_file(project_id, &file, cx);
                    }
                }
                self.toast(crate::state::settings::Status::Error, &message, cx);
            }
            other => return Some(other),
        }
        None
    }

    /// A store file's text: the answer to a read, or a save from this window or another. A tab
    /// that waits for its text takes it. A loaded tab takes it only when it holds no unsaved
    /// typing, so a save from another window never replaces what this one typed.
    fn query_file_text(
        &mut self,
        project: ProjectId,
        path: &str,
        text: String,
        cx: &mut Context<Self>,
    ) {
        let address = crate::state::db::queries_address(path);
        let typed = self
            .projects
            .get(&project)
            .and_then(|open| open.db.query_tab(&address))
            .and_then(|tab| tab.editor.clone())
            .map(|editor| editor.read(cx).value().to_string());
        let Some(tab) = self
            .projects
            .get_mut(&project)
            .and_then(|open| open.db.query_tab_mut(&address))
        else {
            return;
        };
        if tab.loaded {
            let clean =
                tab.text == tab.saved_text && typed.as_ref().is_none_or(|typed| *typed == tab.text);
            if !clean || text == tab.saved_text {
                return;
            }
        } else {
            tab.loaded = true;
            tab.notice = None;
        }
        tab.saved_text = text.clone();
        tab.text = text.clone();
        // Without a widget yet the text seeds it; with one, `build_db_sql_widgets` sets it.
        if tab.editor.is_some() {
            tab.pending_text = Some(text);
        }
        cx.notify();
    }
}

/// Whether the store file at `path` waits on a rename or a delete: its own, or one of a folder
/// above it.
fn editing_under(editing: &std::collections::HashSet<String>, path: &str) -> bool {
    editing.iter().any(|at| moved_path(path, at, "").is_some())
}
