//! A project's object stores as the window holds them: the drivers the host offers, the saved
//! connections, the Storage explorer's tree, the listing tabs open over them, the transfers in
//! flight and the connection form.
//!
//! **State only.** Nothing here renders, sends a message or names a driver. A driver is a
//! [`DriverSpec`] the host listed, and every screen branches on its `caps`, its `FieldKind`s and its
//! `AuthKind`s, never on its id.
//!
//! **A request is a number.** The tree and the listing tabs share one counter. A `StoreListed` whose
//! `request` is neither a tree request nor the latest request of a tab is stale and is dropped
//! ([`StoreState::accept_listing`]).

use std::collections::{BTreeSet, HashMap, HashSet};

use gpui::{Entity, Subscription};
use gpui_component::input::InputState;
use kubiq_proto::ids::{StoreConnId, StoreTransferId};
use kubiq_proto::store::{
    DriverSpec, Entry, EntryKind, Listing, ObjMeta, ObjRef, Root, StoreConnInfo, StoreFailure,
};

pub mod form;

pub use form::StoreConnForm;

/// What every listing tab key starts with.
const LISTING_PREFIX: &str = "store:";

/// The tab key of a listing: `store:<conn>:<root>:<prefix>`. **The one convention**: the panel's
/// payload and a saved layout read it here. The prefix is the last field, so it may hold a `:`.
pub fn store_listing_key(conn: StoreConnId, root: &str, prefix: &str) -> String {
    format!("{LISTING_PREFIX}{conn}:{root}:{prefix}")
}

/// The same key read back, or nothing for a key that names no listing.
pub fn store_listing_from_key(key: &str) -> Option<(StoreConnId, String, String)> {
    let mut parts = key.strip_prefix(LISTING_PREFIX)?.splitn(3, ':');
    let conn = parts.next()?.parse::<StoreConnId>().ok()?;
    let root = parts.next()?.to_string();
    let prefix = parts.next()?.to_string();
    Some((conn, root, prefix))
}

/// The prefix one level up: `a/b/` → `a/`, `a/` → empty.
pub fn parent_prefix(prefix: &str) -> String {
    let trimmed = prefix.trim_end_matches('/');
    match trimmed.rsplit_once('/') {
        Some((up, _)) => format!("{up}/"),
        None => String::new(),
    }
}

/// The last segment of a prefix, without its slash. Empty for the root.
pub fn prefix_name(prefix: &str) -> &str {
    let trimmed = prefix.trim_end_matches('/');
    trimmed.rsplit('/').next().unwrap_or(trimmed)
}

/// A size in the units a person reads: `812 B`, `4.1 KB`, `2.3 MB`.
pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    match unit {
        0 => format!("{bytes} B"),
        _ => format!("{value:.1} {}", UNITS[unit]),
    }
}

/// A modified time (seconds since the epoch, UTC) as `2026-12-01 10:02`.
pub fn human_time(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rest = secs.rem_euclid(86_400);
    // The civil date of a day count (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}",
        rest / 3600,
        (rest % 3600) / 60
    )
}

/// Where a load stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Load<T> {
    Loading,
    Loaded(T),
    Failed(StoreFailure),
}

/// One node of the Storage explorer: a connection, a root, or a directory prefix in a root.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum TreeNode {
    Conn(StoreConnId),
    Root(StoreConnId, String),
    Dir(StoreConnId, String, String),
}

impl TreeNode {
    pub fn conn(&self) -> StoreConnId {
        match self {
            TreeNode::Conn(conn) | TreeNode::Root(conn, _) | TreeNode::Dir(conn, _, _) => *conn,
        }
    }

    /// The root and the prefix a listing of this node opens on. A connection has none.
    pub fn location(&self) -> Option<(&str, &str)> {
        match self {
            TreeNode::Conn(_) => None,
            TreeNode::Root(_, root) => Some((root, "")),
            TreeNode::Dir(_, root, prefix) => Some((root, prefix)),
        }
    }
}

/// One drawn row of the tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeRow {
    pub node: TreeNode,
    pub depth: usize,
    pub label: String,
    pub open: bool,
    pub loading: bool,
    /// Why the node's children did not load.
    pub failed: Option<String>,
    /// A first page only: the listing tab has the rest.
    pub more: bool,
}

/// The Storage explorer's tree: which nodes are open, and what each answered. Lazy: a node asks for
/// its children the first time it opens.
#[derive(Default)]
pub struct StoreTree {
    pub open: HashSet<TreeNode>,
    pub roots: HashMap<StoreConnId, Load<Vec<Root>>>,
    /// The directories directly under a prefix, by `(conn, root, prefix)`, and whether a cursor
    /// remained.
    pub dirs: HashMap<DirKey, Load<(Vec<Entry>, bool)>>,
    /// The tree's own `StoreList` requests, by request.
    pub requests: HashMap<u64, DirKey>,
    pub selected: Option<TreeNode>,
}

/// A folder of the tree: `(conn, root, prefix)`.
pub type DirKey = (StoreConnId, String, String);

impl StoreTree {
    /// Forget everything about one connection: it was edited or removed.
    pub fn reset(&mut self, conn: StoreConnId) {
        self.open.retain(|node| node.conn() != conn);
        self.roots.remove(&conn);
        self.dirs.retain(|(c, _, _), _| *c != conn);
        self.requests.retain(|_, (c, _, _)| *c != conn);
    }

    /// Forget what one node's children were, so the next open asks again.
    pub fn refresh(&mut self, node: &TreeNode) {
        match node {
            TreeNode::Conn(conn) => self.reset(*conn),
            TreeNode::Root(conn, root) => {
                self.dirs.retain(|(c, r, _), _| !(c == conn && r == root));
            }
            TreeNode::Dir(conn, root, prefix) => {
                self.dirs
                    .retain(|(c, r, p), _| !(c == conn && r == root && p.starts_with(prefix)));
            }
        }
    }

    /// Open or shut a node. Answers whether its children must be asked for.
    pub fn toggle(&mut self, node: &TreeNode) -> bool {
        if !self.open.remove(node) {
            self.open.insert(node.clone());
            return self.wants(node);
        }
        false
    }

    /// Whether an open node has nothing loaded or loading.
    pub fn wants(&self, node: &TreeNode) -> bool {
        match node {
            TreeNode::Conn(conn) => !self.roots.contains_key(conn),
            TreeNode::Root(conn, root) => {
                !self
                    .dirs
                    .contains_key(&(*conn, root.clone(), String::new()))
            }
            TreeNode::Dir(conn, root, prefix) => {
                !self
                    .dirs
                    .contains_key(&(*conn, root.clone(), prefix.clone()))
            }
        }
    }

    /// The rows to draw, connection by connection in the list's order.
    pub fn rows(&self, conns: &[StoreConnInfo]) -> Vec<TreeRow> {
        let mut out = Vec::new();
        for info in conns {
            let conn = info.conn.id;
            let node = TreeNode::Conn(conn);
            let open = self.open.contains(&node);
            let load = self.roots.get(&conn);
            out.push(TreeRow {
                node,
                depth: 0,
                label: info.conn.name.clone(),
                open,
                loading: open && matches!(load, Some(Load::Loading)),
                failed: match load {
                    Some(Load::Failed(failure)) if open => Some(failure.message.clone()),
                    _ => None,
                },
                more: false,
            });
            if !open {
                continue;
            }
            let Some(Load::Loaded(roots)) = load else {
                continue;
            };
            for root in roots {
                let node = TreeNode::Root(conn, root.name.clone());
                self.push_dir(&mut out, node, 1, root.name.clone(), conn, &root.name, "");
            }
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn push_dir(
        &self,
        out: &mut Vec<TreeRow>,
        node: TreeNode,
        depth: usize,
        label: String,
        conn: StoreConnId,
        root: &str,
        prefix: &str,
    ) {
        let open = self.open.contains(&node);
        let load = self.dirs.get(&(conn, root.to_string(), prefix.to_string()));
        out.push(TreeRow {
            node,
            depth,
            label,
            open,
            loading: open && matches!(load, Some(Load::Loading)),
            failed: match load {
                Some(Load::Failed(failure)) if open => Some(failure.message.clone()),
                _ => None,
            },
            more: open && matches!(load, Some(Load::Loaded((_, true)))),
        });
        if !open {
            return;
        }
        let Some(Load::Loaded((entries, _))) = load else {
            return;
        };
        for entry in entries.iter().filter(|e| e.kind == EntryKind::Dir) {
            let child = TreeNode::Dir(conn, root.to_string(), entry.key.clone());
            self.push_dir(
                out,
                child,
                depth + 1,
                entry.name.trim_end_matches('/').to_string(),
                conn,
                root,
                &entry.key,
            );
        }
    }
}

/// The question a listing tab is asking in place, while one is up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ListingPrompt {
    /// The name of a new folder under the current prefix.
    NewFolder,
    /// Delete the selected objects.
    Delete,
    /// How long the link to the selected object lives.
    Link,
}

/// The fields a listing tab types into. Built in `render`, where there is a `Window`.
pub struct ListingWidgets {
    /// The prefix filter: sent to the host as `prefix + filter`.
    pub filter: Entity<InputState>,
    /// The name of a new folder.
    pub folder: Entity<InputState>,
    pub _subscriptions: Vec<Subscription>,
}

/// One listing tab: the entries under a prefix, paged.
pub struct StoreListingTab {
    /// The key the tab opened with ([`store_listing_key`]). It names the panel and does not change
    /// when the tab walks to another folder.
    pub key: String,
    pub conn: StoreConnId,
    pub root: String,
    /// The folder on screen.
    pub prefix: String,
    /// The filter as last applied.
    pub filter: String,
    pub entries: Vec<Entry>,
    /// The next page's cursor. `Some` while more remains.
    pub cursor: Option<String>,
    pub loading: bool,
    /// The latest request. An answer to any other is dropped.
    pub request: u64,
    /// Whether the first page was asked for since the tab (or the connection list) arrived.
    pub requested: bool,
    pub error: Option<StoreFailure>,
    /// The selected entries, by key.
    pub selected: BTreeSet<String>,
    /// Where a shift-click extends from.
    pub anchor: Option<String>,
    /// The folders walked out of, most recent last.
    pub back: Vec<String>,
    pub forward: Vec<String>,
    /// The object the metadata line is about, and its facts once they arrive.
    pub meta: Option<(String, Option<Result<ObjMeta, StoreFailure>>)>,
    pub prompt: Option<ListingPrompt>,
    /// The last act's failure, said on the status line.
    pub notice: Option<StoreFailure>,
    /// The filter field must be emptied in the next `render` (the tab walked to another folder).
    pub clear_filter: bool,
    pub widgets: Option<ListingWidgets>,
}

impl StoreListingTab {
    pub fn new(conn: StoreConnId, root: &str, prefix: &str) -> Self {
        Self {
            key: store_listing_key(conn, root, prefix),
            conn,
            root: root.to_string(),
            prefix: prefix.to_string(),
            filter: String::new(),
            entries: Vec::new(),
            cursor: None,
            loading: false,
            request: 0,
            requested: false,
            error: None,
            selected: BTreeSet::new(),
            anchor: None,
            back: Vec::new(),
            forward: Vec::new(),
            meta: None,
            prompt: None,
            notice: None,
            clear_filter: false,
            widgets: None,
        }
    }

    /// What a `StoreList` asks for: the prefix and the filter, joined.
    pub fn list_prefix(&self) -> String {
        format!("{}{}", self.prefix, self.filter)
    }

    /// What the tab is called: the folder's name, or the root's at the top.
    pub fn label(&self) -> String {
        match prefix_name(&self.prefix) {
            "" => self.root.clone(),
            name => name.to_string(),
        }
    }

    /// A request goes out. A first page (`reset`) forgets what was listed.
    pub fn begin(&mut self, request: u64, reset: bool) {
        self.request = request;
        self.requested = true;
        self.loading = true;
        self.error = None;
        if reset {
            self.entries.clear();
            self.cursor = None;
            self.selected.clear();
            self.anchor = None;
            self.meta = None;
        }
    }

    /// An answer arrives. Answers `false` for a stale one, which changes nothing. A page appends,
    /// and the folders stay first.
    pub fn accept(&mut self, request: u64, result: Result<Listing, StoreFailure>) -> bool {
        if request != self.request {
            return false;
        }
        self.loading = false;
        match result {
            Ok(listing) => {
                let known: HashSet<String> = self.entries.iter().map(|e| e.key.clone()).collect();
                self.entries.extend(
                    listing
                        .entries
                        .into_iter()
                        .filter(|entry| !known.contains(&entry.key)),
                );
                self.entries
                    .sort_by_key(|entry| entry.kind != EntryKind::Dir);
                self.cursor = listing.cursor;
            }
            Err(failure) => {
                self.cursor = None;
                self.error = Some(failure);
            }
        }
        true
    }

    /// Walk into a folder. The way back is remembered.
    pub fn enter(&mut self, prefix: &str) {
        if prefix == self.prefix {
            return;
        }
        self.back
            .push(std::mem::replace(&mut self.prefix, prefix.to_string()));
        self.forward.clear();
        self.filter.clear();
        self.prompt = None;
    }

    /// One folder up. Answers whether the tab moved.
    pub fn up(&mut self) -> bool {
        if self.prefix.is_empty() {
            return false;
        }
        let up = parent_prefix(&self.prefix);
        self.enter(&up);
        true
    }

    /// Back to the folder walked out of last. Answers whether the tab moved.
    pub fn go_back(&mut self) -> bool {
        let Some(prefix) = self.back.pop() else {
            return false;
        };
        self.forward
            .push(std::mem::replace(&mut self.prefix, prefix));
        self.filter.clear();
        self.prompt = None;
        true
    }

    pub fn go_forward(&mut self) -> bool {
        let Some(prefix) = self.forward.pop() else {
            return false;
        };
        self.back.push(std::mem::replace(&mut self.prefix, prefix));
        self.filter.clear();
        self.prompt = None;
        true
    }

    /// A press on a row: `additive` toggles it (⌘/Ctrl), `range` extends from the anchor (Shift),
    /// and a plain press selects it alone.
    pub fn click(&mut self, key: &str, additive: bool, range: bool) {
        if range && let Some(anchor) = self.anchor.clone() {
            let at = |k: &str| self.entries.iter().position(|e| e.key == k);
            if let (Some(a), Some(b)) = (at(&anchor), at(key)) {
                let (lo, hi) = (a.min(b), a.max(b));
                self.selected = self.entries[lo..=hi]
                    .iter()
                    .map(|e| e.key.clone())
                    .collect();
                return;
            }
        }
        if additive {
            if !self.selected.remove(key) {
                self.selected.insert(key.to_string());
            }
        } else {
            self.selected.clear();
            self.selected.insert(key.to_string());
        }
        self.anchor = Some(key.to_string());
    }

    /// The selected entries, in listing order.
    pub fn selection(&self) -> Vec<&Entry> {
        self.entries
            .iter()
            .filter(|entry| self.selected.contains(&entry.key))
            .collect()
    }

    /// The selected objects (not folders), as references.
    pub fn selected_objects(&self) -> Vec<ObjRef> {
        self.selection()
            .into_iter()
            .filter(|entry| entry.kind != EntryKind::Dir)
            .map(|entry| ObjRef::new(self.root.clone(), entry.key.clone()))
            .collect()
    }

    /// The selection as references, folders included, for a delete.
    pub fn selected_refs(&self) -> Vec<ObjRef> {
        self.selection()
            .into_iter()
            .map(|entry| ObjRef::new(self.root.clone(), entry.key.clone()))
            .collect()
    }

    /// The one selected object, when exactly one entry is selected and it is an object.
    pub fn single_object(&self) -> Option<ObjRef> {
        match self.selection().as_slice() {
            [entry] if entry.kind != EntryKind::Dir => {
                Some(ObjRef::new(self.root.clone(), entry.key.clone()))
            }
            _ => None,
        }
    }

    /// The path the breadcrumb shows: the root, then each folder.
    pub fn crumbs(&self) -> Vec<(String, String)> {
        let mut out = vec![(self.root.clone(), String::new())];
        let mut at = String::new();
        for part in self.prefix.split('/').filter(|p| !p.is_empty()) {
            at = format!("{at}{part}/");
            out.push((part.to_string(), at.clone()));
        }
        out
    }
}

/// Where a transfer stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TransferState {
    Running,
    /// Stop was asked; the host's `StoreDone` ends it.
    Cancelling,
}

/// What a finished transfer does next.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AfterTransfer {
    Nothing,
    /// Open the downloaded copy in the IDE.
    Open,
    /// Refresh the listing tab with this key.
    Refresh(String),
}

/// One transfer in flight.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Transfer {
    pub id: StoreTransferId,
    pub conn: StoreConnId,
    /// What the strip calls it: the object's name.
    pub label: String,
    /// An upload, rather than a download.
    pub upload: bool,
    pub done: u64,
    pub total: Option<u64>,
    pub state: TransferState,
    pub after: AfterTransfer,
}

impl Transfer {
    /// How far along it is, when the size is known.
    pub fn fraction(&self) -> Option<f32> {
        let total = self.total.filter(|t| *t > 0)?;
        Some((self.done as f64 / total as f64).clamp(0.0, 1.0) as f32)
    }
}

/// The Storage explorer's right-click menu, while it is up.
#[derive(Clone, Debug)]
pub struct StoreMenu {
    pub epoch: u64,
    pub x: f32,
    pub y: f32,
    pub node: TreeNode,
}

/// One entry of the explorer's menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StoreAction {
    Open,
    NewFolder,
    Refresh,
    CopyPath,
    Settings,
}

impl StoreAction {
    pub fn label(self) -> &'static str {
        match self {
            StoreAction::Open => "Open",
            StoreAction::NewFolder => "New folder",
            StoreAction::Refresh => "Refresh",
            StoreAction::CopyPath => "Copy path",
            StoreAction::Settings => "Connection settings",
        }
    }
}

impl StoreMenu {
    /// What the menu offers for its node. A connection opens nothing and copies no path. New
    /// folder is offered only where the connection writes.
    pub fn entries(&self, writes: bool) -> Vec<StoreAction> {
        let mut out = Vec::new();
        if !matches!(self.node, TreeNode::Conn(_)) {
            out.push(StoreAction::Open);
            if writes {
                out.push(StoreAction::NewFolder);
            }
        }
        out.push(StoreAction::Refresh);
        if !matches!(self.node, TreeNode::Conn(_)) {
            out.push(StoreAction::CopyPath);
        }
        out.push(StoreAction::Settings);
        out
    }
}

/// The object stores of one project.
#[derive(Default)]
pub struct StoreState {
    /// The drivers the host offers.
    pub drivers: Vec<DriverSpec>,
    pub drivers_loaded: bool,
    /// The saved connections, as the host last listed them.
    pub conns: Vec<StoreConnInfo>,
    /// Whether the list arrived at all: a list not yet here draws as waiting, not as empty.
    pub loaded: bool,
    pub tree: StoreTree,
    pub menu: Option<StoreMenu>,
    pub menu_epoch: u64,
    pub listings: Vec<StoreListingTab>,
    pub transfers: Vec<Transfer>,
    pub form: Option<StoreConnForm>,
    /// The answers to Test, by probe. `None` while the probe runs.
    pub probes: HashMap<u64, Option<Result<(), StoreFailure>>>,
    /// The Test each settings row last sent.
    pub row_tests: HashMap<StoreConnId, u64>,
    /// The last request or probe number handed out.
    pub counter: u64,
    /// The explorer's last failed act, said under its header.
    pub notice: Option<StoreFailure>,
    /// The listing tab the file picker is up for (Upload or Download).
    pub picking: Option<String>,
}

impl StoreState {
    /// A fresh number for a request or a probe.
    pub fn next_id(&mut self) -> u64 {
        self.counter += 1;
        self.counter
    }

    pub fn connection(&self, id: StoreConnId) -> Option<&StoreConnInfo> {
        self.conns.iter().find(|info| info.conn.id == id)
    }

    pub fn driver(&self, id: &str) -> Option<&DriverSpec> {
        self.drivers.iter().find(|driver| driver.id == id)
    }

    /// The driver of a saved connection.
    pub fn driver_of(&self, conn: StoreConnId) -> Option<&DriverSpec> {
        self.driver(&self.connection(conn)?.conn.driver)
    }

    /// Whether a connection accepts writes: its driver writes and it is not read-only. The host
    /// refuses a write anyway; this only hides the controls.
    pub fn writes(&self, conn: StoreConnId) -> bool {
        let Some(info) = self.connection(conn) else {
            return false;
        };
        !info.conn.read_only && self.driver_of(conn).is_some_and(|driver| driver.caps.write)
    }

    /// Whether a connection's driver makes links.
    pub fn presigns(&self, conn: StoreConnId) -> bool {
        self.driver_of(conn)
            .is_some_and(|driver| driver.caps.presign)
    }

    /// Take a new list of connections. A connection that went, or whose record changed, loses its
    /// tree. Answers the connections that went.
    pub fn accept_connections(&mut self, conns: Vec<StoreConnInfo>) -> Vec<StoreConnId> {
        let gone: Vec<StoreConnId> = self
            .conns
            .iter()
            .filter(|old| {
                conns
                    .iter()
                    .find(|new| new.conn.id == old.conn.id)
                    .is_none_or(|new| new.conn != old.conn)
            })
            .map(|old| old.conn.id)
            .collect();
        for conn in &gone {
            self.tree.reset(*conn);
        }
        let removed: Vec<StoreConnId> = self
            .conns
            .iter()
            .map(|old| old.conn.id)
            .filter(|id| !conns.iter().any(|new| new.conn.id == *id))
            .collect();
        self.conns = conns;
        self.loaded = true;
        self.listings.retain(|tab| !removed.contains(&tab.conn));
        // An edited connection's tabs list again with the new settings.
        for tab in self
            .listings
            .iter_mut()
            .filter(|tab| gone.contains(&tab.conn))
        {
            tab.requested = false;
        }
        removed
    }

    pub fn listing(&self, key: &str) -> Option<&StoreListingTab> {
        self.listings.iter().find(|tab| tab.key == key)
    }

    pub fn listing_mut(&mut self, key: &str) -> Option<&mut StoreListingTab> {
        self.listings.iter_mut().find(|tab| tab.key == key)
    }

    /// Whether a listing tab of this key is open — what keeps its panel drawn.
    pub fn holds_tab(&self, key: &str) -> bool {
        self.listing(key).is_some()
    }

    /// The tab already showing a location: one opened there, or one that walked there.
    pub fn tab_at(&self, conn: StoreConnId, root: &str, prefix: &str) -> Option<&StoreListingTab> {
        let key = store_listing_key(conn, root, prefix);
        self.listings.iter().find(|tab| tab.key == key).or_else(|| {
            self.listings
                .iter()
                .find(|tab| tab.conn == conn && tab.root == root && tab.prefix == prefix)
        })
    }

    /// File a `StoreListed`: into the tree when the tree asked, into the tab whose latest request it
    /// is, or nowhere. Answers whether it landed.
    pub fn accept_listing(&mut self, request: u64, result: Result<Listing, StoreFailure>) -> bool {
        if let Some(at) = self.tree.requests.remove(&request) {
            let load = match result {
                Ok(listing) => Load::Loaded((
                    listing
                        .entries
                        .into_iter()
                        .filter(|entry| entry.kind == EntryKind::Dir)
                        .collect(),
                    listing.cursor.is_some(),
                )),
                Err(failure) => Load::Failed(failure),
            };
            self.tree.dirs.insert(at, load);
            return true;
        }
        match self.listings.iter_mut().find(|tab| tab.request == request) {
            Some(tab) => tab.accept(request, result),
            None => false,
        }
    }

    /// Note a transfer's progress. Answers whether the transfer is known.
    pub fn progress(&mut self, id: StoreTransferId, done: u64, total: Option<u64>) -> bool {
        match self.transfers.iter_mut().find(|t| t.id == id) {
            Some(transfer) => {
                transfer.done = done;
                if total.is_some() {
                    transfer.total = total;
                }
                true
            }
            None => false,
        }
    }

    /// A transfer ended: take it off the strip and answer what it was.
    pub fn finish(&mut self, id: StoreTransferId) -> Option<Transfer> {
        let at = self.transfers.iter().position(|t| t.id == id)?;
        Some(self.transfers.remove(at))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_listing_key_round_trips_and_its_prefix_may_hold_a_colon() {
        let conn = StoreConnId::generate();
        let key = store_listing_key(conn, "assets", "img/a:b/");
        assert_eq!(
            store_listing_from_key(&key),
            Some((conn, "assets".to_string(), "img/a:b/".to_string()))
        );
        assert_eq!(store_listing_from_key("db:x"), None);
    }

    #[test]
    fn parent_and_name_of_a_prefix() {
        assert_eq!(parent_prefix("a/b/"), "a/");
        assert_eq!(parent_prefix("a/"), "");
        assert_eq!(prefix_name("a/b/"), "b");
        assert_eq!(prefix_name(""), "");
    }

    #[test]
    fn sizes_and_times_read_as_a_person_reads_them() {
        assert_eq!(human_size(812), "812 B");
        assert_eq!(human_size(4200), "4.1 KB");
        assert_eq!(human_time(0), "1970-01-01 00:00");
        assert_eq!(human_time(1_796_119_320), "2026-12-01 10:02");
    }
}
