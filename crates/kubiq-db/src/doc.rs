//! The document model (`inbox-data-connectors` §4.2): what a document store answers, beside the
//! relational model in [`crate::model`]. Pure data and pure logic; the trait a document driver
//! implements is `driver::DocConnection`, behind `drivers`.
//!
//! A document is a [`serde_json::Value`] in canonical extended JSON: the types JSON lacks are
//! wrapped objects (`{"$oid": …}`, `{"$date": …}`, `{"$numberDecimal": …}`, `{"$binary": …}`).
//! A store with plain JSON documents (Cosmos DB NoSQL) never writes a wrapper.
//!
//! Two query languages share one page type: the MongoDB `find` / `aggregate` pair and a SQL text
//! (Cosmos DB NoSQL). A driver states which it speaks in [`DocCaps`].

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::model::{DbError, Result};

/// One document, canonical extended JSON.
pub type Doc = serde_json::Value;

/// A collection (MongoDB) or a container (Cosmos DB) inside a database.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct CollRef {
    pub database: String,
    pub collection: String,
}

impl CollRef {
    pub fn new(database: impl Into<String>, collection: impl Into<String>) -> Self {
        Self {
            database: database.into(),
            collection: collection.into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CollKind {
    Collection,
    View,
    TimeSeries,
    /// A Cosmos DB container.
    Container,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CollectionInfo {
    pub name: String,
    pub kind: CollKind,
    /// An estimate, when the store gives one cheaply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<u64>,
    /// The partition key path (`/tenantId`), when the store partitions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub partition_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IndexInfo {
    pub name: String,
    /// The key document (`{"a": 1, "b": -1}`), or the Cosmos indexing policy entry.
    pub keys: Doc,
    #[serde(default)]
    pub unique: bool,
}

/// What a document query asks for.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DocQuery {
    /// MongoDB `find`.
    Find {
        filter: Doc,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        projection: Option<Doc>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sort: Option<Doc>,
    },
    /// MongoDB `aggregate`: an array of stages.
    Aggregate { pipeline: Vec<Doc> },
    /// A SQL text with named parameters (`@p`): Cosmos DB NoSQL.
    Sql {
        text: String,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        params: BTreeMap<String, Doc>,
    },
}

/// Which page to fetch. A store with server cursors (Cosmos DB) answers a continuation; the
/// others page by `skip`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Page {
    #[serde(default)]
    pub skip: u64,
    pub limit: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continuation: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct DocPage {
    pub docs: Vec<Doc>,
    /// More documents remain after this page.
    pub has_more: bool,
    /// The server cursor for the next page, when the store pages that way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continuation: Option<String>,
    /// The request charge in request units (Cosmos DB).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub charge: Option<f64>,
    pub elapsed_ms: u64,
}

/// One field path seen in a sample, for the grid's columns.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldStat {
    /// A dotted path, at most one level deep (`customer.name`).
    pub path: String,
    /// The extended-JSON type names seen, most frequent first (`string`, `objectId`, `int`, …).
    pub types: Vec<String>,
    /// In how many of the sampled documents the path is present.
    pub present: u32,
}

/// One write, addressed by the document's id. `partition` is the partition key value, required
/// by a partitioned store (Cosmos DB) and ignored by the others.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DocEdit {
    Insert {
        doc: Doc,
    },
    Replace {
        id: Doc,
        doc: Doc,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        partition: Option<Doc>,
    },
    Delete {
        id: Doc,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        partition: Option<Doc>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ApplyReport {
    pub inserted: u64,
    pub replaced: u64,
    pub deleted: u64,
}

/// What a document driver speaks. The interface shows the query editor these allow.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct DocCaps {
    pub find: bool,
    pub aggregate: bool,
    pub sql: bool,
    pub explain: bool,
    /// The server can refuse a write itself (a read preference, a read-only key). False: the
    /// host's gate is the only guard.
    pub server_read_only: bool,
}

impl DocCaps {
    /// What the driver of `kind` speaks. `None` for a relational kind. The interface reads it
    /// from a saved connection's kind, before any dial.
    pub fn of(kind: crate::conn::DbKind) -> Option<DocCaps> {
        use crate::conn::DbKind;
        match kind {
            DbKind::MongoDb => Some(DocCaps {
                find: true,
                aggregate: true,
                sql: false,
                explain: true,
                server_read_only: false,
            }),
            DbKind::Cosmos => Some(DocCaps {
                find: false,
                aggregate: false,
                sql: true,
                explain: false,
                server_read_only: false,
            }),
            DbKind::Postgres
            | DbKind::MySql
            | DbKind::Sqlite
            | DbKind::MsSql
            | DbKind::Databricks => None,
        }
    }
}

/// The document read-only gate (`inbox-data-connectors` §6), layer 1: refuse a query that
/// writes. `find` never writes. `aggregate` writes through `$out` and `$merge` at any depth
/// (inside `$facet` or `$lookup` too). A SQL text must be one `SELECT` (Cosmos DB NoSQL has no
/// other statement, so this is a sanity check). Writes through [`DocEdit`] are refused by the
/// host before they reach a driver.
pub fn check_read_only(query: &DocQuery) -> Result<()> {
    match query {
        DocQuery::Find { .. } => Ok(()),
        DocQuery::Aggregate { pipeline } => {
            if pipeline.iter().any(writes) {
                Err(DbError::ReadOnly(
                    "the pipeline writes ($out or $merge)".into(),
                ))
            } else {
                Ok(())
            }
        }
        DocQuery::Sql { text, .. } => {
            let t = text.trim_start();
            let first = t
                .split(|c: char| c.is_whitespace() || c == '(')
                .next()
                .unwrap_or("");
            if first.eq_ignore_ascii_case("select") {
                Ok(())
            } else {
                Err(DbError::ReadOnly("only a SELECT query runs here".into()))
            }
        }
    }
}

fn writes(stage: &Doc) -> bool {
    match stage {
        Doc::Object(map) => map
            .iter()
            .any(|(k, v)| k == "$out" || k == "$merge" || writes(v)),
        Doc::Array(items) => items.iter().any(writes),
        _ => false,
    }
}

/// The extended-JSON type name of a value.
pub fn type_name(v: &Doc) -> &'static str {
    match v {
        Doc::Null => "null",
        Doc::Bool(_) => "bool",
        Doc::Number(n) if n.is_i64() || n.is_u64() => "int",
        Doc::Number(_) => "double",
        Doc::String(_) => "string",
        Doc::Array(_) => "array",
        Doc::Object(map) => match map.keys().next().map(String::as_str) {
            Some("$oid") if map.len() == 1 => "objectId",
            Some("$date") if map.len() == 1 => "date",
            Some("$numberDecimal") if map.len() == 1 => "decimal",
            Some("$numberLong") if map.len() == 1 => "long",
            Some("$numberInt") if map.len() == 1 => "int",
            Some("$numberDouble") if map.len() == 1 => "double",
            Some("$binary") if map.len() == 1 => "binData",
            Some("$uuid") if map.len() == 1 => "uuid",
            Some("$timestamp") if map.len() == 1 => "timestamp",
            Some("$regularExpression") if map.len() == 1 => "regex",
            _ => "object",
        },
    }
}

/// The grid's columns from a sample: every top-level path, and one level inside a plain object
/// (not inside an extended-JSON wrapper). Ordered by presence, then first appearance; `_id` (or
/// Cosmos `id`) first.
pub fn sample_fields(docs: &[Doc]) -> Vec<FieldStat> {
    // path → (first seen, present, type counts)
    let mut seen: Vec<(String, u32, BTreeMap<&'static str, u32>)> = Vec::new();
    let note =
        |path: String, v: &Doc, seen: &mut Vec<(String, u32, BTreeMap<&'static str, u32>)>| {
            let i = match seen.iter().position(|(p, ..)| *p == path) {
                Some(i) => i,
                None => {
                    seen.push((path, 0, BTreeMap::new()));
                    seen.len() - 1
                }
            };
            seen[i].1 += 1;
            *seen[i].2.entry(type_name(v)).or_default() += 1;
        };
    for doc in docs {
        let Doc::Object(map) = doc else { continue };
        for (k, v) in map {
            if type_name(v) == "object" {
                if let Doc::Object(inner) = v {
                    if inner.is_empty() {
                        note(k.clone(), v, &mut seen);
                    }
                    for (ik, iv) in inner {
                        note(format!("{k}.{ik}"), iv, &mut seen);
                    }
                }
            } else {
                note(k.clone(), v, &mut seen);
            }
        }
    }
    let mut out: Vec<(usize, FieldStat)> = seen
        .into_iter()
        .enumerate()
        .map(|(order, (path, present, types))| {
            let mut types: Vec<(&str, u32)> = types.into_iter().collect();
            types.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
            (
                order,
                FieldStat {
                    path,
                    types: types.into_iter().map(|(t, _)| t.to_string()).collect(),
                    present,
                },
            )
        })
        .collect();
    out.sort_by(|(oa, a), (ob, b)| {
        let ida = a.path == "_id" || a.path == "id";
        let idb = b.path == "_id" || b.path == "id";
        idb.cmp(&ida)
            .then(b.present.cmp(&a.present))
            .then(oa.cmp(ob))
    });
    out.into_iter().map(|(_, f)| f).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_gate_refuses_a_pipeline_that_writes_at_any_depth() {
        let ok = DocQuery::Aggregate {
            pipeline: vec![
                json!({"$match": {"a": 1}}),
                json!({"$group": {"_id": "$a"}}),
            ],
        };
        assert!(check_read_only(&ok).is_ok());
        let out = DocQuery::Aggregate {
            pipeline: vec![json!({"$match": {}}), json!({"$out": "copy"})],
        };
        assert!(check_read_only(&out).is_err());
        let nested = DocQuery::Aggregate {
            pipeline: vec![json!({"$facet": {"x": [{"$merge": {"into": "t"}}]}})],
        };
        assert!(check_read_only(&nested).is_err());
        let find = DocQuery::Find {
            filter: json!({}),
            projection: None,
            sort: None,
        };
        assert!(check_read_only(&find).is_ok());
    }

    #[test]
    fn the_gate_takes_only_a_select() {
        let q = |t: &str| DocQuery::Sql {
            text: t.into(),
            params: BTreeMap::new(),
        };
        assert!(check_read_only(&q("  SELECT * FROM c")).is_ok());
        assert!(check_read_only(&q("select(1)")).is_ok());
        assert!(check_read_only(&q("DELETE FROM c")).is_err());
    }

    #[test]
    fn a_sample_gives_columns_id_first_then_by_presence() {
        let docs = vec![
            json!({"_id": {"$oid": "a"}, "status": "open", "customer": {"name": "R"}}),
            json!({"_id": {"$oid": "b"}, "status": 3, "total": 1.5}),
        ];
        let f = sample_fields(&docs);
        let paths: Vec<&str> = f.iter().map(|s| s.path.as_str()).collect();
        assert_eq!(paths, ["_id", "status", "customer.name", "total"]);
        assert_eq!(f[0].types, ["objectId"]);
        assert_eq!(f[1].present, 2);
        assert_eq!(f[1].types.len(), 2);
    }
}
