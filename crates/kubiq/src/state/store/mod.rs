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

/// What every preview key starts with.
const PREVIEW_PREFIX: &str = "storeobj:";

/// The key of the preview panel: `storeobj:<conn>:<root>:<key>`, the object it opened on. The
/// object key is the last field, so it may hold a `:`.
pub fn store_preview_key(conn: StoreConnId, root: &str, key: &str) -> String {
    format!("{PREVIEW_PREFIX}{conn}:{root}:{key}")
}

/// The same key read back, or nothing for a key that names no preview.
pub fn store_preview_from_key(key: &str) -> Option<(StoreConnId, String, String)> {
    let mut parts = key.strip_prefix(PREVIEW_PREFIX)?.splitn(3, ':');
    let conn = parts.next()?.parse::<StoreConnId>().ok()?;
    let root = parts.next()?.to_string();
    let key = parts.next()?.to_string();
    Some((conn, root, key))
}

/// The connection a listing key or a preview key names.
pub fn store_key_conn(key: &str) -> Option<StoreConnId> {
    store_listing_from_key(key)
        .or_else(|| store_preview_from_key(key))
        .map(|(conn, _, _)| conn)
}

/// The most bytes of a text object the preview reads.
pub const TEXT_HEAD: u64 = 128 * 1024;
/// The largest image the preview reads and draws.
pub const IMAGE_MAX: u64 = 4 * 1024 * 1024;

/// What the preview can show of an object, from its content type and its name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreviewKind {
    Text,
    Image(gpui::ImageFormat),
    /// Metadata only.
    Other,
}

/// The extensions whose content reads as text.
const TEXT_EXTENSIONS: &[&str] = &[
    "txt",
    "md",
    "markdown",
    "json",
    "jsonl",
    "ndjson",
    "csv",
    "tsv",
    "yaml",
    "yml",
    "toml",
    "xml",
    "html",
    "htm",
    "css",
    "log",
    "ini",
    "cfg",
    "conf",
    "env",
    "sql",
    "sh",
    "bash",
    "zsh",
    "ps1",
    "py",
    "rs",
    "go",
    "js",
    "mjs",
    "cjs",
    "ts",
    "tsx",
    "jsx",
    "java",
    "kt",
    "c",
    "h",
    "cpp",
    "hpp",
    "cs",
    "rb",
    "php",
    "swift",
    "scala",
    "r",
    "lua",
    "pl",
    "tf",
    "hcl",
    "proto",
    "graphql",
    "gql",
    "properties",
    "gitignore",
    "dockerfile",
    "makefile",
];

/// Whether a content type names text: `text/*`, JSON, XML, YAML, CSV, or a script.
fn text_content_type(content_type: &str) -> bool {
    let base = content_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    base.starts_with("text/")
        || [
            "json",
            "xml",
            "yaml",
            "csv",
            "javascript",
            "x-sh",
            "sql",
            "toml",
        ]
        .iter()
        .any(|word| base.contains(word))
}

/// What the preview shows of an object named `name`. A known image extension or image content type
/// wins, then text by content type or extension.
pub fn preview_kind(name: &str, content_type: Option<&str>) -> PreviewKind {
    use gpui::ImageFormat;
    let lower = name.to_ascii_lowercase();
    let ext = lower.rsplit_once('.').map(|(_, ext)| ext).unwrap_or(&lower);
    let image = match ext {
        "png" => Some(ImageFormat::Png),
        "jpg" | "jpeg" => Some(ImageFormat::Jpeg),
        "gif" => Some(ImageFormat::Gif),
        "svg" => Some(ImageFormat::Svg),
        "webp" => Some(ImageFormat::Webp),
        _ => match content_type.map(str::to_ascii_lowercase).as_deref() {
            Some("image/png") => Some(ImageFormat::Png),
            Some("image/jpeg") => Some(ImageFormat::Jpeg),
            Some("image/gif") => Some(ImageFormat::Gif),
            Some("image/svg+xml") => Some(ImageFormat::Svg),
            Some("image/webp") => Some(ImageFormat::Webp),
            _ => None,
        },
    };
    if let Some(format) = image {
        return PreviewKind::Image(format);
    }
    if content_type.is_some_and(text_content_type) || TEXT_EXTENSIONS.contains(&ext) {
        return PreviewKind::Text;
    }
    PreviewKind::Other
}

/// The read a preview asks for, given what it shows and the object's size: `None` reads nothing,
/// `Some(None)` reads all of it, `Some(Some(n))` reads the first `n` bytes.
pub fn preview_read(kind: PreviewKind, size: u64) -> Option<Option<u64>> {
    match kind {
        PreviewKind::Text if size > TEXT_HEAD => Some(Some(TEXT_HEAD)),
        PreviewKind::Text => Some(None),
        PreviewKind::Image(_) if size <= IMAGE_MAX => Some(None),
        PreviewKind::Image(_) | PreviewKind::Other => None,
    }
}

/// What the preview's body holds.
#[derive(Clone, Debug)]
pub enum PreviewBody {
    /// Nothing read: the facts are not here yet, or the object shows metadata only.
    None,
    Loading,
    Text {
        text: String,
        truncated: bool,
    },
    /// Bytes that do not read as text.
    Binary,
    Image(std::sync::Arc<gpui::Image>),
    Failed(StoreFailure),
}

impl PreviewBody {
    /// The body built from the bytes a read answered.
    pub fn from_head(kind: PreviewKind, bytes: Vec<u8>, truncated: bool) -> Self {
        match kind {
            PreviewKind::Image(format) => {
                PreviewBody::Image(std::sync::Arc::new(gpui::Image::from_bytes(format, bytes)))
            }
            _ if bytes.iter().take(8000).any(|b| *b == 0) => PreviewBody::Binary,
            _ => PreviewBody::Text {
                text: String::from_utf8_lossy(&bytes).into_owned(),
                truncated,
            },
        }
    }
}

/// The preview panel: one object of a connection, its facts and its first bytes. One for each
/// window's project, reused: a new selection replaces the object, and the key stays.
pub struct StorePreview {
    /// The key the panel opened with ([`store_preview_key`]). It names the panel.
    pub key: String,
    pub conn: StoreConnId,
    pub root: String,
    /// The object on screen.
    pub obj: String,
    /// The facts, once `StoreStated` answers.
    pub meta: Option<Result<ObjMeta, StoreFailure>>,
    pub body: PreviewBody,
    /// Whether the facts were asked for since the preview (or the connection list) arrived.
    pub requested: bool,
}

impl StorePreview {
    pub fn new(conn: StoreConnId, root: &str, obj: &str) -> Self {
        Self {
            key: store_preview_key(conn, root, obj),
            conn,
            root: root.to_string(),
            obj: obj.to_string(),
            meta: None,
            body: PreviewBody::None,
            requested: false,
        }
    }

    /// Show another object. The key stays. Answers whether the object changed.
    pub fn show(&mut self, conn: StoreConnId, root: &str, obj: &str) -> bool {
        if self.conn == conn && self.root == root && self.obj == obj {
            return false;
        }
        self.conn = conn;
        self.root = root.to_string();
        self.obj = obj.to_string();
        self.meta = None;
        self.body = PreviewBody::None;
        self.requested = false;
        true
    }

    pub fn is_of(&self, conn: StoreConnId, at: &ObjRef) -> bool {
        self.conn == conn && self.root == at.root && self.obj == at.key
    }

    /// The object as a reference.
    pub fn at(&self) -> ObjRef {
        ObjRef::new(self.root.clone(), self.obj.clone())
    }

    /// What the preview shows of its object, from its name and the facts so far.
    pub fn kind(&self) -> PreviewKind {
        let content_type = match &self.meta {
            Some(Ok(meta)) => meta.content_type.as_deref(),
            _ => None,
        };
        preview_kind(prefix_name(&self.obj), content_type)
    }

    /// Take the facts. Answers the read to send, if any, and marks the body as loading.
    pub fn accept_meta(&mut self, result: Result<ObjMeta, StoreFailure>) -> Option<Option<u64>> {
        let size = result.as_ref().ok().map(|meta| meta.size);
        self.meta = Some(result);
        let read = preview_read(self.kind(), size?)?;
        if size == Some(0) {
            self.body = match self.kind() {
                PreviewKind::Text => PreviewBody::Text {
                    text: String::new(),
                    truncated: false,
                },
                _ => PreviewBody::None,
            };
            return None;
        }
        self.body = PreviewBody::Loading;
        Some(read)
    }

    /// Take the bytes a read answered.
    pub fn accept_head(&mut self, result: Result<(Vec<u8>, bool), StoreFailure>) {
        self.body = match result {
            Ok((bytes, truncated)) => PreviewBody::from_head(self.kind(), bytes, truncated),
            Err(failure) => PreviewBody::Failed(failure),
        };
    }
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
    /// The listing tab (or the preview) the file picker is up for (Upload or Download).
    pub picking: Option<String>,
    /// The preview panel, while it is open.
    pub preview: Option<StorePreview>,
    /// The user closed the preview: a selection does not open it again until Preview is pressed.
    pub preview_off: bool,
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
        if self
            .preview
            .as_ref()
            .is_some_and(|preview| removed.contains(&preview.conn))
        {
            self.preview = None;
        }
        if let Some(preview) = self
            .preview
            .as_mut()
            .filter(|preview| gone.contains(&preview.conn))
        {
            preview.meta = None;
            preview.body = PreviewBody::None;
            preview.requested = false;
        }
        removed
    }

    pub fn listing(&self, key: &str) -> Option<&StoreListingTab> {
        self.listings.iter().find(|tab| tab.key == key)
    }

    pub fn listing_mut(&mut self, key: &str) -> Option<&mut StoreListingTab> {
        self.listings.iter_mut().find(|tab| tab.key == key)
    }

    /// Whether a listing tab or the preview of this key is open — what keeps its panel drawn.
    pub fn holds_tab(&self, key: &str) -> bool {
        self.listing(key).is_some() || self.preview.as_ref().is_some_and(|p| p.key == key)
    }

    /// The preview, when its panel has this key.
    pub fn preview_of(&self, key: &str) -> Option<&StorePreview> {
        self.preview.as_ref().filter(|preview| preview.key == key)
    }

    /// The objects an act of the tab or the preview with this key is about: a listing's selected
    /// objects, or the preview's object.
    pub fn objects_of(&self, key: &str) -> Option<(StoreConnId, Vec<ObjRef>)> {
        if let Some(tab) = self.listing(key) {
            return Some((tab.conn, tab.selected_objects()));
        }
        self.preview_of(key)
            .map(|preview| (preview.conn, vec![preview.at()]))
    }

    /// The objects a drag from a listing row carries: the selected objects when the row is one of
    /// them, else the row alone. A folder row carries nothing.
    pub fn drag_objects(&self, key: &str, row: &str) -> Vec<String> {
        let Some(tab) = self.listing(key) else {
            return Vec::new();
        };
        if !tab
            .entries
            .iter()
            .any(|e| e.key == row && e.kind != EntryKind::Dir)
        {
            return Vec::new();
        }
        if tab.selected.contains(row) {
            return tab
                .selected_objects()
                .into_iter()
                .map(|at| at.key)
                .collect();
        }
        vec![row.to_string()]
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
    fn a_preview_key_round_trips_and_its_object_key_may_hold_a_colon() {
        let conn = StoreConnId::generate();
        let key = store_preview_key(conn, "assets", "logs/12:00.log");
        assert_eq!(
            store_preview_from_key(&key),
            Some((conn, "assets".to_string(), "logs/12:00.log".to_string()))
        );
        assert_eq!(store_key_conn(&key), Some(conn));
        assert_eq!(
            store_preview_from_key(&store_listing_key(conn, "a", "")),
            None
        );
        assert_eq!(
            store_key_conn(&store_listing_key(conn, "a", "b/")),
            Some(conn)
        );
    }

    #[test]
    fn the_preview_kind_comes_from_the_name_or_the_content_type() {
        use gpui::ImageFormat;
        assert_eq!(preview_kind("a/b.JSON", None), PreviewKind::Text);
        assert_eq!(preview_kind("data.csv", None), PreviewKind::Text);
        assert_eq!(
            preview_kind("noext", Some("text/plain; charset=utf-8")),
            PreviewKind::Text
        );
        assert_eq!(
            preview_kind("blob", Some("application/json")),
            PreviewKind::Text
        );
        assert_eq!(
            preview_kind("p.png", None),
            PreviewKind::Image(ImageFormat::Png)
        );
        assert_eq!(
            preview_kind("photo", Some("image/jpeg")),
            PreviewKind::Image(ImageFormat::Jpeg)
        );
        assert_eq!(
            preview_kind("a.bin", Some("application/octet-stream")),
            PreviewKind::Other
        );
    }

    #[test]
    fn the_preview_reads_the_head_of_text_and_only_small_images() {
        let png = PreviewKind::Image(gpui::ImageFormat::Png);
        assert_eq!(preview_read(PreviewKind::Text, 10), Some(None));
        assert_eq!(
            preview_read(PreviewKind::Text, TEXT_HEAD + 1),
            Some(Some(TEXT_HEAD))
        );
        assert_eq!(preview_read(png, IMAGE_MAX), Some(None));
        assert_eq!(preview_read(png, IMAGE_MAX + 1), None);
        assert_eq!(preview_read(PreviewKind::Other, 10), None);
    }

    #[test]
    fn a_preview_takes_facts_then_bytes_and_a_new_object_starts_over() {
        let conn = StoreConnId::generate();
        let mut preview = StorePreview::new(conn, "b", "a.txt");
        let key = preview.key.clone();
        let read = preview.accept_meta(Ok(ObjMeta {
            size: 5,
            ..ObjMeta::default()
        }));
        assert_eq!(read, Some(None));
        assert!(matches!(preview.body, PreviewBody::Loading));
        preview.accept_head(Ok((b"hello".to_vec(), false)));
        assert!(matches!(&preview.body, PreviewBody::Text { text, .. } if text == "hello"));
        // Binary bytes do not show as text.
        preview.accept_head(Ok((vec![0, 1, 2], false)));
        assert!(matches!(preview.body, PreviewBody::Binary));

        assert!(preview.show(conn, "b", "c.bin"));
        assert_eq!(preview.key, key, "the panel keeps its key");
        assert!(preview.meta.is_none() && !preview.requested);
        assert!(!preview.show(conn, "b", "c.bin"));
        let read = preview.accept_meta(Ok(ObjMeta {
            size: 5,
            ..ObjMeta::default()
        }));
        assert_eq!(read, None, "an unknown type shows metadata only");
        assert!(matches!(preview.body, PreviewBody::None));
    }

    #[test]
    fn the_preview_is_a_held_tab_and_names_its_object_for_open_and_download() {
        let conn = StoreConnId::generate();
        let mut store = StoreState::default();
        let preview = StorePreview::new(conn, "b", "x/y.txt");
        let key = preview.key.clone();
        assert!(!store.holds_tab(&key));
        store.preview = Some(preview);
        assert!(store.holds_tab(&key));
        assert_eq!(
            store.objects_of(&key),
            Some((conn, vec![ObjRef::new("b", "x/y.txt")]))
        );
        assert_eq!(store.objects_of("store:nothing"), None);
    }

    #[test]
    fn a_drag_carries_the_selection_when_the_row_is_in_it() {
        let conn = StoreConnId::generate();
        let mut store = StoreState::default();
        let mut tab = StoreListingTab::new(conn, "b", "");
        let entry = |key: &str, kind| Entry {
            name: key.to_string(),
            key: key.to_string(),
            kind,
            size: None,
            modified: None,
        };
        tab.entries = vec![
            entry("d/", EntryKind::Dir),
            entry("a.txt", EntryKind::Object),
            entry("b.txt", EntryKind::Object),
            entry("c.txt", EntryKind::Object),
        ];
        tab.click("a.txt", false, false);
        tab.click("b.txt", true, false);
        tab.click("d/", true, false);
        let key = tab.key.clone();
        store.listings.push(tab);
        assert_eq!(store.drag_objects(&key, "a.txt"), ["a.txt", "b.txt"]);
        assert_eq!(store.drag_objects(&key, "c.txt"), ["c.txt"]);
        assert!(store.drag_objects(&key, "d/").is_empty());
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
