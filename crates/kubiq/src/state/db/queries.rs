//! The query store as the window holds it (`inbox-unified-explorer` §7.2, §7.3): the files the
//! host listed, and the connection cache.
//!
//! The host owns both. This is the last listing it sent, plus the window's own optimistic changes:
//! a picked connection is written here at once and sent with `SetQueryConnection`, so the next Run
//! does not wait for an answer the host never sends.

use std::collections::HashMap;

use kubiq_proto::ids::{DbConnId, ProjectId};

/// Where the picker of a query tab is open: the tab, and the point the press was at.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct QueryPicker {
    pub session: kubiq_proto::ids::DbSessionId,
    pub x: f32,
    pub y: f32,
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
    /// The picker on screen, while one is open.
    pub picker: Option<QueryPicker>,
    /// Whether the `DbSql` drafts of the view blob have been moved into the store.
    pub migrated: bool,
}

impl QueryStore {
    /// Take the host's listing.
    pub fn accept(&mut self, files: Vec<String>, connections: HashMap<String, DbConnId>) {
        self.loaded = true;
        self.files = files;
        self.connections = connections;
    }

    /// A free store path for a new query named after `stem`: `stem.sql`, else `stem 2.sql`, and on.
    /// Characters a path cannot carry become `-`.
    pub fn free_name(&self, stem: &str) -> String {
        let stem: String = stem
            .trim()
            .chars()
            .map(|c| match c {
                '/' | '\\' | ':' => '-',
                c if c.is_control() => '-',
                c => c,
            })
            .collect();
        let stem = match stem.trim_start_matches('.') {
            "" => "query",
            stem => stem,
        };
        let mut name = format!("{stem}.sql");
        let mut n = 2;
        while self
            .files
            .iter()
            .any(|file| file.eq_ignore_ascii_case(&name))
        {
            name = format!("{stem} {n}.sql");
            n += 1;
        }
        name
    }

    /// Add a path the window created, before the host lists it.
    pub fn add(&mut self, path: &str) {
        if !self.files.iter().any(|file| file == path) {
            self.files.push(path.to_string());
            self.files.sort();
        }
    }

    /// Move every cache entry at `from`, or under it as a folder, to `to`. Both are addresses.
    /// The host's `RekeyQueryConnections` rule, applied to the window's copy.
    pub fn rekey(&mut self, from: &str, to: &str) {
        let folder = format!("{from}/");
        let moved: Vec<(String, String)> = self
            .connections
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
            if let Some(conn) = self.connections.remove(&old) {
                self.connections.insert(new, conn);
            }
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
    fn a_new_name_is_free_and_safe() {
        let mut store = QueryStore::default();
        assert_eq!(store.free_name("orders (prod)"), "orders (prod).sql");
        store.add("orders (prod).sql");
        assert_eq!(store.free_name("orders (prod)"), "orders (prod) 2.sql");
        assert_eq!(store.free_name("a/b"), "a-b.sql");
        assert_eq!(store.free_name(" "), "query.sql");
        assert_eq!(store.free_name(".."), "query.sql");
    }

    #[test]
    fn a_rekey_moves_a_file_and_a_folder() {
        let mut store = QueryStore::default();
        let conn = DbConnId::generate();
        store.connections.insert("files/sql/a.sql".into(), conn);
        store
            .connections
            .insert("files/sql/deep/b.sql".into(), conn);
        store.connections.insert("files/sqlx.sql".into(), conn);
        store.rekey("files/sql", "files/q");
        assert!(store.connections.contains_key("files/q/a.sql"));
        assert!(store.connections.contains_key("files/q/deep/b.sql"));
        assert!(store.connections.contains_key("files/sqlx.sql"));
    }
}
