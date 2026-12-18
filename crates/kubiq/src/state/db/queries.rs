//! The query store as the window holds it (`inbox-unified-explorer` §7.2, §7.3): the files the
//! host listed, and the connection cache.
//!
//! The host owns both, and it chooses the name of every new file. This is the last listing it
//! sent, plus the window's own optimistic cache changes: a picked connection is written here at
//! once and sent with `SetQueryConnection`, so the next Run does not wait for an answer the host
//! never sends. A rename or a delete changes nothing here until the host confirms it.

use std::collections::{HashMap, HashSet};

use kubiq_proto::ids::{DbConnId, DbSessionId, ProjectId};

/// Where the picker of a query tab is open: the tab, and the point the press was at.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct QueryPicker {
    pub session: DbSessionId,
    pub x: f32,
    pub y: f32,
}

/// The Queries section's right-click menu: the store path it was opened on, and the point the
/// press was at. `path` is a file, a folder (`dir`), or the store's top level (empty, `dir`).
/// `epoch` lets a dismiss for a menu already replaced do nothing.
#[derive(Clone, Debug, PartialEq)]
pub struct QueryMenu {
    pub epoch: u64,
    pub x: f32,
    pub y: f32,
    pub path: String,
    pub dir: bool,
}

/// One entry of the Queries section's right-click menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueryAction {
    Open,
    NewQuery,
    NewFolder,
    Rename,
}

impl QueryAction {
    pub fn label(self) -> &'static str {
        match self {
            QueryAction::Open => "Open",
            QueryAction::NewQuery => "New query",
            QueryAction::NewFolder => "New folder\u{2026}",
            QueryAction::Rename => "Rename\u{2026}",
        }
    }
}

impl QueryMenu {
    /// The menu's entries, in order. A pick is an index into this list.
    pub fn entries(&self) -> &'static [QueryAction] {
        match (self.dir, self.path.is_empty()) {
            (false, _) => &[QueryAction::Open, QueryAction::Rename],
            (true, true) => &[QueryAction::NewQuery, QueryAction::NewFolder],
            (true, false) => &[
                QueryAction::NewQuery,
                QueryAction::NewFolder,
                QueryAction::Rename,
            ],
        }
    }
}

/// One line of the Queries section's tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueryRow {
    /// The store path.
    pub path: String,
    /// The last segment of the path.
    pub name: String,
    /// The number of folders above it.
    pub depth: usize,
    pub dir: bool,
    /// Whether a folder shows what it holds.
    pub open: bool,
}

/// A `CreateQueryFile` the host has not answered yet, by its request token.
#[derive(Clone, Debug)]
pub enum Creating {
    /// A new query. Its tab opens under `session` once the host names the file.
    Tab {
        session: DbSessionId,
        conn: Option<DbConnId>,
        database: Option<String>,
        text: String,
    },
    /// An old `DbSql` draft, by its panel key. The draft leaves the view blob only when its file
    /// exists.
    Draft {
        key: String,
        conn: Option<DbConnId>,
        database: Option<String>,
    },
}

/// The query store of one project.
#[derive(Clone, Debug, Default)]
pub struct QueryStore {
    /// Whether `QueryFiles` has been asked.
    pub asked: bool,
    /// Whether the host has answered it.
    pub loaded: bool,
    /// The store's files, as store paths, sorted.
    pub files: Vec<String>,
    /// The store's folders, empty ones included, as store paths, sorted.
    pub folders: Vec<String>,
    /// The folders the window shows open. Window state, never sent.
    pub open: HashSet<String>,
    /// The folder a dragged row would move into while the pointer is over it. Empty is the top
    /// level.
    pub drop_onto: Option<String>,
    /// The connection each query file last ran on, by address.
    pub connections: HashMap<String, DbConnId>,
    /// The database each query file selects first, by address.
    pub databases: HashMap<String, String>,
    /// The picker on screen, while one is open.
    pub picker: Option<QueryPicker>,
    /// The Queries section's right-click menu, while one is open.
    pub menu: Option<QueryMenu>,
    /// Counts the menus opened, so a stale dismiss is told apart.
    pub menu_epoch: u64,
    /// Whether the `DbSql` drafts of the view blob have been sent to the store.
    pub migrated: bool,
    /// The creates the host has not answered, by request token.
    pub creating: HashMap<String, Creating>,
    /// The store paths with a rename or a delete in flight. Their tabs do not save until the host
    /// answers, so a save never goes to a name that is about to go.
    pub editing: HashSet<String>,
}

impl QueryStore {
    /// Take the host's listing.
    pub fn accept(
        &mut self,
        files: Vec<String>,
        folders: Vec<String>,
        connections: HashMap<String, DbConnId>,
        databases: HashMap<String, String>,
    ) {
        self.loaded = true;
        self.files = files;
        self.folders = folders;
        self.connections = connections;
        self.databases = databases;
    }

    /// Whether `path` is a folder of the store: listed by the host, or above a listed file.
    pub fn is_folder(&self, path: &str) -> bool {
        let under = format!("{path}/");
        self.folders.iter().any(|folder| folder == path)
            || self.files.iter().any(|file| file.starts_with(&under))
    }

    /// The tree's lines, in order: each folder before what it holds, folders before files, and
    /// nothing under a closed folder. A folder that only a file path names is drawn too.
    pub fn rows(&self) -> Vec<QueryRow> {
        let mut folders: std::collections::BTreeSet<&str> =
            self.folders.iter().map(String::as_str).collect();
        for file in &self.files {
            let mut at = 0;
            while let Some(slash) = file[at..].find('/') {
                folders.insert(&file[..at + slash]);
                at += slash + 1;
            }
        }
        let mut rows = Vec::new();
        self.push_rows("", 0, &folders, &mut rows);
        rows
    }

    fn push_rows(
        &self,
        parent: &str,
        depth: usize,
        folders: &std::collections::BTreeSet<&str>,
        rows: &mut Vec<QueryRow>,
    ) {
        fn child<'a>(parent: &str, path: &'a str) -> Option<&'a str> {
            match parent {
                "" => (!path.contains('/')).then_some(path),
                parent => path
                    .strip_prefix(parent)
                    .and_then(|rest| rest.strip_prefix('/'))
                    .filter(|leaf| !leaf.contains('/')),
            }
        }
        for folder in folders.iter().copied() {
            let Some(name) = child(parent, folder) else {
                continue;
            };
            let open = self.open.contains(folder);
            rows.push(QueryRow {
                path: folder.to_string(),
                name: name.to_string(),
                depth,
                dir: true,
                open,
            });
            if open {
                self.push_rows(folder, depth + 1, folders, rows);
            }
        }
        for file in &self.files {
            if let Some(name) = child(parent, file) {
                rows.push(QueryRow {
                    path: file.clone(),
                    name: name.to_string(),
                    depth,
                    dir: false,
                    open: false,
                });
            }
        }
    }

    /// The window's own copy of a confirmed rename of the file or folder at `from`: every listed
    /// path at or under it moves, and so do the open folders.
    pub fn moved(&mut self, from: &str, to: &str) {
        let follow = |path: &mut String| {
            if let Some(rest) = moved_path(path, from, to) {
                *path = rest;
            }
        };
        self.files.iter_mut().for_each(follow);
        self.folders.iter_mut().for_each(follow);
        self.files.sort();
        self.folders.sort();
        self.open = self
            .open
            .drain()
            .map(|path| moved_path(&path, from, to).unwrap_or(path))
            .collect();
    }

    /// Move every cache entry at `from`, or under it as a folder, to `to`. Both are addresses.
    /// The host's `RekeyQueryConnections` rule, applied to the window's copy.
    pub fn rekey(&mut self, from: &str, to: &str) {
        rekey_map(&mut self.connections, from, to);
        rekey_map(&mut self.databases, from, to);
    }

    /// Set or forget the cache entry of `address`.
    pub fn remember(&mut self, address: &str, conn: Option<DbConnId>, database: Option<String>) {
        match conn {
            Some(conn) => self.connections.insert(address.to_string(), conn),
            None => self.connections.remove(address),
        };
        match conn.and(database) {
            Some(database) => self.databases.insert(address.to_string(), database),
            None => self.databases.remove(address),
        };
    }
}

/// Whether `name` can name a store file or folder that the listing shows. The host skips a name
/// that starts with `.` or ends with `.tmp`, so a rename to one would hide the file.
pub fn listed_name(name: &str) -> bool {
    !name.is_empty() && !name.contains('/') && !name.starts_with('.') && !name.ends_with(".tmp")
}

/// `path` after a move of `from` to `to`, when `path` is `from` or under it.
pub fn moved_path(path: &str, from: &str, to: &str) -> Option<String> {
    if path == from {
        return Some(to.to_string());
    }
    path.strip_prefix(from)
        .and_then(|rest| rest.strip_prefix('/'))
        .map(|rest| format!("{to}/{rest}"))
}

/// Where a drag of `path` onto the folder `into` (empty for the top level) moves it, or `None`
/// when the drop does nothing: the row is already there, or a folder would go into itself.
pub fn move_target(path: &str, into: &str) -> Option<String> {
    let (parent, leaf) = match path.rsplit_once('/') {
        Some((parent, leaf)) => (parent, leaf),
        None => ("", path),
    };
    if parent == into || into == path || into.starts_with(&format!("{path}/")) {
        return None;
    }
    Some(match into {
        "" => leaf.to_string(),
        into => format!("{into}/{leaf}"),
    })
}

fn rekey_map<V>(map: &mut HashMap<String, V>, from: &str, to: &str) {
    let folder = format!("{from}/");
    let moved: Vec<(String, String)> = map
        .keys()
        .filter_map(|key| {
            if key == from {
                Some((key.clone(), to.to_string()))
            } else {
                key.strip_prefix(&folder)
                    .map(|rest| (key.clone(), format!("{to}/{rest}")))
            }
        })
        .collect();
    for (old, new) in moved {
        if let Some(value) = map.remove(&old) {
            map.insert(new, value);
        }
    }
}

/// The message that asks for `project`'s store.
pub fn ask(project: ProjectId) -> kubiq_proto::messages::Message {
    kubiq_proto::messages::Message::QueryFiles {
        project_id: project,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rekey_moves_a_file_and_a_folder() {
        let mut store = QueryStore::default();
        let conn = DbConnId::generate();
        store.connections.insert("files/sql/a.sql".into(), conn);
        store
            .connections
            .insert("files/sql/deep/b.sql".into(), conn);
        store.connections.insert("files/sqlx.sql".into(), conn);
        store
            .databases
            .insert("files/sql/a.sql".into(), "shop".into());
        store.rekey("files/sql", "files/q");
        assert!(store.connections.contains_key("files/q/a.sql"));
        assert!(store.connections.contains_key("files/q/deep/b.sql"));
        assert!(store.connections.contains_key("files/sqlx.sql"));
        assert!(store.databases.contains_key("files/q/a.sql"));
    }

    #[test]
    fn the_tree_puts_folders_first_and_hides_closed_ones() {
        let mut store = QueryStore::default();
        store.accept(
            vec!["a/x.sql".into(), "b.sql".into(), "deep/c/y.sql".into()],
            vec!["a".into(), "empty".into()],
            HashMap::new(),
            HashMap::new(),
        );
        let lines = |store: &QueryStore| {
            store
                .rows()
                .into_iter()
                .map(|row| format!("{}{}", "  ".repeat(row.depth), row.name))
                .collect::<Vec<_>>()
        };
        assert_eq!(lines(&store), ["a", "deep", "empty", "b.sql"]);
        store.open.insert("a".into());
        store.open.insert("deep".into());
        assert_eq!(
            lines(&store),
            ["a", "  x.sql", "deep", "  c", "empty", "b.sql"]
        );
        assert!(store.is_folder("deep/c") && store.is_folder("empty"));
        assert!(!store.is_folder("b.sql"));

        store.moved("deep", "a/deep");
        assert!(store.open.contains("a/deep"));
        assert_eq!(store.files, ["a/deep/c/y.sql", "a/x.sql", "b.sql"]);
    }

    #[test]
    fn a_drop_moves_only_where_it_changes_something() {
        assert_eq!(move_target("a/x.sql", "").as_deref(), Some("x.sql"));
        assert_eq!(move_target("x.sql", "a").as_deref(), Some("a/x.sql"));
        assert_eq!(move_target("a", "b/c").as_deref(), Some("b/c/a"));
        assert_eq!(move_target("a/x.sql", "a"), None, "already there");
        assert_eq!(move_target("x.sql", ""), None, "already there");
        assert_eq!(move_target("a", "a"), None, "onto itself");
        assert_eq!(move_target("a", "a/b"), None, "into itself");
        assert_eq!(move_target("a", "ab").as_deref(), Some("ab/a"));
    }
}
