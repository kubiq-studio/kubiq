//! The object stores' wire: what a gesture asks of the host, and where each reply lands.
//!
//! **Every request has one sender here**, so this is the only place a `Store*` message is built.
//! `receive_store` is the one place the replies arrive (called from `app/wire.rs`): the drivers,
//! the connections, the tree's roots and folders, the listing pages, the transfers and the ends of
//! the acts. The screens in `ui/store/` call the methods below and never reach `self.bus`.
//!
//! **A reply for a tab the user has closed is dropped by its request number**
//! ([`StoreState::accept_listing`]).

use super::*;
use crate::state::store::form::{FormText, StoreFormInputs, is_text};
use crate::state::store::{
    AfterTransfer, ListingPrompt, ListingWidgets, Load, StoreAction, StoreConnForm,
    StoreListingTab, StoreMenu, StorePreview, StoreState, Transfer, TransferState, TreeNode,
    store_key_conn, store_listing_from_key, store_preview_from_key,
};
use gpui::ClipboardItem;
use kubiq_proto::ids::{StoreConnId, StoreTransferId};
use kubiq_proto::store::{
    DriverSpec, EntryKind, ObjRef, StoreDest, StoreErrorKind, StoreFailure, StoreOp, StoreOutcome,
};

/// One text field of the connection form, with its text in it.
fn text_input(
    window: &mut Window,
    cx: &mut Context<AppState>,
    placeholder: &str,
    value: &str,
    masked: bool,
) -> Entity<InputState> {
    let placeholder = placeholder.to_string();
    let state = cx.new(|cx| {
        let state = InputState::new(window, cx).placeholder(placeholder);
        match masked {
            true => state.masked(true),
            false => state,
        }
    });
    if !value.is_empty() {
        state.update(cx, |state, cx| state.set_value(value, window, cx));
    }
    state
}

/// The name an object takes in a project folder: its last segment.
fn file_name(key: &str) -> String {
    ObjRef::new("", key).name().to_string()
}

impl AppState {
    /// The object stores of the project on screen.
    pub fn store(&self, cx: &App) -> Option<&StoreState> {
        self.open_project(cx).map(|open| &open.store)
    }

    pub fn store_mut(&mut self, cx: &App) -> Option<&mut StoreState> {
        let id = self.project(cx)?;
        self.projects.get_mut(&id).map(|open| &mut open.store)
    }

    // ── Arrival and settings ────────────────────────────────────────

    /// Ask for the drivers and the connections of a project, once each until answered.
    fn ask_store(&mut self, project: ProjectId) {
        let Some(open) = self.projects.get(&project) else {
            return;
        };
        if !open.store.drivers_loaded {
            self.bus.send(Message::StoreDrivers {
                project_id: project,
            });
        }
        if !open.store.loaded {
            self.bus.send(Message::StoreConnections {
                project_id: project,
            });
        }
    }

    /// Storage mode's `on_enter`: the drivers and the connections, once.
    pub(crate) fn ask_store_on_arrival(&mut self, cx: &mut Context<Self>) {
        if let Some(project) = self.project(cx) {
            self.ask_store(project);
        }
    }

    /// The Storage settings section's `on_show`: the section works in a project that has not
    /// opted into the mode, so nothing else will have asked.
    pub(crate) fn on_show_project_storage(&mut self, cx: &mut Context<Self>) {
        if let Some(project) = self.editing_project() {
            self.ask_store(project);
        }
        cx.notify();
    }

    /// Raise the project settings dialog open on the Storage section.
    pub fn open_store_settings(&mut self, cx: &mut Context<Self>) {
        self.open_edit_project(cx);
        let Some(settings) = self.workbench.project_settings.as_mut() else {
            return;
        };
        settings.nav = ProjectNav(ext_ids::PROJECT_STORAGE);
        self.on_show_project_storage(cx);
        cx.notify();
    }

    /// Leave the project settings for the application's Connectors section — the form's
    /// "New connection…".
    pub fn open_connectors_settings(&mut self, cx: &mut Context<Self>) {
        if !self.workbench.settings.open {
            self.toggle_settings(cx);
        }
        self.set_settings_nav(SettingsSection(ext_ids::CONNECTORS), cx);
    }

    /// Open a URL a failure carries (a consent page) in the browser.
    pub fn open_store_consent(&mut self, url: String, cx: &mut Context<Self>) {
        cx.open_url(&url);
    }

    // ── The tree ────────────────────────────────────────────────────

    /// Ask for every open node that has nothing loaded or loading.
    fn fill_store_tree(&mut self, project: ProjectId) {
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        let store = &mut open.store;
        let wanted: Vec<TreeNode> = store
            .tree
            .open
            .iter()
            .filter(|node| store.tree.wants(node))
            .cloned()
            .collect();
        for node in wanted {
            match node {
                TreeNode::Conn(conn) => {
                    store.tree.roots.insert(conn, Load::Loading);
                    self.bus.send(Message::StoreRoots {
                        project_id: project,
                        conn,
                    });
                }
                TreeNode::Root(conn, root) => {
                    let request = store.next_id();
                    let at = (conn, root.clone(), String::new());
                    store.tree.requests.insert(request, at.clone());
                    store.tree.dirs.insert(at, Load::Loading);
                    self.bus.send(Message::StoreList {
                        project_id: project,
                        conn,
                        root,
                        prefix: String::new(),
                        cursor: None,
                        request,
                    });
                }
                TreeNode::Dir(conn, root, prefix) => {
                    let request = store.next_id();
                    let at = (conn, root.clone(), prefix.clone());
                    store.tree.requests.insert(request, at.clone());
                    store.tree.dirs.insert(at, Load::Loading);
                    self.bus.send(Message::StoreList {
                        project_id: project,
                        conn,
                        root,
                        prefix,
                        cursor: None,
                        request,
                    });
                }
            }
        }
    }

    /// Open or shut a node of the tree.
    pub fn toggle_store_node(&mut self, node: TreeNode, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let wants = self
            .store_mut(cx)
            .is_some_and(|store| store.tree.toggle(&node));
        if wants {
            self.fill_store_tree(project);
        }
        cx.notify();
    }

    /// A press on a tree row: it selects. A double press opens a root or a folder as a listing tab
    /// and opens or shuts a connection.
    pub fn click_store_row(&mut self, node: TreeNode, clicks: usize, cx: &mut Context<Self>) {
        if let Some(store) = self.store_mut(cx) {
            store.tree.selected = Some(node.clone());
        }
        match (clicks >= 2, node.location()) {
            (true, Some((root, prefix))) => {
                let (root, prefix) = (root.to_string(), prefix.to_string());
                self.open_store_listing(node.conn(), &root, &prefix, cx);
            }
            (_, None) => self.toggle_store_node(node, cx),
            _ => cx.notify(),
        }
    }

    /// Raise the explorer's menu over a row.
    pub fn open_store_menu(&mut self, node: TreeNode, at: (f32, f32), cx: &mut Context<Self>) {
        let Some(store) = self.store_mut(cx) else {
            return;
        };
        store.tree.selected = Some(node.clone());
        store.menu_epoch = store.menu_epoch.wrapping_add(1);
        store.menu = Some(StoreMenu {
            epoch: store.menu_epoch,
            x: at.0,
            y: at.1,
            node,
        });
        self.workbench.open_menu = Some(MenuId::Store);
        cx.notify();
    }

    /// Take the menu down with the window's own `close_menu`.
    pub(crate) fn drop_store_menu(&mut self, cx: &mut Context<Self>) {
        if let Some(store) = self.store_mut(cx) {
            store.menu = None;
        }
    }

    /// The menu's own outside click, carrying the menu it was drawn for.
    pub fn dismiss_store_menu(&mut self, epoch: u64, cx: &mut Context<Self>) {
        let gone = match self.store_mut(cx) {
            Some(store) => {
                if store.menu.as_ref().is_some_and(|menu| menu.epoch == epoch) {
                    store.menu = None;
                }
                store.menu.is_none()
            }
            None => false,
        };
        if gone && self.workbench.open_menu == Some(MenuId::Store) {
            self.workbench.open_menu = None;
        }
        cx.notify();
    }

    /// Act on the entry the menu drew at `index`.
    pub fn pick_store_action(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(store) = self.store_mut(cx) else {
            return;
        };
        let Some(menu) = store.menu.take() else {
            return;
        };
        let writes = store.writes(menu.node.conn());
        self.workbench.open_menu = None;
        let Some(action) = menu.entries(writes).get(index).copied() else {
            cx.notify();
            return;
        };
        let node = menu.node;
        let conn = node.conn();
        match action {
            StoreAction::Open | StoreAction::NewFolder => {
                if let Some((root, prefix)) = node.location() {
                    let (root, prefix) = (root.to_string(), prefix.to_string());
                    let key = self.open_store_listing(conn, &root, &prefix, cx);
                    if action == StoreAction::NewFolder
                        && let Some(key) = key
                    {
                        self.store_prompt(&key, Some(ListingPrompt::NewFolder), window, cx);
                    }
                }
            }
            StoreAction::Refresh => {
                if let Some(open) = self.projects.get_mut(&project) {
                    open.store.tree.refresh(&node);
                }
                self.fill_store_tree(project);
                if let Some((root, _)) = node.location() {
                    let root = root.to_string();
                    self.refresh_store_listings(project, conn, &root);
                }
            }
            StoreAction::CopyPath => {
                if let Some((root, prefix)) = node.location() {
                    let path = match root.ends_with('/') {
                        true => format!("{root}{prefix}"),
                        false => format!("{root}/{prefix}"),
                    };
                    cx.write_to_clipboard(ClipboardItem::new_string(path));
                    self.toast(crate::state::settings::Status::Ok, "Path copied.", cx);
                }
            }
            StoreAction::Settings => {
                self.open_store_settings(cx);
                self.open_store_form(Some(conn), window, cx);
            }
        }
        cx.notify();
    }

    // ── Listing tabs ────────────────────────────────────────────────

    /// Open (or bring forward) the listing of a folder. Answers the tab's key.
    pub fn open_store_listing(
        &mut self,
        conn: StoreConnId,
        root: &str,
        prefix: &str,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        let project = self.project(cx)?;
        let open = self.projects.get_mut(&project)?;
        let key = match open.store.tab_at(conn, root, prefix) {
            Some(tab) => tab.key.clone(),
            None => {
                let tab = StoreListingTab::new(conn, root, prefix);
                let key = tab.key.clone();
                open.store.listings.push(tab);
                self.pending_panels
                    .push(PanelEdit::Open(PanelKind::StoreListing(key.clone())));
                self.store_list(project, &key, true);
                key
            }
        };
        self.pending_panels
            .push(PanelEdit::Reveal(PanelKind::StoreListing(key.clone())));
        cx.notify();
        Some(key)
    }

    /// A listing tab's or the preview's × (or a removal by the dock): its state goes with it. A
    /// closed preview stays closed until Preview is pressed.
    pub fn closed_store_panel(&mut self, kind: &PanelKind, cx: &mut Context<Self>) {
        let Some(key) = kind.store_key().map(str::to_string) else {
            return;
        };
        if let Some(store) = self.store_mut(cx) {
            store.listings.retain(|tab| tab.key != key);
            if store.preview.as_ref().is_some_and(|p| p.key == key) {
                store.preview = None;
                store.preview_off = true;
            }
        }
        self.panels.remove(kind);
        cx.notify();
    }

    // ── The preview ─────────────────────────────────────────────────

    /// Show an object in the preview. With `open`, a preview that is not up opens; without it, only
    /// a preview already up changes. The facts are asked for; the first bytes follow them.
    fn store_preview_show(
        &mut self,
        project: ProjectId,
        conn: StoreConnId,
        at: &ObjRef,
        open: bool,
    ) {
        let Some(store) = self.projects.get_mut(&project).map(|open| &mut open.store) else {
            return;
        };
        let key = match store.preview.as_mut() {
            Some(preview) => {
                if !preview.show(conn, &at.root, &at.key) {
                    return;
                }
                preview.key.clone()
            }
            None if open => {
                let preview = StorePreview::new(conn, &at.root, &at.key);
                let key = preview.key.clone();
                store.preview = Some(preview);
                self.pending_panels
                    .push(PanelEdit::Open(PanelKind::StorePreview(key.clone())));
                key
            }
            None => return,
        };
        self.store_preview_stat(project);
        if open {
            self.pending_panels
                .push(PanelEdit::Reveal(PanelKind::StorePreview(key)));
        }
    }

    /// Ask for the preview's facts, once for each object.
    fn store_preview_stat(&mut self, project: ProjectId) {
        let Some(preview) = self
            .projects
            .get_mut(&project)
            .and_then(|open| open.store.preview.as_mut())
            .filter(|preview| !preview.requested)
        else {
            return;
        };
        preview.requested = true;
        let (conn, at) = (preview.conn, preview.at());
        self.bus.send(Message::StoreStat {
            project_id: project,
            conn,
            at,
        });
    }

    /// A listing's Preview: open the preview on the single selected object.
    pub fn store_open_preview(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(store) = self.store_mut(cx) else {
            return;
        };
        store.preview_off = false;
        let Some((conn, at)) = store
            .listing(key)
            .and_then(|tab| tab.single_object().map(|at| (tab.conn, at)))
        else {
            return;
        };
        self.store_preview_show(project, conn, &at, true);
        cx.notify();
    }

    // ── Drag and drop ───────────────────────────────────────────────

    /// A project file dropped on a listing: upload it into the folder on screen. A folder is not
    /// uploaded.
    pub fn store_drop_upload(&mut self, key: &str, path: String, cx: &mut Context<Self>) {
        use crate::state::settings::Status;
        let Some(project) = self.project(cx) else {
            return;
        };
        let writes = self
            .store(cx)
            .and_then(|store| store.listing(key).map(|tab| store.writes(tab.conn)))
            .unwrap_or(false);
        if !writes {
            return;
        }
        let is_dir = self
            .explorer(cx)
            .is_some_and(|explorer| explorer.target_dir(&path) == path);
        if is_dir {
            self.toast(Status::Warning, "Folder not uploaded: drop files.", cx);
            return;
        }
        self.store_put_files(project, key, vec![path]);
        cx.notify();
    }

    /// Objects dropped from a listing on a project folder (`folder` project-relative, empty for
    /// the project root): download each into it.
    pub fn store_drop_download(
        &mut self,
        conn: StoreConnId,
        root: String,
        keys: Vec<String>,
        folder: String,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.project(cx) else {
            return;
        };
        if let Some(open) = self.open_project_mut(cx) {
            open.explorer.drop_onto = None;
        }
        let refs = keys
            .into_iter()
            .map(|key| ObjRef::new(root.clone(), key))
            .collect();
        self.store_get_into(project, conn, refs, &folder);
        cx.notify();
    }

    /// Ask for a page of a tab: the first (`reset`), or the next while a cursor remains.
    fn store_list(&mut self, project: ProjectId, key: &str, reset: bool) {
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        let request = open.store.next_id();
        let Some(tab) = open.store.listing_mut(key) else {
            return;
        };
        let cursor = match reset {
            true => None,
            false => match tab.cursor.clone() {
                Some(cursor) => Some(cursor),
                None => return,
            },
        };
        tab.begin(request, reset);
        let (conn, root, prefix) = (tab.conn, tab.root.clone(), tab.list_prefix());
        self.bus.send(Message::StoreList {
            project_id: project,
            conn,
            root,
            prefix,
            cursor,
            request,
        });
    }

    /// List every tab of a root again: something in it changed.
    fn refresh_store_listings(&mut self, project: ProjectId, conn: StoreConnId, root: &str) {
        let keys: Vec<String> = self
            .projects
            .get(&project)
            .map(|open| {
                open.store
                    .listings
                    .iter()
                    .filter(|tab| tab.conn == conn && tab.root == root)
                    .map(|tab| tab.key.clone())
                    .collect()
            })
            .unwrap_or_default();
        for key in keys {
            self.store_list(project, &key, true);
        }
    }

    /// Run `edit` on a tab of the project on screen, then list it again from the top when it
    /// answers `true`.
    fn store_tab_step(
        &mut self,
        key: &str,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut StoreListingTab) -> bool,
    ) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let moved = self
            .store_mut(cx)
            .and_then(|store| store.listing_mut(key))
            .is_some_and(edit);
        if moved {
            self.clear_store_filter_field(key, cx);
            self.store_list(project, key, true);
        }
        cx.notify();
    }

    /// Empty a tab's filter field in the next `render`: the folder it filtered is left.
    fn clear_store_filter_field(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(tab) = self.store_mut(cx).and_then(|store| store.listing_mut(key)) {
            tab.clear_filter = true;
        }
    }

    pub fn store_enter(&mut self, key: &str, prefix: String, cx: &mut Context<Self>) {
        self.store_tab_step(key, cx, |tab| {
            tab.enter(&prefix);
            true
        });
    }

    pub fn store_up(&mut self, key: &str, cx: &mut Context<Self>) {
        self.store_tab_step(key, cx, StoreListingTab::up);
    }

    pub fn store_back(&mut self, key: &str, cx: &mut Context<Self>) {
        self.store_tab_step(key, cx, StoreListingTab::go_back);
    }

    pub fn store_forward(&mut self, key: &str, cx: &mut Context<Self>) {
        self.store_tab_step(key, cx, StoreListingTab::go_forward);
    }

    pub fn store_refresh(&mut self, key: &str, cx: &mut Context<Self>) {
        self.store_tab_step(key, cx, |tab| {
            tab.notice = None;
            true
        });
    }

    pub fn store_load_more(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(project) = self.project(cx) {
            self.store_list(project, key, false);
        }
        cx.notify();
    }

    /// The filter field's Enter: list `prefix + filter` from the top.
    fn store_apply_filter(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let value = self
            .store(cx)
            .and_then(|store| store.listing(key))
            .and_then(|tab| tab.widgets.as_ref())
            .map(|widgets| widgets.filter.read(cx).value().to_string());
        let Some(value) = value else {
            return;
        };
        if let Some(tab) = self.store_mut(cx).and_then(|store| store.listing_mut(key)) {
            tab.filter = value;
        }
        self.store_list(project, key, true);
        cx.notify();
    }

    /// A press on an entry. A double press on a folder walks into it, and on an object opens it.
    /// A single object selected alone asks for its facts.
    pub fn click_store_entry(
        &mut self,
        key: &str,
        entry: String,
        clicks: usize,
        additive: bool,
        range: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(tab) = self.store_mut(cx).and_then(|store| store.listing_mut(key)) else {
            return;
        };
        let kind = tab.entries.iter().find(|e| e.key == entry).map(|e| e.kind);
        if clicks >= 2 && kind == Some(EntryKind::Dir) {
            self.store_enter(key, entry, cx);
            return;
        }
        tab.click(&entry, additive, range);
        if clicks >= 2 {
            self.store_open_selected(key, cx);
            return;
        }
        let single = tab.single_object();
        let conn = tab.conn;
        match single {
            Some(at) if tab.meta.as_ref().is_none_or(|(k, _)| *k != at.key) => {
                tab.meta = Some((at.key.clone(), None));
                // The preview's own `StoreStat` answers the tab's metadata line too.
                let open = self
                    .store(cx)
                    .is_some_and(|store| !store.preview_off || store.preview.is_some());
                self.store_preview_show(project, conn, &at, open);
                let previewed = self
                    .store(cx)
                    .and_then(|store| store.preview.as_ref())
                    .filter(|preview| preview.is_of(conn, &at))
                    .map(|preview| preview.meta.clone());
                if let Some(Some(meta)) = &previewed
                    && let Some(tab) = self.store_mut(cx).and_then(|store| store.listing_mut(key))
                {
                    tab.meta = Some((at.key.clone(), Some(meta.clone())));
                }
                if previewed.is_none() {
                    self.bus.send(Message::StoreStat {
                        project_id: project,
                        conn,
                        at,
                    });
                }
            }
            Some(_) => {}
            None => tab.meta = None,
        }
        cx.notify();
    }

    /// Raise or take down a tab's in-place question. New folder empties and focuses its field.
    pub fn store_prompt(
        &mut self,
        key: &str,
        prompt: Option<ListingPrompt>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let field = self.store_mut(cx).and_then(|store| {
            let tab = store.listing_mut(key)?;
            tab.prompt = prompt.clone();
            tab.widgets.as_ref().map(|widgets| widgets.folder.clone())
        });
        if prompt == Some(ListingPrompt::NewFolder)
            && let Some(field) = field
        {
            field.update(cx, |state, cx| {
                state.set_value("", window, cx);
                state.focus(window, cx);
            });
        }
        cx.notify();
    }

    /// New folder, answered: make `prefix + name/`.
    pub fn store_mkdir_confirm(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(tab) = self.store_mut(cx).and_then(|store| store.listing_mut(key)) else {
            return;
        };
        let name = tab
            .widgets
            .as_ref()
            .map(|widgets| widgets.folder.read(cx).value().trim().to_string())
            .unwrap_or_default();
        let name = name.trim_matches('/');
        if name.is_empty() {
            return;
        }
        tab.prompt = None;
        let at = ObjRef::new(tab.root.clone(), format!("{}{name}/", tab.prefix));
        let conn = tab.conn;
        self.bus.send(Message::StoreMkdir {
            project_id: project,
            conn,
            at,
        });
        cx.notify();
    }

    /// Delete, answered: the selection goes, in order.
    pub fn store_delete_confirm(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(tab) = self.store_mut(cx).and_then(|store| store.listing_mut(key)) else {
            return;
        };
        tab.prompt = None;
        let at = tab.selected_refs();
        let conn = tab.conn;
        if !at.is_empty() {
            self.bus.send(Message::StoreDelete {
                project_id: project,
                conn,
                at,
            });
        }
        cx.notify();
    }

    /// Get link, answered with a lifetime: the URL comes back in `StoreDone`.
    pub fn store_presign(&mut self, key: &str, ttl_secs: u64, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(tab) = self.store_mut(cx).and_then(|store| store.listing_mut(key)) else {
            return;
        };
        tab.prompt = None;
        let (at, conn) = (tab.single_object(), tab.conn);
        if let Some(at) = at {
            self.bus.send(Message::StorePresign {
                project_id: project,
                conn,
                at,
                ttl_secs,
            });
        }
        cx.notify();
    }

    /// Start one download and show it on the strip.
    fn store_get(
        &mut self,
        project: ProjectId,
        conn: StoreConnId,
        at: ObjRef,
        dest: StoreDest,
        after: AfterTransfer,
    ) {
        let transfer = StoreTransferId::generate();
        if let Some(open) = self.projects.get_mut(&project) {
            open.store.transfers.push(Transfer {
                id: transfer,
                conn,
                label: at.name().to_string(),
                upload: false,
                done: 0,
                total: None,
                state: TransferState::Running,
                after,
            });
        }
        self.bus.send(Message::StoreGet {
            project_id: project,
            conn,
            at,
            dest,
            transfer,
        });
    }

    /// Open: download the selected objects (or the preview's object) as temporary copies and open
    /// each in the IDE. A save does not upload the copy back.
    pub fn store_open_selected(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some((conn, refs)) = self.store(cx).and_then(|store| store.objects_of(key)) else {
            return;
        };
        for at in refs {
            self.store_get(project, conn, at, StoreDest::Temp, AfterTransfer::Open);
        }
        cx.notify();
    }

    /// Upload: pick project files for the folder on screen.
    pub fn store_upload(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let forest = self
            .explorer(cx)
            .map(|explorer| crate::state::file_picker::forest_from_explorer(&explorer.root))
            .unwrap_or_default();
        if forest.is_empty() {
            return;
        }
        if let Some(store) = self.store_mut(cx) {
            store.picking = Some(key.to_string());
        }
        let request = crate::state::file_picker::PickerRequest::new(
            PickerOwner::StoreUpload,
            "Pick the project files to upload",
        )
        .kind(PickKind::Files);
        self.open_file_picker(request, forest, PickerView::Tree, window, cx);
    }

    /// The upload picker's answer: one `StorePut` for each file, into the tab's folder.
    pub(super) fn store_upload_picked(&mut self, picked: Vec<String>, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(key) = self.store_mut(cx).and_then(|store| store.picking.take()) else {
            return;
        };
        self.store_put_files(project, &key, picked);
        cx.notify();
    }

    /// One `StorePut` for each project file, into the folder the tab with `key` shows. Each shows
    /// on the strip, and the tab lists again when it ends.
    fn store_put_files(&mut self, project: ProjectId, key: &str, files: Vec<String>) {
        let Some(tab) = self
            .projects
            .get(&project)
            .and_then(|open| open.store.listing(key))
        else {
            return;
        };
        let (conn, root, prefix) = (tab.conn, tab.root.clone(), tab.prefix.clone());
        for src in files {
            let name = src.rsplit('/').next().unwrap_or(&src).to_string();
            let at = ObjRef::new(root.clone(), format!("{prefix}{name}"));
            let transfer = StoreTransferId::generate();
            if let Some(open) = self.projects.get_mut(&project) {
                open.store.transfers.push(Transfer {
                    id: transfer,
                    conn,
                    label: name,
                    upload: true,
                    done: 0,
                    total: None,
                    state: TransferState::Running,
                    after: AfterTransfer::Refresh(key.to_string()),
                });
            }
            self.bus.send(Message::StorePut {
                project_id: project,
                conn,
                at,
                src,
                transfer,
            });
        }
    }

    /// Download: pick the project folder the selection goes into.
    pub fn store_download(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let forest = self
            .explorer(cx)
            .map(|explorer| crate::state::file_picker::forest_from_explorer(&explorer.root))
            .unwrap_or_default();
        // A project with no listed folder downloads into its root.
        if forest.is_empty() {
            if let Some(store) = self.store_mut(cx) {
                store.picking = Some(key.to_string());
            }
            self.store_download_into("", cx);
            return;
        }
        if let Some(store) = self.store_mut(cx) {
            store.picking = Some(key.to_string());
        }
        let request = crate::state::file_picker::PickerRequest::new(
            PickerOwner::StoreDownload,
            "Pick the project folder to download into",
        )
        .kind(PickKind::Folders)
        .count(crate::state::file_picker::PickerCount::Single);
        self.open_file_picker(request, forest, PickerView::Tree, window, cx);
    }

    /// The download picker's answer: one `StoreGet` for each selected object, into `folder`
    /// (project-relative, empty for the project root).
    pub(super) fn store_download_into(&mut self, folder: &str, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(key) = self.store_mut(cx).and_then(|store| store.picking.take()) else {
            return;
        };
        let Some((conn, refs)) = self.store(cx).and_then(|store| store.objects_of(&key)) else {
            return;
        };
        self.store_get_into(project, conn, refs, folder);
        cx.notify();
    }

    /// One `StoreGet` for each object, into the project folder `folder` (empty for the root).
    fn store_get_into(
        &mut self,
        project: ProjectId,
        conn: StoreConnId,
        refs: Vec<ObjRef>,
        folder: &str,
    ) {
        let folder = folder.trim_end_matches('/');
        for at in refs {
            let name = file_name(&at.key);
            let rel = match folder.is_empty() {
                true => name,
                false => format!("{folder}/{name}"),
            };
            self.store_get(
                project,
                conn,
                at,
                StoreDest::Project(rel),
                AfterTransfer::Nothing,
            );
        }
    }

    /// Stop a transfer. Its `StoreDone` takes it off the strip.
    pub fn store_cancel(&mut self, transfer: StoreTransferId, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        if let Some(t) = self
            .store_mut(cx)
            .and_then(|store| store.transfers.iter_mut().find(|t| t.id == transfer))
        {
            t.state = TransferState::Cancelling;
        }
        self.bus.send(Message::StoreCancel {
            project_id: project,
            transfer,
        });
        cx.notify();
    }

    // ── Widgets ─────────────────────────────────────────────────────

    /// Build what the listing tabs need a `Window` for, put back the tabs a saved layout names, and
    /// ask for the first page of every tab that has not asked since the connections arrived.
    pub(super) fn build_store_widgets(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let clears: Vec<Entity<InputState>> = self
            .projects
            .get_mut(&project)
            .map(|open| {
                open.store
                    .listings
                    .iter_mut()
                    .filter(|tab| tab.clear_filter)
                    .filter_map(|tab| {
                        tab.clear_filter = false;
                        tab.widgets.as_ref().map(|widgets| widgets.filter.clone())
                    })
                    .collect()
            })
            .unwrap_or_default();
        for field in clears {
            field.update(cx, |state, cx| state.set_value("", window, cx));
        }
        self.restore_store_listings(project);
        let Some(open) = self.projects.get(&project) else {
            return;
        };
        let unbuilt: Vec<String> = open
            .store
            .listings
            .iter()
            .filter(|tab| tab.widgets.is_none())
            .map(|tab| tab.key.clone())
            .collect();
        for key in unbuilt {
            let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter by prefix"));
            let folder = cx.new(|cx| InputState::new(window, cx).placeholder("Folder name"));
            let mut subscriptions = Vec::new();
            let tab_key = key.clone();
            subscriptions.push(cx.subscribe_in(
                &filter,
                window,
                move |this, _, event: &InputEvent, _, cx| {
                    if let InputEvent::PressEnter { .. } = event {
                        this.store_apply_filter(&tab_key, cx);
                    }
                },
            ));
            let tab_key = key.clone();
            subscriptions.push(cx.subscribe_in(
                &folder,
                window,
                move |this, _, event: &InputEvent, _, cx| {
                    if let InputEvent::PressEnter { .. } = event {
                        this.store_mkdir_confirm(&tab_key, cx);
                    }
                },
            ));
            if let Some(tab) = self
                .projects
                .get_mut(&project)
                .and_then(|open| open.store.listing_mut(&key))
            {
                tab.widgets = Some(ListingWidgets {
                    filter,
                    folder,
                    _subscriptions: subscriptions,
                });
            }
        }
        let due: Vec<String> = self
            .projects
            .get(&project)
            .map(|open| {
                open.store
                    .listings
                    .iter()
                    .filter(|tab| {
                        !tab.requested
                            && open.store.loaded
                            && open.store.connection(tab.conn).is_some()
                    })
                    .map(|tab| tab.key.clone())
                    .collect()
            })
            .unwrap_or_default();
        for key in due {
            self.store_list(project, &key, true);
        }
        let preview_due = self.projects.get(&project).is_some_and(|open| {
            open.store.loaded
                && open
                    .store
                    .preview
                    .as_ref()
                    .is_some_and(|p| !p.requested && open.store.connection(p.conn).is_some())
        });
        if preview_due {
            self.store_preview_stat(project);
        }
    }

    /// The listing tabs a saved layout names and the window does not hold: each is rebuilt from its
    /// key once the connections are known, like a restored object tab.
    fn restore_store_listings(&mut self, project: ProjectId) {
        let Some(open) = self.projects.get(&project) else {
            return;
        };
        if !open.store.loaded {
            return;
        }
        let restored: Vec<(StoreConnId, String, String)> = self
            .panels
            .keys()
            .filter_map(|kind| match kind {
                PanelKind::StoreListing(key) if !open.store.holds_tab(key) => {
                    store_listing_from_key(key)
                }
                _ => None,
            })
            .filter(|(conn, _, _)| open.store.connection(*conn).is_some())
            .collect();
        // The preview a saved layout names, on the object it opened with.
        let preview = match open.store.preview {
            Some(_) => None,
            None => self.panels.keys().find_map(|kind| match kind {
                PanelKind::StorePreview(key) => store_preview_from_key(key)
                    .filter(|(conn, _, _)| open.store.connection(*conn).is_some()),
                _ => None,
            }),
        };
        if let Some(open) = self.projects.get_mut(&project) {
            for (conn, root, prefix) in restored {
                open.store
                    .listings
                    .push(StoreListingTab::new(conn, &root, &prefix));
            }
            if let Some((conn, root, obj)) = preview {
                open.store.preview = Some(StorePreview::new(conn, &root, &obj));
            }
        }
    }

    // ── Replies ─────────────────────────────────────────────────────

    /// The store family's replies. Every arm is guarded on the project still being held.
    ///
    /// Answers with the message when it belongs to another family.
    pub(super) fn receive_store(
        &mut self,
        message: Message,
        cx: &mut Context<Self>,
    ) -> Option<Message> {
        match message {
            Message::StoreDriversListed {
                project_id,
                drivers,
            } => {
                let open = self.projects.get_mut(&project_id)?;
                open.store.drivers = drivers;
                open.store.drivers_loaded = true;
                cx.notify();
            }
            Message::StoreConnectionsListed { project_id, conns } => {
                let open = self.projects.get_mut(&project_id)?;
                open.store.accept_connections(conns);
                let gone: Vec<PanelKind> = self
                    .panels
                    .keys()
                    .filter(|kind| {
                        kind.store_key().is_some_and(|key| {
                            store_key_conn(key).is_some_and(|conn| {
                                self.projects
                                    .get(&project_id)
                                    .is_some_and(|open| open.store.connection(conn).is_none())
                            })
                        })
                    })
                    .cloned()
                    .collect();
                for kind in gone {
                    self.pending_panels.push(PanelEdit::Close(kind));
                }
                self.fill_store_tree(project_id);
                cx.notify();
            }
            Message::StoreTested {
                project_id,
                probe,
                result,
            } => {
                let open = self.projects.get_mut(&project_id)?;
                open.store.probes.insert(probe, Some(result));
                cx.notify();
            }
            Message::StoreRootsListed {
                project_id,
                conn,
                result,
            } => {
                let open = self.projects.get_mut(&project_id)?;
                let tree = &mut open.store.tree;
                // A connection with one root (SFTP's `/`) opens it at once.
                if let Ok([only]) = result.as_deref() {
                    tree.open.insert(TreeNode::Root(conn, only.name.clone()));
                }
                let load = match result {
                    Ok(roots) => Load::Loaded(roots),
                    Err(failure) => Load::Failed(failure),
                };
                tree.roots.insert(conn, load);
                self.fill_store_tree(project_id);
                cx.notify();
            }
            Message::StoreListed {
                project_id,
                request,
                result,
                ..
            } => {
                let open = self.projects.get_mut(&project_id)?;
                if open.store.accept_listing(request, result) {
                    cx.notify();
                }
            }
            Message::StoreStated {
                project_id,
                conn,
                at,
                result,
            } => {
                let open = self.projects.get_mut(&project_id)?;
                for tab in open
                    .store
                    .listings
                    .iter_mut()
                    .filter(|tab| tab.conn == conn && tab.root == at.root)
                {
                    if let Some((key, facts)) = tab.meta.as_mut()
                        && *key == at.key
                    {
                        *facts = Some(result.clone());
                    }
                }
                let read = open
                    .store
                    .preview
                    .as_mut()
                    .filter(|preview| preview.is_of(conn, &at))
                    .and_then(|preview| preview.accept_meta(result));
                if let Some(len) = read {
                    self.bus.send(Message::StoreRead {
                        project_id,
                        conn,
                        at,
                        len,
                    });
                }
                cx.notify();
            }
            Message::StoreReadDone {
                project_id,
                conn,
                at,
                result,
            } => {
                let open = self.projects.get_mut(&project_id)?;
                if let Some(preview) = open
                    .store
                    .preview
                    .as_mut()
                    .filter(|preview| preview.is_of(conn, &at))
                {
                    preview.accept_head(result.map(|head| (head.bytes, head.truncated)));
                    cx.notify();
                }
            }
            Message::StoreTransfer {
                project_id,
                transfer,
                done,
                total,
            } => {
                let open = self.projects.get_mut(&project_id)?;
                if open.store.progress(transfer, done, total) {
                    cx.notify();
                }
            }
            Message::StoreDone {
                project_id,
                conn,
                op,
                result,
            } => self.on_store_done(project_id, conn, *op, result, cx),
            other => return Some(other),
        }
        None
    }

    /// The end of an act.
    fn on_store_done(
        &mut self,
        project: ProjectId,
        conn: StoreConnId,
        op: StoreOp,
        result: Result<StoreOutcome, StoreFailure>,
        cx: &mut Context<Self>,
    ) {
        use crate::state::settings::Status;
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        let (root, transfer) = match &op {
            StoreOp::Get { at, transfer } | StoreOp::Put { at, transfer } => {
                (at.root.clone(), Some(*transfer))
            }
            StoreOp::Delete { at } => {
                (at.first().map(|a| a.root.clone()).unwrap_or_default(), None)
            }
            StoreOp::Copy { to, .. } => (to.root.clone(), None),
            StoreOp::Mkdir { at } | StoreOp::Presign { at } => (at.root.clone(), None),
        };
        let finished = transfer.and_then(|id| open.store.finish(id));
        let failure = match result {
            Ok(outcome) => {
                match (&op, outcome) {
                    (StoreOp::Get { .. }, StoreOutcome::Downloaded { rel_path, .. }) => {
                        match finished.map(|t| t.after) {
                            Some(AfterTransfer::Open) => self.select_file(rel_path, cx),
                            _ => self.toast(Status::Ok, &format!("Downloaded {rel_path}."), cx),
                        }
                    }
                    (StoreOp::Presign { .. }, StoreOutcome::Url(url)) => {
                        cx.write_to_clipboard(ClipboardItem::new_string(url));
                        self.toast(Status::Ok, "Link copied.", cx);
                    }
                    (StoreOp::Put { at, .. }, _) => {
                        self.toast(Status::Ok, &format!("Uploaded {}.", at.name()), cx);
                        self.after_store_write(project, conn, &root);
                    }
                    (StoreOp::Delete { at }, _) => {
                        self.toast(Status::Ok, &format!("Deleted {}.", at.len()), cx);
                        self.after_store_write(project, conn, &root);
                    }
                    (StoreOp::Mkdir { .. } | StoreOp::Copy { .. }, _) => {
                        self.after_store_write(project, conn, &root);
                    }
                    _ => {}
                }
                None
            }
            Err(failure) if failure.kind == StoreErrorKind::Cancelled => {
                self.toast(Status::Warning, "Transfer cancelled.", cx);
                None
            }
            Err(failure) => Some(failure),
        };
        if let Some(failure) = failure {
            self.toast(
                Status::Error,
                &crate::ui::kit::plain_error(&failure.message),
                cx,
            );
            if let Some(open) = self.projects.get_mut(&project) {
                for tab in open
                    .store
                    .listings
                    .iter_mut()
                    .filter(|tab| tab.conn == conn && tab.root == root)
                {
                    tab.notice = Some(failure.clone());
                }
            }
        }
        cx.notify();
    }

    /// A write changed a root: its tabs and its tree folders list again.
    fn after_store_write(&mut self, project: ProjectId, conn: StoreConnId, root: &str) {
        if let Some(open) = self.projects.get_mut(&project) {
            open.store
                .tree
                .refresh(&TreeNode::Root(conn, root.to_string()));
        }
        self.fill_store_tree(project);
        self.refresh_store_listings(project, conn, root);
    }

    // ── The connection form ─────────────────────────────────────────

    /// The inputs for a driver's form, the name kept.
    fn store_form_inputs(
        &mut self,
        form: &StoreConnForm,
        driver: &DriverSpec,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> StoreFormInputs {
        let text = form.text(driver);
        let fields = driver
            .fields
            .iter()
            .filter(|field| is_text(&field.kind))
            .map(|field| {
                let placeholder = field.default.clone().unwrap_or_else(|| field.label.clone());
                let value = text.fields.get(&field.key).cloned().unwrap_or_default();
                (
                    field.key.clone(),
                    text_input(window, cx, &placeholder, &value, false),
                )
            })
            .collect();
        let mut secrets = std::collections::BTreeMap::new();
        for option in &driver.auth {
            if let kubiq_proto::store::AuthKind::Secret { parts } = &option.kind {
                for part in parts {
                    if !secrets.contains_key(&part.key) {
                        let input = text_input(window, cx, &part.label, "", part.masked);
                        secrets.insert(part.key.clone(), input);
                    }
                }
            }
        }
        StoreFormInputs {
            name: text_input(window, cx, "Name", name, false),
            fields,
            secrets,
        }
    }

    /// Raise the connection form: on the first driver for a new connection, from the saved one for
    /// an edit.
    pub fn open_store_form(
        &mut self,
        conn: Option<StoreConnId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(store) = self.store(cx) else {
            return;
        };
        let saved = conn.and_then(|id| store.connection(id)).cloned();
        let (mut form, name) = match &saved {
            Some(info) => (StoreConnForm::editing(info), info.conn.name.clone()),
            None => {
                let Some(driver) = store.drivers.first() else {
                    return;
                };
                (
                    StoreConnForm::new(StoreConnId::generate(), driver),
                    String::new(),
                )
            }
        };
        let driver = store.driver(&form.driver).cloned();
        let inputs = match &driver {
            Some(driver) => self.store_form_inputs(&form, driver, &name, window, cx),
            None => StoreFormInputs {
                name: text_input(window, cx, "Name", &name, false),
                fields: Default::default(),
                secrets: Default::default(),
            },
        };
        form.inputs = Some(inputs);
        self.workbench.open_menu = None;
        let snapshot = form.values(cx);
        if let Some(store) = self.store_mut(cx) {
            store.form = Some(form);
        }
        self.detail_begin(snapshot);
        cx.notify();
    }

    /// Take the form down with nothing saved.
    pub fn close_store_form(&mut self, cx: &mut Context<Self>) {
        if let Some(store) = self.store_mut(cx) {
            store.form = None;
        }
        self.detail_keep(cx);
    }

    /// What the form holds now (the leave guard).
    pub fn store_form_values(&self, cx: &App) -> Vec<String> {
        self.store(cx)
            .and_then(|store| store.form.as_ref())
            .map(|form| form.values(cx))
            .unwrap_or_default()
    }

    /// Flip a flag or set a value of the form that is not a text input.
    pub fn edit_store_form(
        &mut self,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut StoreConnForm),
    ) {
        if let Some(form) = self.store_mut(cx).and_then(|store| store.form.as_mut()) {
            edit(form);
            form.error = None;
        }
        cx.notify();
    }

    /// Choose the driver: its fields replace the old ones, the name stays.
    pub fn pick_store_form_driver(
        &mut self,
        driver: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(store) = self.store(cx) else {
            return;
        };
        let Some(spec) = store.driver(&driver).cloned() else {
            return;
        };
        let Some(form) = store.form.as_ref() else {
            return;
        };
        if form.driver == driver {
            return;
        }
        let name = form
            .inputs
            .as_ref()
            .map(|inputs| inputs.name.read(cx).value().to_string())
            .unwrap_or_default();
        let mut next = StoreConnForm::new(form.id, &spec);
        next.is_new = form.is_new;
        next.read_only = form.read_only;
        next.agent = form.agent;
        let inputs = self.store_form_inputs(&next, &spec, &name, window, cx);
        next.inputs = Some(inputs);
        if let Some(store) = self.store_mut(cx) {
            store.form = Some(next);
        }
        cx.notify();
    }

    /// The form's text fields, read off their inputs.
    fn read_store_form(&self, cx: &App) -> Option<FormText> {
        let inputs = self.store(cx)?.form.as_ref()?.inputs.clone()?;
        let get = |input: &Entity<InputState>| input.read(cx).value().to_string();
        Some(FormText {
            name: get(&inputs.name),
            fields: inputs
                .fields
                .iter()
                .map(|(key, input)| (key.clone(), get(input)))
                .collect(),
            secrets: inputs
                .secrets
                .iter()
                .map(|(key, input)| (key.clone(), get(input)))
                .collect(),
        })
    }

    /// Fold the form into what Save and Test send, or say on the form why not.
    fn collect_store_form(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<(
        kubiq_proto::store::StoreConnection,
        kubiq_proto::store::SecretParts,
    )> {
        let text = self.read_store_form(cx)?;
        let store = self.store_mut(cx)?;
        let driver = store
            .form
            .as_ref()
            .and_then(|form| store.drivers.iter().find(|d| d.id == form.driver))
            .cloned();
        let form = store.form.as_mut()?;
        let Some(driver) = driver else {
            form.error = Some("The driver is not available on this host.".into());
            return None;
        };
        match form.collect(&driver, &text) {
            Ok(conn) => {
                form.error = None;
                Some((conn, form.secret_parts(&driver, &text)))
            }
            Err(error) => {
                form.error = Some(error);
                None
            }
        }
    }

    /// Try the form's connection without saving it.
    pub fn test_store_form(&mut self, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some((conn, secrets)) = self.collect_store_form(cx) else {
            cx.notify();
            return;
        };
        let Some(store) = self.store_mut(cx) else {
            return;
        };
        let probe = store.next_id();
        store.probes.insert(probe, None);
        if let Some(form) = store.form.as_mut() {
            form.probe = Some(probe);
        }
        self.bus.send(Message::TestStoreConnection {
            project_id: project,
            probe,
            conn: Box::new(conn),
            secrets,
        });
        cx.notify();
    }

    /// Test a saved connection from its row, with the parts the host holds.
    pub fn test_store_row(&mut self, conn: StoreConnId, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(store) = self.store_mut(cx) else {
            return;
        };
        let Some(saved) = store.connection(conn).map(|info| info.conn.clone()) else {
            return;
        };
        let probe = store.next_id();
        store.probes.insert(probe, None);
        store.row_tests.insert(conn, probe);
        self.bus.send(Message::TestStoreConnection {
            project_id: project,
            probe,
            conn: Box::new(saved),
            secrets: None,
        });
        cx.notify();
    }

    /// Save the form. A refusal is said on the form; an accepted one closes it, and the host
    /// answers every window with the list.
    pub fn save_store_form(&mut self, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some((conn, secrets)) = self.collect_store_form(cx) else {
            cx.notify();
            return;
        };
        if let Some(store) = self.store_mut(cx) {
            store.form = None;
            store.tree.reset(conn.id);
        }
        self.bus.send(Message::SaveStoreConnection {
            project_id: project,
            conn: Box::new(conn),
            secrets,
        });
        self.detail_keep(cx);
        cx.notify();
    }

    /// The footer's Delete, confirmed.
    pub fn delete_store_form_connection(&mut self, conn: StoreConnId, cx: &mut Context<Self>) {
        if let Some(project) = self.project(cx) {
            self.bus.send(Message::DeleteStoreConnection {
                project_id: project,
                id: conn,
            });
        }
        self.close_store_form(cx);
    }
}
