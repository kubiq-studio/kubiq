//! The item tab (`inbox-unified-explorer` §6.2): one tab kind that opens a node, whatever its
//! source, and draws it on a facet.
//!
//! **An item is named by its tab key**, the key the store that holds its buffer already uses: a
//! project file's `rel_path` (or the path behind a diff prefix, `state::editor::tab_key`), or a
//! knowledge-base document's `kb:<source>:<path>` (`state::kb::kb_tab_key`). The key is what a
//! saved layout writes, so a layout from before the item tab restores into one.
//!
//! **The active facet is not part of the key.** The dock keys its panels by kind, so a facet in the
//! key would re-key the panel on every subtab press. The window keeps the active facet beside the
//! key (`AppState::item_facets`). The saved layout does not write it, so a restored tab opens on
//! its first facet.

use kubiq_proto::ids::{KbSourceId, ProjectId};

use crate::ext::SlotId;
use crate::state::kb::KbDocKey;
use crate::state::node::{Node, NodeCaps, NodeKind, NodeUri};

/// Whether a project path names a query file: its name ends in `.sql`, in any letter case. The
/// item tab and the DB lens's leaf filter both ask this.
pub fn is_query_path(path: &str) -> bool {
    path.to_ascii_lowercase().ends_with(".sql")
}

/// What starts the tab key of a query store file: `queries://<path>`. No other tab key starts with
/// it. A project file's key is a relative path, perhaps behind a diff prefix
/// (`state::editor::tab_key`). The explorer never makes a path with an empty segment, so a folder
/// named `queries:` is never followed by `//`. A guest file's key is an absolute path, and an
/// absolute path does not start with `queries:`.
pub const QUERY_TAB_PREFIX: &str = "queries://";

/// The tab key of the query store file at `path`.
pub fn query_tab_key(path: &str) -> String {
    format!("{QUERY_TAB_PREFIX}{path}")
}

/// One facet of a node: an id in the facet container (`ext::facet`).
pub type FacetId = SlotId;

/// The node one crumb of the breadcrumb names. A press reveals it in the explorer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CrumbTarget {
    /// A project path. The empty path is the project row.
    File(String),
    /// A path in a KB source. The empty path is the source row.
    Kb(KbDocKey),
    /// A path in the query store. The empty path is the Queries section.
    Query(String),
}

/// One crumb: what it says and the node it names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Crumb {
    pub label: String,
    pub target: CrumbTarget,
}

/// The crumbs of `path` under a root crumb: the root, then one crumb for each segment.
fn crumbs_under(root: &str, path: &str, target: impl Fn(String) -> CrumbTarget) -> Vec<Crumb> {
    let mut out = vec![Crumb {
        label: root.to_string(),
        target: target(String::new()),
    }];
    let mut walked = String::new();
    for segment in path.split('/').filter(|segment| !segment.is_empty()) {
        if !walked.is_empty() {
            walked.push('/');
        }
        walked.push_str(segment);
        out.push(Crumb {
            label: segment.to_string(),
            target: target(walked.clone()),
        });
    }
    out
}

/// What names one item tab.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ItemKey {
    /// The tab key of the store that holds the item's buffer.
    pub tab: String,
    /// The workspace root the item reads from, when it is not the root on screen (§11). `None` is
    /// the root whose arrangement holds the tab. Only a project file has one: the tab reads the
    /// buffer of that root's editor, and wears the branch mark.
    pub workspace: Option<ProjectId>,
}

impl ItemKey {
    pub fn new(tab: impl Into<String>) -> Self {
        Self {
            tab: tab.into(),
            workspace: None,
        }
    }

    /// A project file's tab that reads from another workspace root.
    pub fn in_workspace(tab: impl Into<String>, root: ProjectId) -> Self {
        Self {
            tab: tab.into(),
            workspace: Some(root),
        }
    }

    /// Whether the item reads from a workspace that is not on screen.
    pub fn is_foreign(&self) -> bool {
        self.workspace.is_some()
    }

    /// The knowledge-base document this item is, for an item that is one.
    pub fn doc(&self) -> Option<KbDocKey> {
        KbDocKey::from_tab_key(&self.tab)
    }

    /// The query store path this item is, for a store file.
    pub fn store_query(&self) -> Option<&str> {
        self.tab.strip_prefix(QUERY_TAB_PREFIX)
    }

    /// Whether this item is a file of the query store, which no project file store holds.
    pub fn is_store_query(&self) -> bool {
        self.store_query().is_some()
    }

    /// The address a query file's connection is cached under: `queries/<path>` for a store file,
    /// `files/<path>` for a project query file. `None` for any other item.
    pub fn query_address(&self) -> Option<String> {
        if let Some(path) = self.store_query() {
            return Some(format!("queries/{path}"));
        }
        self.is_query_file()
            .then(|| format!("files/{}", crate::state::editor::from_tab_key(&self.tab).0))
    }

    /// Whether this item is a knowledge-base document rather than a project file.
    pub fn is_doc(&self) -> bool {
        self.doc().is_some()
    }

    /// Whether this item is a query file: a query store file, or a project file whose name ends in
    /// `.sql`. The DB lens draws these and no other project file.
    pub fn is_query_file(&self) -> bool {
        if self.is_store_query() {
            return true;
        }
        if self.is_doc() {
            return false;
        }
        let (path, subject) = crate::state::editor::from_tab_key(&self.tab);
        subject == crate::state::editor::Subject::File && is_query_path(&path)
    }

    /// The breadcrumb of the item (§6.2): the root's label, then each segment of the path. The
    /// root of a project file is "Files", of a query store file "Queries", of a KB document the
    /// source's name (`kb_name`), or "Knowledge base" when the window does not know the source.
    pub fn crumbs(&self, kb_name: impl Fn(KbSourceId) -> Option<String>) -> Vec<Crumb> {
        if let Some(path) = self.store_query() {
            return crumbs_under("Queries", path, CrumbTarget::Query);
        }
        if let Some(doc) = self.doc() {
            let source = doc.source;
            let root = kb_name(source).unwrap_or_else(|| "Knowledge base".to_string());
            return crumbs_under(&root, &doc.path, |path| {
                CrumbTarget::Kb(KbDocKey::new(source, path))
            });
        }
        let path = crate::state::editor::from_tab_key(&self.tab).0;
        crumbs_under("Files", &path, CrumbTarget::File)
    }

    /// The item in the shared node vocabulary, for the facets to claim. A project file is a
    /// `File`, a project `.sql` file and a query store file a `QueryFile`, a knowledge-base
    /// document a `Document`. With no project (a guest file dropped in from outside every project)
    /// the node has no address.
    pub fn describe(&self, project: Option<ProjectId>) -> Node {
        if let Some(path) = self.store_query() {
            return Node {
                label: path.rsplit('/').next().unwrap_or(path).to_string(),
                uri: project.map(|p| NodeUri::query(p, path)),
                kind: NodeKind::QueryFile,
                badges: Vec::new(),
                caps: NodeCaps::LEAF,
            };
        }
        let path = match self.doc() {
            Some(doc) => doc.path,
            None => crate::state::editor::from_tab_key(&self.tab).0,
        };
        let (uri, kind) = match self.doc() {
            Some(doc) => (
                project.map(|p| NodeUri::kb(p, doc.source, &doc.path)),
                NodeKind::Document,
            ),
            None if self.is_query_file() => (
                project.map(|p| self.file_uri(p, &path)),
                NodeKind::QueryFile,
            ),
            None => (project.map(|p| self.file_uri(p, &path)), NodeKind::File),
        };
        Node {
            label: path.rsplit('/').next().unwrap_or(&path).to_string(),
            uri,
            kind,
            badges: Vec::new(),
            caps: NodeCaps::LEAF,
        }
    }

    /// A project file's address, with the workspace it reads from when that is not on screen.
    fn file_uri(&self, project: ProjectId, path: &str) -> NodeUri {
        let uri = NodeUri::file(project, path);
        match self.workspace {
            Some(root) => uri.in_workspace(root.to_string()),
            None => uri,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(crumbs: &[Crumb]) -> Vec<&str> {
        crumbs.iter().map(|crumb| crumb.label.as_str()).collect()
    }

    #[test]
    fn a_file_s_breadcrumb_starts_at_files() {
        let crumbs = ItemKey::new("src/app/mod.rs").crumbs(|_| None);
        assert_eq!(labels(&crumbs), ["Files", "src", "app", "mod.rs"]);
        assert_eq!(crumbs[0].target, CrumbTarget::File(String::new()));
        assert_eq!(crumbs[2].target, CrumbTarget::File("src/app".into()));
        assert_eq!(crumbs[3].target, CrumbTarget::File("src/app/mod.rs".into()));
    }

    #[test]
    fn a_document_s_breadcrumb_starts_at_its_source() {
        let source = KbSourceId::generate();
        let item = ItemKey::new(crate::state::kb::kb_tab_key(source, "guide/a.md"));
        let crumbs = item.crumbs(|id| (id == source).then(|| "handbook".to_string()));
        assert_eq!(labels(&crumbs), ["handbook", "guide", "a.md"]);
        assert_eq!(crumbs[0].target, CrumbTarget::Kb(KbDocKey::new(source, "")));
        assert_eq!(
            crumbs[1].target,
            CrumbTarget::Kb(KbDocKey::new(source, "guide"))
        );
        let unknown = item.crumbs(|_| None);
        assert_eq!(unknown[0].label, "Knowledge base");
    }

    #[test]
    fn a_store_query_s_breadcrumb_starts_at_queries() {
        let crumbs = ItemKey::new(query_tab_key("reports/top.sql")).crumbs(|_| None);
        assert_eq!(labels(&crumbs), ["Queries", "reports", "top.sql"]);
        assert_eq!(crumbs[0].target, CrumbTarget::Query(String::new()));
        assert_eq!(
            crumbs[2].target,
            CrumbTarget::Query("reports/top.sql".into())
        );
    }

    #[test]
    fn a_file_and_a_document_are_told_apart_by_their_key() {
        let project = ProjectId::generate();
        let file = ItemKey::new("src/main.rs");
        assert!(!file.is_doc());
        let node = file.describe(Some(project));
        assert_eq!(node.kind, NodeKind::File);
        assert_eq!(node.label, "main.rs");
        assert_eq!(file.describe(None).uri, None);

        let source = KbSourceId::generate();
        let doc = ItemKey::new(crate::state::kb::kb_tab_key(source, "guide/a.md"));
        assert_eq!(doc.doc(), Some(KbDocKey::new(source, "guide/a.md")));
        let node = doc.describe(Some(project));
        assert_eq!(node.kind, NodeKind::Document);
        assert_eq!(node.uri, Some(NodeUri::kb(project, source, "guide/a.md")));
    }

    #[test]
    fn a_tab_of_another_workspace_writes_it_into_its_address() {
        let project = ProjectId::generate();
        let root = ProjectId::generate();
        let item = ItemKey::in_workspace("src/main.rs", root);
        assert!(item.is_foreign());
        assert_ne!(item, ItemKey::new("src/main.rs"));
        let uri = item.describe(Some(project)).uri.expect("an address");
        assert_eq!(uri.workspace, Some(root.to_string()));
        assert_eq!(
            uri,
            NodeUri::file(project, "src/main.rs").in_workspace(root.to_string())
        );
    }

    #[test]
    fn a_query_file_is_a_project_file_ending_in_sql() {
        assert!(ItemKey::new("q/report.sql").is_query_file());
        assert!(ItemKey::new("q/REPORT.SQL").is_query_file());
        assert!(!ItemKey::new("src/main.rs").is_query_file());
        let source = KbSourceId::generate();
        let doc = ItemKey::new(crate::state::kb::kb_tab_key(source, "notes.sql"));
        assert!(!doc.is_query_file());
    }

    #[test]
    fn a_store_query_has_its_own_address() {
        let project = ProjectId::generate();
        let item = ItemKey::new(query_tab_key("reports/top.sql"));
        assert_eq!(item.store_query(), Some("reports/top.sql"));
        assert!(item.is_query_file());
        assert_eq!(
            item.query_address().as_deref(),
            Some("queries/reports/top.sql")
        );
        let node = item.describe(Some(project));
        assert_eq!(node.kind, NodeKind::QueryFile);
        assert_eq!(node.label, "top.sql");
        assert_eq!(node.uri, Some(NodeUri::query(project, "reports/top.sql")));

        let file = ItemKey::new("sql/one.sql");
        assert!(!file.is_store_query());
        // A project file whose name looks like the prefix stays a project file.
        let lookalike = ItemKey::new("queries:x.sql");
        assert!(!lookalike.is_store_query());
        assert_eq!(
            lookalike.query_address().as_deref(),
            Some("files/queries:x.sql")
        );
        assert_eq!(file.query_address().as_deref(), Some("files/sql/one.sql"));
        assert_eq!(file.describe(Some(project)).kind, NodeKind::QueryFile);
        assert_eq!(ItemKey::new("src/main.rs").query_address(), None);
    }
}
