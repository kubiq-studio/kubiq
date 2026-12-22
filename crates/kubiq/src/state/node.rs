//! The node model every explorer source shares (`inbox-unified-explorer` §4).
//!
//! ```text
//! Source   a root the user configured: the project files, a KB source, a data connection,
//!          the query store
//!   Node   a thing inside a source: a folder, a file, a database, a table …
//! ```
//!
//! **A node is a description, not a store.** Each explorer keeps its own loaded tree — the file
//! tree, a KB source's tree, a connection's structure — and describes a row of it as a [`Node`]
//! when something outside the explorer needs to ask about it: what it is, what it can do, and
//! where it lives. [`NodeSource`] is that description, spoken by each explorer's state. It is an
//! adapter over the message families that exist: the bus gets no generic "children" message.
//!
//! **A node's address is a [`NodeUri`]**, `kubiq://<project>[@<workspace>]/<source>/<path…>`.
//! The workspace slot is written from the start, so the workspace axis needs no migration. The
//! interface holds no host path in it: a file is a project id plus a `rel_path`, as everywhere.

use std::fmt;

use kubiq_proto::ids::{DbConnId, KbSourceId, ProjectId};

const SCHEME: &str = "kubiq://";

/// A kind of root the explorer draws a section for. A lens names the kinds it shows
/// (`LensSpec::roots`); the explorer draws one section per kind, in this order.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum RootKind {
    /// The project's files.
    Files,
    /// The knowledge base's sources.
    Kb,
    /// The database connections.
    Data,
    /// The project's private query store.
    Queries,
    /// The object stores and file servers.
    Storage,
    /// The API sources: request collections and their environments.
    Apis,
}

impl RootKind {
    /// Every kind, in the order the explorer draws its sections.
    pub const ALL: [RootKind; 6] = [
        RootKind::Files,
        RootKind::Kb,
        RootKind::Data,
        RootKind::Queries,
        RootKind::Storage,
        RootKind::Apis,
    ];

    /// The section's heading.
    pub fn label(self) -> &'static str {
        match self {
            RootKind::Files => "Files",
            RootKind::Kb => "Knowledge base",
            RootKind::Data => "Databases",
            RootKind::Queries => "Queries",
            RootKind::Storage => "Storage",
            RootKind::Apis => "APIs",
        }
    }
}

/// The source a node belongs to, as its address names it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum SourceRef {
    /// The project's own files, in the workspace on screen.
    Files,
    /// A knowledge-base source of the project.
    Kb(KbSourceId),
    /// A saved data connection.
    Data(DbConnId),
    /// The project's private query store.
    Queries,
}

impl SourceRef {
    /// The source segment of an address. A source with an id writes it as a second segment.
    pub fn slug(&self) -> &'static str {
        match self {
            SourceRef::Files => "files",
            SourceRef::Kb(_) => "kb",
            SourceRef::Data(_) => "data",
            SourceRef::Queries => "queries",
        }
    }

    /// Whether the source follows the workspace on screen. Only the project's own files do.
    pub fn is_workspace_scoped(&self) -> bool {
        matches!(self, SourceRef::Files)
    }
}

/// The address of a node: `kubiq://<project>[@<workspace>]/<source>[/<id>]/<path…>`.
///
/// `path` is a list of segments, each written escaped, so a segment may hold a `/` (a table name)
/// without being read as two. A file's `rel_path` is its segments joined by `/`. An empty `path`
/// is the source's own root.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct NodeUri {
    pub project: ProjectId,
    /// The workspace (git worktree) the node was read in. `None` for a project-scoped source,
    /// and for a workspace-scoped one read in the workspace on screen.
    pub workspace: Option<String>,
    pub source: SourceRef,
    pub path: Vec<String>,
}

impl NodeUri {
    pub fn new(project: ProjectId, source: SourceRef, path: Vec<String>) -> Self {
        Self {
            project,
            workspace: None,
            source,
            path,
        }
    }

    /// A project file, from its `rel_path`.
    pub fn file(project: ProjectId, rel_path: &str) -> Self {
        Self::new(project, SourceRef::Files, split_rel(rel_path))
    }

    /// A file of the project's query store, from its path inside the store.
    pub fn query(project: ProjectId, path: &str) -> Self {
        Self::new(project, SourceRef::Queries, split_rel(path))
    }

    /// A document of a KB source, from its path inside the source.
    pub fn kb(project: ProjectId, source: KbSourceId, rel_path: &str) -> Self {
        Self::new(project, SourceRef::Kb(source), split_rel(rel_path))
    }

    /// A node of a data connection, from its segments: database, schema, object, column.
    pub fn data(project: ProjectId, conn: DbConnId, path: Vec<String>) -> Self {
        Self::new(project, SourceRef::Data(conn), path)
    }

    /// The same node, read in a named workspace. Ignored for a project-scoped source.
    pub fn in_workspace(mut self, workspace: impl Into<String>) -> Self {
        if self.source.is_workspace_scoped() {
            self.workspace = Some(workspace.into());
        }
        self
    }

    /// The path as a `rel_path`: its segments joined by `/`. Empty for the source's root.
    pub fn rel_path(&self) -> String {
        self.path.join("/")
    }

    /// The last segment, or empty for a source's root.
    pub fn name(&self) -> &str {
        self.path.last().map(String::as_str).unwrap_or("")
    }

    /// The node one level up. `None` for a source's root.
    pub fn parent(&self) -> Option<NodeUri> {
        if self.path.is_empty() {
            return None;
        }
        let mut up = self.clone();
        up.path.pop();
        Some(up)
    }

    /// The node one level down.
    pub fn child(&self, segment: impl Into<String>) -> NodeUri {
        let mut down = self.clone();
        down.path.push(segment.into());
        down
    }

    /// Whether `self` is `other` or sits under it.
    pub fn is_within(&self, other: &NodeUri) -> bool {
        self.project == other.project
            && self.workspace == other.workspace
            && self.source == other.source
            && self.path.starts_with(&other.path)
    }

    /// Read an address back. `None` for text that is not one: parsing is total, as for a link.
    pub fn parse(text: &str) -> Option<NodeUri> {
        let rest = text.strip_prefix(SCHEME)?;
        // A locus or a lens preference is not part of the node's address.
        let rest = rest.split(['#', '?']).next().unwrap_or(rest);
        let mut segments = rest.split('/');
        let head = segments.next()?;
        let (project, workspace) = match head.split_once('@') {
            Some((project, workspace)) if !workspace.is_empty() => {
                (project, Some(decode(workspace)?))
            }
            Some(_) => return None,
            None => (head, None),
        };
        let project: ProjectId = project.parse().ok()?;
        let source = match segments.next()? {
            "files" => SourceRef::Files,
            "queries" => SourceRef::Queries,
            "kb" => SourceRef::Kb(segments.next()?.parse().ok()?),
            "data" => SourceRef::Data(segments.next()?.parse().ok()?),
            _ => return None,
        };
        if workspace.is_some() && !source.is_workspace_scoped() {
            return None;
        }
        let mut path = Vec::new();
        for segment in segments {
            if segment.is_empty() {
                return None;
            }
            path.push(decode(segment)?);
        }
        Some(NodeUri {
            project,
            workspace,
            source,
            path,
        })
    }
}

impl fmt::Display for NodeUri {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{SCHEME}{}", self.project)?;
        if let Some(workspace) = &self.workspace {
            write!(f, "@{}", encode(workspace))?;
        }
        write!(f, "/{}", self.source.slug())?;
        match &self.source {
            SourceRef::Kb(id) => write!(f, "/{id}")?,
            SourceRef::Data(id) => write!(f, "/{id}")?,
            SourceRef::Files | SourceRef::Queries => {}
        }
        for segment in &self.path {
            write!(f, "/{}", encode(segment))?;
        }
        Ok(())
    }
}

/// A `rel_path` as segments. Empty for the root.
fn split_rel(rel_path: &str) -> Vec<String> {
    rel_path
        .split('/')
        .filter(|segment| !segment.is_empty())
        .map(str::to_string)
        .collect()
}

/// Escape one segment: `%`, `/`, `?`, `#`, `@`, a space and the control bytes.
fn encode(segment: &str) -> String {
    let mut out = String::with_capacity(segment.len());
    for ch in segment.chars() {
        match ch {
            '%' | '/' | '?' | '#' | '@' | ' ' | '\u{0}'..='\u{1f}' | '\u{7f}' => {
                out.push_str(&format!("%{:02X}", ch as u32))
            }
            _ => out.push(ch),
        }
    }
    out
}

/// Undo [`encode`]. A malformed escape fails the whole parse.
fn decode(segment: &str) -> Option<String> {
    let raw = segment.as_bytes();
    let mut out = Vec::with_capacity(raw.len());
    let mut at = 0;
    while at < raw.len() {
        if raw[at] == b'%' {
            let hex = std::str::from_utf8(raw.get(at + 1..at + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            at += 3;
        } else {
            out.push(raw[at]);
            at += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// What a node is. One vocabulary over every source, so a lens can name the kinds it is home
/// for and a facet the kinds it claims.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NodeKind {
    /// A source's own root row.
    Source,
    Folder,
    File,
    /// A file of a knowledge-base source.
    Document,
    /// A file a query driver claims by extension.
    QueryFile,
    Connection,
    Database,
    Schema,
    /// A row that groups children of one kind: "Tables", "Admin".
    Group,
    Table,
    View,
    Function,
    /// Any other database object: a sequence, a type, a synonym.
    Object,
    Column,
    Collection,
    Prefix,
    /// A line of text that is not a thing: "(no objects)".
    Note,
    /// An entry an edition contributed, named by its slot.
    Contributed(crate::ext::SlotId),
}

/// What a node can do. A capability, never an IDE-only branch: a row with `children` has a
/// twisty, whatever its source.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NodeCaps {
    pub children: bool,
    pub rename: bool,
    pub delete: bool,
    pub write: bool,
    pub drag: bool,
    pub drop: bool,
}

impl NodeCaps {
    /// A node with children and nothing else.
    pub const CONTAINER: NodeCaps = NodeCaps {
        children: true,
        rename: false,
        delete: false,
        write: false,
        drag: false,
        drop: false,
    };

    /// A node with nothing at all.
    pub const LEAF: NodeCaps = NodeCaps {
        children: false,
        rename: false,
        delete: false,
        write: false,
        drag: false,
        drop: false,
    };
}

/// A short mark drawn after a node's label.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Badge {
    /// The source cannot be written.
    ReadOnly,
    /// A dim count or estimate: a row count, a member count.
    Detail(String),
    /// The node's children could not be read.
    Failed(String),
}

/// One node, described. What the explorer draws for a row and what a lens or a facet decides on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    /// `None` for a row that is not a thing and has no address: a group, a note.
    pub uri: Option<NodeUri>,
    pub kind: NodeKind,
    pub label: String,
    pub badges: Vec<Badge>,
    pub caps: NodeCaps,
}

/// The node vocabulary one explorer state speaks. An adapter in the interface, over the messages
/// its source already has.
pub trait NodeSource {
    /// The key a row of this source is found by.
    type Key;

    /// The source's own root nodes, in the order the explorer draws them. The project is the one
    /// the explorer shows: it is the first segment of every address.
    fn roots(&self, project: ProjectId) -> Vec<Node>;

    /// The node at `key`, when the loaded tree holds one.
    fn node(&self, project: ProjectId, key: &Self::Key) -> Option<Node>;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project() -> ProjectId {
        ProjectId::generate()
    }

    #[test]
    fn a_file_address_round_trips() {
        let uri = NodeUri::file(project(), "src/main file.rs");
        let text = uri.to_string();
        assert!(text.ends_with("/files/src/main%20file.rs"), "{text}");
        assert_eq!(NodeUri::parse(&text), Some(uri.clone()));
        assert_eq!(uri.rel_path(), "src/main file.rs");
        assert_eq!(uri.name(), "main file.rs");
    }

    #[test]
    fn a_data_segment_keeps_its_slash() {
        let conn = DbConnId::generate();
        let uri = NodeUri::data(project(), conn, vec!["shop".into(), "a/b".into()]);
        let text = uri.to_string();
        assert!(text.ends_with("/shop/a%2Fb"), "{text}");
        assert_eq!(NodeUri::parse(&text), Some(uri));
    }

    #[test]
    fn the_workspace_is_written_for_files_only() {
        let p = project();
        let file = NodeUri::file(p, "a.rs").in_workspace("feat/x");
        assert_eq!(file.workspace.as_deref(), Some("feat/x"));
        let text = file.to_string();
        assert!(text.contains("@feat%2Fx/files/"), "{text}");
        assert_eq!(NodeUri::parse(&text), Some(file));
        let kb = NodeUri::kb(p, KbSourceId::generate(), "a.md").in_workspace("main");
        assert_eq!(kb.workspace, None);
    }

    #[test]
    fn a_lens_and_a_locus_are_not_the_address() {
        let uri = NodeUri::file(project(), "a.rs");
        let text = format!("{uri}?lens=ide#L4");
        assert_eq!(NodeUri::parse(&text), Some(uri));
    }

    #[test]
    fn what_is_not_an_address_is_none() {
        let p = project();
        for text in [
            "https://x/files/a",
            "kubiq://nope/files/a",
            &format!("kubiq://{p}/view/a"),
            &format!("kubiq://{p}/files//a"),
            &format!("kubiq://{p}/files/%zz"),
            &format!("kubiq://{p}@/files/a"),
            &format!("kubiq://{p}@main/queries/a.sql"),
        ] {
            assert_eq!(NodeUri::parse(text), None, "{text}");
        }
    }

    #[test]
    fn parent_child_and_within() {
        let root = NodeUri::file(project(), "");
        let leaf = root.child("src").child("lib.rs");
        assert_eq!(leaf.parent(), Some(root.child("src")));
        assert!(leaf.is_within(&root));
        assert!(!root.is_within(&leaf));
        assert_eq!(root.parent(), None);
    }
}
