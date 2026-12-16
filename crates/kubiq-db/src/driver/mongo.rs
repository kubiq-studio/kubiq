//! MongoDB, through the official `mongodb` crate's blocking `sync` API. The crate runs one shared
//! runtime of its own: this module starts none.
//!
//! The connection string is [`crate::conn::mongo::uri`]. `connect` sends `{ping: 1}` so that a
//! bad host or a refused login fails there, not at the first query. A server selection that
//! takes longer than 15 seconds fails, unless the string sets `serverSelectionTimeoutMS`.
//!
//! | Call | Command |
//! |---|---|
//! | `databases` | `listDatabases` (names only) |
//! | `collections` | `listCollections`. No count: `estimatedDocumentCount` is one round trip per collection |
//! | `indexes` | `listIndexes` |
//! | `query` `Find` | `find` with `skip` and `limit + 1`. The extra document sets `has_more` |
//! | `query` `Aggregate` | `aggregate`, with `$skip` and `$limit: limit + 1` appended, except after a final `$out` / `$merge` |
//! | `query` `Sql` | `Unsupported` |
//! | `sample` | `aggregate [{$sample: {size: n}}]` |
//! | `apply` | `insertOne`, `replaceOne` / `deleteOne` on `{_id: id}` |
//! | `explain` | `explain` with verbosity `queryPlanner` |
//!
//! Documents go out as canonical extended JSON ([`to_json`]) and come in through bson's extended
//! JSON reader ([`to_doc`]), which takes canonical and relaxed forms. A plain JSON number comes in
//! as an `int` when it fits in 32 bits, a `long` when it fits in 64, and a `double` otherwise.
//!
//! Read-only: MongoDB has no read-only session. The host's gate refuses a write
//! ([`crate::doc::check_read_only`]), so `DocCaps::server_read_only` is false. `apply` also
//! refuses on a read-only config, as a second guard.

use std::time::{Duration, Instant};

use bson::{Bson, Document, doc};
use mongodb::error::ErrorKind;
use mongodb::options::ClientOptions;
use mongodb::results::CollectionType;
use mongodb::sync::Client;

use super::doc::DocConnection;
use crate::conn::{ConnectionConfig, DbKind, mongo};
use crate::doc::{
    ApplyReport, CollKind, CollRef, CollectionInfo, Doc, DocCaps, DocEdit, DocPage, DocQuery,
    IndexInfo, Page,
};
use crate::model::{DbError, Result};

const SELECTION_TIMEOUT: Duration = Duration::from_secs(15);

pub(super) fn connect(cfg: &ConnectionConfig) -> Result<Box<dyn DocConnection>> {
    let mut opts = ClientOptions::parse(mongo::uri(cfg))
        .run()
        .map_err(|e| DbError::Connect(e.to_string()))?;
    if opts.server_selection_timeout.is_none() {
        opts.server_selection_timeout = Some(SELECTION_TIMEOUT);
    }
    if opts.app_name.is_none() {
        opts.app_name = Some("Kubiq".into());
    }
    let client = Client::with_options(opts).map_err(|e| DbError::Connect(e.to_string()))?;
    let mut conn = Mongo {
        client,
        default_db: cfg.database.clone().filter(|d| !d.is_empty()),
        read_only: cfg.read_only,
    };
    conn.ping().map_err(|e| match e {
        DbError::Query(m) | DbError::Disconnected(m) => DbError::Connect(m),
        e => e,
    })?;
    Ok(Box::new(conn))
}

struct Mongo {
    client: Client,
    /// The string's database: `ping` runs there, since a user with rights on one database only
    /// may not reach `admin`.
    default_db: Option<String>,
    read_only: bool,
}

impl Mongo {
    fn coll(&self, c: &CollRef) -> mongodb::sync::Collection<Document> {
        self.client.database(&c.database).collection(&c.collection)
    }
}

impl DocConnection for Mongo {
    fn kind(&self) -> DbKind {
        DbKind::MongoDb
    }

    fn caps(&self) -> DocCaps {
        DocCaps {
            find: true,
            aggregate: true,
            sql: false,
            explain: true,
            server_read_only: false,
        }
    }

    fn ping(&mut self) -> Result<()> {
        let db = self.default_db.as_deref().unwrap_or("admin");
        self.client
            .database(db)
            .run_command(doc! { "ping": 1 })
            .run()
            .map(|_| ())
            .map_err(err)
    }

    fn databases(&mut self) -> Result<Vec<String>> {
        self.client.list_database_names().run().map_err(err)
    }

    fn collections(&mut self, database: &str) -> Result<Vec<CollectionInfo>> {
        let cursor = self
            .client
            .database(database)
            .list_collections()
            .run()
            .map_err(err)?;
        let mut out = Vec::new();
        for spec in cursor {
            let spec = spec.map_err(err)?;
            let kind = match spec.collection_type {
                CollectionType::View => CollKind::View,
                CollectionType::Timeseries => CollKind::TimeSeries,
                _ => CollKind::Collection,
            };
            out.push(CollectionInfo {
                name: spec.name,
                kind,
                count: None,
                partition_key: None,
            });
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }

    fn indexes(&mut self, coll: &CollRef) -> Result<Vec<IndexInfo>> {
        let cursor = self.coll(coll).list_indexes().run().map_err(err)?;
        let mut out = Vec::new();
        for model in cursor {
            let model = model.map_err(err)?;
            let opts = model.options.unwrap_or_default();
            out.push(IndexInfo {
                name: opts.name.unwrap_or_default(),
                keys: to_json(Bson::Document(model.keys)),
                unique: opts.unique.unwrap_or(false),
            });
        }
        Ok(out)
    }

    fn query(&mut self, coll: &CollRef, query: &DocQuery, page: &Page) -> Result<DocPage> {
        let started = Instant::now();
        let c = self.coll(coll);
        let fetched: Vec<Document> = match query {
            DocQuery::Find {
                filter,
                projection,
                sort,
            } => {
                let mut find = c.find(to_doc(filter)?).skip(page.skip);
                if let Some(p) = projection {
                    find = find.projection(to_doc(p)?);
                }
                if let Some(s) = sort {
                    find = find.sort(to_doc(s)?);
                }
                if let Some(limit) = fetch_limit(page) {
                    find = find.limit(i64::from(limit));
                }
                find.run()
                    .map_err(err)?
                    .collect::<Result<_, _>>()
                    .map_err(err)?
            }
            DocQuery::Aggregate { pipeline } => {
                let stages = paged_pipeline(pipeline, page)
                    .iter()
                    .map(to_doc)
                    .collect::<Result<Vec<_>>>()?;
                c.aggregate(stages)
                    .run()
                    .map_err(err)?
                    .collect::<Result<_, _>>()
                    .map_err(err)?
            }
            DocQuery::Sql { .. } => {
                return Err(DbError::Unsupported(
                    "MongoDB runs find and aggregate queries, not SQL".into(),
                ));
            }
        };
        let docs = fetched
            .into_iter()
            .map(|d| to_json(Bson::Document(d)))
            .collect();
        let (docs, has_more) = cut_page(docs, page);
        Ok(DocPage {
            docs,
            has_more,
            continuation: None,
            charge: None,
            elapsed_ms: started.elapsed().as_millis() as u64,
        })
    }

    fn sample(&mut self, coll: &CollRef, n: u32) -> Result<Vec<Doc>> {
        let cursor = self
            .coll(coll)
            .aggregate([doc! { "$sample": { "size": i64::from(n) } }])
            .run()
            .map_err(err)?;
        cursor
            .map(|d| d.map(|d| to_json(Bson::Document(d))).map_err(err))
            .collect()
    }

    fn apply(&mut self, coll: &CollRef, edits: &[DocEdit]) -> Result<ApplyReport> {
        refuse_when_read_only(self.read_only)?;
        let c = self.coll(coll);
        let mut report = ApplyReport::default();
        for edit in edits {
            match edit {
                DocEdit::Insert { doc } => {
                    c.insert_one(to_doc(doc)?).run().map_err(err)?;
                    report.inserted += 1;
                }
                DocEdit::Replace { id, doc, .. } => {
                    let r = c
                        .replace_one(id_filter(id)?, to_doc(doc)?)
                        .run()
                        .map_err(err)?;
                    if r.matched_count == 0 {
                        return Err(DbError::NotFound(format!("no document with _id {id}")));
                    }
                    report.replaced += 1;
                }
                DocEdit::Delete { id, .. } => {
                    let r = c.delete_one(id_filter(id)?).run().map_err(err)?;
                    if r.deleted_count == 0 {
                        return Err(DbError::NotFound(format!("no document with _id {id}")));
                    }
                    report.deleted += 1;
                }
            }
        }
        Ok(report)
    }

    fn explain(&mut self, coll: &CollRef, query: &DocQuery) -> Result<Doc> {
        let inner = match query {
            DocQuery::Find {
                filter,
                projection,
                sort,
            } => {
                let mut cmd = doc! { "find": &coll.collection, "filter": to_doc(filter)? };
                if let Some(p) = projection {
                    cmd.insert("projection", to_doc(p)?);
                }
                if let Some(s) = sort {
                    cmd.insert("sort", to_doc(s)?);
                }
                cmd
            }
            DocQuery::Aggregate { pipeline } => {
                let stages = pipeline.iter().map(to_doc).collect::<Result<Vec<_>>>()?;
                doc! { "aggregate": &coll.collection, "pipeline": stages, "cursor": {} }
            }
            DocQuery::Sql { .. } => {
                return Err(DbError::Unsupported(
                    "MongoDB explains find and aggregate queries, not SQL".into(),
                ));
            }
        };
        let plan = self
            .client
            .database(&coll.database)
            .run_command(doc! { "explain": inner, "verbosity": "queryPlanner" })
            .run()
            .map_err(err)?;
        Ok(to_json(Bson::Document(plan)))
    }
}

/// The driver's own read-only guard on `apply`.
fn refuse_when_read_only(read_only: bool) -> Result<()> {
    if read_only {
        Err(DbError::ReadOnly(
            "the connection is read-only: no document changes".into(),
        ))
    } else {
        Ok(())
    }
}

/// How many documents to ask for: one more than the page, to learn whether more remain. `None`
/// (a limit of 0) asks for every document.
fn fetch_limit(page: &Page) -> Option<u32> {
    (page.limit > 0).then(|| page.limit.saturating_add(1))
}

/// The fetched documents cut to the page, and whether the extra one came back.
fn cut_page(mut docs: Vec<Doc>, page: &Page) -> (Vec<Doc>, bool) {
    if page.limit == 0 || docs.len() <= page.limit as usize {
        return (docs, false);
    }
    docs.truncate(page.limit as usize);
    (docs, true)
}

/// The pipeline with the page appended: `$skip` (when not 0) and `$limit: limit + 1`. A pipeline
/// that ends in `$out` or `$merge` takes no stage after it, and runs as given.
fn paged_pipeline(pipeline: &[Doc], page: &Page) -> Vec<Doc> {
    let mut out = pipeline.to_vec();
    let ends_in_write = pipeline
        .last()
        .and_then(Doc::as_object)
        .is_some_and(|s| s.contains_key("$out") || s.contains_key("$merge"));
    if ends_in_write {
        return out;
    }
    if page.skip > 0 {
        out.push(serde_json::json!({ "$skip": page.skip }));
    }
    if let Some(limit) = fetch_limit(page) {
        out.push(serde_json::json!({ "$limit": limit }));
    }
    out
}

fn id_filter(id: &Doc) -> Result<Document> {
    let id = Bson::try_from(id.clone()).map_err(|e| DbError::Query(format!("bad _id: {e}")))?;
    Ok(doc! { "_id": id })
}

/// A BSON value as canonical extended JSON.
pub(crate) fn to_json(v: Bson) -> Doc {
    v.into_canonical_extjson()
}

/// An extended JSON object (canonical or relaxed) as a BSON document. Anything but an object is
/// refused.
pub(crate) fn to_doc(v: &Doc) -> Result<Document> {
    match v {
        Doc::Object(map) => Document::try_from(map.clone())
            .map_err(|e| DbError::Query(format!("not a valid document: {e}"))),
        other => Err(DbError::Query(format!(
            "expected a JSON object, got `{other}`"
        ))),
    }
}

fn err(e: mongodb::error::Error) -> DbError {
    let msg = e.to_string();
    match *e.kind {
        ErrorKind::Authentication { .. }
        | ErrorKind::ServerSelection { .. }
        | ErrorKind::DnsResolve { .. }
        | ErrorKind::InvalidArgument { .. } => DbError::Connect(msg),
        ErrorKind::Io(_) | ErrorKind::ConnectionPoolCleared { .. } => DbError::Disconnected(msg),
        _ => DbError::Query(msg),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn page(skip: u64, limit: u32) -> Page {
        Page {
            skip,
            limit,
            continuation: None,
        }
    }

    #[test]
    fn extended_json_round_trips_the_bson_types() {
        let canonical = json!({
            "_id": {"$oid": "65a1f0c2e4b0a1b2c3d4e5f6"},
            "at": {"$date": {"$numberLong": "1700000000000"}},
            "price": {"$numberDecimal": "12.50"},
            "blob": {"$binary": {"base64": "AQID", "subType": "00"}},
            "n": {"$numberInt": "7"},
            "big": {"$numberLong": "9000000000"},
            "x": {"$numberDouble": "1.5"},
            "tags": ["a", {"$numberInt": "1"}],
        });
        let d = to_doc(&canonical).unwrap();
        assert!(matches!(d.get("_id"), Some(Bson::ObjectId(_))));
        assert!(matches!(d.get("at"), Some(Bson::DateTime(_))));
        assert!(matches!(d.get("price"), Some(Bson::Decimal128(_))));
        assert!(matches!(d.get("blob"), Some(Bson::Binary(_))));
        assert_eq!(d.get("n"), Some(&Bson::Int32(7)));
        assert_eq!(d.get("big"), Some(&Bson::Int64(9_000_000_000)));
        assert_eq!(to_json(Bson::Document(d)), canonical);
    }

    #[test]
    fn relaxed_and_plain_json_come_in() {
        let d = to_doc(&json!({
            "at": {"$date": "2024-01-02T03:04:05Z"},
            "n": 1,
            "big": 5_000_000_000_i64,
            "f": 2.5,
        }))
        .unwrap();
        assert!(matches!(d.get("at"), Some(Bson::DateTime(_))));
        assert_eq!(d.get("n"), Some(&Bson::Int32(1)));
        assert_eq!(d.get("big"), Some(&Bson::Int64(5_000_000_000)));
        assert_eq!(d.get("f"), Some(&Bson::Double(2.5)));
        assert!(to_doc(&json!([1, 2])).is_err());
    }

    #[test]
    fn a_find_page_asks_one_more_and_cuts_it() {
        assert_eq!(fetch_limit(&page(0, 50)), Some(51));
        assert_eq!(fetch_limit(&page(0, 0)), None);
        let docs: Vec<Doc> = (0..51).map(|i| json!({"i": i})).collect();
        let (cut, more) = cut_page(docs.clone(), &page(0, 50));
        assert_eq!(cut.len(), 50);
        assert!(more);
        let (cut, more) = cut_page(docs[..50].to_vec(), &page(0, 50));
        assert_eq!(cut.len(), 50);
        assert!(!more);
        let (cut, more) = cut_page(docs, &page(0, 0));
        assert_eq!(cut.len(), 51);
        assert!(!more);
    }

    #[test]
    fn an_aggregate_gets_the_page_appended() {
        let p = vec![json!({"$match": {"a": 1}})];
        assert_eq!(
            paged_pipeline(&p, &page(100, 50)),
            vec![
                json!({"$match": {"a": 1}}),
                json!({"$skip": 100}),
                json!({"$limit": 51}),
            ]
        );
        assert_eq!(
            paged_pipeline(&p, &page(0, 10)),
            vec![json!({"$match": {"a": 1}}), json!({"$limit": 11})]
        );
        let writes = vec![json!({"$match": {}}), json!({"$out": "copy"})];
        assert_eq!(paged_pipeline(&writes, &page(10, 10)), writes);
    }

    #[test]
    fn apply_is_refused_when_read_only() {
        assert!(matches!(
            refuse_when_read_only(true),
            Err(DbError::ReadOnly(_))
        ));
        assert!(refuse_when_read_only(false).is_ok());
        // The client connects lazily: `apply` refuses before any round trip.
        let mut conn = Mongo {
            client: Client::with_uri_str("mongodb://127.0.0.1:1/?serverSelectionTimeoutMS=100")
                .unwrap(),
            default_db: None,
            read_only: true,
        };
        let edits = [DocEdit::Insert {
            doc: json!({"a": 1}),
        }];
        assert!(matches!(
            conn.apply(&CollRef::new("db", "c"), &edits),
            Err(DbError::ReadOnly(_))
        ));
    }

    #[test]
    fn an_id_filter_keeps_the_id_type() {
        let f = id_filter(&json!({"$oid": "65a1f0c2e4b0a1b2c3d4e5f6"})).unwrap();
        assert!(matches!(f.get("_id"), Some(Bson::ObjectId(_))));
        let f = id_filter(&json!("plain")).unwrap();
        assert_eq!(f.get("_id"), Some(&Bson::String("plain".into())));
    }
}
