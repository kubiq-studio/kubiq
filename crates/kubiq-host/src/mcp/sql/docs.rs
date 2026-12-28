//! The SQL servers' tools for a document connection (MongoDB, Cosmos DB NoSQL).
//!
//! `collections`, `find`, `aggregate` and `sample_schema` are on both servers. On a Cosmos DB
//! connection the `query` tool runs its SQL text as a document query ([`sql_query`]).
//! `edit_documents` is the write server's alone, and files its edits for the user's confirmation
//! (`D262`) as `edit_rows` does. Every call goes through [`crate::db::AgentDb`], so the read-only
//! gate of `crate::db::docs` applies: a read runs read-only unless the agent may write, and a
//! pipeline with `$out` or `$merge` is refused on the read server.
//!
//! Answers are TOON, cut at [`OUTPUT_CAP`] characters: the documents that do not fit are left
//! out and `more` says so.

use std::time::Duration;

use kubiq_db::conn::DbKind;
use kubiq_proto::db::{CollRef, DbListing, DbNode, Doc, DocCaps, DocEdit, DocPage, DocQuery, Page};
use serde_json::{Value, json};

use super::confirm::{PendingWrite, Write};
use super::encode::OUTPUT_CAP;
use super::{Args, SqlReach, Who, failure_text, file, resolve, toon_of};
use crate::db::agent::AgentConn;

/// The most documents one call reads.
const MAX_DOCS: u64 = 1_000;
/// The most documents one `sample_schema` reads.
const MAX_SAMPLE: u64 = 1_000;
/// The most edits one `edit_documents` call carries.
pub const MAX_DOC_EDITS: usize = 200;
const DEFAULT_TIMEOUT_MS: u64 = 30_000;

/// A document connection, or why the tool does not serve this one.
fn doc_conn(
    write: bool,
    who: &Who,
    args: &Args,
    reach: &SqlReach,
) -> Result<(AgentConn, DocCaps), String> {
    let conn = resolve(write, who, reach, args.optional("connection")?)?;
    let caps = DocCaps::of(conn.kind).ok_or_else(|| {
        format!(
            "connection '{}' is a SQL database; use query and list_objects on it",
            conn.name
        )
    })?;
    Ok((conn, caps))
}

/// The collection a call names: `collection`, in `database` or the connection's own.
fn coll_of(conn: &AgentConn, args: &Args) -> Result<CollRef, String> {
    let database = args
        .optional("database")?
        .or_else(|| conn.database.clone())
        .ok_or_else(|| "'database' is required: this connection names no database".to_string())?;
    Ok(CollRef::new(database, args.name("collection")?))
}

fn timeout(args: &Args) -> Result<Duration, String> {
    Ok(Duration::from_millis(
        args.integer("timeout_ms", 100, 300_000)?
            .unwrap_or(DEFAULT_TIMEOUT_MS),
    ))
}

/// A JSON argument that must be an object, when given.
fn object(args: &Args, name: &str) -> Result<Option<Doc>, String> {
    match args.0.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(v @ Value::Object(_)) => Ok(Some(v.clone())),
        Some(_) => Err(format!("'{name}' must be a JSON object")),
    }
}

fn page_of(args: &Args) -> Result<Page, String> {
    Ok(Page {
        skip: args.integer("skip", 0, u64::MAX / 2)?.unwrap_or(0),
        limit: args.required_integer("max_docs", 1, MAX_DOCS)? as u32,
        continuation: args.optional("continuation")?,
    })
}

fn engine_label(kind: DbKind) -> &'static str {
    kind.display_name()
}

/// `collections`: with no database (and none on the connection) the databases, else the
/// collections or containers of one.
pub fn collections(write: bool, who: &Who, args: &Args, reach: &SqlReach) -> Result<Value, String> {
    let (conn, _) = doc_conn(write, who, args, reach)?;
    let node = match args.optional("database")?.or_else(|| conn.database.clone()) {
        Some(database) => DbNode::Collections { database },
        None => DbNode::Databases,
    };
    let listing = reach
        .db
        .tree(
            who.key,
            who.project,
            &who.path,
            conn.id,
            node,
            Duration::from_secs(60),
        )
        .map_err(|failure| failure_text(&failure))?;
    toon_of(&listing_value(&conn, listing)?)
}

/// A document connection's tree listing as the tools answer it.
pub fn listing_value(conn: &AgentConn, listing: DbListing) -> Result<Value, String> {
    Ok(match listing {
        DbListing::Names(names) => json!({"connection": conn.name, "databases": names}),
        DbListing::Collections(colls) => {
            let rows: Vec<Value> = colls
                .iter()
                .map(|c| {
                    json!({
                        "name": c.name,
                        "kind": format!("{:?}", c.kind).to_lowercase(),
                        "count": c.count,
                        "partition_key": c.partition_key,
                    })
                })
                .collect();
            json!({"connection": conn.name, "collections": rows})
        }
        DbListing::Indexes(indexes) => {
            let rows: Vec<Value> = indexes
                .iter()
                .map(|i| json!({"name": i.name, "keys": i.keys.to_string(), "unique": i.unique}))
                .collect();
            json!({"connection": conn.name, "indexes": rows})
        }
        DbListing::Objects(_) | DbListing::Columns(_) | DbListing::Table { .. } => {
            return Err("unexpected listing".to_string());
        }
    })
}

/// One page of `query`, always read-only: a write goes through `edit_documents`, confirmed.
fn run(
    who: &Who,
    conn: &AgentConn,
    coll: CollRef,
    query: DocQuery,
    page: Page,
    timeout: Duration,
    reach: &SqlReach,
) -> Result<Value, String> {
    let result = reach
        .db
        .doc_query(
            who.key,
            who.project,
            &who.path,
            conn.id,
            coll.clone(),
            query,
            page,
            true,
            timeout,
        )
        .map_err(|failure| failure_text(&failure))?;
    page_value(conn, &coll, result)
}

/// A page of documents as TOON, cut at [`OUTPUT_CAP`].
fn page_value(conn: &AgentConn, coll: &CollRef, page: DocPage) -> Result<Value, String> {
    let total = page.docs.len();
    let mut used = 0usize;
    let mut docs = Vec::new();
    for doc in page.docs {
        let size = doc.to_string().len();
        if used + size > OUTPUT_CAP && !docs.is_empty() {
            break;
        }
        used += size;
        docs.push(doc);
    }
    let cut = docs.len() < total;
    toon_of(&json!({
        "connection": conn.name,
        "database": coll.database,
        "collection": coll.collection,
        "returned": docs.len(),
        "more": page.has_more || cut,
        "cut_for_size": cut,
        "continuation": page.continuation,
        "request_charge": page.charge,
        "elapsed_ms": page.elapsed_ms,
        "docs": docs,
    }))
}

/// `find` (MongoDB).
pub fn find(write: bool, who: &Who, args: &Args, reach: &SqlReach) -> Result<Value, String> {
    let (conn, caps) = doc_conn(write, who, args, reach)?;
    if !caps.find {
        return Err(format!(
            "{} has no find; use query with a SQL text",
            engine_label(conn.kind)
        ));
    }
    let coll = coll_of(&conn, args)?;
    let query = DocQuery::Find {
        filter: object(args, "filter")?.unwrap_or_else(|| json!({})),
        projection: object(args, "projection")?,
        sort: object(args, "sort")?,
    };
    run(
        who,
        &conn,
        coll,
        query,
        page_of(args)?,
        timeout(args)?,
        reach,
    )
}

/// `aggregate` (MongoDB).
pub fn aggregate(write: bool, who: &Who, args: &Args, reach: &SqlReach) -> Result<Value, String> {
    let (conn, caps) = doc_conn(write, who, args, reach)?;
    if !caps.aggregate {
        return Err(format!(
            "{} has no aggregation pipeline; use query with a SQL text",
            engine_label(conn.kind)
        ));
    }
    let coll = coll_of(&conn, args)?;
    let pipeline = match args.0.get("pipeline") {
        Some(Value::Array(stages)) if stages.iter().all(Value::is_object) => stages.clone(),
        _ => return Err("'pipeline' is required: a JSON array of stage objects".to_string()),
    };
    run(
        who,
        &conn,
        coll,
        DocQuery::Aggregate { pipeline },
        page_of(args)?,
        timeout(args)?,
        reach,
    )
}

/// The `query` tool on a Cosmos DB connection: one `SELECT` over a container. `max_rows` is the
/// page size.
pub fn sql_query(
    who: &Who,
    args: &Args,
    conn: &AgentConn,
    reach: &SqlReach,
) -> Result<Value, String> {
    let coll = coll_of(conn, args).map_err(|e| {
        format!("{e}. On a Cosmos DB connection, query takes 'collection' (the container)")
    })?;
    let page = Page {
        skip: 0,
        limit: args.required_integer("max_rows", 1, MAX_DOCS)? as u32,
        continuation: args.optional("continuation")?,
    };
    let query = DocQuery::Sql {
        text: args.required_text("sql")?.to_string(),
        params: Default::default(),
    };
    run(who, conn, coll, query, page, timeout(args)?, reach)
}

/// `sample_schema`: the field paths of a sample, for the shape of a collection.
pub fn sample_schema(
    write: bool,
    who: &Who,
    args: &Args,
    reach: &SqlReach,
) -> Result<Value, String> {
    let (conn, _) = doc_conn(write, who, args, reach)?;
    let coll = coll_of(&conn, args)?;
    let sample = args.integer("sample", 1, MAX_SAMPLE)?.unwrap_or(100) as u32;
    let fields = reach
        .db
        .doc_schema(
            who.key,
            who.project,
            &who.path,
            conn.id,
            coll.clone(),
            sample,
            timeout(args)?,
        )
        .map_err(|failure| failure_text(&failure))?;
    let rows: Vec<Value> = fields
        .iter()
        .map(|f| json!({"path": f.path, "types": f.types.join("|"), "present": f.present}))
        .collect();
    toon_of(&json!({
        "connection": conn.name,
        "collection": coll.collection,
        "fields": rows,
    }))
}

/// `edit_documents` (the write server): insert, replace or delete by id, filed for the user's
/// confirmation.
pub fn edit_documents(who: &Who, args: &Args, reach: &SqlReach) -> Result<Value, String> {
    let caller = who.caller()?;
    let (conn, _) = doc_conn(true, who, args, reach)?;
    if conn.read_only {
        return Err(format!(
            "connection '{}' is read-only: nothing can be written",
            conn.name
        ));
    }
    let coll = coll_of(&conn, args)?;
    let edits = edits_of(args)?;
    let preview = edits
        .iter()
        .map(|e| serde_json::to_string(e).unwrap_or_default())
        .collect();
    file(
        reach,
        PendingWrite {
            caller,
            tool: "edit_documents",
            database: Some(coll.database.clone()),
            conn,
            preview,
            write: Write::Docs {
                coll,
                edits,
                timeout: timeout(args)?,
            },
            decision: None,
        },
    )
}

/// `edits`: 1 to [`MAX_DOC_EDITS`] objects `{op, id, doc, partition}`.
pub fn edits_of(args: &Args) -> Result<Vec<DocEdit>, String> {
    let Some(Value::Array(items)) = args.0.get("edits") else {
        return Err("'edits' is required: a list of {op, id, doc, partition}".to_string());
    };
    if items.is_empty() || items.len() > MAX_DOC_EDITS {
        return Err(format!(
            "'edits' takes between 1 and {MAX_DOC_EDITS} edits, not {}",
            items.len()
        ));
    }
    items
        .iter()
        .enumerate()
        .map(|(i, item)| {
            let field = |name: &str| item.get(name).filter(|v| !v.is_null()).cloned();
            let doc = || match field("doc") {
                Some(d @ Value::Object(_)) => Ok(d),
                _ => Err(format!("edit {i}: 'doc' must be a JSON object")),
            };
            let id = || field("id").ok_or_else(|| format!("edit {i}: 'id' is required"));
            match item.get("op").and_then(Value::as_str) {
                Some("insert") => Ok(DocEdit::Insert { doc: doc()? }),
                Some("replace") => Ok(DocEdit::Replace {
                    id: id()?,
                    doc: doc()?,
                    partition: field("partition"),
                }),
                Some("delete") => Ok(DocEdit::Delete {
                    id: id()?,
                    partition: field("partition"),
                }),
                _ => Err(format!("edit {i}: 'op' must be insert, replace or delete")),
            }
        })
        .collect()
}

/// Run confirmed document edits, and say how they went.
pub fn run_confirmed(
    who: &Who,
    conn: &AgentConn,
    coll: &CollRef,
    edits: &[DocEdit],
    timeout: Duration,
    reach: &SqlReach,
) -> Result<String, String> {
    match reach.db.doc_apply(
        who.key,
        who.project,
        &who.path,
        conn.id,
        coll.clone(),
        edits.to_vec(),
        timeout,
    ) {
        Ok(r) => Ok(format!(
            "Done: {} inserted, {} replaced, {} deleted.",
            r.inserted, r.replaced, r.deleted
        )),
        Err(failure) => Err(format!(
            "The edits stopped at a failure. Edits before it stay applied.\n{}",
            failure_text(&failure)
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_parse_by_op_and_refuse_what_is_missing() {
        let value = json!({"edits": [
            {"op": "insert", "doc": {"a": 1}},
            {"op": "replace", "id": {"$oid": "x"}, "doc": {"a": 2}},
            {"op": "delete", "id": "y", "partition": "t1"},
        ]});
        let edits = edits_of(&Args(&value)).unwrap();
        assert_eq!(edits.len(), 3);
        assert!(matches!(&edits[2], DocEdit::Delete { partition: Some(p), .. } if p == "t1"));
        for bad in [
            json!({"edits": []}),
            json!({"edits": [{"op": "replace", "doc": {}}]}),
            json!({"edits": [{"op": "insert", "doc": 3}]}),
            json!({"edits": [{"op": "upsert"}]}),
        ] {
            assert!(edits_of(&Args(&bad)).is_err(), "{bad}");
        }
    }
}
