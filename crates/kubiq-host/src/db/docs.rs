//! A document connection's jobs: MongoDB and Cosmos DB NoSQL, through
//! [`kubiq_db::driver::DocConnection`].
//!
//! A session holds either a relational connection or a document one ([`super::session`]). This
//! module runs every job a document session takes: the tree (`Databases` → `Collections` →
//! `Indexes`), a page of a query, a sample for the grid's columns, edits by id, and a plan. Any
//! other job is refused `Unsupported`, as a relational session refuses a [`DocJob`].
//!
//! **Read-only is enforced here** (`inbox-data-connectors` §6, the document row), and fails
//! closed. Layer 1: on a read-only connection, or a run that asks for it, every query and every
//! plan passes [`doc::check_read_only`] before it reaches the driver. Layer 2: an edit batch on a
//! read-only connection is refused before the driver. No document driver has a server-side
//! guard yet (`DocCaps::server_read_only` is false).

use std::sync::Arc;
use std::time::Instant;

use kubiq_db::conn::DbKind;
use kubiq_db::doc::{self, ApplyReport, CollRef, Doc, DocEdit, DocPage, DocQuery, FieldStat, Page};
use kubiq_db::driver::DocConnection;
use kubiq_proto::db::{DbFailure, DbFailureKind, DbListing, DbNode};
use kubiq_proto::ids::{DbQueryId, DbSessionId};
use kubiq_proto::messages::Message;

use super::jobs::{self, Job, keeps};
use super::session::Origin;

/// The most documents one page carries, whatever was asked for.
pub const MAX_DOCS: u32 = 1_000;
/// The most documents one sample reads.
pub const MAX_SAMPLE: u32 = 1_000;

/// A document session's live connection, and whether its connection is read-only as dialled.
pub struct DocLive {
    pub conn: Box<dyn DocConnection>,
    pub read_only: bool,
}

/// A document connection's job. The window's answer through the session's [`Origin`]; an
/// agent's on `reply`.
pub enum DocJob {
    Query {
        session: DbSessionId,
        request: DbQueryId,
        coll: CollRef,
        query: DocQuery,
        page: Page,
        /// The tab's lock. A read-only connection is read-only whatever this says.
        read_only: bool,
    },
    Schema {
        session: DbSessionId,
        request: DbQueryId,
        coll: CollRef,
        sample: u32,
    },
    Apply {
        session: DbSessionId,
        request: DbQueryId,
        coll: CollRef,
        edits: Vec<DocEdit>,
    },
    Explain {
        session: DbSessionId,
        request: DbQueryId,
        coll: CollRef,
        query: DocQuery,
        read_only: bool,
    },
    AgentQuery {
        request: DbQueryId,
        coll: CollRef,
        query: DocQuery,
        page: Page,
        read_only: bool,
        reply: flume::Sender<Result<DocPage, DbFailure>>,
    },
    AgentSchema {
        coll: CollRef,
        sample: u32,
        reply: flume::Sender<Result<Vec<FieldStat>, DbFailure>>,
    },
    AgentApply {
        request: DbQueryId,
        coll: CollRef,
        edits: Vec<DocEdit>,
        reply: flume::Sender<Result<ApplyReport, DbFailure>>,
    },
}

impl DocJob {
    /// The reply for a job that could not run. An agent's job answers on its `reply` and needs
    /// no message.
    pub fn refuse(&self, o: &Origin, failure: DbFailure) -> Option<Message> {
        let project_id = o.project;
        Some(match self {
            DocJob::Query {
                session, request, ..
            } => {
                o.runs.end(*request);
                Message::DbDocPage {
                    project_id,
                    session: *session,
                    request: *request,
                    result: Err(failure),
                }
            }
            DocJob::Schema {
                session, request, ..
            } => Message::DbDocSchemaResult {
                project_id,
                session: *session,
                request: *request,
                result: Err(failure),
            },
            DocJob::Apply {
                session, request, ..
            } => {
                o.runs.end(*request);
                Message::DbDocApplied {
                    project_id,
                    session: *session,
                    request: *request,
                    result: Err(failure),
                }
            }
            DocJob::Explain {
                session, request, ..
            } => {
                o.runs.end(*request);
                Message::DbDocExplained {
                    project_id,
                    session: *session,
                    request: *request,
                    result: Err(failure),
                }
            }
            DocJob::AgentQuery { request, reply, .. } => {
                o.runs.end(*request);
                let _ = reply.send(Err(failure));
                return None;
            }
            DocJob::AgentSchema { reply, .. } => {
                let _ = reply.send(Err(failure));
                return None;
            }
            DocJob::AgentApply { request, reply, .. } => {
                o.runs.end(*request);
                let _ = reply.send(Err(failure));
                return None;
            }
        })
    }
}

/// A document job sent to a relational connection.
pub fn not_document(kind: DbKind) -> DbFailure {
    DbFailure::new(
        DbFailureKind::Unsupported,
        format!("{kind} is not a document store: this connection takes SQL"),
    )
}

/// A relational job sent to a document connection.
pub fn not_relational(kind: DbKind) -> DbFailure {
    DbFailure::new(
        DbFailureKind::Unsupported,
        format!("{kind} is a document store: it takes no SQL tables, schemas or statements here"),
    )
}

/// Run one job on a document connection. Answers whether the connection is still good: a
/// `Disconnected` drops it, and the next job dials again.
pub fn run(o: &Origin, live: &mut DocLive, job: Job) -> bool {
    match job {
        Job::Connect => true,
        Job::Tree { node } => {
            let result = tree(&mut *live.conn, &node);
            let keep = keeps(&result);
            if let Ok(listing) = &result {
                o.keep(&node, listing);
            }
            o.say(Message::DbTreeListing {
                project_id: o.project,
                conn: o.conn,
                node,
                result,
                kept: None,
            });
            keep
        }
        Job::AgentTree { node, reply } => {
            let result = tree(&mut *live.conn, &node);
            let keep = keeps(&result);
            let _ = reply.send(result);
            keep
        }
        Job::Doc(job) => run_doc(o, live, job),
        other => {
            if let Some(message) = other.refuse(o, not_relational(live.conn.kind())) {
                o.say(message);
            }
            true
        }
    }
}

/// One node of a document connection's tree. The relational levels are `Unsupported`.
pub fn tree(conn: &mut dyn DocConnection, node: &DbNode) -> Result<DbListing, DbFailure> {
    let listing = match node {
        DbNode::Databases => conn.databases().map(DbListing::Names),
        DbNode::Collections { database } => conn.collections(database).map(DbListing::Collections),
        DbNode::Indexes { coll } => conn.indexes(coll).map(DbListing::Indexes),
        DbNode::Schemas { .. }
        | DbNode::Objects { .. }
        | DbNode::Columns { .. }
        | DbNode::Table { .. } => {
            return Err(not_relational(conn.kind()));
        }
    };
    listing.map_err(|e| jobs::failure(&e))
}

/// Layer 1 of the gate: refuse a query that writes when the run is read-only.
pub fn gate(read_only: bool, query: &DocQuery) -> Result<(), DbFailure> {
    if !read_only {
        return Ok(());
    }
    doc::check_read_only(query).map_err(|e| {
        DbFailure::new(
            DbFailureKind::ReadOnly,
            format!("read-only: {}", jobs::failure(&e).message),
        )
    })
}

/// Layer 2 of the gate: no edit reaches the driver of a read-only connection.
pub fn gate_edits(read_only: bool) -> Result<(), DbFailure> {
    if read_only {
        Err(DbFailure::new(
            DbFailureKind::ReadOnly,
            "read-only: this connection takes no edits",
        ))
    } else {
        Ok(())
    }
}

fn run_doc(o: &Origin, live: &mut DocLive, job: DocJob) -> bool {
    let project_id = o.project;
    match job {
        DocJob::Query {
            session,
            request,
            coll,
            query,
            page,
            read_only,
        } => {
            let result = query_page(o, live, request, &coll, &query, page, read_only);
            let keep = keeps(&result);
            o.say(Message::DbDocPage {
                project_id,
                session,
                request,
                result: result.map(Box::new),
            });
            keep
        }
        DocJob::AgentQuery {
            request,
            coll,
            query,
            page,
            read_only,
            reply,
        } => {
            let result = query_page(o, live, request, &coll, &query, page, read_only);
            let keep = keeps(&result);
            let _ = reply.send(result);
            keep
        }
        DocJob::Schema {
            session,
            request,
            coll,
            sample,
        } => {
            let result = schema(live, &coll, sample);
            let keep = keeps(&result);
            o.say(Message::DbDocSchemaResult {
                project_id,
                session,
                request,
                result,
            });
            keep
        }
        DocJob::AgentSchema {
            coll,
            sample,
            reply,
        } => {
            let result = schema(live, &coll, sample);
            let keep = keeps(&result);
            let _ = reply.send(result);
            keep
        }
        DocJob::Apply {
            session,
            request,
            coll,
            edits,
        } => {
            let result = apply(o, live, request, &coll, &edits);
            let keep = keeps(&result);
            o.say(Message::DbDocApplied {
                project_id,
                session,
                request,
                result,
            });
            keep
        }
        DocJob::AgentApply {
            request,
            coll,
            edits,
            reply,
        } => {
            let result = apply(o, live, request, &coll, &edits);
            let keep = keeps(&result);
            let _ = reply.send(result);
            keep
        }
        DocJob::Explain {
            session,
            request,
            coll,
            query,
            read_only,
        } => {
            let result = explain(o, live, request, &coll, &query, read_only);
            let keep = keeps(&result);
            o.say(Message::DbDocExplained {
                project_id,
                session,
                request,
                result: result.map(Box::new),
            });
            keep
        }
    }
}

/// Ends a run's cancel registration when the job is over, however it ends.
struct EndRun<'a>(&'a Origin, DbQueryId);

impl Drop for EndRun<'_> {
    fn drop(&mut self) {
        self.0.runs.end(self.1);
    }
}

/// Arm the run with the driver's cancel handle. A run cancelled already does not start.
fn arm(o: &Origin, conn: &dyn DocConnection, request: DbQueryId) -> Result<(), DbFailure> {
    let handle: Option<Arc<dyn kubiq_db::driver::CancelHandle>> = conn.cancel_handle();
    if o.runs.arm(request, handle) {
        Err(DbFailure::new(DbFailureKind::Cancelled, "cancelled"))
    } else {
        Ok(())
    }
}

fn query_page(
    o: &Origin,
    live: &mut DocLive,
    request: DbQueryId,
    coll: &CollRef,
    query: &DocQuery,
    mut page: Page,
    read_only: bool,
) -> Result<DocPage, DbFailure> {
    let _end = EndRun(o, request);
    gate(read_only || live.read_only, query)?;
    page.limit = page.limit.clamp(1, MAX_DOCS);
    arm(o, &*live.conn, request)?;
    let started = Instant::now();
    let mut result = live
        .conn
        .query(coll, query, &page)
        .map_err(|e| jobs::failure(&e))?;
    if result.elapsed_ms == 0 {
        result.elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    }
    Ok(result)
}

fn schema(live: &mut DocLive, coll: &CollRef, sample: u32) -> Result<Vec<FieldStat>, DbFailure> {
    live.conn
        .sample_schema(coll, sample.clamp(1, MAX_SAMPLE))
        .map_err(|e| jobs::failure(&e))
}

fn apply(
    o: &Origin,
    live: &mut DocLive,
    request: DbQueryId,
    coll: &CollRef,
    edits: &[DocEdit],
) -> Result<ApplyReport, DbFailure> {
    let _end = EndRun(o, request);
    gate_edits(live.read_only)?;
    arm(o, &*live.conn, request)?;
    live.conn.apply(coll, edits).map_err(|e| jobs::failure(&e))
}

fn explain(
    o: &Origin,
    live: &mut DocLive,
    request: DbQueryId,
    coll: &CollRef,
    query: &DocQuery,
    read_only: bool,
) -> Result<Doc, DbFailure> {
    let _end = EndRun(o, request);
    gate(read_only || live.read_only, query)?;
    arm(o, &*live.conn, request)?;
    live.conn
        .explain(coll, query)
        .map_err(|e| jobs::failure(&e))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Mutex;

    use kubiq_db::doc::{CollKind, CollectionInfo, DocCaps, IndexInfo};
    use kubiq_db::driver::DocConnection;
    use kubiq_proto::bus::{To, hub};
    use kubiq_proto::ids::{DbConnId, ProjectId};
    use serde_json::json;

    use super::*;
    use crate::db::secrets::{MemoryKeys, Secrets};
    use crate::db::session::Runs;
    use crate::db::store;

    /// A document store in memory: one database `shop`, one collection `orders`. It counts what
    /// reached it, so a test sees that the gate stopped a call before the driver.
    #[derive(Default)]
    struct Fake {
        calls: Arc<Mutex<Vec<&'static str>>>,
    }

    impl DocConnection for Fake {
        fn kind(&self) -> DbKind {
            DbKind::MongoDb
        }
        fn caps(&self) -> DocCaps {
            DocCaps::of(DbKind::MongoDb).unwrap()
        }
        fn ping(&mut self) -> kubiq_db::Result<()> {
            Ok(())
        }
        fn databases(&mut self) -> kubiq_db::Result<Vec<String>> {
            Ok(vec!["shop".into()])
        }
        fn collections(&mut self, _: &str) -> kubiq_db::Result<Vec<CollectionInfo>> {
            Ok(vec![CollectionInfo {
                name: "orders".into(),
                kind: CollKind::Collection,
                count: Some(2),
                partition_key: None,
            }])
        }
        fn indexes(&mut self, _: &CollRef) -> kubiq_db::Result<Vec<IndexInfo>> {
            Ok(vec![IndexInfo {
                name: "_id_".into(),
                keys: json!({"_id": 1}),
                unique: true,
            }])
        }
        fn query(&mut self, _: &CollRef, _: &DocQuery, page: &Page) -> kubiq_db::Result<DocPage> {
            self.calls.lock().unwrap().push("query");
            Ok(DocPage {
                docs: vec![json!({"_id": 1, "n": page.limit})],
                ..Default::default()
            })
        }
        fn sample(&mut self, _: &CollRef, _: u32) -> kubiq_db::Result<Vec<Doc>> {
            Ok(vec![json!({"_id": 1, "status": "open"})])
        }
        fn apply(&mut self, _: &CollRef, edits: &[DocEdit]) -> kubiq_db::Result<ApplyReport> {
            self.calls.lock().unwrap().push("apply");
            Ok(ApplyReport {
                inserted: edits.len() as u64,
                ..Default::default()
            })
        }
        fn explain(&mut self, _: &CollRef, _: &DocQuery) -> kubiq_db::Result<Doc> {
            self.calls.lock().unwrap().push("explain");
            Ok(json!({"plan": 1}))
        }
    }

    struct Rig {
        origin: Origin,
        client: kubiq_proto::bus::Client,
        _hub: kubiq_proto::bus::Hub,
        _dir: tempfile::TempDir,
    }

    fn rig() -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let (hub, host) = hub();
        let client = hub.connect();
        let root = dir.path().to_path_buf();
        let origin = Origin {
            project: ProjectId::generate(),
            conn: DbConnId::generate(),
            session: None,
            reply: host.mailbox(To::Client(client.id())),
            project_path: PathBuf::new(),
            files: store::Files {
                list: root.join("db.toml"),
                agents: root.join("db-agents.toml"),
                structure: root.join("db-structure.sqlite"),
            },
            secrets: Arc::new(Secrets::new(root.clone(), Arc::new(MemoryKeys::new()))),
            runs: Arc::new(Runs::default()),
            ssh: crate::db::tunnel::no_profiles(),
            config_root: root,
            tokens: None,
            closed: Default::default(),
            announce: false,
            dialled: None,
            identity: None,
            activity_pid: Default::default(),
            ms_server: Default::default(),
            workspace: None,
            pin: None,
            bound: Default::default(),
        };
        Rig {
            origin,
            client,
            _hub: hub,
            _dir: dir,
        }
    }

    impl Rig {
        fn next(&self) -> Message {
            self.client
                .from_host()
                .recv_timeout(std::time::Duration::from_secs(5))
                .expect("an answer")
        }
    }

    fn live(read_only: bool) -> (DocLive, Arc<Mutex<Vec<&'static str>>>) {
        let fake = Fake::default();
        let calls = fake.calls.clone();
        (
            DocLive {
                conn: Box::new(fake),
                read_only,
            },
            calls,
        )
    }

    fn coll() -> CollRef {
        CollRef::new("shop", "orders")
    }

    fn writing() -> DocQuery {
        DocQuery::Aggregate {
            pipeline: vec![json!({"$match": {}}), json!({"$merge": {"into": "copy"}})],
        }
    }

    #[test]
    fn the_gate_refuses_a_writing_pipeline_only_when_read_only() {
        assert_eq!(
            gate(true, &writing()).unwrap_err().kind,
            DbFailureKind::ReadOnly
        );
        assert!(gate(false, &writing()).is_ok());
        assert!(gate_edits(true).is_err());
        assert!(gate_edits(false).is_ok());
    }

    #[test]
    fn a_read_only_connection_refuses_a_writing_pipeline_before_the_driver() {
        let rig = rig();
        let (mut live, calls) = live(true);
        let (session, request) = (DbSessionId::generate(), DbQueryId::generate());
        rig.origin.runs.begin(rig.client.id(), session, request);
        let job = DocJob::Query {
            session,
            request,
            coll: coll(),
            query: writing(),
            page: Page::default(),
            read_only: false,
        };
        assert!(run(&rig.origin, &mut live, Job::Doc(job)));
        match rig.next() {
            Message::DbDocPage { result, .. } => {
                assert_eq!(result.unwrap_err().kind, DbFailureKind::ReadOnly)
            }
            other => panic!("{other:?}"),
        }
        let explain = DocJob::Explain {
            session,
            request,
            coll: coll(),
            query: writing(),
            read_only: false,
        };
        run(&rig.origin, &mut live, Job::Doc(explain));
        assert!(matches!(
            rig.next(),
            Message::DbDocExplained { result: Err(f), .. } if f.kind == DbFailureKind::ReadOnly
        ));
        let apply = DocJob::Apply {
            session,
            request,
            coll: coll(),
            edits: vec![DocEdit::Insert { doc: json!({}) }],
        };
        run(&rig.origin, &mut live, Job::Doc(apply));
        assert!(matches!(
            rig.next(),
            Message::DbDocApplied { result: Err(f), .. } if f.kind == DbFailureKind::ReadOnly
        ));
        assert!(
            calls.lock().unwrap().is_empty(),
            "nothing reached the driver"
        );
    }

    #[test]
    fn a_writable_connection_runs_queries_edits_and_the_tree() {
        let rig = rig();
        let (mut live, calls) = live(false);
        let (session, request) = (DbSessionId::generate(), DbQueryId::generate());
        rig.origin.runs.begin(rig.client.id(), session, request);
        let job = DocJob::Query {
            session,
            request,
            coll: coll(),
            query: DocQuery::Find {
                filter: json!({}),
                projection: None,
                sort: None,
            },
            page: Page {
                limit: 50_000,
                ..Default::default()
            },
            read_only: false,
        };
        run(&rig.origin, &mut live, Job::Doc(job));
        match rig.next() {
            Message::DbDocPage { result, .. } => {
                // the page size is capped
                assert_eq!(result.unwrap().docs[0]["n"], json!(MAX_DOCS));
            }
            other => panic!("{other:?}"),
        }
        rig.origin.runs.begin(rig.client.id(), session, request);
        let apply = DocJob::Apply {
            session,
            request,
            coll: coll(),
            edits: vec![DocEdit::Insert { doc: json!({}) }],
        };
        run(&rig.origin, &mut live, Job::Doc(apply));
        assert!(matches!(
            rig.next(),
            Message::DbDocApplied { result: Ok(r), .. } if r.inserted == 1
        ));
        let schema = DocJob::Schema {
            session,
            request,
            coll: coll(),
            sample: 10,
        };
        run(&rig.origin, &mut live, Job::Doc(schema));
        assert!(matches!(
            rig.next(),
            Message::DbDocSchemaResult { result: Ok(f), .. } if f[0].path == "_id"
        ));
        let node = DbNode::Collections {
            database: "shop".into(),
        };
        run(&rig.origin, &mut live, Job::Tree { node });
        assert!(matches!(
            rig.next(),
            Message::DbTreeListing { result: Ok(DbListing::Collections(c)), .. } if c[0].name == "orders"
        ));
        assert_eq!(*calls.lock().unwrap(), ["query", "apply"]);
    }

    #[test]
    fn a_relational_job_on_a_document_connection_is_unsupported() {
        let rig = rig();
        let (mut live, _) = live(false);
        let node = DbNode::Columns {
            table: kubiq_db::TableRef::new(Some("shop"), None, "orders"),
        };
        run(&rig.origin, &mut live, Job::Tree { node });
        assert!(matches!(
            rig.next(),
            Message::DbTreeListing { result: Err(f), .. } if f.kind == DbFailureKind::Unsupported
        ));
        let dbml = Job::Dbml {
            request: kubiq_proto::ids::DbExportId::generate(),
            database: None,
            scope: Default::default(),
        };
        run(&rig.origin, &mut live, dbml);
        assert!(matches!(
            rig.next(),
            Message::DbDbmlReady { result: Err(f), .. } if f.kind == DbFailureKind::Unsupported
        ));
    }
}
