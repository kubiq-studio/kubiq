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

/// The Queries section's right-click menu: the store file, and the point the press was at.
/// `epoch` lets a dismiss for a menu already replaced do nothing.
#[derive(Clone, Debug, PartialEq)]
pub struct QueryMenu {
    pub epoch: u64,
    pub x: f32,
    pub y: f32,
    pub path: String,
}

impl QueryMenu {
    /// The menu's entries, in order. A pick is an index into this list.
    pub const ENTRIES: [&'static str; 2] = ["Open", "Rename\u{2026}"];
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
        connections: HashMap<String, DbConnId>,
        databases: HashMap<String, String>,
    ) {
        self.loaded = true;
        self.files = files;
        self.connections = connections;
        self.databases = databases;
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
}
