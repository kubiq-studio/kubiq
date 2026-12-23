//! The kept structure of a project's connections: what the explorer's tree last listed, so it
//! opens with no connection.
//!
//! One SQLite file per project, `db-structure.sqlite`, under the config root and never in the
//! project's folder: a schema is private to the person who may read it. A row is one listing, by
//! connection and [`DbNode`]. The file is a cache. A file that is missing, corrupt or not writable
//! costs the offline tree and nothing else, so each failure is a log line.
//!
//! **A row belongs to a definition of its connection** ([`identity`]). A connection that now names
//! another server, database or user finds nothing here, and its next listing drops the old rows.
//!
//! [`Walk`] fills the rest of the tree: the parts nobody opened, read in steps while the session
//! has nothing else to do.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;
use std::time::Duration;

use chrono::{DateTime, Utc};
use kubiq_db::conn::{ConnectionConfig, DbKind};
use kubiq_db::dbml::{Column, StructureScope};
use kubiq_db::driver::Connection;
use kubiq_db::model::{ColumnMeta, TablePart, TableRef};
use kubiq_proto::db::{DbListing, DbNode};
use kubiq_proto::ids::{DbConnId, SshProfileId};
use rusqlite::{ErrorCode, OptionalExtension as _, params};

use super::session::{self, Origin};
use super::store;

/// The file's name, under the project's `local/`.
pub const FILE: &str = "db-structure.sqlite";

/// How long a session is quiet before [`Walk`] takes a step.
pub const QUIET: Duration = Duration::from_secs(1);

/// A new column or table means a new name here: a table of another version is not read.
const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS listing_1 (
  conn     TEXT    NOT NULL,
  node     TEXT    NOT NULL,
  identity TEXT    NOT NULL,
  at       INTEGER NOT NULL,
  listing  TEXT    NOT NULL,
  PRIMARY KEY (conn, node)
) WITHOUT ROWID;";

type Result<T> = std::result::Result<T, rusqlite::Error>;

/// Which definition a listing was read through: a hash of everything that decides what the
/// connection reaches. The label, the password and the read-only switch are not in it. `config`
/// has its workspace bound ([`session::bind_workspace`]), so each branch's database is its own.
pub fn identity(config: &ConnectionConfig, ssh: Option<SshProfileId>) -> String {
    let mut config = config.clone();
    store::scrub(&mut config);
    config.name = String::new();
    config.password = None;
    config.read_only = false;
    let text = serde_json::to_string(&(config, ssh)).unwrap_or_default();
    // FNV-1a, 64 bits: stable across builds and platforms, unlike the std hasher.
    let hash = text.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    });
    format!("{hash:016x}")
}

/// [`identity`] of the connection an origin names, as its next dial would bind it.
pub fn identity_of(o: &Origin) -> Option<String> {
    let mut stored = session::stored(o).ok()?;
    session::bind_workspace(&mut stored.config, o.workspace.as_ref(), &o.project_path);
    Some(identity(&stored.config, stored.ssh))
}

/// The listing kept for `node`, and when it was read.
pub fn read(
    file: &Path,
    conn: DbConnId,
    identity: &str,
    node: &DbNode,
) -> Option<(DbListing, DateTime<Utc>)> {
    if !file.exists() {
        return None;
    }
    let row: Option<(String, i64)> = told(file, "read", |db| {
        db.query_row(
            "SELECT listing, at FROM listing_1 WHERE conn = ?1 AND node = ?2 AND identity = ?3",
            params![conn.to_string(), key(node), identity],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
    })?;
    let (listing, at) = row?;
    Some((
        serde_json::from_str(&listing).ok()?,
        DateTime::from_timestamp(at, 0)?,
    ))
}

/// Keep listings, and drop what they show to be gone: a removed schema takes its tables with it.
pub fn write(file: &Path, conn: DbConnId, identity: &str, listings: &[(DbNode, DbListing)]) {
    let id = conn.to_string();
    let at = Utc::now().timestamp();
    told(file, "written", |db| {
        let tx = db.transaction()?;
        tx.execute(
            "DELETE FROM listing_1 WHERE conn = ?1 AND identity <> ?2",
            params![id, identity],
        )?;
        for (node, listing) in listings {
            let Ok(text) = serde_json::to_string(listing) else {
                continue;
            };
            tx.execute(
                "INSERT OR REPLACE INTO listing_1 (conn, node, identity, at, listing) \
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![id, key(node), identity, at, text],
            )?;
        }
        // A table and a collection's indexes list nothing that has rows of its own.
        let parents: Vec<_> = listings
            .iter()
            .filter(|(_, listing)| {
                matches!(
                    listing,
                    DbListing::Names(_) | DbListing::Objects(_) | DbListing::Collections(_)
                )
            })
            .collect();
        if !parents.is_empty() {
            let held: Vec<String> = tx
                .prepare("SELECT node FROM listing_1 WHERE conn = ?1")?
                .query_map([&id], |row| row.get(0))?
                .collect::<Result<_>>()?;
            for text in held {
                let Ok(node) = serde_json::from_str::<DbNode>(&text) else {
                    continue;
                };
                if parents.iter().any(|(at, now)| gone(at, now, &node)) {
                    tx.execute(
                        "DELETE FROM listing_1 WHERE conn = ?1 AND node = ?2",
                        params![id, text],
                    )?;
                }
            }
        }
        tx.commit()
    });
}

/// Forget a connection: it was removed.
pub fn forget(file: &Path, conn: DbConnId) {
    if file.exists() {
        told(file, "cleared", |db| {
            db.execute("DELETE FROM listing_1 WHERE conn = ?1", [conn.to_string()])
        });
    }
}

/// The nodes a connection has rows for, as [`key`] writes them.
fn nodes(file: &Path, conn: DbConnId, identity: &str) -> HashSet<String> {
    told(file, "read", |db| {
        db.prepare("SELECT node FROM listing_1 WHERE conn = ?1 AND identity = ?2")?
            .query_map(params![conn.to_string(), identity], |row| row.get(0))?
            .collect()
    })
    .unwrap_or_default()
}

fn key(node: &DbNode) -> String {
    serde_json::to_string(node).unwrap_or_default()
}

/// Run `act` on the open file. A file that is not a database is deleted: the next write makes it
/// again.
fn told<T>(
    file: &Path,
    done: &str,
    act: impl FnOnce(&mut rusqlite::Connection) -> Result<T>,
) -> Option<T> {
    if let Some(dir) = file.parent()
        && let Err(error) = std::fs::create_dir_all(dir)
    {
        tracing::warn!("the kept database structure has no folder: {error}");
        return None;
    }
    let result = rusqlite::Connection::open(file).and_then(|mut db| {
        db.busy_timeout(Duration::from_secs(5))?;
        db.execute_batch(SCHEMA)?;
        act(&mut db)
    });
    match result {
        Ok(value) => Some(value),
        Err(error) => {
            tracing::warn!("the kept database structure could not be {done}: {error}");
            if matches!(
                error.sqlite_error_code(),
                Some(ErrorCode::NotADatabase | ErrorCode::DatabaseCorrupt)
            ) {
                let _ = std::fs::remove_file(file);
            }
            None
        }
    }
}

/// Whether `listing`, the children of `parent` as they are now, leaves no place for `node`.
fn gone(parent: &DbNode, listing: &DbListing, node: &DbNode) -> bool {
    let (database, schema) = match node {
        DbNode::Databases => return false,
        DbNode::Schemas { database } | DbNode::Collections { database } => (Some(database), None),
        DbNode::Objects { database, schema } => (Some(database), schema.as_ref()),
        DbNode::Columns { table } | DbNode::Table { table } => (table.database.as_ref(), table.schema.as_ref()),
        DbNode::Indexes { coll } => (Some(&coll.database), None),
    };
    match (parent, listing) {
        (DbNode::Databases, DbListing::Names(names)) => database.is_some_and(|d| !names.contains(d)),
        (DbNode::Schemas { database: at }, DbListing::Names(names)) => {
            database == Some(at) && schema.is_some_and(|s| !names.contains(s))
        }
        (
            DbNode::Objects {
                database: at,
                schema: under,
            },
            DbListing::Objects(objects),
        ) => match node {
            DbNode::Columns { table } | DbNode::Table { table } => {
                database.is_none_or(|d| d == at)
                    && schema == under.as_ref()
                    && !objects.iter().any(|object| object.table_ref() == *table)
            }
            _ => false,
        },
        (DbNode::Collections { database: at }, DbListing::Collections(collections)) => match node {
            DbNode::Indexes { coll } => {
                database == Some(at) && !collections.iter().any(|c| c.name == coll.collection)
            }
            _ => false,
        },
        _ => false,
    }
}

/// One step of a [`Walk`].
#[derive(Debug, PartialEq)]
enum Step {
    /// List this node, unless it is kept.
    Node(DbNode),
    /// A schema's tables, their columns in one read and their parts in another, and then each
    /// of the other relations.
    Tables {
        database: String,
        schema: Option<String>,
        relations: Vec<TableRef>,
    },
}

/// The rest of the tree, read in the background on the tree's own session: the connection's own
/// database, and the tables of each schema the user opens. It takes a step only while no job
/// waits ([`QUIET`]). What is kept already is not read again; opening a node does that.
///
/// Databricks is left out, because a catalog query keeps a billed warehouse awake. A document
/// store is kept as it is browsed.
#[derive(Default)]
pub struct Walk {
    steps: VecDeque<Step>,
}

impl Walk {
    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }

    pub fn clear(&mut self) {
        self.steps.clear();
    }

    /// Queue what a listing leads to. `fresh`: it was read now, and not from the file.
    pub fn follow(
        &mut self,
        o: &Origin,
        kind: DbKind,
        node: &DbNode,
        listing: &DbListing,
        fresh: bool,
    ) {
        if kind == DbKind::Databricks || kind.is_document() {
            return;
        }
        match (node, listing) {
            (DbNode::Databases, DbListing::Names(names)) => {
                let own = o.dialled.as_ref().and_then(|c| c.database.as_ref());
                let database = match names.as_slice() {
                    [only] => Some(only),
                    _ => names.iter().find(|name| Some(*name) == own),
                };
                if let Some(database) = database.cloned() {
                    self.push(Step::Node(match kind.has_schemas() {
                        true => DbNode::Schemas { database },
                        false => DbNode::Objects {
                            database,
                            schema: None,
                        },
                    }));
                }
            }
            (DbNode::Schemas { database }, DbListing::Names(names)) => {
                for schema in names {
                    self.push(Step::Node(DbNode::Objects {
                        database: database.clone(),
                        schema: Some(schema.clone()),
                    }));
                }
            }
            (DbNode::Objects { database, schema }, DbListing::Objects(objects)) => {
                let mut relations: Vec<TableRef> = objects
                    .iter()
                    .filter(|object| object.kind.is_relation())
                    .map(|object| object.table_ref())
                    .collect();
                if !fresh && let Some(identity) = &o.identity {
                    let held = nodes(&o.files.structure, o.conn, identity);
                    relations.retain(|table| {
                        !held.contains(&key(&DbNode::Table {
                            table: table.clone(),
                        }))
                    });
                }
                if !relations.is_empty() {
                    self.push(Step::Tables {
                        database: database.clone(),
                        schema: schema.clone(),
                        relations,
                    });
                }
            }
            _ => {}
        }
    }

    fn push(&mut self, step: Step) {
        if !self.steps.contains(&step) {
            self.steps.push_back(step);
        }
    }

    /// Take one step. Answers whether the connection is still good.
    pub fn step(&mut self, o: &Origin, conn: &mut Box<dyn Connection>) -> bool {
        let (Some(step), Some(identity)) = (self.steps.pop_front(), &o.identity) else {
            return true;
        };
        let file = &o.files.structure;
        match step {
            Step::Node(node) => {
                if let Some((listing, _)) = read(file, o.conn, identity, &node) {
                    self.follow(o, conn.kind(), &node, &listing, false);
                    return true;
                }
                match super::jobs::tree(conn, &node) {
                    Ok(listing) => {
                        self.follow(o, conn.kind(), &node, &listing, true);
                        o.keep(&node, &listing);
                        true
                    }
                    Err(failure) => {
                        tracing::debug!("a database's structure was not read: {}", failure.message);
                        failure.kind != kubiq_proto::db::DbFailureKind::Disconnected
                    }
                }
            }
            Step::Tables {
                database,
                schema,
                relations,
            } => {
                let scope = StructureScope {
                    schema: schema.clone(),
                    tables: Vec::new(),
                };
                let structure = match conn.structure(&database, &scope) {
                    Ok(structure) => structure,
                    Err(error) => {
                        tracing::debug!("a schema's columns were not read: {error}");
                        return !matches!(error, kubiq_db::DbError::Disconnected(_));
                    }
                };
                let mut parts: HashMap<String, Vec<TablePart>> = HashMap::new();
                match conn.parts(&database, schema.as_deref(), None) {
                    Ok(all) => {
                        for (table, part) in all {
                            parts.entry(table).or_default().push(part);
                        }
                    }
                    Err(error) => {
                        tracing::debug!("a schema's constraints were not read: {error}");
                        return !matches!(error, kubiq_db::DbError::Disconnected(_));
                    }
                }
                let mut found = Vec::new();
                for table in relations {
                    let columns = structure
                        .tables
                        .iter()
                        .find(|t| t.name == table.name && t.schema == table.schema)
                        .map(|t| t.columns.iter().map(|c| column(conn.kind(), c)).collect());
                    let parts = parts.remove(&table.name).unwrap_or_default();
                    let node = DbNode::Table { table };
                    match columns {
                        Some(columns) => found.push((node, DbListing::Table { columns, parts })),
                        // A view, or a synonym: a read of its own.
                        None => self.push(Step::Node(node)),
                    }
                }
                if !o.closed() && !found.is_empty() {
                    write(file, o.conn, identity, &found);
                }
                true
            }
        }
    }
}

/// A column of the structure read as the tree lists it.
fn column(kind: DbKind, column: &Column) -> ColumnMeta {
    ColumnMeta {
        nullable: column.nullable,
        is_pk: column.pk,
        auto_increment: column.auto_increment,
        ..ColumnMeta::new(kind, &column.name, &column.native_type)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(names: &[&str]) -> DbListing {
        DbListing::Names(names.iter().map(|n| n.to_string()).collect())
    }

    fn schemas(database: &str) -> DbNode {
        DbNode::Schemas {
            database: database.into(),
        }
    }

    #[test]
    fn a_listing_is_kept_for_its_own_definition_only() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("local").join(FILE);
        let conn = DbConnId::generate();
        let mut config = ConnectionConfig::new(DbKind::Postgres);
        config.host = Some("db1".into());
        let first = identity(&config, None);
        config.name = "renamed".into();
        config.password = Some("hunter2".into());
        config.read_only = true;
        assert_eq!(identity(&config, None), first, "none of these moves it");
        config.host = Some("db2".into());
        let second = identity(&config, None);
        assert_ne!(first, second);

        assert!(read(&file, conn, &first, &DbNode::Databases).is_none());
        write(&file, conn, &first, &[(DbNode::Databases, names(&["a"]))]);
        let (listing, _) = read(&file, conn, &first, &DbNode::Databases).unwrap();
        assert_eq!(listing, names(&["a"]));
        assert!(read(&file, conn, &second, &DbNode::Databases).is_none());
        assert!(read(&file, DbConnId::generate(), &first, &DbNode::Databases).is_none());

        forget(&file, conn);
        assert!(read(&file, conn, &first, &DbNode::Databases).is_none());
    }

    #[test]
    fn a_database_that_is_gone_takes_its_rows_with_it() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(FILE);
        let conn = DbConnId::generate();
        let rows = [
            (DbNode::Databases, names(&["a", "b"])),
            (schemas("a"), names(&["public"])),
            (schemas("b"), names(&["public"])),
        ];
        write(&file, conn, "x", &rows);
        write(&file, conn, "x", &[(DbNode::Databases, names(&["b"]))]);
        assert!(read(&file, conn, "x", &schemas("a")).is_none());
        assert!(read(&file, conn, "x", &schemas("b")).is_some());
    }

    #[test]
    fn a_file_that_is_not_a_database_is_made_again() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(FILE);
        std::fs::write(&file, "not a database, and long enough to be read as one").unwrap();
        let conn = DbConnId::generate();
        assert!(read(&file, conn, "x", &DbNode::Databases).is_none());
        write(&file, conn, "x", &[(DbNode::Databases, names(&["a"]))]);
        assert!(read(&file, conn, "x", &DbNode::Databases).is_some());
    }
}
