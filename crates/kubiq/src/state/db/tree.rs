//! The explorer's structure tree: nodes, what each has loaded, the flattened rows, the filter and
//! the right-click menu's pure half.
//!
//! Levels follow the driver contract: connection → database → [schema] → object group → object →
//! folder (Columns, Constraints, Indexes, Triggers) → column or part. One `Table` listing answers
//! all the folders of a table. A document connection (MongoDB, Cosmos DB) has connection → database → collection →
//! the Indexes folder → index, with no schema level. A node's children are fetched the first time it is expanded, by one `DbTree` request
//! whose `DbNode` is derived from the node alone ([`Node::request`]); the groups under a schema (or
//! a database without schemas) arrive together with their objects, because one `Objects` listing
//! answers all of them. **No GPUI value but two handles** — the tree's scroll and the keyboard's
//! focus — and nothing here sends: every mutator answers with the request the caller should make.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Utc};
use kubiq_proto::db::{
    AdminFeature, CollKind, CollRef, CollectionInfo, ColumnMeta, DbConnState, DbConnection, DbKind,
    DbListing, DbNode, DbObject, ObjectKind, PartKind, StructureScope, TablePart, TableRef,
    engine_has_advanced,
};
use kubiq_proto::ids::{DbConnId, DbProbeId, ProjectId};

use crate::ext::{SlotId, ids};
use crate::state::node::{self, Badge, NodeCaps, NodeUri};
use crate::state::tree::{self as gtree, TreeNode, TreeState};

/// What a node is.
#[derive(Clone, Debug)]
pub enum NodeKind {
    Connection,
    Database(String),
    Schema {
        database: String,
        schema: String,
    },
    Group(ObjectKind),
    Object(DbObject),
    /// A folder under a table, a view or a synonym.
    Folder(TableFolder),
    Column {
        pk: bool,
    },
    /// A constraint, an index or a trigger of a table: what it covers is the row's detail.
    Part(PartKind),
    /// A line of text under a node: "(no objects)".
    Note,
    /// The Admin group under an advanced connection, after its databases.
    Admin,
    /// A row of the Admin group, named by its entry in `ext::db_admin`: a press runs the entry.
    AdminPanel(SlotId),
    /// A collection (MongoDB) or a container (Cosmos DB) of a document store's database.
    Collection {
        database: String,
        info: CollectionInfo,
    },
    /// The Indexes folder under a collection.
    Indexes(CollRef),
    /// One index of a collection: its keys are the row's detail.
    Index {
        unique: bool,
    },
}

/// The folders under a table, in display order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TableFolder {
    Columns,
    /// The primary key, and the unique, foreign key and check constraints.
    Constraints,
    Indexes,
    Triggers,
}

impl TableFolder {
    pub fn label(self) -> &'static str {
        match self {
            TableFolder::Columns => "Columns",
            TableFolder::Constraints => "Constraints",
            TableFolder::Indexes => "Indexes",
            TableFolder::Triggers => "Triggers",
        }
    }

    fn of(part: PartKind) -> TableFolder {
        match part {
            PartKind::PrimaryKey | PartKind::Unique | PartKind::ForeignKey | PartKind::Check => {
                TableFolder::Constraints
            }
            PartKind::UniqueIndex | PartKind::Index => TableFolder::Indexes,
            PartKind::Trigger => TableFolder::Triggers,
        }
    }
}

/// The base's own Admin rows, for the panels that write a count on theirs. Each is a seeded entry
/// of `ext::db_admin`, and [`Self::id`] is its id there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdminPanel {
    Activity,
    /// PostgreSQL's principals panel.
    Roles,
    /// SQL Server's principals panel: the same panel as [`Self::Roles`], under its own row.
    Logins,
    Tablespaces,
    Settings,
}

impl AdminPanel {
    pub fn id(self) -> SlotId {
        match self {
            AdminPanel::Activity => ids::DB_ADMIN_ACTIVITY,
            AdminPanel::Roles => ids::DB_ADMIN_ROLES,
            AdminPanel::Logins => ids::DB_ADMIN_LOGINS,
            AdminPanel::Tablespaces => ids::DB_ADMIN_TABLESPACES,
            AdminPanel::Settings => ids::DB_ADMIN_SETTINGS,
        }
    }
}

/// Where a node's children stand.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Load {
    /// Not fetched yet.
    Idle,
    Loading,
    Done,
    /// Shown on the node, in the danger colour.
    Failed(String),
}

#[derive(Clone, Debug)]
pub struct Node {
    /// Unique in the whole tree: `<conn>/d:main/g:Tables/o:users`.
    pub id: String,
    pub conn: DbConnId,
    pub kind: NodeKind,
    pub label: String,
    /// Dim text after the label: a column type, a member count, a synonym's target.
    pub detail: String,
    pub expanded: bool,
    pub load: Load,
    pub children: Vec<Node>,
    /// When the children were read, for children that may be out of date: they came from the
    /// structure the host keeps, or the connection went down after they were read. They are read
    /// again once the connection is up.
    pub kept: Option<DateTime<Utc>>,
}

impl Node {
    fn new(parent: &str, tag: &str, conn: DbConnId, kind: NodeKind, label: &str) -> Node {
        let load = match kind {
            NodeKind::Group(_)
            | NodeKind::Folder(_)
            | NodeKind::Column { .. }
            | NodeKind::Part(_)
            | NodeKind::Note
            | NodeKind::Admin
            | NodeKind::AdminPanel(_)
            | NodeKind::Collection { .. }
            | NodeKind::Index { .. } => Load::Done,
            NodeKind::Object(ref obj) if !obj.kind.is_relation() => Load::Done,
            _ => Load::Idle,
        };
        Node {
            id: format!("{parent}/{tag}:{label}"),
            conn,
            kind,
            label: label.to_string(),
            detail: String::new(),
            expanded: false,
            load,
            children: Vec::new(),
            kept: None,
        }
    }

    /// The root node of a saved connection.
    pub fn connection(conn: DbConnId, label: &str) -> Node {
        Node {
            id: conn.to_string(),
            conn,
            kind: NodeKind::Connection,
            label: label.to_string(),
            detail: String::new(),
            expanded: false,
            load: Load::Idle,
            children: Vec::new(),
            kept: None,
        }
    }

    /// Whether the row has a disclosure arrow.
    pub fn expandable(&self) -> bool {
        match &self.kind {
            NodeKind::Column { .. }
            | NodeKind::Part(_)
            | NodeKind::Note
            | NodeKind::AdminPanel(_)
            | NodeKind::Index { .. } => false,
            // A sequence, a function or a type has no columns.
            NodeKind::Object(obj) => obj.kind.is_relation(),
            _ => true,
        }
    }

    /// The `ext::db_admin` entry a press on this row runs, for a row of the Admin group.
    pub fn admin_panel(&self) -> Option<SlotId> {
        match self.kind {
            NodeKind::AdminPanel(panel) => Some(panel),
            _ => None,
        }
    }

    /// The table a double-click opens: relations only.
    pub fn table_ref(&self) -> Option<TableRef> {
        match &self.kind {
            NodeKind::Object(obj) if obj.kind.is_relation() => Some(obj.table_ref()),
            _ => None,
        }
    }

    /// The database this node sits in, for a SQL editor opened from it.
    pub fn database(&self) -> Option<String> {
        match &self.kind {
            NodeKind::Database(name) => Some(name.clone()),
            NodeKind::Schema { database, .. } => Some(database.clone()),
            NodeKind::Object(obj) => obj.database.clone(),
            NodeKind::Collection { database, .. } => Some(database.clone()),
            _ => None,
        }
    }

    /// The collection a double-click opens in a document tab, with what the explorer knows of it.
    pub fn collection(&self) -> Option<(CollRef, &CollectionInfo)> {
        match &self.kind {
            NodeKind::Collection { database, info } => {
                Some((CollRef::new(database.clone(), info.name.clone()), info))
            }
            _ => None,
        }
    }

    /// What a DBML export of this node asks for: the database and the scope. A connection is the
    /// session's current database whole, a database that database whole, a schema that schema, a
    /// table itself. Anything else (a group, a column, a note) has no export.
    pub fn dbml_scope(&self) -> Option<(Option<String>, StructureScope)> {
        let scope = match &self.kind {
            NodeKind::Connection | NodeKind::Database(_) => StructureScope::default(),
            NodeKind::Schema { schema, .. } => StructureScope {
                schema: Some(schema.clone()),
                tables: Vec::new(),
            },
            NodeKind::Object(obj) if obj.kind.is_relation() => StructureScope {
                schema: obj.schema.clone(),
                tables: vec![obj.name.clone()],
            },
            _ => return None,
        };
        Some((self.database(), scope))
    }

    /// What this node needs fetched, derived from the node alone.
    pub fn request(&self, kind: DbKind) -> Option<DbNode> {
        match &self.kind {
            NodeKind::Connection => Some(DbNode::Databases),
            NodeKind::Database(database) if kind.is_document() => Some(DbNode::Collections {
                database: database.clone(),
            }),
            NodeKind::Indexes(coll) => Some(DbNode::Indexes { coll: coll.clone() }),
            NodeKind::Database(database) if kind.has_schemas() => Some(DbNode::Schemas {
                database: database.clone(),
            }),
            NodeKind::Database(database) => Some(DbNode::Objects {
                database: database.clone(),
                schema: None,
            }),
            NodeKind::Schema { database, schema } => Some(DbNode::Objects {
                database: database.clone(),
                schema: Some(schema.clone()),
            }),
            NodeKind::Object(obj) if obj.kind.is_relation() => Some(DbNode::Table {
                table: obj.table_ref(),
            }),
            NodeKind::Object(_) => None,
            NodeKind::Group(_)
            | NodeKind::Folder(_)
            | NodeKind::Column { .. }
            | NodeKind::Part(_)
            | NodeKind::Note
            | NodeKind::Admin
            | NodeKind::AdminPanel(_)
            | NodeKind::Collection { .. }
            | NodeKind::Index { .. } => None,
        }
    }

    pub fn find(&self, id: &str) -> Option<&Node> {
        if self.id == id {
            return Some(self);
        }
        self.children.iter().find_map(|child| child.find(id))
    }

    pub fn find_mut(&mut self, id: &str) -> Option<&mut Node> {
        if self.id == id {
            return Some(self);
        }
        self.children
            .iter_mut()
            .find_map(|child| child.find_mut(id))
    }

    /// The node whose `request` is `want` — where a listing is filed.
    fn answering(&mut self, kind: DbKind, want: &DbNode) -> Option<&mut Node> {
        if self.request(kind).as_ref() == Some(want) {
            return Some(self);
        }
        self.children
            .iter_mut()
            .find_map(|child| child.answering(kind, want))
    }

    /// Back to "never loaded": a disconnect, or a refresh.
    pub fn reset(&mut self) {
        self.expanded = false;
        self.load = Load::Idle;
        self.children.clear();
        self.kept = None;
    }

    /// The connection went down, or the node is being read again: what is loaded below stays on
    /// screen, as of `at`. A node that was loading or failed with nothing to show is closed.
    fn set_kept(&mut self, at: DateTime<Utc>) {
        if !matches!(self.load, Load::Idle | Load::Done) {
            if self.children.is_empty() {
                self.reset();
                return;
            }
            self.load = Load::Done;
        }
        if self.load == Load::Done && self.kept.is_none() {
            self.kept = Some(at);
        }
        for child in &mut self.children {
            child.set_kept(at);
        }
    }

    /// Carry over what `old`, the same row before a new listing, had open and loaded.
    fn graft(&mut self, old: Node) {
        self.expanded = old.expanded;
        if self.load == Load::Idle {
            self.load = old.load;
            self.children = old.children;
            self.kept = old.kept;
        } else {
            graft(&mut self.children, old.children);
        }
    }

    /// The open nodes under this one whose children may be out of date, marked loading. Only the
    /// nearest: the ones below ask in their turn, when these have answered.
    fn reload_open(&mut self, kind: DbKind, out: &mut Vec<DbNode>) {
        for child in self.children.iter_mut().filter(|child| child.expanded) {
            match child.request(kind) {
                Some(request) if child.kept.is_some() => {
                    child.load = Load::Loading;
                    out.push(request);
                }
                _ => child.reload_open(kind, out),
            }
        }
    }

    /// The node's address (`state::node`): `data/<conn>/<database>/<schema>/<object>/<column>`.
    /// `None` for a row that is not a thing — a group, a note, the Admin group and its rows.
    pub fn uri(&self, project: ProjectId) -> Option<NodeUri> {
        let segments = match &self.kind {
            NodeKind::Connection => Vec::new(),
            NodeKind::Database(database) => vec![database.clone()],
            NodeKind::Schema { database, schema } => vec![database.clone(), schema.clone()],
            NodeKind::Object(obj) => obj
                .database
                .iter()
                .chain(obj.schema.iter())
                .cloned()
                .chain(std::iter::once(obj.name.clone()))
                .collect(),
            NodeKind::Collection { database, info } => vec![database.clone(), info.name.clone()],
            NodeKind::Indexes(_) | NodeKind::Index { .. } => return None,
            NodeKind::Column { .. }
            | NodeKind::Part(_)
            | NodeKind::Folder(_)
            | NodeKind::Group(_)
            | NodeKind::Note
            | NodeKind::Admin
            | NodeKind::AdminPanel(_) => return None,
        };
        Some(NodeUri::data(project, self.conn, segments))
    }

    /// The node in the shared vocabulary (`state::node`).
    pub fn describe(&self, project: ProjectId) -> node::Node {
        let kind = match &self.kind {
            NodeKind::Connection => node::NodeKind::Connection,
            NodeKind::Database(_) => node::NodeKind::Database,
            NodeKind::Schema { .. } => node::NodeKind::Schema,
            NodeKind::Group(_) | NodeKind::Folder(_) | NodeKind::Admin => node::NodeKind::Group,
            NodeKind::Object(obj) => match obj.kind {
                ObjectKind::Table => node::NodeKind::Table,
                ObjectKind::Function | ObjectKind::Procedure => node::NodeKind::Function,
                kind if kind.is_relation() => node::NodeKind::View,
                ObjectKind::Database => node::NodeKind::Database,
                ObjectKind::Schema => node::NodeKind::Schema,
                _ => node::NodeKind::Object,
            },
            NodeKind::Column { .. } => node::NodeKind::Column,
            NodeKind::Note => node::NodeKind::Note,
            NodeKind::AdminPanel(slot) => node::NodeKind::Contributed(*slot),
            NodeKind::Collection { .. } => node::NodeKind::Collection,
            NodeKind::Indexes(_) => node::NodeKind::Group,
            NodeKind::Index { .. } | NodeKind::Part(_) => node::NodeKind::Object,
        };
        let mut badges = Vec::new();
        if !self.detail.is_empty() {
            badges.push(Badge::Detail(self.detail.clone()));
        }
        if let Load::Failed(message) = &self.load {
            badges.push(Badge::Failed(message.clone()));
        }
        node::Node {
            uri: self.uri(project),
            kind,
            label: self.label.clone(),
            badges,
            caps: if self.expandable() {
                NodeCaps::CONTAINER
            } else {
                NodeCaps::LEAF
            },
        }
    }
}

impl TreeNode for Node {
    type Key = String;

    fn key(&self) -> &String {
        &self.id
    }

    fn children(&self) -> &[Node] {
        &self.children
    }

    fn expanded(&self) -> bool {
        self.expanded
    }

    fn matches(&self, needle: &str) -> bool {
        !matches!(self.kind, NodeKind::Note | NodeKind::Folder(_))
            && self.label.to_lowercase().contains(needle)
    }
}

/// The Admin group of an advanced connection of `kind`, with one row per `ext::db_admin` group
/// entry drawn for that engine.
fn admin_group(pid: &str, conn: DbConnId, kind: DbKind) -> Node {
    let mut group = Node::new(pid, "a", conn, NodeKind::Admin, "Admin");
    group.children = crate::ext::db_admin::group_entries(kind)
        .map(|entry| {
            Node::new(
                &group.id,
                "p",
                conn,
                NodeKind::AdminPanel(entry.id),
                entry.label,
            )
        })
        .collect();
    group
}

/// [`Node::graft`] over two lists of children, matched by id. A row that is gone stays gone.
fn graft(new: &mut [Node], old: Vec<Node>) {
    let mut old: HashMap<String, Node> = old.into_iter().map(|n| (n.id.clone(), n)).collect();
    for node in new {
        if let Some(before) = old.remove(&node.id) {
            node.graft(before);
        }
    }
}

/// Shape a listing as the children of `parent`. An `advanced` connection's databases are followed
/// by the Admin group.
fn fill(parent: &Node, kind: DbKind, listing: DbListing, advanced: bool) -> Vec<Node> {
    let (pid, conn) = (parent.id.as_str(), parent.conn);
    match (&parent.kind, listing) {
        (NodeKind::Connection, DbListing::Names(names)) => {
            let mut nodes: Vec<Node> = names
                .iter()
                .map(|name| Node::new(pid, "d", conn, NodeKind::Database(name.clone()), name))
                .collect();
            if advanced {
                nodes.push(admin_group(pid, conn, kind));
            }
            nodes
        }
        (NodeKind::Database(database), DbListing::Names(names)) => names
            .iter()
            .map(|schema| {
                let kind = NodeKind::Schema {
                    database: database.clone(),
                    schema: schema.clone(),
                };
                Node::new(pid, "s", conn, kind, schema)
            })
            .collect(),
        (NodeKind::Database(database), DbListing::Collections(collections)) => {
            let mut nodes: Vec<Node> = collections
                .into_iter()
                .map(|info| {
                    let coll = CollRef::new(database.clone(), info.name.clone());
                    let label = info.name.clone();
                    let mut node = Node::new(
                        pid,
                        "k",
                        conn,
                        NodeKind::Collection {
                            database: database.clone(),
                            info,
                        },
                        &label,
                    );
                    let indexes =
                        Node::new(&node.id, "i", conn, NodeKind::Indexes(coll), "Indexes");
                    node.children = vec![indexes];
                    node
                })
                .collect();
            if nodes.is_empty() {
                nodes.push(Node::new(
                    pid,
                    "n",
                    conn,
                    NodeKind::Note,
                    "(no collections)",
                ));
            }
            nodes
        }
        (NodeKind::Indexes(_), DbListing::Indexes(indexes)) => {
            let mut nodes: Vec<Node> = indexes
                .iter()
                .map(|index| {
                    let mut node = Node::new(
                        pid,
                        "x",
                        conn,
                        NodeKind::Index {
                            unique: index.unique,
                        },
                        &index.name,
                    );
                    node.detail = index.keys.to_string();
                    node
                })
                .collect();
            if nodes.is_empty() {
                nodes.push(Node::new(pid, "n", conn, NodeKind::Note, "(no indexes)"));
            }
            nodes
        }
        (_, DbListing::Objects(objects)) => groups(pid, conn, kind, objects),
        (_, DbListing::Table { columns, parts }) => folders(pid, conn, &columns, &parts),
        // A listing that does not fit its node: nothing to show rather than a wrong tree.
        _ => Vec::new(),
    }
}

/// The folders of a table, empty ones left out. The columns are what a table is opened for, so
/// their folder starts open.
fn folders(pid: &str, conn: DbConnId, columns: &[ColumnMeta], parts: &[TablePart]) -> Vec<Node> {
    let folder = |which: TableFolder| {
        let mut node = Node::new(pid, "f", conn, NodeKind::Folder(which), which.label());
        node.expanded = which == TableFolder::Columns;
        node
    };
    let mut out = vec![folder(TableFolder::Columns)];
    for col in columns {
        let kind = NodeKind::Column { pk: col.is_pk };
        let mut node = Node::new(&out[0].id, "c", conn, kind, &col.name);
        node.detail = col.native_type.clone();
        out[0].children.push(node);
    }
    for which in [
        TableFolder::Constraints,
        TableFolder::Indexes,
        TableFolder::Triggers,
    ] {
        let mut under = folder(which);
        for part in parts.iter().filter(|p| TableFolder::of(p.kind) == which) {
            let mut node = Node::new(&under.id, "p", conn, NodeKind::Part(part.kind), &part.name);
            // Names repeat: SQLite's constraints have none, and a foreign key takes its target's.
            node.id = format!("{}:{}:{}", node.id, part.kind.label(), part.detail);
            node.detail = part.detail.clone();
            under.children.push(node);
        }
        if !under.children.is_empty() {
            out.push(under);
        }
    }
    for node in &mut out {
        node.detail = node.children.len().to_string();
    }
    out
}

/// A synonym's target as its row shows it: without the database and the schema it shares with the
/// synonym. A target in another database keeps its schema.
fn short_target(obj: &DbObject, target: &TableRef) -> String {
    // SQL Server compares names by the collation, and in most of them case does not count.
    let same = |a: &Option<String>, b: &Option<String>| match (a, b) {
        (Some(a), Some(b)) => a.to_lowercase() == b.to_lowercase(),
        (None, _) => true,
        (Some(_), None) => false,
    };
    let mut short = target.clone();
    if same(&target.database, &obj.database) {
        short.database = None;
        if same(&target.schema, &obj.schema) {
            short.schema = None;
        }
    }
    short.to_string()
}

/// One group node per object kind the engine has, empty ones left out.
fn groups(pid: &str, conn: DbConnId, kind: DbKind, objects: Vec<DbObject>) -> Vec<Node> {
    let mut out = Vec::new();
    for &object_kind in kind.object_kinds() {
        let members: Vec<&DbObject> = objects.iter().filter(|o| o.kind == object_kind).collect();
        if members.is_empty() {
            continue;
        }
        let mut group = Node::new(
            pid,
            "g",
            conn,
            NodeKind::Group(object_kind),
            object_kind.group_label(),
        );
        group.detail = members.len().to_string();
        group.children = members
            .into_iter()
            .map(|obj| {
                // An overloaded function shows its arguments, so each overload has its own id.
                let label = match &obj.args {
                    Some(args) => format!("{}({args})", obj.name),
                    None => obj.name.clone(),
                };
                let mut node =
                    Node::new(&group.id, "o", conn, NodeKind::Object(obj.clone()), &label);
                if let Some(target) = &obj.target {
                    node.detail = format!("-> {}", short_target(obj, target));
                }
                node
            })
            .collect();
        out.push(group);
    }
    if out.is_empty() {
        out.push(Node::new(pid, "n", conn, NodeKind::Note, "(no objects)"));
    }
    out
}

/// A row estimate for display: `~12`, `~12.3k`, `~123k`, `~4.1M`. One decimal below 100 of a
/// unit, none above; a value that rounds up to 1000 of a unit moves to the next one.
pub fn humanise_rows(n: u64) -> String {
    const UNITS: [(f64, &str); 4] = [(1e3, "k"), (1e6, "M"), (1e9, "B"), (1e12, "T")];
    if n < 1000 {
        return format!("~{n}");
    }
    let shown = |value: f64| {
        if value < 100.0 {
            (value * 10.0).round() / 10.0
        } else {
            value.round()
        }
    };
    let mut ix = UNITS
        .iter()
        .rposition(|(size, _)| n as f64 >= *size)
        .unwrap_or(0);
    let mut value = shown(n as f64 / UNITS[ix].0);
    // 999_950 would read 1000k: say 1M instead.
    if value >= 1000.0 && ix + 1 < UNITS.len() {
        ix += 1;
        value = shown(n as f64 / UNITS[ix].0);
    }
    let text = if value < 100.0 {
        format!("{value:.1}").trim_end_matches(".0").to_string()
    } else {
        format!("{value:.0}")
    };
    format!("~{text}{}", UNITS[ix].1)
}

/// What a row shows right-aligned: the estimate of a table or materialized view. `None` for
/// everything else and for a table the engine has no statistics for.
pub fn approx_label(obj: &DbObject) -> Option<String> {
    matches!(obj.kind, ObjectKind::Table | ObjectKind::MaterializedView)
        .then_some(obj.approx_rows)
        .flatten()
        .map(humanise_rows)
}

/// What a collection row's tooltip says: its name, its kind, the estimated count and the partition
/// key, those the store gave.
pub fn collection_tip(info: &CollectionInfo) -> String {
    let kind = match info.kind {
        CollKind::Collection => "collection",
        CollKind::View => "view",
        CollKind::TimeSeries => "time series",
        CollKind::Container => "container",
    };
    let mut tip = format!("{} \u{b7} {kind}", info.name);
    if let Some(count) = info.count {
        tip.push_str(&format!(" \u{b7} {} documents", humanise_rows(count)));
    }
    if let Some(key) = &info.partition_key {
        tip.push_str(&format!(" \u{b7} partition key {key}"));
    }
    tip
}

/// One visible line of the flattened tree: the generic tree's row over this tree's nodes.
pub type Row<'a> = gtree::Row<'a, Node>;

/// Flatten what is visible, depth first. With no filter that is every expanded node's children;
/// with one it is every **loaded** node whose name contains it, case-insensitively, plus the
/// ancestors that lead to one — the filter fetches nothing, so it answers over what is in memory.
/// The generic tree (`state::tree`) does the walk.
pub fn visible<'a>(roots: &'a [Node], filter: &str) -> Vec<Row<'a>> {
    gtree::flatten(roots, filter)
}

/// The keys the tree answers to once it holds the keyboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DbKey {
    Up,
    Down,
    Left,
    Right,
    Enter,
    Dismiss,
}

// ── The right-click menu ────────────────────────────────────────────────────

/// Which kind of row a menu was raised on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DbMenuRow {
    Connection {
        /// Whether the host holds a live connection (`DbConnState::Connected`).
        connected: bool,
        /// The advanced switch, when the connection can be advanced (PostgreSQL or SQL Server,
        /// not read-only). `None`: the menu offers no toggle.
        advanced: Option<bool>,
    },
    /// A database or a schema.
    Container,
    /// A table, view, materialized view or synonym.
    Relation,
    /// Any other relation of an advanced PostgreSQL connection (not a table, not a materialized
    /// view), such as a view or a foreign table: [`Self::Relation`]'s entries plus Properties,
    /// Copy DDL and Export. The export reads it through `COPY (SELECT …)`.
    AdvancedRelation,
    /// A table of an advanced PostgreSQL connection: an [`Self::AdvancedRelation`] that also
    /// takes the four maintenance statements and Import.
    AdvancedTable,
    /// A materialized view of an advanced PostgreSQL connection: an [`Self::AdvancedTable`]
    /// without Import.
    AdvancedMatview,
    /// A database of an advanced PostgreSQL connection: a container plus maintenance.
    AdvancedDatabase,
    /// A schema of an advanced PostgreSQL connection: a container plus `REINDEX SCHEMA`.
    AdvancedSchema,
    /// A sequence or a function of an advanced PostgreSQL connection: Properties and Copy DDL.
    AdvancedObject,
    /// The root of a document connection: no SQL editor and no DBML.
    DocConnection {
        connected: bool,
    },
    /// A database of a document connection.
    DocDatabase,
    /// A collection of a document connection.
    Collection,
    /// A table of an advanced connection whose engine serves table properties and none of the
    /// PostgreSQL rows' other features (SQL Server): [`Self::Relation`]'s entries plus Properties.
    PropsTable,
    /// A row that only has a name to copy: a column, a constraint, an index, a trigger, a type,
    /// and a function or a sequence without an object panel.
    Column,
}

/// One command the explorer's right-click offers. Nothing is drawn disabled: an entry a row cannot
/// do is left out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DbAction {
    Connect,
    Disconnect,
    NewSql,
    Refresh,
    RefreshCounts,
    EditConnection,
    /// Switch the connection's advanced mode on, and save it.
    EnableAdvanced,
    /// Switch the connection's advanced mode off, and save it.
    DisableAdvanced,
    Remove,
    OpenData,
    /// A collection's document tab.
    OpenDocs,
    OpenInSql,
    CopyName,
    /// DBML export, to the clipboard.
    CopyDbml,
    /// DBML export, into a new untitled file.
    OpenDbml,
    /// The table tab, on its General view (advanced mode).
    Properties,
    /// The reverse-engineered DDL, to the clipboard (advanced mode).
    CopyDdl,
    /// The Maintenance dialog, on this statement (advanced mode).
    Maintenance(super::maintenance::MaintKind),
    /// The Import / Export dialog, on this direction (advanced mode).
    Copy(kubiq_db::pg::copy::CopyDirection),
    /// The Backup dialog of a database (advanced mode).
    Backup,
    /// The Restore dialog of a database (advanced mode).
    Restore,
    /// The name question of a new database (advanced mode).
    NewDatabase,
    /// The name question of a new schema in this database (advanced mode).
    NewSchema,
    /// An edition's entry, by its index in `ext::db_admin::menu_entries` (advanced mode).
    Ext(usize),
    /// The line between two groups. An action so it holds a slot in the list the pick indexes.
    Separator,
}

impl DbMenuRow {
    /// The advanced features the row's entries need. The row is offered only on a connection
    /// whose engine serves all of them ([`DbTreeState::menu_row`]): a SQL Server table gets
    /// [`Self::PropsTable`], never [`Self::AdvancedTable`] with its maintenance and COPY.
    pub fn features(self) -> &'static [AdminFeature] {
        use AdminFeature as F;
        match self {
            DbMenuRow::Connection { .. }
            | DbMenuRow::DocConnection { .. }
            | DbMenuRow::DocDatabase
            | DbMenuRow::Collection
            | DbMenuRow::Container
            | DbMenuRow::Relation
            | DbMenuRow::Column => &[],
            DbMenuRow::AdvancedRelation => &[F::TableProps, F::Copy],
            DbMenuRow::AdvancedTable | DbMenuRow::AdvancedMatview => {
                &[F::TableProps, F::Maintenance, F::Copy]
            }
            DbMenuRow::AdvancedDatabase => &[F::ObjectProps, F::Maintenance, F::Backup],
            DbMenuRow::AdvancedSchema => &[F::ObjectProps, F::Maintenance],
            DbMenuRow::AdvancedObject => &[F::ObjectProps],
            DbMenuRow::PropsTable => &[F::TableProps],
        }
    }

    /// Whether the row is one of an advanced PostgreSQL connection, below the connection itself.
    /// An edition's menu entries attach to these rows only.
    pub fn is_advanced(self) -> bool {
        matches!(
            self,
            DbMenuRow::AdvancedRelation
                | DbMenuRow::AdvancedTable
                | DbMenuRow::AdvancedMatview
                | DbMenuRow::AdvancedDatabase
                | DbMenuRow::AdvancedSchema
                | DbMenuRow::AdvancedObject
        )
    }
}

impl DbAction {
    pub fn label(self) -> &'static str {
        match self {
            DbAction::Connect => "Connect",
            DbAction::Disconnect => "Disconnect",
            DbAction::NewSql => "New SQL editor",
            DbAction::Refresh => "Refresh",
            DbAction::RefreshCounts => "Refresh counts",
            DbAction::EditConnection => "Edit connection\u{2026}",
            DbAction::EnableAdvanced => "Enable advanced mode",
            DbAction::DisableAdvanced => "Disable advanced mode",
            DbAction::Remove => "Remove",
            DbAction::OpenData => "Open data",
            DbAction::OpenDocs => "Open",
            DbAction::OpenInSql => "Open in SQL editor",
            DbAction::CopyName => "Copy name",
            DbAction::CopyDbml => "DBML: Copy to clipboard",
            DbAction::OpenDbml => "DBML: Open in new file",
            DbAction::Properties => "Properties",
            DbAction::CopyDdl => "Copy DDL",
            DbAction::Maintenance(kind) => match kind {
                super::maintenance::MaintKind::Vacuum => "Maintenance: Vacuum\u{2026}",
                super::maintenance::MaintKind::Analyze => "Maintenance: Analyze\u{2026}",
                super::maintenance::MaintKind::Reindex => "Maintenance: Reindex\u{2026}",
                super::maintenance::MaintKind::Cluster => "Maintenance: Cluster\u{2026}",
            },
            DbAction::Copy(kubiq_db::pg::copy::CopyDirection::Import) => "Import data\u{2026}",
            DbAction::Copy(kubiq_db::pg::copy::CopyDirection::Export) => "Export data\u{2026}",
            DbAction::Backup => "Backup\u{2026}",
            DbAction::Restore => "Restore\u{2026}",
            DbAction::NewDatabase => "New database\u{2026}",
            DbAction::NewSchema => "New schema\u{2026}",
            DbAction::Ext(index) => crate::ext::db_admin::menu_entries()
                .get(index)
                .map_or("", |entry| entry.label),
            DbAction::Separator => "",
        }
    }

    pub fn is_separator(self) -> bool {
        self == DbAction::Separator
    }
}

/// The DBML pair. The kit's menu is flat, so it is two prefixed entries rather than a submenu.
const DBML: [DbAction; 2] = [DbAction::CopyDbml, DbAction::OpenDbml];

/// The four maintenance statements, flat and prefixed for the same reason.
const MAINTENANCE: [DbAction; 4] = [
    DbAction::Maintenance(super::maintenance::MaintKind::Vacuum),
    DbAction::Maintenance(super::maintenance::MaintKind::Analyze),
    DbAction::Maintenance(super::maintenance::MaintKind::Reindex),
    DbAction::Maintenance(super::maintenance::MaintKind::Cluster),
];

/// What a right-click on this kind of row offers, in the order the menu draws it. The order is
/// what the pick reads, so it is decided here rather than by whoever draws the list.
pub fn db_menu_entries(row: DbMenuRow) -> Vec<DbAction> {
    let groups: Vec<Vec<DbAction>> = match row {
        DbMenuRow::Connection {
            connected,
            advanced,
        } => {
            let mut manage = vec![DbAction::EditConnection];
            match advanced {
                Some(false) => manage.push(DbAction::EnableAdvanced),
                Some(true) => manage.push(DbAction::DisableAdvanced),
                None => {}
            }
            manage.push(DbAction::Remove);
            if connected {
                vec![
                    vec![DbAction::NewSql, DbAction::Refresh, DbAction::Disconnect],
                    DBML.to_vec(),
                    manage,
                ]
            } else {
                vec![vec![DbAction::Connect], manage]
            }
        }
        DbMenuRow::DocConnection { connected } => {
            let manage = vec![DbAction::EditConnection, DbAction::Remove];
            match connected {
                true => vec![vec![DbAction::Refresh, DbAction::Disconnect], manage],
                false => vec![vec![DbAction::Connect], manage],
            }
        }
        DbMenuRow::DocDatabase => vec![vec![DbAction::Refresh, DbAction::CopyName]],
        DbMenuRow::Collection => vec![vec![
            DbAction::OpenDocs,
            DbAction::Refresh,
            DbAction::CopyName,
        ]],
        DbMenuRow::Container => vec![
            vec![DbAction::NewSql, DbAction::RefreshCounts],
            DBML.to_vec(),
        ],
        DbMenuRow::Relation => vec![
            vec![DbAction::OpenData, DbAction::OpenInSql],
            vec![DbAction::CopyName, DbAction::Refresh],
            DBML.to_vec(),
        ],
        DbMenuRow::AdvancedRelation => vec![
            vec![DbAction::OpenData, DbAction::OpenInSql],
            vec![DbAction::Properties, DbAction::CopyDdl],
            vec![DbAction::Copy(kubiq_db::pg::copy::CopyDirection::Export)],
            vec![DbAction::CopyName, DbAction::Refresh],
            DBML.to_vec(),
        ],
        DbMenuRow::AdvancedTable => vec![
            vec![DbAction::OpenData, DbAction::OpenInSql],
            vec![DbAction::Properties, DbAction::CopyDdl],
            MAINTENANCE.to_vec(),
            vec![
                DbAction::Copy(kubiq_db::pg::copy::CopyDirection::Import),
                DbAction::Copy(kubiq_db::pg::copy::CopyDirection::Export),
            ],
            vec![DbAction::CopyName, DbAction::Refresh],
            DBML.to_vec(),
        ],
        DbMenuRow::AdvancedMatview => vec![
            vec![DbAction::OpenData, DbAction::OpenInSql],
            vec![DbAction::Properties, DbAction::CopyDdl],
            MAINTENANCE.to_vec(),
            vec![DbAction::Copy(kubiq_db::pg::copy::CopyDirection::Export)],
            vec![DbAction::CopyName, DbAction::Refresh],
            DBML.to_vec(),
        ],
        DbMenuRow::AdvancedDatabase => vec![
            vec![DbAction::NewSql, DbAction::RefreshCounts],
            MAINTENANCE.to_vec(),
            vec![DbAction::Backup, DbAction::Restore],
            vec![DbAction::Properties, DbAction::CopyDdl],
            vec![DbAction::NewSchema, DbAction::NewDatabase],
            DBML.to_vec(),
        ],
        DbMenuRow::AdvancedSchema => vec![
            vec![DbAction::NewSql, DbAction::RefreshCounts],
            vec![DbAction::Maintenance(
                super::maintenance::MaintKind::Reindex,
            )],
            vec![DbAction::Properties, DbAction::CopyDdl],
            DBML.to_vec(),
        ],
        DbMenuRow::AdvancedObject => vec![
            vec![DbAction::Properties, DbAction::CopyDdl],
            vec![DbAction::CopyName],
        ],
        DbMenuRow::PropsTable => vec![
            vec![DbAction::OpenData, DbAction::OpenInSql],
            vec![DbAction::Properties],
            vec![DbAction::CopyName, DbAction::Refresh],
            DBML.to_vec(),
        ],
        DbMenuRow::Column => vec![vec![DbAction::CopyName]],
    };
    let mut groups = groups;
    // An edition's entries (`ext::db_admin`), after the base's own, on an advanced row only.
    if row.is_advanced() {
        let contributed: Vec<DbAction> = crate::ext::db_admin::menu_entries()
            .iter()
            .enumerate()
            .filter(|(_, entry)| match entry.place {
                crate::ext::db_admin::DbAdminPlace::Menu(when) => when(row),
                crate::ext::db_admin::DbAdminPlace::Group
                | crate::ext::db_admin::DbAdminPlace::GroupWhen(_) => false,
            })
            .map(|(index, _)| DbAction::Ext(index))
            .collect();
        if !contributed.is_empty() {
            groups.push(contributed);
        }
    }
    let mut items = Vec::new();
    for group in groups {
        if !items.is_empty() {
            items.push(DbAction::Separator);
        }
        items.extend(group);
    }
    items
}

/// What the menu's advanced toggle reads from a saved connection: the switch, when the engine has
/// an advanced mode (PostgreSQL, SQL Server) and the connection is not read-only. `None` hides it.
pub fn advanced_switch(conn: &DbConnection) -> Option<bool> {
    (engine_has_advanced(conn.config.kind) && !conn.config.read_only).then_some(conn.advanced)
}

/// The explorer's right-click menu: where it opened, which row it is about, and which tick of
/// `menu_epoch` it is. Everything its entry list depends on is copied in as it opens, so
/// [`DbMenu::entries`] stays a pure function of what was remembered and the pick, an index into
/// that list, points at the row that was actually drawn.
#[derive(Clone, Debug)]
pub struct DbMenu {
    pub epoch: u64,
    pub x: f32,
    pub y: f32,
    pub conn: DbConnId,
    /// The node's id in [`DbTreeState::roots`].
    pub node: String,
    pub row: DbMenuRow,
}

impl DbMenu {
    pub fn entries(&self) -> Vec<DbAction> {
        db_menu_entries(self.row)
    }
}

// ── The state ───────────────────────────────────────────────────────────────

/// What the gesture that expanded a node asks the caller to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Toggled {
    /// Nothing to ask: collapsed, already loaded, or not expandable.
    Done,
    /// Send this `DbTree` for the node. While the connection is down, the structure the host
    /// keeps will do.
    Ask(DbNode),
    /// Send this `DbTree`, and have the server answer it: this is what dials.
    Fetch(DbNode),
}

/// The tree's state, and the small amount of the explorer's and the settings list's UI that has no
/// better owner.
#[derive(Default)]
pub struct DbTreeState {
    /// One root per saved connection, in the list's order.
    pub roots: Vec<Node>,
    /// The generic tree's own state (`state::tree`): the filter, the cursor by node id, the
    /// scroll and the focus. The filter filters the *loaded* nodes and never fetches.
    pub view: TreeState<String>,
    /// The connections in advanced mode, with their engine: their root lists the Admin group,
    /// and their rows offer what the engine serves ([`Self::serves`]).
    pub advanced: HashMap<DbConnId, DbKind>,
    /// The document connections (MongoDB, Cosmos DB): their rows offer the document menus.
    pub documents: HashSet<DbConnId>,
    /// The connections that are up ([`Self::set_up`]).
    up: HashSet<DbConnId>,
    /// The Test each settings row last sent, looked up in `DbState::probes`.
    pub tests: HashMap<DbConnId, DbProbeId>,
    /// The password prompt's field, made when the prompt first needs one.
    pub prompt_input: Option<gpui::Entity<gpui_component::input::InputState>>,
}

impl node::NodeSource for DbTreeState {
    /// A connection and a node id inside its tree.
    type Key = (DbConnId, String);

    fn roots(&self, project: ProjectId) -> Vec<node::Node> {
        self.roots
            .iter()
            .map(|root| root.describe(project))
            .collect()
    }

    fn node(&self, project: ProjectId, (conn, id): &(DbConnId, String)) -> Option<node::Node> {
        Some(self.node(*conn, id)?.describe(project))
    }
}

impl DbTreeState {
    /// Follow the connection list: a root stays with its tree, a new connection gets a fresh
    /// root, a removed one takes its tree with it, and a rename relabels.
    pub fn sync(&mut self, connections: &[DbConnection]) {
        self.advanced = connections
            .iter()
            .filter(|conn| conn.is_advanced())
            .map(|conn| (conn.id, conn.config.kind))
            .collect();
        self.documents = connections
            .iter()
            .filter(|conn| conn.config.kind.is_document())
            .map(|conn| conn.id)
            .collect();
        let mut held = std::mem::take(&mut self.roots);
        self.roots = connections
            .iter()
            .map(
                |conn| match held.iter().position(|root| root.conn == conn.id) {
                    Some(at) => {
                        let mut root = held.remove(at);
                        root.label = conn.config.name.clone();
                        root
                    }
                    None => Node::connection(conn.id, &conn.config.name),
                },
            )
            .collect();
        if self
            .view
            .cursor
            .as_ref()
            .is_some_and(|id| self.roots.iter().all(|root| root.find(id).is_none()))
        {
            self.view.cursor = None;
        }
    }

    pub fn root(&self, conn: DbConnId) -> Option<&Node> {
        self.roots.iter().find(|root| root.conn == conn)
    }

    pub fn root_mut(&mut self, conn: DbConnId) -> Option<&mut Node> {
        self.roots.iter_mut().find(|root| root.conn == conn)
    }

    pub fn node(&self, conn: DbConnId, id: &str) -> Option<&Node> {
        self.root(conn)?.find(id)
    }

    fn node_mut(&mut self, conn: DbConnId, id: &str) -> Option<&mut Node> {
        self.root_mut(conn)?.find_mut(id)
    }

    /// Open a node, or close it. Opening one that has not been fetched (or failed last time)
    /// marks it loading and answers with the request to send.
    pub fn toggle(&mut self, conn: DbConnId, id: &str, kind: DbKind) -> Toggled {
        let up = self.up.contains(&conn);
        let Some(node) = self.node_mut(conn, id) else {
            return Toggled::Done;
        };
        if !node.expandable() {
            return Toggled::Done;
        }
        if node.expanded {
            node.expanded = false;
            return Toggled::Done;
        }
        node.expanded = true;
        Self::load_if_needed(node, kind, up)
    }

    /// `up`: the server can answer, so children that may be out of date are read again.
    fn load_if_needed(node: &mut Node, kind: DbKind, up: bool) -> Toggled {
        let wanted = match node.load {
            Load::Idle | Load::Failed(_) => true,
            Load::Loading => false,
            Load::Done => up && node.kept.is_some(),
        };
        if !wanted {
            return Toggled::Done;
        }
        match node.request(kind) {
            Some(request) => {
                node.load = Load::Loading;
                Toggled::Ask(request)
            }
            None => Toggled::Done,
        }
    }

    /// Open a connection's root and have the server list its databases, unless the connection is
    /// up and has listed them.
    pub fn connect(&mut self, conn: DbConnId, _kind: DbKind) -> Toggled {
        let up = self.up.contains(&conn);
        let Some(root) = self.root_mut(conn) else {
            return Toggled::Done;
        };
        root.expanded = true;
        if up && root.load == Load::Done && root.kept.is_none() {
            return Toggled::Done;
        }
        root.load = Load::Loading;
        Toggled::Fetch(DbNode::Databases)
    }

    /// The connection came up, or went down. A tree whose connection went down stays: it is the
    /// structure as last read.
    pub fn set_up(&mut self, conn: DbConnId, up: bool) {
        if up {
            self.up.insert(conn);
        } else if self.up.remove(&conn)
            && let Some(root) = self.root_mut(conn)
        {
            root.set_kept(Utc::now());
        }
    }

    /// When the tree of a connection was read, while it is the kept one and not the server's.
    pub fn kept_at(&self, conn: DbConnId) -> Option<DateTime<Utc>> {
        if self.up.contains(&conn) {
            return None;
        }
        self.root(conn)?.kept
    }

    /// Fetch a node's children again, and then those of the open nodes under it. What is loaded
    /// stays on screen until the answer replaces it.
    pub fn refresh(&mut self, conn: DbConnId, id: &str, kind: DbKind) -> Toggled {
        let Some(node) = self.node_mut(conn, id) else {
            return Toggled::Done;
        };
        let Some(request) = node.request(kind) else {
            return Toggled::Done;
        };
        node.set_kept(Utc::now());
        node.expanded = true;
        node.load = Load::Loading;
        Toggled::Fetch(request)
    }

    /// [`Self::refresh`] the nearest node above the first node `hit` accepts that fetches its
    /// children: the node that lists it. `Done` when no node matches.
    pub fn refresh_parent(
        &mut self,
        conn: DbConnId,
        kind: DbKind,
        hit: impl Fn(&Node) -> bool,
    ) -> Toggled {
        /// The ids above the first node `hit` accepts, nearest first.
        fn above(node: &Node, hit: &dyn Fn(&Node) -> bool, out: &mut Vec<String>) -> bool {
            if hit(node) {
                return true;
            }
            if node.children.iter().any(|c| above(c, hit, out)) {
                out.push(node.id.clone());
                return true;
            }
            false
        }
        let mut ids = Vec::new();
        if let Some(root) = self.root(conn) {
            above(root, &hit, &mut ids);
        }
        let Some(id) = ids.into_iter().find(|id| {
            self.node(conn, id)
                .is_some_and(|node| node.request(kind).is_some())
        }) else {
            return Toggled::Done;
        };
        self.refresh(conn, &id, kind)
    }

    /// The databases the tree has listed under a connection, in its order.
    pub fn databases(&self, conn: DbConnId) -> Vec<String> {
        self.root(conn)
            .map(|root| {
                root.children
                    .iter()
                    .filter_map(|node| match &node.kind {
                        NodeKind::Database(name) => Some(name.clone()),
                        _ => None,
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Show a count beside an Admin row, once its panel has read it.
    pub fn set_admin_count(&mut self, conn: DbConnId, panel: AdminPanel, count: usize) {
        fn walk(node: &mut Node, panel: AdminPanel, count: usize) {
            if node.admin_panel() == Some(panel.id()) {
                node.detail = count.to_string();
            }
            for child in &mut node.children {
                walk(child, panel, count);
            }
        }
        if let Some(root) = self.root_mut(conn) {
            walk(root, panel, count);
        }
    }

    /// A connection went away (disconnect, edit): its tree is closed and forgotten.
    pub fn reset(&mut self, conn: DbConnId) {
        if let Some(root) = self.root_mut(conn) {
            root.reset();
        }
    }

    /// The connection came up: a root that is open and had failed (a password had to be typed),
    /// or shows the kept structure, asks again. Answers the request to send.
    pub fn on_up(&mut self, conn: DbConnId, kind: DbKind) -> Option<DbNode> {
        let root = self.root_mut(conn)?;
        if !root.expanded {
            return None;
        }
        match Self::load_if_needed(root, kind, true) {
            Toggled::Ask(request) | Toggled::Fetch(request) => Some(request),
            Toggled::Done => None,
        }
    }

    /// File a listing under the node that asked for it. What was open under it stays open, and
    /// the answer is what to ask next: the open nodes whose children may be out of date. A listing
    /// for a node the tree no longer holds is dropped, and so is a failure nobody waits for.
    ///
    /// `kept` is when the listing was read, for one from the structure the host keeps. Such a
    /// listing never replaces one from the server.
    pub fn apply(
        &mut self,
        conn: DbConnId,
        kind: DbKind,
        asked: &DbNode,
        result: Result<DbListing, kubiq_proto::db::DbFailure>,
        kept: Option<DateTime<Utc>>,
    ) -> Vec<DbNode> {
        let mut next = Vec::new();
        let advanced = self.advanced.contains_key(&conn);
        let Some(node) = self
            .root_mut(conn)
            .and_then(|root| root.answering(kind, asked))
        else {
            return next;
        };
        let waiting = node.load == Load::Loading;
        match result {
            Ok(_) if kept.is_some() && !waiting => {}
            Ok(listing) => {
                let mut children = fill(node, kind, listing, advanced);
                graft(&mut children, std::mem::take(&mut node.children));
                node.children = children;
                node.load = Load::Done;
                node.kept = kept;
                if kept.is_none() {
                    node.reload_open(kind, &mut next);
                }
            }
            Err(failure) if waiting => node.load = Load::Failed(failure.message),
            Err(_) => {}
        }
        next
    }

    // ── The keyboard ────────────────────────────────────────────────────

    /// Move the cursor `delta` rows through what is visible.
    pub fn step(&mut self, delta: isize) {
        self.view.step(&self.roots, delta);
    }

    /// The index of the cursor in the visible rows.
    pub fn cursor_index(&self) -> Option<usize> {
        self.view.cursor_index(&self.roots)
    }

    /// The id of the visible row above the cursor's with a smaller depth.
    pub fn parent_of_cursor(&self) -> Option<String> {
        self.view.parent_of_cursor(&self.roots)
    }

    /// The visible rows under the filter.
    pub fn rows(&self) -> Vec<Row<'_>> {
        self.view.rows(&self.roots)
    }

    /// Whether `conn` is in advanced mode and its engine serves `feature`.
    pub fn serves(&self, conn: DbConnId, feature: AdminFeature) -> bool {
        self.advanced
            .get(&conn)
            .is_some_and(|kind| feature.served_by(*kind))
    }

    /// The first of `rows` whose features `conn` serves ([`DbMenuRow::features`]). The last row
    /// needs none.
    fn first_served(&self, conn: DbConnId, rows: &[DbMenuRow]) -> DbMenuRow {
        rows.iter()
            .copied()
            .find(|row| row.features().iter().all(|f| self.serves(conn, *f)))
            .unwrap_or(DbMenuRow::Container)
    }

    /// The row the menu or a key is about, with the connection state its kind depends on, and
    /// the richest row the connection's engine serves.
    pub fn menu_row(
        &self,
        conn: DbConnId,
        id: &str,
        state: &DbConnState,
        advanced: Option<bool>,
    ) -> Option<DbMenuRow> {
        let node = self.node(conn, id)?;
        if self.documents.contains(&conn) {
            return Some(match &node.kind {
                NodeKind::Connection => DbMenuRow::DocConnection {
                    connected: matches!(state, DbConnState::Connected { .. }),
                },
                NodeKind::Database(_) => DbMenuRow::DocDatabase,
                NodeKind::Collection { .. } => DbMenuRow::Collection,
                NodeKind::Index { .. } => DbMenuRow::Column,
                _ => return None,
            });
        }
        Some(match &node.kind {
            NodeKind::Connection => DbMenuRow::Connection {
                connected: matches!(state, DbConnState::Connected { .. }),
                advanced,
            },
            NodeKind::Database(_) => {
                self.first_served(conn, &[DbMenuRow::AdvancedDatabase, DbMenuRow::Container])
            }
            NodeKind::Schema { .. } => {
                self.first_served(conn, &[DbMenuRow::AdvancedSchema, DbMenuRow::Container])
            }
            NodeKind::Object(obj) if obj.kind == ObjectKind::Table => self.first_served(
                conn,
                &[
                    DbMenuRow::AdvancedTable,
                    DbMenuRow::PropsTable,
                    DbMenuRow::Relation,
                ],
            ),
            NodeKind::Object(obj) if obj.kind == ObjectKind::MaterializedView => {
                self.first_served(conn, &[DbMenuRow::AdvancedMatview, DbMenuRow::Relation])
            }
            NodeKind::Object(obj) if obj.kind.is_relation() => {
                self.first_served(conn, &[DbMenuRow::AdvancedRelation, DbMenuRow::Relation])
            }
            NodeKind::Object(obj)
                if matches!(
                    obj.kind,
                    ObjectKind::Sequence | ObjectKind::Function | ObjectKind::Procedure
                ) && self.serves(conn, AdminFeature::ObjectProps) =>
            {
                DbMenuRow::AdvancedObject
            }
            NodeKind::Object(_) | NodeKind::Column { .. } | NodeKind::Part(_) => DbMenuRow::Column,
            NodeKind::Group(_)
            | NodeKind::Folder(_)
            | NodeKind::Note
            | NodeKind::Admin
            | NodeKind::AdminPanel(_)
            | NodeKind::Collection { .. }
            | NodeKind::Indexes(_)
            | NodeKind::Index { .. } => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kubiq_proto::db::{ConnectionConfig, DbFailure, DbFailureKind};

    fn object(kind: ObjectKind, name: &str, rows: Option<u64>) -> DbObject {
        DbObject {
            kind,
            name: name.into(),
            schema: Some("public".into()),
            database: Some("shop".into()),
            target: None,
            comment: None,
            approx_rows: rows,
            args: None,
        }
    }

    fn connection(name: &str) -> DbConnection {
        let mut config = ConnectionConfig::new(DbKind::Postgres);
        config.name = name.into();
        DbConnection {
            id: DbConnId::generate(),
            config,
            password: Default::default(),
            agent: Default::default(),
            ssh: None,
            advanced: false,
        }
    }

    /// A Postgres tree loaded down to the tables of `shop.public`, two tables and a view.
    fn loaded() -> (DbTreeState, DbConnId) {
        let conn = connection("staging");
        let id = conn.id;
        let mut tree = DbTreeState::default();
        tree.sync(&[conn]);
        let kind = DbKind::Postgres;
        assert_eq!(
            tree.connect(id, kind),
            Toggled::Fetch(DbNode::Databases),
            "a first connect asks for the databases"
        );
        tree.apply(
            id,
            kind,
            &DbNode::Databases,
            Ok(DbListing::Names(vec!["shop".into()])),
            None,
        );
        let db = tree.root(id).unwrap().children[0].id.clone();
        assert_eq!(
            tree.toggle(id, &db, kind),
            Toggled::Ask(DbNode::Schemas {
                database: "shop".into()
            })
        );
        tree.apply(
            id,
            kind,
            &DbNode::Schemas {
                database: "shop".into(),
            },
            Ok(DbListing::Names(vec!["public".into()])),
            None,
        );
        let schema = tree.node(id, &db).unwrap().children[0].id.clone();
        let want = DbNode::Objects {
            database: "shop".into(),
            schema: Some("public".into()),
        };
        assert_eq!(tree.toggle(id, &schema, kind), Toggled::Ask(want.clone()));
        tree.apply(
            id,
            kind,
            &want,
            Ok(DbListing::Objects(vec![
                object(ObjectKind::Table, "orders", Some(12_300)),
                object(ObjectKind::Table, "customers", None),
                object(ObjectKind::View, "order_totals", None),
            ])),
            None,
        );
        (tree, id)
    }

    fn names(tree: &DbTreeState) -> Vec<String> {
        visible(&tree.roots, &tree.view.filter)
            .iter()
            .map(|row| row.node.label.clone())
            .collect()
    }

    #[test]
    fn an_advanced_connection_lists_the_admin_group_after_its_databases() {
        let mut conn = connection("prod");
        conn.advanced = true;
        let id = conn.id;
        let mut tree = DbTreeState::default();
        tree.sync(&[conn]);
        let kind = DbKind::Postgres;
        tree.connect(id, kind);
        tree.apply(
            id,
            kind,
            &DbNode::Databases,
            Ok(DbListing::Names(vec!["shop".into()])),
            None,
        );
        let root = tree.root(id).unwrap();
        assert_eq!(root.children.len(), 2);
        let admin = &root.children[1];
        assert!(matches!(admin.kind, NodeKind::Admin));
        assert_eq!(
            admin.children[0].admin_panel(),
            Some(AdminPanel::Activity.id())
        );
        let roles = &admin.children[1];
        assert_eq!(roles.admin_panel(), Some(AdminPanel::Roles.id()));
        assert!(!roles.expandable());
        let roles_id = roles.id.clone();
        tree.set_admin_count(id, AdminPanel::Roles, 7);
        assert_eq!(tree.node(id, &roles_id).unwrap().detail, "7");
    }

    #[test]
    fn a_loaded_tree_flattens_only_what_is_open() {
        let (mut tree, id) = loaded();
        // Groups arrive closed, so the tables are not rows yet.
        assert_eq!(
            names(&tree),
            ["staging", "shop", "public", "Tables", "Views"]
        );
        let tables = tree.root(id).unwrap().children[0].children[0].children[0]
            .id
            .clone();
        tree.toggle(id, &tables, DbKind::Postgres);
        assert_eq!(
            names(&tree),
            [
                "staging",
                "shop",
                "public",
                "Tables",
                "orders",
                "customers",
                "Views"
            ]
        );
    }

    #[test]
    fn the_filter_keeps_the_ancestors_of_a_match_and_nothing_else() {
        let (mut tree, _) = loaded();
        tree.view.filter = "ORDER".into();
        // `orders` and the view `order_totals` match, so their groups and every ancestor stay open
        // to show them; `customers` does not match and goes.
        assert_eq!(
            names(&tree),
            [
                "staging",
                "shop",
                "public",
                "Tables",
                "orders",
                "Views",
                "order_totals"
            ]
        );
        tree.view.filter = "nothing like it".into();
        assert!(names(&tree).is_empty());
        tree.view.filter = "  ".into();
        assert_eq!(names(&tree).len(), 5);
    }

    #[test]
    fn a_filter_finds_nothing_it_has_not_loaded() {
        let (mut tree, id) = loaded();
        // The columns of `orders` were never fetched, so `total` is not in memory to find.
        tree.view.filter = "total".into();
        assert_eq!(
            names(&tree),
            ["staging", "shop", "public", "Views", "order_totals"]
        );
        let orders = tree.root(id).unwrap().children[0].children[0].children[0].children[0]
            .id
            .clone();
        let kind = DbKind::Postgres;
        let want = DbNode::Table {
            table: TableRef::new(Some("shop"), Some("public"), "orders"),
        };
        assert_eq!(tree.toggle(id, &orders, kind), Toggled::Ask(want.clone()));
        let mut col = ColumnMeta::new(kind, "total", "numeric");
        col.is_pk = false;
        tree.apply(
            id,
            kind,
            &want,
            Ok(DbListing::Table {
                columns: vec![col],
                parts: Vec::new(),
            }),
            None,
        );
        assert!(names(&tree).contains(&"total".to_string()));
    }

    fn part(kind: PartKind, name: &str, detail: &str) -> TablePart {
        TablePart {
            kind,
            name: name.into(),
            detail: detail.into(),
        }
    }

    #[test]
    fn a_table_sorts_its_parts_into_folders() {
        let conn = DbConnId::generate();
        let mut id = ColumnMeta::new(DbKind::Sqlite, "id", "INTEGER");
        id.is_pk = true;
        let nodes = folders(
            "t",
            conn,
            &[id],
            &[
                part(PartKind::PrimaryKey, "primary key", "(id)"),
                part(PartKind::ForeignKey, "author", "(a) REFERENCES author(id)"),
                part(PartKind::ForeignKey, "author", "(b) REFERENCES author(id)"),
                part(PartKind::Index, "by_a", "(a)"),
            ],
        );
        let shown: Vec<(&str, &str, bool)> = nodes
            .iter()
            .map(|n| (n.label.as_str(), n.detail.as_str(), n.expanded))
            .collect();
        assert_eq!(
            shown,
            [
                ("Columns", "1", true),
                ("Constraints", "3", false),
                ("Indexes", "1", false)
            ],
            "a folder with nothing in it is left out"
        );
        let keys = &nodes[1].children;
        assert_ne!(keys[1].id, keys[2].id, "two keys to one table are two rows");
        assert!(!keys[0].expandable());
        assert_eq!(nodes[0].children[0].detail, "INTEGER");
    }

    #[test]
    fn a_synonym_shows_only_the_part_of_its_target_that_differs() {
        let mut obj = object(ObjectKind::Synonym, "s", None);
        for (database, schema, want) in [
            ("shop", "public", "-> orders"),
            ("SHOP", "Public", "-> orders"),
            ("shop", "dbo", "-> dbo.orders"),
            ("other", "public", "-> other.public.orders"),
        ] {
            obj.target = Some(TableRef::new(Some(database), Some(schema), "orders"));
            let nodes = groups("p", DbConnId::generate(), DbKind::MsSql, vec![obj.clone()]);
            assert_eq!(nodes[0].children[0].detail, want);
        }
    }

    #[test]
    fn a_tree_whose_connection_goes_down_stays_and_is_read_again_in_place() {
        let (mut tree, id) = loaded();
        let kind = DbKind::Postgres;
        let before = names(&tree);
        tree.set_up(id, true);
        assert_eq!(tree.kept_at(id), None);
        tree.set_up(id, false);
        assert_eq!(names(&tree), before);
        assert!(tree.kept_at(id).is_some());
        // Down, a closed and opened row asks nothing: what is there will do.
        let shop = tree.root(id).unwrap().children[0].id.clone();
        tree.toggle(id, &shop, kind);
        assert_eq!(tree.toggle(id, &shop, kind), Toggled::Done);

        // Up again: the root asks, and each answer asks for the open rows under it.
        tree.set_up(id, true);
        assert_eq!(tree.on_up(id, kind), Some(DbNode::Databases));
        let schemas = DbNode::Schemas {
            database: "shop".into(),
        };
        let answer = Ok(DbListing::Names(vec!["shop".into()]));
        assert_eq!(
            tree.apply(id, kind, &DbNode::Databases, answer, None),
            std::slice::from_ref(&schemas)
        );
        assert_eq!(names(&tree), before, "nothing closes while it is read");
        let answer = Ok(DbListing::Names(vec!["private".into()]));
        assert!(tree.apply(id, kind, &schemas, answer, None).is_empty());
        assert_eq!(names(&tree), ["staging", "shop", "private"]);

        // A kept listing that comes late replaces nothing.
        let late = Ok(DbListing::Names(vec!["old".into()]));
        tree.apply(id, kind, &schemas, late, Some(Utc::now()));
        assert_eq!(names(&tree), ["staging", "shop", "private"]);
    }

    #[test]
    fn a_failed_listing_is_retried_by_opening_it_again() {
        let conn = connection("down");
        let id = conn.id;
        let mut tree = DbTreeState::default();
        tree.sync(&[conn]);
        let kind = DbKind::Postgres;
        tree.connect(id, kind);
        let failure = DbFailure::new(DbFailureKind::NeedsPassword, "password needed");
        tree.apply(id, kind, &DbNode::Databases, Err(failure), None);
        assert_eq!(
            tree.root(id).unwrap().load,
            Load::Failed("password needed".into())
        );
        // The password was typed and the host connected: the open root asks again by itself.
        assert_eq!(tree.on_up(id, kind), Some(DbNode::Databases));
        assert_eq!(tree.root(id).unwrap().load, Load::Loading);
        assert_eq!(tree.on_up(id, kind), None);
    }

    #[test]
    fn syncing_keeps_a_tree_for_a_connection_that_stays_and_drops_one_that_goes() {
        let (mut tree, id) = loaded();
        let mut renamed = connection("renamed");
        renamed.id = id;
        let other = connection("other");
        tree.sync(&[other.clone(), renamed]);
        assert_eq!(tree.roots[0].label, "other");
        assert_eq!(tree.roots[1].label, "renamed");
        assert!(tree.roots[1].expanded, "its tree survives a rename");
        tree.sync(&[other]);
        assert_eq!(tree.roots.len(), 1);
    }

    #[test]
    fn row_counts_are_humanised() {
        for (n, want) in [
            (0, "~0"),
            (999, "~999"),
            (1_000, "~1k"),
            (12_300, "~12.3k"),
            (123_456, "~123k"),
            (999_500, "~1M"),
            (4_100_000, "~4.1M"),
            (2_500_000_000, "~2.5B"),
        ] {
            assert_eq!(humanise_rows(n), want, "{n}");
        }
        let mut obj = object(ObjectKind::Table, "t", Some(1500));
        assert_eq!(approx_label(&obj).as_deref(), Some("~1.5k"));
        obj.kind = ObjectKind::View;
        assert_eq!(approx_label(&obj), None);
    }

    #[test]
    fn the_menu_offers_each_kind_of_row_its_own_entries() {
        use DbAction::*;
        let connected = DbMenuRow::Connection {
            connected: true,
            advanced: None,
        };
        let idle = DbMenuRow::Connection {
            connected: false,
            advanced: None,
        };
        assert_eq!(
            db_menu_entries(connected),
            [
                NewSql,
                Refresh,
                Disconnect,
                Separator,
                CopyDbml,
                OpenDbml,
                Separator,
                EditConnection,
                Remove
            ]
        );
        assert_eq!(
            db_menu_entries(idle),
            [Connect, Separator, EditConnection, Remove]
        );
        assert_eq!(
            db_menu_entries(DbMenuRow::Container),
            [NewSql, RefreshCounts, Separator, CopyDbml, OpenDbml]
        );
        assert_eq!(
            db_menu_entries(DbMenuRow::Relation),
            [
                OpenData, OpenInSql, Separator, CopyName, Refresh, Separator, CopyDbml, OpenDbml
            ]
        );
        assert_eq!(db_menu_entries(DbMenuRow::Column), [CopyName]);
        // a view exports, a materialized view exports and takes maintenance, neither imports
        use kubiq_db::pg::copy::CopyDirection::{Export, Import};
        let view = db_menu_entries(DbMenuRow::AdvancedRelation);
        assert!(view.contains(&Copy(Export)) && !view.contains(&Copy(Import)));
        let matview = db_menu_entries(DbMenuRow::AdvancedMatview);
        assert!(matview.contains(&Copy(Export)) && !matview.contains(&Copy(Import)));
        assert!(matview.iter().any(|a| matches!(a, Maintenance(_))));
        let database = db_menu_entries(DbMenuRow::AdvancedDatabase);
        assert!(database.contains(&NewSchema) && database.contains(&NewDatabase));
    }

    #[test]
    fn a_sequence_or_a_function_is_a_leaf_with_its_own_menu() {
        let conn = DbConnId::generate();
        let mut function = object(ObjectKind::Function, "add", None);
        function.args = Some("integer, integer".into());
        let node = Node::new(
            "p",
            "o",
            conn,
            NodeKind::Object(function),
            "add(integer, integer)",
        );
        assert!(!node.expandable());
        assert_eq!(node.load, Load::Done);
        assert!(node.request(DbKind::Postgres).is_none());
        assert!(node.table_ref().is_none());
        let seq = Node::new(
            "p",
            "o",
            conn,
            NodeKind::Object(object(ObjectKind::Sequence, "s", None)),
            "s",
        );
        assert!(!seq.expandable());
        assert_eq!(
            db_menu_entries(DbMenuRow::AdvancedObject),
            vec![
                DbAction::Properties,
                DbAction::CopyDdl,
                DbAction::Separator,
                DbAction::CopyName
            ]
        );
    }

    #[test]
    fn the_advanced_toggle_sits_with_edit_and_flips_its_label() {
        use DbAction::*;
        for connected in [true, false] {
            let off = db_menu_entries(DbMenuRow::Connection {
                connected,
                advanced: Some(false),
            });
            let on = db_menu_entries(DbMenuRow::Connection {
                connected,
                advanced: Some(true),
            });
            assert_eq!(
                off[off.len() - 3..],
                [EditConnection, EnableAdvanced, Remove]
            );
            assert_eq!(
                on[on.len() - 3..],
                [EditConnection, DisableAdvanced, Remove]
            );
        }
        assert_eq!(EnableAdvanced.label(), "Enable advanced mode");
        assert_eq!(DisableAdvanced.label(), "Disable advanced mode");
    }

    #[test]
    fn the_advanced_switch_is_offered_on_postgres_and_sql_server_unless_read_only() {
        let mut conn = connection("c");
        assert_eq!(advanced_switch(&conn), Some(false));
        conn.advanced = true;
        assert_eq!(advanced_switch(&conn), Some(true));
        conn.config.kind = DbKind::MsSql;
        assert_eq!(advanced_switch(&conn), Some(true));
        for kind in [DbKind::Sqlite, DbKind::MySql] {
            conn.config.kind = kind;
            assert_eq!(advanced_switch(&conn), None, "{kind:?}");
        }
        conn.config.kind = DbKind::Postgres;
        conn.config.read_only = true;
        assert_eq!(advanced_switch(&conn), None, "read-only");
    }

    #[test]
    fn the_menu_row_follows_the_node_and_the_connection_state() {
        let (tree, id) = loaded();
        let up = DbConnState::Connected {
            server: "16".into(),
        };
        assert_eq!(
            tree.menu_row(id, &id.to_string(), &up, Some(false)),
            Some(DbMenuRow::Connection {
                connected: true,
                advanced: Some(false)
            })
        );
        assert_eq!(
            tree.menu_row(id, &id.to_string(), &DbConnState::Idle, None),
            Some(DbMenuRow::Connection {
                connected: false,
                advanced: None
            })
        );
        let group = &tree.root(id).unwrap().children[0].children[0].children[0];
        assert_eq!(
            tree.menu_row(id, &group.id, &up, None),
            None,
            "a group has no menu"
        );
        let table = &group.children[0];
        assert_eq!(
            tree.menu_row(id, &table.id, &up, None),
            Some(DbMenuRow::Relation)
        );
        // an advanced connection's table adds Properties and Copy DDL, then the four
        // maintenance statements, each flat in its own group
        let table_id = table.id.clone();
        let mut tree = tree;
        tree.advanced.insert(id, DbKind::Postgres);
        let row = tree.menu_row(id, &table_id, &up, None).unwrap();
        assert_eq!(row, DbMenuRow::AdvancedTable);
        use super::super::maintenance::MaintKind as M;
        use DbAction::*;
        assert_eq!(
            db_menu_entries(row),
            [
                OpenData,
                OpenInSql,
                Separator,
                Properties,
                CopyDdl,
                Separator,
                Maintenance(M::Vacuum),
                Maintenance(M::Analyze),
                Maintenance(M::Reindex),
                Maintenance(M::Cluster),
                Separator,
                Copy(kubiq_db::pg::copy::CopyDirection::Import),
                Copy(kubiq_db::pg::copy::CopyDirection::Export),
                Separator,
                CopyName,
                Refresh,
                Separator,
                CopyDbml,
                OpenDbml
            ]
        );
        assert_eq!(
            Maintenance(M::Vacuum).label(),
            "Maintenance: Vacuum\u{2026}"
        );
        assert_eq!(
            db_menu_entries(DbMenuRow::AdvancedSchema),
            [
                NewSql,
                RefreshCounts,
                Separator,
                Maintenance(M::Reindex),
                Separator,
                Properties,
                CopyDdl,
                Separator,
                CopyDbml,
                OpenDbml
            ]
        );
        // A type has no object panel: its name is all there is to copy.
        let ty = Node::new(
            &id.to_string(),
            "o",
            id,
            NodeKind::Object(object(ObjectKind::Type, "mood", None)),
            "mood",
        );
        let ty_id = ty.id.clone();
        tree.root_mut(id).unwrap().children.push(ty);
        assert_eq!(
            tree.menu_row(id, &ty_id, &up, None),
            Some(DbMenuRow::Column)
        );
        assert_eq!(tree.databases(id), vec!["shop".to_string()]);

        // An advanced SQL Server connection: a table offers Properties only, and no PostgreSQL
        // row (maintenance, COPY, backup, object properties) is ever offered.
        tree.advanced.insert(id, DbKind::MsSql);
        let row = tree.menu_row(id, &table_id, &up, None).unwrap();
        assert_eq!(row, DbMenuRow::PropsTable);
        assert!(
            !row.is_advanced(),
            "an edition's PostgreSQL entries stay off"
        );
        assert_eq!(
            db_menu_entries(row),
            [
                OpenData, OpenInSql, Separator, Properties, Separator, CopyName, Refresh,
                Separator, CopyDbml, OpenDbml
            ]
        );
        let shop = tree.root(id).unwrap().children[0].id.clone();
        assert_eq!(
            tree.menu_row(id, &shop, &up, None),
            Some(DbMenuRow::Container)
        );
        let schema = tree.root(id).unwrap().children[0].children[0].id.clone();
        assert_eq!(
            tree.menu_row(id, &schema, &up, None),
            Some(DbMenuRow::Container)
        );
        assert!(tree.serves(id, AdminFeature::TableProps));
        assert!(!tree.serves(id, AdminFeature::ObjectProps));
    }

    #[test]
    fn the_keyboard_walks_the_visible_rows() {
        let (mut tree, _) = loaded();
        tree.step(1);
        assert_eq!(names(&tree)[tree.cursor_index().unwrap()], "staging");
        tree.step(2);
        assert_eq!(names(&tree)[tree.cursor_index().unwrap()], "public");
        assert_eq!(tree.parent_of_cursor().map(|id| id.len() > 10), Some(true));
        tree.step(100);
        assert_eq!(names(&tree)[tree.cursor_index().unwrap()], "Views");
        tree.step(-100);
        assert_eq!(tree.cursor_index(), Some(0));
    }

    #[test]
    fn a_document_tree_lists_collections_and_their_indexes() {
        let mut saved = connection("docs");
        saved.config = ConnectionConfig::new(DbKind::Cosmos);
        saved.config.name = "docs".into();
        let id = saved.id;
        let kind = DbKind::Cosmos;
        let mut tree = DbTreeState::default();
        tree.sync(&[saved]);
        assert!(tree.documents.contains(&id));
        assert_eq!(tree.connect(id, kind), Toggled::Fetch(DbNode::Databases));
        tree.apply(
            id,
            kind,
            &DbNode::Databases,
            Ok(DbListing::Names(vec!["shop".into()])),
            None,
        );
        let db = tree.root(id).unwrap().children[0].id.clone();
        assert_eq!(
            tree.toggle(id, &db, kind),
            Toggled::Ask(DbNode::Collections {
                database: "shop".into()
            })
        );
        let info = CollectionInfo {
            name: "orders".into(),
            kind: CollKind::Container,
            count: Some(1200),
            partition_key: Some("/tenantId".into()),
        };
        tree.apply(
            id,
            kind,
            &DbNode::Collections {
                database: "shop".into(),
            },
            Ok(DbListing::Collections(vec![info.clone()])),
            None,
        );
        let coll = tree.node(id, &db).unwrap().children[0].clone();
        let (coll_ref, held) = coll.collection().unwrap();
        assert_eq!(coll_ref, CollRef::new("shop", "orders"));
        assert_eq!(held.partition_key.as_deref(), Some("/tenantId"));
        assert_eq!(coll.database().as_deref(), Some("shop"));
        assert_eq!(
            collection_tip(&info),
            "orders \u{b7} container \u{b7} ~1.2k documents \u{b7} partition key /tenantId"
        );
        // The collection holds the Indexes folder at once; the folder asks for the indexes.
        assert_eq!(tree.toggle(id, &coll.id, kind), Toggled::Done);
        let folder = coll.children[0].id.clone();
        let want = DbNode::Indexes {
            coll: CollRef::new("shop", "orders"),
        };
        assert_eq!(tree.toggle(id, &folder, kind), Toggled::Ask(want.clone()));
        tree.apply(
            id,
            kind,
            &want,
            Ok(DbListing::Indexes(vec![kubiq_proto::db::IndexInfo {
                name: "status_1".into(),
                keys: serde_json::json!({"status": 1}),
                unique: true,
            }])),
            None,
        );
        let index = &tree.node(id, &folder).unwrap().children[0];
        assert_eq!(index.label, "status_1");
        assert!(!index.expandable());
        // The menus are the document ones.
        let state = DbConnState::Connected { server: "x".into() };
        assert_eq!(
            tree.menu_row(id, &coll.id, &state, None),
            Some(DbMenuRow::Collection)
        );
        assert_eq!(
            db_menu_entries(DbMenuRow::Collection),
            vec![DbAction::OpenDocs, DbAction::Refresh, DbAction::CopyName]
        );
        assert_eq!(
            tree.menu_row(id, &db, &state, None),
            Some(DbMenuRow::DocDatabase)
        );
        assert_eq!(
            tree.menu_row(id, &id.to_string(), &state, None),
            Some(DbMenuRow::DocConnection { connected: true })
        );
        assert!(
            !db_menu_entries(DbMenuRow::DocConnection { connected: true })
                .contains(&DbAction::NewSql)
        );
    }
}
