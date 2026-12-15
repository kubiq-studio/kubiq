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

use kubiq_proto::ids::ProjectId;

use crate::ext::SlotId;
use crate::state::kb::KbDocKey;
use crate::state::node::{Node, NodeCaps, NodeKind, NodeUri};

/// Whether a project path names a query file: its name ends in `.sql`, in any letter case. The
/// item tab and the DB lens's leaf filter both ask this.
pub fn is_query_path(path: &str) -> bool {
    path.to_ascii_lowercase().ends_with(".sql")
}

/// One facet of a node: an id in the facet container (`ext::facet`).
pub type FacetId = SlotId;

/// What names one item tab.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ItemKey {
    /// The tab key of the store that holds the item's buffer.
    pub tab: String,
}

impl ItemKey {
    pub fn new(tab: impl Into<String>) -> Self {
        Self { tab: tab.into() }
    }

    /// The knowledge-base document this item is, for an item that is one.
    pub fn doc(&self) -> Option<KbDocKey> {
        KbDocKey::from_tab_key(&self.tab)
    }

    /// Whether this item is a knowledge-base document rather than a project file.
    pub fn is_doc(&self) -> bool {
        self.doc().is_some()
    }

    /// Whether this item is a query file: a project file whose name ends in `.sql`. The DB lens
    /// draws these and no other project file.
    pub fn is_query_file(&self) -> bool {
        if self.is_doc() {
            return false;
        }
        let (path, subject) = crate::state::editor::from_tab_key(&self.tab);
        subject == crate::state::editor::Subject::File && is_query_path(&path)
    }

    /// The item in the shared node vocabulary, for the facets to claim. A project file is a
    /// `File`, a knowledge-base document a `Document`. With no project (a guest file dropped in
    /// from outside every project) the node has no address.
    pub fn describe(&self, project: Option<ProjectId>) -> Node {
        let path = match self.doc() {
            Some(doc) => doc.path,
            None => crate::state::editor::from_tab_key(&self.tab).0,
        };
        let (uri, kind) = match self.doc() {
            Some(doc) => (
                project.map(|p| NodeUri::kb(p, doc.source, &doc.path)),
                NodeKind::Document,
            ),
            None => (project.map(|p| NodeUri::file(p, &path)), NodeKind::File),
        };
        Node {
            label: path.rsplit('/').next().unwrap_or(&path).to_string(),
            uri,
            kind,
            badges: Vec::new(),
            caps: NodeCaps::LEAF,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kubiq_proto::ids::KbSourceId;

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
    fn a_query_file_is_a_project_file_ending_in_sql() {
        assert!(ItemKey::new("q/report.sql").is_query_file());
        assert!(ItemKey::new("q/REPORT.SQL").is_query_file());
        assert!(!ItemKey::new("src/main.rs").is_query_file());
        let source = KbSourceId::generate();
        let doc = ItemKey::new(crate::state::kb::kb_tab_key(source, "notes.sql"));
        assert!(!doc.is_query_file());
    }
}
