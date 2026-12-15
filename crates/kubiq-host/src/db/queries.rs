//! The query store and its connection cache (`inbox-unified-explorer` §7.2, §7.3).
//!
//! **The store** is a folder of query files in the project's data directory
//! ([`ProjectData::queries`]). It is private to this person and never committed. A path is relative
//! to the folder, with `/` between folders, and [`checked`] refuses one that could leave it.
//!
//! **The cache** is one TOML file beside it ([`ProjectData::query_connections`]). It maps a query
//! file's address (`queries/<path>` or `files/<path>`) to the connection the file last ran on. The
//! file names no connection itself. A cache that is missing or does not parse reads as empty:
//! losing it costs one choice in the picker, nothing more.
//!
//! Every function here is plain file work. The [`super::Db`] service runs it on its ordered admin
//! thread, so a create followed by a rename land in order and the coordinator never waits.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use kubiq_proto::ids::DbConnId;
use serde::{Deserialize, Serialize};

use crate::atomic::write_atomic;
use crate::store::project_dir::ProjectData;

/// The cache file's format.
pub const CACHE_VERSION: u32 = 1;

/// The address of a store file: what the cache keys it by.
pub fn address(path: &str) -> String {
    format!("queries/{path}")
}

#[derive(Default, Serialize, Deserialize)]
struct CacheFile {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    connections: BTreeMap<String, DbConnId>,
}

/// `path` under the store, or why it is refused: empty, absolute, a `..` or an empty segment, or a
/// backslash.
pub fn checked(data: &ProjectData, path: &str) -> Result<PathBuf, String> {
    let bad = path.is_empty()
        || path.starts_with('/')
        || path.contains('\\')
        || path
            .split('/')
            .any(|segment| segment.is_empty() || segment == "." || segment == "..");
    if bad {
        return Err(format!("Query path refused: {path}"));
    }
    Ok(data.queries().join(path))
}

/// Every file in the store, as store paths, sorted. A missing store is empty. Hidden names and
/// the leftovers of an interrupted write are skipped.
pub fn list(data: &ProjectData) -> Vec<String> {
    let mut files = Vec::new();
    walk(&data.queries(), "", &mut files);
    files.sort();
    files
}

fn walk(dir: &Path, prefix: &str, out: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || name.ends_with(".tmp") {
            continue;
        }
        let rel = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => walk(&entry.path(), &rel, out),
            Ok(kind) if kind.is_file() => out.push(rel),
            _ => {}
        }
    }
}

/// One store file's text.
pub fn read(data: &ProjectData, path: &str) -> Result<String, String> {
    let file = checked(data, path)?;
    std::fs::read_to_string(&file).map_err(|e| format!("Query file not read: {e}"))
}

/// Save one store file, whole. `create` refuses a path that already exists. The folders it names
/// are created.
pub fn write(data: &ProjectData, path: &str, text: &str, create: bool) -> Result<(), String> {
    let file = checked(data, path)?;
    if create && file.exists() {
        return Err(format!("Query file not created: {path} already exists"));
    }
    write_atomic(&file, text.as_bytes()).map_err(|e| format!("Query file not saved: {e}"))
}

/// Rename a store file. The destination must not exist. The file's cache entry moves with it.
pub fn rename(data: &ProjectData, from: &str, to: &str) -> Result<(), String> {
    let source = checked(data, from)?;
    let target = checked(data, to)?;
    if target.exists() {
        return Err(format!("Query file not renamed: {to} already exists"));
    }
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("Query file not renamed: {e}"))?;
    }
    std::fs::rename(&source, &target).map_err(|e| format!("Query file not renamed: {e}"))?;
    rekey(data, &address(from), &address(to));
    Ok(())
}

/// Delete a store file and its cache entry.
pub fn delete(data: &ProjectData, path: &str) -> Result<(), String> {
    let file = checked(data, path)?;
    std::fs::remove_file(&file).map_err(|e| format!("Query file not deleted: {e}"))?;
    set_connection(data, &address(path), None);
    Ok(())
}

/// The whole cache. Missing or unreadable reads as empty.
pub fn connections(data: &ProjectData) -> BTreeMap<String, DbConnId> {
    std::fs::read_to_string(data.query_connections())
        .ok()
        .and_then(|raw| toml::from_str::<CacheFile>(&raw).ok())
        .map(|file| file.connections)
        .unwrap_or_default()
}

fn save(data: &ProjectData, connections: BTreeMap<String, DbConnId>) {
    let file = CacheFile {
        version: CACHE_VERSION,
        connections,
    };
    let written = toml::to_string_pretty(&file)
        .map_err(|e| e.to_string())
        .and_then(|body| {
            write_atomic(&data.query_connections(), body.as_bytes()).map_err(|e| e.to_string())
        });
    if let Err(e) = written {
        tracing::warn!("query connection cache not saved: {e}");
    }
}

/// Remember `conn` for `address`, or forget the entry when `conn` is `None`.
pub fn set_connection(data: &ProjectData, address: &str, conn: Option<DbConnId>) {
    let mut all = connections(data);
    let changed = match conn {
        Some(conn) => all.insert(address.to_string(), conn) != Some(conn),
        None => all.remove(address).is_some(),
    };
    if changed {
        save(data, all);
    }
}

/// Move every entry at `from`, or under it as a folder, to the same place under `to`.
pub fn rekey(data: &ProjectData, from: &str, to: &str) {
    let all = connections(data);
    let folder = format!("{from}/");
    let mut moved = false;
    let next: BTreeMap<String, DbConnId> = all
        .into_iter()
        .map(|(key, conn)| {
            let new = if key == from {
                to.to_string()
            } else if let Some(rest) = key.strip_prefix(&folder) {
                format!("{to}/{rest}")
            } else {
                return (key, conn);
            };
            moved = true;
            (new, conn)
        })
        .collect();
    if moved {
        save(data, next);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data() -> (tempfile::TempDir, ProjectData) {
        let dir = tempfile::tempdir().expect("a temp dir");
        let data = ProjectData::new(dir.path().to_path_buf());
        (dir, data)
    }

    #[test]
    fn a_query_file_round_trips_through_the_store() {
        let (_dir, data) = data();
        assert!(list(&data).is_empty());
        write(&data, "top.sql", "select 1;", true).expect("created");
        write(&data, "reports/daily.sql", "select 2;", true).expect("created in a folder");
        assert_eq!(list(&data), vec!["reports/daily.sql", "top.sql"]);
        assert_eq!(read(&data, "top.sql").as_deref(), Ok("select 1;"));
        assert!(
            write(&data, "top.sql", "again", true).is_err(),
            "create refuses"
        );
        write(&data, "top.sql", "select 3;", false).expect("saved");
        assert_eq!(read(&data, "top.sql").as_deref(), Ok("select 3;"));

        rename(&data, "top.sql", "best.sql").expect("renamed");
        assert_eq!(list(&data), vec!["best.sql", "reports/daily.sql"]);
        assert!(rename(&data, "best.sql", "reports/daily.sql").is_err());
        delete(&data, "best.sql").expect("deleted");
        assert_eq!(list(&data), vec!["reports/daily.sql"]);
    }

    #[test]
    fn a_path_that_leaves_the_store_is_refused() {
        let (_dir, data) = data();
        for bad in [
            "",
            "/etc/passwd",
            "../x.sql",
            "a//b.sql",
            "a/./b.sql",
            "a\\b.sql",
        ] {
            assert!(checked(&data, bad).is_err(), "{bad:?} is refused");
        }
    }

    #[test]
    fn the_cache_remembers_moves_and_forgets() {
        let (_dir, data) = data();
        let (a, b) = (DbConnId::generate(), DbConnId::generate());
        write(&data, "top.sql", "", true).expect("created");
        set_connection(&data, "queries/top.sql", Some(a));
        set_connection(&data, "files/sql/one.sql", Some(b));
        set_connection(&data, "files/sql/deep/two.sql", Some(a));
        assert_eq!(connections(&data).get("queries/top.sql"), Some(&a));

        rename(&data, "top.sql", "best.sql").expect("renamed");
        rekey(&data, "files/sql", "files/q");
        let all = connections(&data);
        assert_eq!(all.get("queries/best.sql"), Some(&a));
        assert_eq!(all.get("files/q/one.sql"), Some(&b));
        assert_eq!(all.get("files/q/deep/two.sql"), Some(&a));
        assert_eq!(all.len(), 3);

        delete(&data, "best.sql").expect("deleted");
        assert!(!connections(&data).contains_key("queries/best.sql"));

        std::fs::write(data.query_connections(), "not toml [").expect("written");
        assert!(
            connections(&data).is_empty(),
            "a broken cache reads as empty"
        );
    }
}
