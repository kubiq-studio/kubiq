//! The query store and its connection cache (`inbox-unified-explorer` §7.2, §7.3).
//!
//! **The store** is a folder of query files in the project's data directory
//! ([`ProjectData::queries`]). It is private to this person and never committed. A path is relative
//! to the folder, with `/` between folders, and [`checked`] refuses one that could leave it.
//!
//! **The cache** is one TOML file beside it ([`ProjectData::query_connections`]). It maps a query
//! file's address (`queries/<path>` or `files/<path>`) to the connection the file last ran on, and
//! to the database it selects first. The file names no connection itself. A cache that is missing
//! or does not parse reads as empty: losing it costs one choice in the picker, nothing more.
//!
//! Every function here is plain file work. The [`super::Db`] service runs it on its ordered admin
//! thread, so a create followed by a rename land in order and the coordinator never waits.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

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

/// The connection cache: the connection and the first database of each query file, by address.
#[derive(Default, Serialize, Deserialize)]
pub struct Cache {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    pub connections: BTreeMap<String, DbConnId>,
    #[serde(default)]
    pub databases: BTreeMap<String, String>,
}

/// `path` under the store, or why it is refused. Every segment must be a plain name: no empty
/// segment, no `.` or `..`, no root and no drive. A `\` or a `:` is refused on every platform, so
/// a path that is safe on one machine is safe on all of them.
pub fn checked(data: &ProjectData, path: &str) -> Result<PathBuf, String> {
    let refused = || format!("Query path refused: {path}");
    if path.is_empty() || path.contains(['\\', ':']) {
        return Err(refused());
    }
    if path
        .split('/')
        .any(|segment| segment.is_empty() || segment == "." || segment == "..")
    {
        return Err(refused());
    }
    if !Path::new(path)
        .components()
        .all(|part| matches!(part, Component::Normal(_)))
    {
        return Err(refused());
    }
    Ok(data.queries().join(path))
}

/// Every file in the store, as store paths, sorted. A missing store is empty. Hidden names and
/// the leftovers of an interrupted write are skipped.
pub fn list(data: &ProjectData) -> Vec<String> {
    listing(data).0
}

/// Every file and every folder in the store, as store paths, each list sorted. An empty folder is
/// listed too, so a folder made for later queries stays on screen.
pub fn listing(data: &ProjectData) -> (Vec<String>, Vec<String>) {
    let (mut files, mut folders) = (Vec::new(), Vec::new());
    walk(&data.queries(), "", &mut files, &mut folders);
    files.sort();
    folders.sort();
    (files, folders)
}

fn walk(dir: &Path, prefix: &str, out: &mut Vec<String>, folders: &mut Vec<String>) {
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
            Ok(kind) if kind.is_dir() => {
                walk(&entry.path(), &rel, out, folders);
                folders.push(rel);
            }
            Ok(kind) if kind.is_file() => out.push(rel),
            _ => {}
        }
    }
}

/// One store file's text. `None` when the file does not exist: it was deleted or renamed outside
/// Kubiq, and the caller treats it as deleted.
pub fn read(data: &ProjectData, path: &str) -> Result<Option<String>, String> {
    let file = checked(data, path)?;
    match std::fs::read_to_string(&file) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("Query file not read: {e}")),
    }
}

/// A free top-level store path for a new query named after `stem`: `stem.sql`, else
/// `stem 2.sql`, and on. A name is taken when a file of the store has it in any letter case.
/// Characters a path cannot carry become `-`.
pub fn free_name(taken: &[String], stem: &str) -> String {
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
    while taken.iter().any(|file| file.eq_ignore_ascii_case(&name)) {
        name = format!("{stem} {n}.sql");
        n += 1;
    }
    name
}

/// Create a new store file under a free name after `stem`, in `folder` (empty for the top
/// level), and give it its cache entry. A missing folder is made. Returns the store path it chose.
pub fn create(
    data: &ProjectData,
    folder: &str,
    stem: &str,
    text: &str,
    conn: Option<DbConnId>,
    database: Option<String>,
) -> Result<String, String> {
    let (files, folders) = listing(data);
    let prefix = match folder {
        "" => String::new(),
        folder => format!("{folder}/"),
    };
    let taken: Vec<String> = files
        .iter()
        .chain(&folders)
        .filter_map(|path| path.strip_prefix(&prefix))
        .filter(|leaf| !leaf.contains('/'))
        .map(str::to_string)
        .collect();
    let path = format!("{prefix}{}", free_name(&taken, stem));
    let file = checked(data, &path)?;
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("Query file not created: {e}"))?;
    }
    if file.exists() {
        return Err(format!("Query file not created: {path} already exists"));
    }
    write_atomic(&file, text.as_bytes()).map_err(|e| format!("Query file not created: {e}"))?;
    if conn.is_some() {
        set_connection(data, &address(&path), conn, database);
    }
    Ok(path)
}

/// Save one store file that exists, whole. A file that is gone is refused: a save never creates
/// a file, so a save cannot land on a name that another file took meanwhile.
pub fn write(data: &ProjectData, path: &str, text: &str) -> Result<(), String> {
    let file = checked(data, path)?;
    if !file.is_file() {
        return Err(format!("Query file not saved: {path} does not exist"));
    }
    write_atomic(&file, text.as_bytes()).map_err(|e| format!("Query file not saved: {e}"))
}

/// Create a store folder. A folder or file that exists at `path` is refused.
pub fn create_folder(data: &ProjectData, path: &str) -> Result<(), String> {
    let dir = checked(data, path)?;
    if dir.exists() {
        return Err(format!("Query folder not created: {path} already exists"));
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("Query folder not created: {e}"))
}

/// Rename or move a store file or folder. The destination must not exist, and a folder cannot
/// move into itself. The cache entries at or under `from` move with it.
pub fn rename(data: &ProjectData, from: &str, to: &str) -> Result<(), String> {
    let source = checked(data, from)?;
    let target = checked(data, to)?;
    if to.starts_with(&format!("{from}/")) {
        return Err(format!("Query folder not moved: {to} is inside {from}"));
    }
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
    set_connection(data, &address(path), None, None);
    Ok(())
}

/// The whole cache. Missing or unreadable reads as empty.
pub fn cache(data: &ProjectData) -> Cache {
    std::fs::read_to_string(data.query_connections())
        .ok()
        .and_then(|raw| toml::from_str::<Cache>(&raw).ok())
        .unwrap_or_default()
}

/// The cache's connections alone.
pub fn connections(data: &ProjectData) -> BTreeMap<String, DbConnId> {
    cache(data).connections
}

fn save(data: &ProjectData, mut file: Cache) {
    file.version = CACHE_VERSION;
    let written = toml::to_string_pretty(&file)
        .map_err(|e| e.to_string())
        .and_then(|body| {
            write_atomic(&data.query_connections(), body.as_bytes()).map_err(|e| e.to_string())
        });
    if let Err(e) = written {
        tracing::warn!("query connection cache not saved: {e}");
    }
}

/// Remember `conn` and `database` for `address`, or forget the entry when `conn` is `None`.
pub fn set_connection(
    data: &ProjectData,
    address: &str,
    conn: Option<DbConnId>,
    database: Option<String>,
) {
    let mut all = cache(data);
    let before = (
        all.connections.get(address).copied(),
        all.databases.get(address).cloned(),
    );
    let database = conn.and(database);
    match conn {
        Some(conn) => all.connections.insert(address.to_string(), conn),
        None => all.connections.remove(address),
    };
    match &database {
        Some(database) => all.databases.insert(address.to_string(), database.clone()),
        None => all.databases.remove(address),
    };
    if before != (conn, database) {
        save(data, all);
    }
}

/// Move every key at `from`, or under it as a folder, to the same place under `to`. Returns
/// whether a key moved.
fn rekey_map<V>(map: &mut BTreeMap<String, V>, from: &str, to: &str) -> bool {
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
    for (old, new) in &moved {
        if let Some(value) = map.remove(old) {
            map.insert(new.clone(), value);
        }
    }
    !moved.is_empty()
}

/// Move every entry at `from`, or under it as a folder, to the same place under `to`.
pub fn rekey(data: &ProjectData, from: &str, to: &str) {
    let mut all = cache(data);
    let conns = rekey_map(&mut all.connections, from, to);
    let databases = rekey_map(&mut all.databases, from, to);
    if conns || databases {
        save(data, all);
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
        assert_eq!(
            create(&data, "", "top", "select 1;", None, None).as_deref(),
            Ok("top.sql")
        );
        assert_eq!(list(&data), vec!["top.sql"]);
        assert_eq!(read(&data, "top.sql"), Ok(Some("select 1;".into())));
        write(&data, "top.sql", "select 3;").expect("saved");
        assert_eq!(read(&data, "top.sql"), Ok(Some("select 3;".into())));
        assert_eq!(
            read(&data, "gone.sql"),
            Ok(None),
            "a missing file reads as gone"
        );
        assert!(
            write(&data, "gone.sql", "lost").is_err(),
            "a save never creates a file"
        );
        assert!(!data.queries().join("gone.sql").exists());

        rename(&data, "top.sql", "reports/best.sql").expect("renamed");
        assert_eq!(list(&data), vec!["reports/best.sql"]);
        create(&data, "", "top", "", None, None).expect("created");
        assert!(rename(&data, "top.sql", "reports/best.sql").is_err());
        delete(&data, "reports/best.sql").expect("deleted");
        assert_eq!(list(&data), vec!["top.sql"]);
    }

    #[test]
    fn folders_are_listed_made_and_moved() {
        let (_dir, data) = data();
        let conn = DbConnId::generate();
        create_folder(&data, "reports").expect("made");
        create_folder(&data, "reports/empty").expect("made");
        assert!(
            create_folder(&data, "reports").is_err(),
            "a folder that exists"
        );
        assert!(
            create_folder(&data, "../out").is_err(),
            "a path that leaves"
        );
        assert_eq!(
            listing(&data),
            (vec![], vec!["reports".into(), "reports/empty".into()]),
            "an empty folder is listed"
        );
        assert_eq!(
            create(&data, "reports", "top", "", Some(conn), None).as_deref(),
            Ok("reports/top.sql")
        );
        assert_eq!(
            create(&data, "reports", "top", "", None, None).as_deref(),
            Ok("reports/top 2.sql"),
            "a name is free within its folder"
        );
        assert_eq!(
            create(&data, "new", "x", "", None, None).as_deref(),
            Ok("new/x.sql"),
            "a missing folder is made"
        );
        assert!(
            rename(&data, "reports", "reports/empty/r").is_err(),
            "a folder never moves into itself"
        );
        rename(&data, "reports", "new/reports").expect("moved");
        let (files, folders) = listing(&data);
        assert_eq!(
            files,
            vec!["new/reports/top 2.sql", "new/reports/top.sql", "new/x.sql"]
        );
        assert_eq!(folders, vec!["new", "new/reports", "new/reports/empty"]);
        assert_eq!(
            connections(&data).get("queries/new/reports/top.sql"),
            Some(&conn),
            "the cache follows the folder"
        );
    }

    #[test]
    fn the_host_chooses_a_free_name() {
        let (_dir, data) = data();
        let conn = DbConnId::generate();
        assert_eq!(
            create(&data, "", "main", "a", Some(conn), Some("shop".into())).as_deref(),
            Ok("main.sql")
        );
        assert_eq!(
            create(&data, "", "MAIN", "b", None, None).as_deref(),
            Ok("MAIN 2.sql"),
            "a name taken in another letter case is taken"
        );
        assert_eq!(
            read(&data, "main.sql"),
            Ok(Some("a".into())),
            "never overwritten"
        );
        let all = cache(&data);
        assert_eq!(all.connections.get("queries/main.sql"), Some(&conn));
        assert_eq!(
            all.databases.get("queries/main.sql").map(String::as_str),
            Some("shop")
        );
        assert!(!all.connections.contains_key("queries/MAIN 2.sql"));

        assert_eq!(free_name(&[], "orders (prod)"), "orders (prod).sql");
        assert_eq!(free_name(&[], "a/b"), "a-b.sql");
        assert_eq!(free_name(&[], "C:x"), "C-x.sql");
        assert_eq!(free_name(&[], " "), "query.sql");
        assert_eq!(free_name(&[], ".."), "query.sql");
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
            "a/../../b.sql",
            "a\\b.sql",
            "C:/Windows/x.sql",
            "C:x.sql",
            "c:",
            "a/b:c.sql",
            "//server/share/x.sql",
            "a/",
        ] {
            assert!(checked(&data, bad).is_err(), "{bad:?} is refused");
        }
        for good in ["x.sql", "reports/daily.sql", "a b/c d.sql", "..x.sql"] {
            assert!(checked(&data, good).is_ok(), "{good:?} is accepted");
        }
    }

    #[test]
    fn the_cache_remembers_moves_and_forgets() {
        let (_dir, data) = data();
        let (a, b) = (DbConnId::generate(), DbConnId::generate());
        create(&data, "", "top", "", None, None).expect("created");
        set_connection(&data, "queries/top.sql", Some(a), Some("shop".into()));
        set_connection(&data, "files/sql/one.sql", Some(b), None);
        set_connection(&data, "files/sql/deep/two.sql", Some(a), None);
        assert_eq!(connections(&data).get("queries/top.sql"), Some(&a));

        rename(&data, "top.sql", "best.sql").expect("renamed");
        rekey(&data, "files/sql", "files/q");
        let all = cache(&data);
        assert_eq!(all.connections.get("queries/best.sql"), Some(&a));
        assert_eq!(
            all.databases.get("queries/best.sql").map(String::as_str),
            Some("shop")
        );
        assert_eq!(all.connections.get("files/q/one.sql"), Some(&b));
        assert_eq!(all.connections.get("files/q/deep/two.sql"), Some(&a));
        assert_eq!(all.connections.len(), 3);

        delete(&data, "best.sql").expect("deleted");
        let all = cache(&data);
        assert!(!all.connections.contains_key("queries/best.sql"));
        assert!(!all.databases.contains_key("queries/best.sql"));

        std::fs::write(data.query_connections(), "not toml [").expect("written");
        assert!(
            connections(&data).is_empty(),
            "a broken cache reads as empty"
        );
    }
}
