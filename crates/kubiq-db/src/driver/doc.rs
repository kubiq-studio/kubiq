//! The trait a document driver implements (`inbox-data-connectors` §4.2): MongoDB and
//! Cosmos DB NoSQL. Blocking, like [`super::Connection`]: a session is one worker thread. The
//! model it speaks is [`crate::doc`].

use std::sync::Arc;

use super::CancelHandle;
use crate::conn::DbKind;
use crate::doc::{
    ApplyReport, CollRef, CollectionInfo, Doc, DocCaps, DocEdit, DocPage, DocQuery, FieldStat,
    IndexInfo, Page,
};
use crate::model::Result;

pub trait DocConnection: Send {
    fn kind(&self) -> DbKind;
    fn caps(&self) -> DocCaps;
    /// A round trip. The dialog's "Test" is `connect` followed by `ping`.
    fn ping(&mut self) -> Result<()>;
    fn databases(&mut self) -> Result<Vec<String>>;
    fn collections(&mut self, database: &str) -> Result<Vec<CollectionInfo>>;
    fn indexes(&mut self, coll: &CollRef) -> Result<Vec<IndexInfo>>;
    /// One page of `query`. A query the driver does not speak (`DocCaps`) is `Unsupported`.
    fn query(&mut self, coll: &CollRef, query: &DocQuery, page: &Page) -> Result<DocPage>;
    /// Up to `n` documents for the grid's columns ([`crate::doc::sample_fields`]).
    fn sample(&mut self, coll: &CollRef, n: u32) -> Result<Vec<Doc>>;
    fn sample_schema(&mut self, coll: &CollRef, n: u32) -> Result<Vec<FieldStat>> {
        Ok(crate::doc::sample_fields(&self.sample(coll, n)?))
    }
    /// Insert, replace or delete by id, in order; the first failure stops the rest.
    fn apply(&mut self, coll: &CollRef, edits: &[DocEdit]) -> Result<ApplyReport>;
    /// The server's plan for `query`, as JSON (`DocCaps::explain`).
    fn explain(&mut self, coll: &CollRef, query: &DocQuery) -> Result<Doc>;
    fn cancel_handle(&self) -> Option<Arc<dyn CancelHandle>> {
        None
    }
}
