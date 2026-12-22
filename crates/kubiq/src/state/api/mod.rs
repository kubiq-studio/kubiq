//! A project's API sources as the window holds them: the trees, the request tabs, the one dialog
//! and the source form. No rendering and no message: `app::api` sends, `ui::api` draws.

use std::collections::{HashMap, HashSet, VecDeque};

use gpui::Entity;
use gpui_component::input::InputState;
use kubiq_http::ENVIRONMENTS_DIR;
use kubiq_proto::api::{
    ApiEnvironment, ApiFile, ApiFound, ApiNode, ApiSource, ApiTree, CollectionPlace, ItemKind,
    NewItem, SendFailure, SendSpec,
};
use kubiq_proto::ids::{ApiSendId, ApiSourceId};

pub mod body;
pub mod json;
pub mod tab;
pub mod widgets;

pub use tab::ApiTab;

use crate::state::quick_open::ApiEntry;
use tab::FileLoad;

const KEY_PREFIX: &str = "api:";

/// The key of a file's tab: `api:<source>:<path>`.
pub fn api_key(file: &ApiFile) -> String {
    format!("{KEY_PREFIX}{}:{}", file.source, file.path)
}

/// The file a key names, or `None` when it is not a request tab's.
pub fn file_from_key(key: &str) -> Option<ApiFile> {
    let (source, path) = key.strip_prefix(KEY_PREFIX)?.split_once(':')?;
    (!path.is_empty()).then_some(())?;
    Some(ApiFile {
        source: source.parse().ok()?,
        path: path.to_string(),
    })
}

/// Whether a path in a collection is an environment's file.
pub fn is_environment(path: &str) -> bool {
    path.strip_prefix(ENVIRONMENTS_DIR)
        .is_some_and(|rest| rest.starts_with('/'))
}

/// A path's file name with no extension.
pub fn file_stem(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rsplit_once('.').map_or(name, |(stem, _)| stem)
}

/// The folder a path is in. Empty at the top level.
pub fn folder_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(folder, _)| folder)
}

/// Where a path is after `from` moved to `to`: the item itself, or something in it.
pub fn moved_path(path: &str, from: &str, to: &str) -> Option<String> {
    match path.strip_prefix(from)? {
        "" => Some(to.to_string()),
        rest if rest.starts_with('/') => Some(format!("{to}{rest}")),
        _ => None,
    }
}

// ── The tree ────────────────────────────────────────────────────────

/// A row's identity in the section.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Node {
    Source(ApiSourceId),
    Folder(ApiFile),
    Request(ApiFile),
    /// A source's environments.
    Environments(ApiSourceId),
    Environment(ApiFile),
}

impl Node {
    pub fn source(&self) -> ApiSourceId {
        match self {
            Node::Source(id) | Node::Environments(id) => *id,
            Node::Folder(file) | Node::Request(file) | Node::Environment(file) => file.source,
        }
    }

    pub fn file(&self) -> Option<&ApiFile> {
        match self {
            Node::Folder(file) | Node::Request(file) | Node::Environment(file) => Some(file),
            Node::Source(_) | Node::Environments(_) => None,
        }
    }

    /// The folder that *New here* writes to.
    pub fn folder(&self) -> &str {
        match self {
            Node::Folder(file) => &file.path,
            Node::Request(file) => folder_of(&file.path),
            _ => "",
        }
    }
}

/// One row of the section.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub node: Node,
    pub depth: usize,
    pub label: String,
    /// Open or shut, for a row with children.
    pub open: Option<bool>,
    /// An HTTP request's method.
    pub method: Option<String>,
    /// A protected environment.
    pub protected: bool,
    /// How many of an environment's secrets have no value here.
    pub missing: usize,
    /// Why the row cannot be read.
    pub problem: Option<String>,
    /// The source's tree has not arrived.
    pub loading: bool,
}

// ── Menus and dialogs ───────────────────────────────────────────────

/// What a menu of the API mode hangs from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuOwner {
    /// The section's `+`.
    Add,
    /// A row's right-click menu.
    Row(Node),
    /// A request tab's method button, by the tab's key.
    Method(String),
    /// A request tab's `⋯`.
    Tab(String),
    /// A request tab's example picker.
    Example(String),
    /// The picker of the body's kind.
    Body(String),
    /// The picker of the auth's kind.
    Auth(String),
}

impl MenuOwner {
    /// The tab that the menu hangs from, by its key.
    pub fn tab(&self) -> Option<&str> {
        match self {
            MenuOwner::Add | MenuOwner::Row(_) => None,
            MenuOwner::Method(key)
            | MenuOwner::Tab(key)
            | MenuOwner::Example(key)
            | MenuOwner::Body(key)
            | MenuOwner::Auth(key) => Some(key),
        }
    }
}

#[derive(Clone, Debug)]
pub struct ApiMenu {
    /// Which opening this is, so an outside click meant for the last menu does not shut this one.
    pub epoch: u64,
    pub at: (f32, f32),
    pub owner: MenuOwner,
    /// The entry the arrow keys are on.
    pub cursor: Option<usize>,
}

/// A menu entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ApiAction {
    Open,
    New(NewItem),
    AddSource,
    PasteCurl,
    Rename,
    CopyPath,
    Delete,
    Refresh,
    SourceSettings,
    Method(&'static str),
    CopyCurl,
    Reload,
    /// Make a copy of the request beside it.
    Clone,
    /// Show an example, by its place, or the request itself.
    Example {
        at: Option<usize>,
        name: String,
        chosen: bool,
    },
    AddExample,
    RenameExample,
    RemoveExample,
    /// A body kind, by its place in [`tab::BODY_KINDS`].
    Body {
        kind: usize,
        chosen: bool,
    },
    /// An auth kind, by its place in [`tab::AUTH_KINDS`].
    Auth {
        kind: usize,
        chosen: bool,
    },
    Separator,
}

/// The methods the menu offers, in the order they are drawn.
pub const METHODS: [&str; 7] = ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"];

impl ApiAction {
    pub fn label(&self) -> &str {
        match self {
            ApiAction::Open => "Open",
            ApiAction::New(NewItem::Request) => "New request",
            ApiAction::New(NewItem::Folder) => "New folder",
            ApiAction::New(NewItem::Environment) => "New environment",
            ApiAction::AddSource => "Add source",
            ApiAction::PasteCurl => "Paste curl command",
            ApiAction::Rename => "Rename",
            ApiAction::CopyPath => "Copy path",
            ApiAction::Delete => "Delete",
            ApiAction::Refresh => "Refresh",
            ApiAction::SourceSettings => "Source settings",
            ApiAction::Method(method) => method,
            ApiAction::CopyCurl => "Copy as curl",
            ApiAction::Reload => "Reload from file",
            ApiAction::Clone => "Clone",
            ApiAction::Example { name, .. } => name,
            ApiAction::AddExample => "Add an example",
            ApiAction::RenameExample => "Rename this example",
            ApiAction::RemoveExample => "Remove this example",
            ApiAction::Body { kind, .. } => tab::BODY_KINDS[*kind],
            ApiAction::Auth { kind, .. } => tab::AUTH_KINDS[*kind],
            ApiAction::Separator => "",
        }
    }

    /// Whether the entry is the value that a picker has now.
    pub fn chosen(&self) -> bool {
        matches!(
            self,
            ApiAction::Example { chosen: true, .. }
                | ApiAction::Body { chosen: true, .. }
                | ApiAction::Auth { chosen: true, .. }
        )
    }
}

impl MenuOwner {
    /// The entries that do not depend on a tab's text, in the order they are drawn. `sources`:
    /// whether there is a source to write to.
    fn entries(&self, sources: bool) -> Vec<ApiAction> {
        use ApiAction::*;
        let new = [
            New(NewItem::Request),
            New(NewItem::Folder),
            New(NewItem::Environment),
        ];
        match self {
            MenuOwner::Add => match sources {
                true => new.into_iter().chain([PasteCurl, AddSource]).collect(),
                false => vec![AddSource],
            },
            MenuOwner::Row(Node::Source(_)) => new
                .into_iter()
                .chain([PasteCurl, Refresh, SourceSettings])
                .collect(),
            MenuOwner::Row(Node::Folder(_)) => vec![
                New(NewItem::Request),
                New(NewItem::Folder),
                PasteCurl,
                Rename,
                CopyPath,
                Delete,
            ],
            MenuOwner::Row(Node::Request(_)) => {
                vec![Open, New(NewItem::Request), Clone, Rename, CopyPath, Delete]
            }
            MenuOwner::Row(Node::Environments(_)) => vec![New(NewItem::Environment)],
            MenuOwner::Row(Node::Environment(_)) => vec![Open, Rename, CopyPath, Delete],
            MenuOwner::Method(_) => METHODS.into_iter().map(Method).collect(),
            MenuOwner::Tab(_) => vec![Clone, CopyCurl, PasteCurl, Reload],
            MenuOwner::Example(_) | MenuOwner::Body(_) | MenuOwner::Auth(_) => Vec::new(),
        }
    }
}

/// What a typed name is for.
#[derive(Clone, Debug, PartialEq)]
pub enum NameFor {
    New {
        source: ApiSourceId,
        folder: String,
        item: NewItem,
        /// The whole file, for a pasted curl command.
        text: Option<String>,
    },
    Rename(ApiFile),
    RenameExample {
        key: String,
        at: usize,
    },
    /// The answer on screen, written into a new example.
    SaveExample {
        key: String,
    },
}

/// The one question the API mode asks at a time.
#[derive(Clone)]
pub enum ApiDialog {
    /// May these secrets go to this host?
    Origin {
        key: String,
        spec: SendSpec,
        confirmed: bool,
        origin: String,
        secrets: Vec<String>,
    },
    /// A method that changes data, on a protected environment.
    Protected {
        key: String,
        spec: SendSpec,
        method: String,
        url: String,
    },
    Name {
        what: NameFor,
        input: Entity<InputState>,
    },
    Delete {
        file: ApiFile,
        label: String,
        folder: bool,
    },
    RemoveExample {
        key: String,
        at: usize,
        name: String,
    },
}

/// The popover that sets a variable with no value.
#[derive(Clone)]
pub struct ValuePopover {
    pub key: String,
    pub name: String,
    pub secret: bool,
    pub at: (f32, f32),
    pub input: Entity<InputState>,
}

/// The source page of the settings section.
#[derive(Clone)]
pub struct SourceForm {
    pub id: ApiSourceId,
    pub is_new: bool,
    /// The files are in Kubiq's own data folder.
    pub internal: bool,
    pub name: Entity<InputState>,
    pub path: Entity<InputState>,
}

/// The answers of a [`SourceForm`], as plain values.
pub fn source_from(
    id: ApiSourceId,
    name: &str,
    internal: bool,
    path: &str,
) -> Result<ApiSource, &'static str> {
    let (name, path) = (name.trim(), path.trim());
    if name.is_empty() {
        return Err("Type a name.");
    }
    if !internal && path.is_empty() {
        return Err("Choose a folder.");
    }
    Ok(ApiSource {
        id,
        name: name.to_string(),
        collection: match internal {
            true => CollectionPlace::Internal,
            false => CollectionPlace::Folder {
                path: path.to_string(),
            },
        },
    })
}

/// One name of the environment picker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnvironmentChoice {
    pub name: String,
    /// Protected in at least one source.
    pub protected: bool,
}

// ── The state ───────────────────────────────────────────────────────

/// The text of a deleted file on its way into a new one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Restoring {
    pub key: String,
    pub text: String,
}

#[derive(Default)]
pub struct ApiState {
    /// The host has been asked for the sources.
    pub requested: bool,
    /// The sources have arrived.
    pub loaded: bool,
    pub sources: Vec<ApiSource>,
    /// The collections in the project that no source names. `None` until the host says.
    pub found: Option<Vec<ApiFound>>,
    pub trees: HashMap<ApiSourceId, ApiTree>,
    pub open: HashSet<Node>,
    pub selected: Option<Node>,
    pub menu: Option<ApiMenu>,
    pub menu_epoch: u64,
    pub tabs: Vec<ApiTab>,
    pub dialog: Option<ApiDialog>,
    pub form: Option<SourceForm>,
    pub popover: Option<ValuePopover>,
    /// The request whose file is read to make a copy of it.
    pub cloning: Option<ApiFile>,
    /// The new items that the host has not answered, in the order they were asked for. Its answers
    /// come in that order. An entry holds the tab whose text goes into the new file.
    pub creating: VecDeque<Option<Restoring>>,
    /// The panels that ended while the project was in the background. A saved layout still names
    /// them.
    pub left: HashSet<String>,
    /// Why the project has no sources to show: the first question was refused.
    pub refusal: Option<String>,
    /// The paths of the bodies that the host writes now.
    pub downloads: HashSet<String>,
    /// What the host refused, shown over the section.
    pub problem: Option<String>,
}

impl ApiState {
    pub fn source(&self, id: ApiSourceId) -> Option<&ApiSource> {
        self.sources.iter().find(|source| source.id == id)
    }

    /// The entries of a menu, in the order they are drawn. A picker's depend on its tab.
    pub fn entries(&self, owner: &MenuOwner) -> Vec<ApiAction> {
        let Some(tab) = owner.tab().and_then(|key| self.tab(key)) else {
            return owner.entries(!self.sources.is_empty());
        };
        match owner {
            MenuOwner::Example(_) => tab.example_entries(),
            MenuOwner::Body(_) => {
                let now = tab.shown().map(|request| tab::body_kind(&request.body));
                (0..tab::BODY_KINDS.len())
                    .map(|kind| ApiAction::Body {
                        kind,
                        chosen: now == Some(kind),
                    })
                    .collect()
            }
            MenuOwner::Auth(_) => {
                let now = tab
                    .request()
                    .and_then(|request| tab::auth_kind(&request.auth));
                (0..tab::AUTH_KINDS.len())
                    .map(|kind| ApiAction::Auth {
                        kind,
                        chosen: now == Some(kind),
                    })
                    .collect()
            }
            _ => owner.entries(!self.sources.is_empty()),
        }
    }

    /// A name for a copy of the request `name`, which no request beside `file` has.
    pub fn free_copy_name(&self, file: &ApiFile, name: &str) -> String {
        fn names<'a>(items: &'a [ApiNode], folder: &str, out: &mut Vec<&'a str>) {
            for item in items {
                if folder_of(&item.path) == folder {
                    out.push(&item.name);
                }
                names(&item.children, folder, out);
            }
        }
        let mut taken = Vec::new();
        if let Some(tree) = self.trees.get(&file.source) {
            names(&tree.items, folder_of(&file.path), &mut taken);
        }
        let stem = format!("{name} copy");
        std::iter::once(stem.clone())
            .chain((2..).map(|n| format!("{stem} {n}")))
            .find(|name| !taken.contains(&name.as_str()))
            .unwrap_or(stem)
    }

    /// Whether a source has the folder. The collection's own folder has no row.
    pub fn has_folder(&self, source: ApiSourceId, folder: &str) -> bool {
        fn find(items: &[ApiNode], folder: &str) -> bool {
            items.iter().any(|item| {
                item.kind == ItemKind::Folder && item.path == folder || find(&item.children, folder)
            })
        }
        folder.is_empty()
            || self
                .trees
                .get(&source)
                .is_some_and(|tree| find(&tree.items, folder))
    }

    pub fn tab(&self, key: &str) -> Option<&ApiTab> {
        self.tabs.iter().find(|tab| tab.key == key)
    }

    pub fn tab_mut(&mut self, key: &str) -> Option<&mut ApiTab> {
        self.tabs.iter_mut().find(|tab| tab.key == key)
    }

    pub fn tab_of(&mut self, file: &ApiFile) -> Option<&mut ApiTab> {
        self.tabs.iter_mut().find(|tab| tab.file == *file)
    }

    /// The tab whose send this is.
    pub fn tab_sending(&mut self, id: ApiSendId) -> Option<&mut ApiTab> {
        self.tabs
            .iter_mut()
            .find(|tab| tab.running.as_ref().is_some_and(|run| run.id == id))
    }

    /// The host's list. A source the window did not know opens, and what belongs to a source that
    /// is gone goes with it. Answers with the sources whose tree is not known.
    pub fn take_sources(&mut self, sources: Vec<ApiSource>) -> Vec<ApiSourceId> {
        self.loaded = true;
        self.refusal = None;
        for source in &sources {
            if self.source(source.id).is_none() {
                self.open.insert(Node::Source(source.id));
            }
        }
        // A changed folder is another collection.
        let kept: Vec<ApiSourceId> = sources
            .iter()
            .filter(|new| {
                self.source(new.id)
                    .is_some_and(|old| old.collection == new.collection)
            })
            .map(|source| source.id)
            .collect();
        self.trees.retain(|id, _| kept.contains(id));
        self.sources = sources;
        let ids: HashSet<ApiSourceId> = self.sources.iter().map(|source| source.id).collect();
        self.open.retain(|node| ids.contains(&node.source()));
        if self
            .selected
            .as_ref()
            .is_some_and(|node| !ids.contains(&node.source()))
        {
            self.selected = None;
        }
        self.sources
            .iter()
            .map(|source| source.id)
            .filter(|id| !self.trees.contains_key(id))
            .collect()
    }

    /// The environment names of every source, merged: the picker's list.
    pub fn environments(&self) -> Vec<EnvironmentChoice> {
        let mut out: Vec<EnvironmentChoice> = Vec::new();
        for source in &self.sources {
            let Some(tree) = self.trees.get(&source.id) else {
                continue;
            };
            for environment in &tree.environments {
                match out.iter_mut().find(|known| known.name == environment.name) {
                    Some(known) => known.protected |= environment.protected,
                    None => out.push(EnvironmentChoice {
                        name: environment.name.clone(),
                        protected: environment.protected,
                    }),
                }
            }
        }
        out.sort_by_key(|choice| choice.name.to_lowercase());
        out
    }

    /// An environment of a source, by its name.
    pub fn environment(&self, source: ApiSourceId, name: &str) -> Option<&ApiEnvironment> {
        self.trees
            .get(&source)?
            .environments
            .iter()
            .find(|environment| environment.name == name)
    }

    /// The environment whose file this is.
    pub fn environment_at(&self, file: &ApiFile) -> Option<&ApiEnvironment> {
        self.trees
            .get(&file.source)?
            .environments
            .iter()
            .find(|environment| environment.path == file.path)
    }

    /// The rows of the section, with the content of a shut row left out.
    pub fn rows(&self) -> Vec<Row> {
        let mut out = Vec::new();
        for source in &self.sources {
            let node = Node::Source(source.id);
            let open = self.open.contains(&node);
            let tree = self.trees.get(&source.id);
            out.push(Row {
                node,
                depth: 0,
                label: source.name.clone(),
                open: Some(open),
                method: None,
                protected: false,
                missing: 0,
                problem: tree.and_then(|tree| tree.problem.clone()),
                loading: tree.is_none(),
            });
            let Some(tree) = tree.filter(|_| open) else {
                continue;
            };
            self.push_items(source.id, &tree.items, 1, &mut out);
            if tree.problem.is_some() && tree.environments.is_empty() {
                continue;
            }
            let node = Node::Environments(source.id);
            let open = self.open.contains(&node);
            out.push(Row {
                node,
                depth: 1,
                label: "Environments".to_string(),
                open: Some(open),
                method: None,
                protected: false,
                missing: 0,
                problem: None,
                loading: false,
            });
            for environment in tree.environments.iter().filter(|_| open) {
                out.push(Row {
                    node: Node::Environment(ApiFile {
                        source: source.id,
                        path: environment.path.clone(),
                    }),
                    depth: 2,
                    label: environment.name.clone(),
                    open: None,
                    method: None,
                    protected: environment.protected,
                    missing: environment.secrets.iter().filter(|(_, set)| !set).count(),
                    problem: environment.problem.clone(),
                    loading: false,
                });
            }
        }
        out
    }

    fn push_items(&self, source: ApiSourceId, items: &[ApiNode], depth: usize, out: &mut Vec<Row>) {
        for item in items {
            let file = ApiFile {
                source,
                path: item.path.clone(),
            };
            let folder = item.kind == ItemKind::Folder;
            let node = match folder {
                true => Node::Folder(file),
                false => Node::Request(file),
            };
            let open = folder.then(|| self.open.contains(&node));
            out.push(Row {
                node,
                depth,
                label: item.name.clone(),
                open,
                method: item.method.clone(),
                protected: false,
                missing: 0,
                problem: item.problem.clone(),
                loading: false,
            });
            if open == Some(true) {
                self.push_items(source, &item.children, depth + 1, out);
            }
        }
    }

    /// Every request, for the explorer's filter.
    pub fn quick_entries(&self) -> Vec<ApiEntry> {
        fn walk(source: &ApiSource, items: &[ApiNode], place: &str, out: &mut Vec<ApiEntry>) {
            for item in items {
                if item.kind == ItemKind::Folder {
                    walk(
                        source,
                        &item.children,
                        &format!("{place} / {}", item.name),
                        out,
                    );
                    continue;
                }
                out.push(ApiEntry {
                    file: ApiFile {
                        source: source.id,
                        path: item.path.clone(),
                    },
                    name: match &item.method {
                        Some(method) => format!("{method} {}", item.name),
                        None => item.name.clone(),
                    },
                    place: place.to_string(),
                });
            }
        }
        let mut out = Vec::new();
        for source in &self.sources {
            if let Some(tree) = self.trees.get(&source.id) {
                walk(source, &tree.items, &source.name, &mut out);
            }
        }
        out
    }

    /// Open every row above a file, so it is on screen, and select it.
    pub fn reveal(&mut self, file: &ApiFile) {
        self.open.insert(Node::Source(file.source));
        if is_environment(&file.path) {
            self.open.insert(Node::Environments(file.source));
            self.selected = Some(Node::Environment(file.clone()));
            return;
        }
        for (at, _) in file.path.match_indices('/') {
            self.open.insert(Node::Folder(ApiFile {
                source: file.source,
                path: file.path[..at].to_string(),
            }));
        }
        self.selected = Some(Node::Request(file.clone()));
    }

    /// An item moved: its tab, and the tabs of everything in it, follow. Answers with the old and
    /// the new key of each.
    pub fn moved(&mut self, from: &ApiFile, to: &ApiFile) -> Vec<(String, String)> {
        let follow = |file: &ApiFile| -> Option<ApiFile> {
            (file.source == from.source).then_some(())?;
            Some(ApiFile {
                source: to.source,
                path: moved_path(&file.path, &from.path, &to.path)?,
            })
        };
        let node = |node: &Node| match node {
            Node::Folder(file) => follow(file).map(Node::Folder),
            Node::Request(file) => follow(file).map(Node::Request),
            Node::Environment(file) => follow(file).map(Node::Environment),
            Node::Source(_) | Node::Environments(_) => None,
        };
        self.open = self
            .open
            .drain()
            .map(|old| node(&old).unwrap_or(old))
            .collect();
        if let Some(new) = self.selected.as_ref().and_then(node) {
            self.selected = Some(new);
        }
        let mut keys = Vec::new();
        for tab in &mut self.tabs {
            if let Some(file) = follow(&tab.file) {
                let key = api_key(&file);
                // A new name can leave the path as it was.
                if key != tab.key {
                    keys.push((std::mem::replace(&mut tab.key, key.clone()), key));
                }
                tab.file = file;
            }
        }
        keys
    }

    /// The host refused a request and does not say which. With sources, a read, a save and a send
    /// each get an answer of their own, so none of them is the one. With none the host does not
    /// serve the project, and everything that waits ends here.
    pub fn refused(&mut self, reason: String) {
        if self.loaded {
            self.problem = Some(reason);
            return;
        }
        for tab in &mut self.tabs {
            tab.saving = None;
            if tab.load == FileLoad::Loading {
                tab.load = FileLoad::Failed(reason.clone());
            }
            if let Some(id) = tab.running.as_ref().map(|running| running.id) {
                tab.done(id, Err(SendFailure::Failed(reason.clone())));
            }
        }
        self.refusal = Some(reason);
    }

    /// An item is gone: a tab with changes stays and says so. Answers with the tabs to close.
    pub fn removed(&mut self, file: &ApiFile) -> Vec<String> {
        let mut close = Vec::new();
        for tab in &mut self.tabs {
            if tab.file.source != file.source
                || moved_path(&tab.file.path, &file.path, "").is_none()
            {
                continue;
            }
            match tab.dirty() {
                true => tab.gone = true,
                false => close.push(tab.key.clone()),
            }
        }
        close
    }
}
