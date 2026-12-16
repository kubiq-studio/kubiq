//! One document tab: a collection of a document store (MongoDB, Cosmos DB), its query, the pages
//! it loaded, the sampled columns, the selected document and the edit in progress.
//!
//! The tab is a session, as a table tab is: it mints a [`DbSessionId`] when it opens, and each
//! request (a page, the column sample, an edit batch, an explain) mints a [`DbQueryId`]. A reply
//! whose id is not the one the tab waits for is stale and dropped.
//!
//! **Pure where it can be.** The query inputs are parsed here ([`parse_object`],
//! [`parse_pipeline`]), the grid's cells are made here ([`result_set`], [`cell`]), and the edits
//! are built here ([`replace_edit`], [`insert_edit`], [`delete_edit`]), so all of it is tested
//! without a window. The widgets are `Option`s that `AppState::build_db_docs_widgets` fills in
//! `render`, the SQL tab's pattern.

use std::collections::BTreeSet;
use std::time::Instant;

use gpui::{Entity, Subscription};
use gpui_component::input::{EditorState, InputState};
use gpui_component::table::TableState;
use kubiq_proto::db::{
    ApplyReport, CollRef, ColumnMeta, DbFailure, DbFailureKind, DbKind, Doc, DocCaps, DocEdit,
    DocPage, DocQuery, FieldStat, Page, ResultSet, Value,
};
use kubiq_proto::ids::{DbConnId, DbQueryId, DbSessionId};

use crate::ui::db::sql::results::GridDelegate;

/// What every document tab key starts with.
const DOCS_PREFIX: &str = "dbdoc:";
/// How many documents one page asks for.
pub const PAGE_SIZE: u32 = 50;
/// How many documents the column sample reads.
pub const SCHEMA_SAMPLE: u32 = 100;
/// The longest line the JSON view draws for one document; the document itself is kept whole.
const MAX_LINE_CHARS: usize = 400;

/// The tab key for one collection: `dbdoc:<conn>:<database>:<collection>`. The collection is last,
/// so a `:` in its name survives the split.
pub fn db_docs_key(conn: DbConnId, coll: &CollRef) -> String {
    format!("{DOCS_PREFIX}{conn}:{}:{}", coll.database, coll.collection)
}

/// The same key read back, or nothing for a key that names no collection.
pub fn db_docs_from_key(key: &str) -> Option<(DbConnId, CollRef)> {
    let mut parts = key.strip_prefix(DOCS_PREFIX)?.splitn(3, ':');
    let conn = parts.next()?.parse::<DbConnId>().ok()?;
    let database = parts.next()?;
    let collection = parts.next().filter(|name| !name.is_empty())?;
    Some((conn, CollRef::new(database, collection)))
}

/// Which query language the bar shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DocMode {
    /// Filter, projection and sort (`find`).
    Find,
    /// An aggregation pipeline, a JSON array of stages.
    Aggregate,
    /// A SQL text (Cosmos DB NoSQL).
    Sql,
}

impl DocMode {
    /// The modes a driver speaks, in the order the bar offers them.
    pub fn offered(caps: DocCaps) -> Vec<DocMode> {
        let mut modes = Vec::new();
        if caps.find {
            modes.push(DocMode::Find);
        }
        if caps.aggregate {
            modes.push(DocMode::Aggregate);
        }
        if caps.sql {
            modes.push(DocMode::Sql);
        }
        modes
    }

    pub fn label(self) -> &'static str {
        match self {
            DocMode::Find => "Find",
            DocMode::Aggregate => "Aggregate",
            DocMode::Sql => "SQL",
        }
    }
}

/// How the documents are drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DocView {
    /// One row per document, one column per sampled field.
    #[default]
    Grid,
    /// One folded JSON line per document.
    Json,
}

/// What the lower pane shows.
#[derive(Clone, Debug, PartialEq)]
pub enum Lower {
    /// The selected document.
    Document,
    /// The server's plan of the last Explain.
    Explain(Doc),
}

/// The note of an act an unsaved edit refuses: a run, a refresh, the lock, an Explain.
pub const EDIT_HOLDS: &str = "Save or cancel the edit first.";

/// The edit in progress in the lower pane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Editing {
    /// The document at this index of [`DbDocsTab::docs`], replaced on Save.
    Replace(usize),
    /// A new document, inserted on Save.
    Insert,
}

/// What a run in flight is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunKind {
    /// The first page of a query: the documents are replaced.
    First,
    /// The next page of the shown query: the documents are appended.
    More,
}

/// A line under the bars: an error or a result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocsNote {
    pub error: bool,
    pub text: String,
}

impl DocsNote {
    pub fn error(text: impl Into<String>) -> Self {
        Self {
            error: true,
            text: text.into(),
        }
    }

    pub fn info(text: impl Into<String>) -> Self {
        Self {
            error: false,
            text: text.into(),
        }
    }
}

/// The widgets a document tab needs a `Window` for.
pub struct DocsWidgets {
    pub filter: Entity<InputState>,
    pub projection: Entity<InputState>,
    pub sort: Entity<InputState>,
    /// The SQL text (Cosmos DB).
    pub sql: Entity<InputState>,
    /// The aggregation pipeline, a JSON array.
    pub pipeline: Entity<EditorState>,
    /// The lower pane: the selected document, the plan, or the edit.
    pub editor: Entity<EditorState>,
    pub _subscriptions: Vec<Subscription>,
}

/// One document tab.
pub struct DbDocsTab {
    pub key: String,
    pub conn: DbConnId,
    pub coll: CollRef,
    pub session: DbSessionId,
    pub caps: DocCaps,
    pub mode: DocMode,
    pub view: DocView,
    /// The partition key path (`/tenantId`) of a Cosmos DB container, from the explorer.
    pub partition_key: Option<String>,
    /// The per-tab lock: no edit while it is on. Session state, not persisted.
    pub locked: bool,

    /// The documents loaded, every page so far.
    pub docs: Vec<Doc>,
    /// The query the shown documents answer, for Load more.
    pub shown: Option<DocQuery>,
    pub has_more: bool,
    /// The server cursor for the next page (Cosmos DB).
    pub continuation: Option<String>,
    /// The request charge of the shown pages, in request units (Cosmos DB).
    pub charge: Option<f64>,
    pub elapsed_ms: u64,
    /// The sampled columns. Empty until the sample answers.
    pub fields: Vec<FieldStat>,

    /// The page run in flight, and what it is.
    pub run: Option<(DbQueryId, RunKind)>,
    /// When the run in flight started, for the timer.
    pub started: Option<Instant>,
    pub schema_request: Option<DbQueryId>,
    pub apply_request: Option<DbQueryId>,
    pub explain_request: Option<DbQueryId>,
    /// The first page and the sample were asked.
    pub requested: bool,
    /// The last page failed for want of a password: run again once the connection is up.
    pub retry: bool,

    pub selected: Option<usize>,
    pub lower: Lower,
    pub editing: Option<Editing>,
    /// The lower pane's text when the edit began.
    pub edit_base: String,
    /// The lower pane's text differs from [`Self::edit_base`].
    pub edit_changed: bool,
    /// Delete waits for a yes.
    pub confirm_delete: bool,
    /// What a query input refused, in words. Run is blocked while it is set.
    pub input_error: Option<String>,
    pub note: Option<DocsNote>,

    pub widgets: Option<DocsWidgets>,
    /// The grid over the loaded documents, rebuilt when they change.
    pub grid: Option<Entity<TableState<GridDelegate>>>,
    /// The documents changed since the grid was built.
    pub grid_stale: bool,
    /// The lower pane's text must follow the selection or the plan.
    pub editor_stale: bool,
}

impl DbDocsTab {
    pub fn new(conn: DbConnId, coll: CollRef, kind: DbKind) -> Self {
        let caps = DocCaps::of(kind).unwrap_or_default();
        let mode = DocMode::offered(caps)
            .first()
            .copied()
            .unwrap_or(DocMode::Find);
        Self {
            key: db_docs_key(conn, &coll),
            conn,
            coll,
            session: DbSessionId::generate(),
            caps,
            mode,
            view: DocView::Grid,
            partition_key: None,
            locked: false,
            docs: Vec::new(),
            shown: None,
            has_more: false,
            continuation: None,
            charge: None,
            elapsed_ms: 0,
            fields: Vec::new(),
            run: None,
            started: None,
            schema_request: None,
            apply_request: None,
            explain_request: None,
            requested: false,
            retry: false,
            selected: None,
            lower: Lower::Document,
            editing: None,
            edit_base: String::new(),
            edit_changed: false,
            confirm_delete: false,
            input_error: None,
            note: None,
            widgets: None,
            grid: None,
            grid_stale: true,
            editor_stale: true,
        }
    }

    /// The partition key path of the container, when the store partitions.
    pub fn partition_key(&self) -> Option<&str> {
        self.partition_key.as_deref()
    }

    pub fn is_running(&self) -> bool {
        self.run.is_some()
    }

    /// Whether the tab may write: the connection is not read-only and the lock is off.
    pub fn can_edit(&self, connection_read_only: bool) -> bool {
        !connection_read_only && !self.locked
    }

    /// Whether the tab is read-only now.
    pub fn read_only(&self, connection_read_only: bool) -> bool {
        !self.can_edit(connection_read_only)
    }

    /// The page after the shown ones: a skip for a store that pages by count, the cursor for one
    /// that pages by continuation.
    pub fn next_page(&self) -> Page {
        Page {
            skip: self.docs.len() as u64,
            limit: PAGE_SIZE,
            continuation: self.continuation.clone(),
        }
    }

    /// The first page.
    pub fn first_page() -> Page {
        Page {
            skip: 0,
            limit: PAGE_SIZE,
            continuation: None,
        }
    }

    /// Record a run sent: `query` for the first page, or the shown query's next page.
    pub fn begin_run(&mut self, request: DbQueryId, kind: RunKind, query: DocQuery) {
        if kind == RunKind::First {
            self.shown = Some(query);
            self.continuation = None;
            self.charge = None;
        }
        self.run = Some((request, kind));
        self.started = Some(Instant::now());
        self.requested = true;
        self.retry = false;
        self.note = None;
    }

    /// Take a `DbDocPage`. Returns whether it was this tab's current run; a stale reply changes
    /// nothing. A first page replaces the documents, a later one appends.
    pub fn accept_page(
        &mut self,
        request: DbQueryId,
        result: Result<Box<DocPage>, DbFailure>,
    ) -> bool {
        let Some((current, kind)) = self.run else {
            return false;
        };
        if current != request {
            return false;
        }
        self.run = None;
        self.started = None;
        match result {
            Err(failure) => {
                self.retry = failure.kind == DbFailureKind::NeedsPassword;
                if failure.kind != DbFailureKind::Cancelled {
                    self.note = Some(DocsNote::error(failure.message));
                }
            }
            Ok(page) => {
                let DocPage {
                    docs,
                    has_more,
                    continuation,
                    charge,
                    elapsed_ms,
                } = *page;
                if kind == RunKind::First {
                    // A dirty edit survives the new page: its original is found again by id.
                    let kept = match self.editing.filter(|_| self.edit_dirty()) {
                        Some(Editing::Replace(ix)) => {
                            let id = self.docs.get(ix).and_then(doc_id);
                            let at =
                                id.and_then(|id| docs.iter().position(|d| doc_id(d) == Some(id)));
                            // Not on the new page: Save says it is no longer loaded.
                            Some(Editing::Replace(at.unwrap_or(usize::MAX)))
                        }
                        other => other,
                    };
                    self.docs = docs;
                    self.confirm_delete = false;
                    match kept {
                        Some(editing) => {
                            self.editing = Some(editing);
                            self.selected = match editing {
                                Editing::Replace(ix) => Some(ix).filter(|ix| *ix < self.docs.len()),
                                Editing::Insert => None,
                            };
                        }
                        None => {
                            self.selected = None;
                            self.editing = None;
                            self.lower = Lower::Document;
                            self.editor_stale = true;
                        }
                    }
                } else {
                    self.docs.extend(docs);
                }
                self.has_more = has_more;
                self.continuation = continuation;
                self.charge = match (self.charge, charge) {
                    (Some(a), Some(b)) if kind == RunKind::More => Some(a + b),
                    (_, charge) => charge,
                };
                self.elapsed_ms = elapsed_ms;
                self.grid_stale = true;
            }
        }
        true
    }

    /// Take a `DbDocSchemaResult`. A failed sample leaves the columns to the loaded documents.
    pub fn accept_schema(
        &mut self,
        request: DbQueryId,
        result: Result<Vec<FieldStat>, DbFailure>,
    ) -> bool {
        if self.schema_request != Some(request) {
            return false;
        }
        self.schema_request = None;
        if let Ok(fields) = result {
            self.fields = fields;
            self.grid_stale = true;
        }
        true
    }

    /// Take a `DbDocApplied`. Returns `Some(true)` when the edits landed and the page should be
    /// read again, `Some(false)` when they failed, `None` for a stale reply.
    pub fn accept_applied(
        &mut self,
        request: DbQueryId,
        result: Result<ApplyReport, DbFailure>,
    ) -> Option<bool> {
        if self.apply_request != Some(request) {
            return None;
        }
        self.apply_request = None;
        match result {
            Ok(report) => {
                self.editing = None;
                self.confirm_delete = false;
                self.note = Some(DocsNote::info(applied_words(report)));
                Some(true)
            }
            Err(failure) => {
                self.note = Some(DocsNote::error(failure.message));
                Some(false)
            }
        }
    }

    /// Take a `DbDocExplained`: the plan goes to the lower pane.
    pub fn accept_explained(
        &mut self,
        request: DbQueryId,
        result: Result<Box<Doc>, DbFailure>,
    ) -> bool {
        if self.explain_request != Some(request) {
            return false;
        }
        self.explain_request = None;
        match result {
            Ok(plan) => {
                self.lower = Lower::Explain(*plan);
                self.editing = None;
                self.editor_stale = true;
            }
            Err(failure) => self.note = Some(DocsNote::error(failure.message)),
        }
        true
    }

    /// Start an edit in the lower pane, which shows `base`. Refused while a first page is on its
    /// way: it would replace the documents the edit is about. Returns whether it started.
    pub fn begin_edit(&mut self, editing: Editing, base: String) -> bool {
        if matches!(self.run, Some((_, RunKind::First))) {
            self.note = Some(DocsNote::info("Wait for the query to finish."));
            return false;
        }
        self.lower = Lower::Document;
        self.editing = Some(editing);
        self.edit_base = base;
        self.edit_changed = false;
        self.note = None;
        true
    }

    /// Record an Explain sent. Refused while one is on its way, and while an unsaved edit holds
    /// the lower pane the plan would take (with [`EDIT_HOLDS`]). Returns whether to send it.
    pub fn begin_explain(&mut self, request: DbQueryId) -> bool {
        if !self.caps.explain || self.explain_request.is_some() {
            return false;
        }
        if self.edit_dirty() {
            self.note = Some(DocsNote::error(EDIT_HOLDS));
            return false;
        }
        self.explain_request = Some(request);
        self.note = None;
        true
    }

    /// The lower pane's text changed. Returns whether the dirty state changed.
    pub fn note_edit_text(&mut self, text: &str) -> bool {
        let was = self.edit_dirty();
        self.edit_changed = self.editing.is_some() && text != self.edit_base;
        was != self.edit_dirty()
    }

    /// Whether the lower pane holds an edit a close, a run or a new selection would lose.
    pub fn edit_dirty(&self) -> bool {
        self.editing.is_some() && self.edit_changed
    }

    /// Whether the tab holds changes a close would lose.
    pub fn close_blocked(&self) -> bool {
        self.edit_dirty()
    }

    /// Select a document: the lower pane follows, and an edit in progress is dropped.
    pub fn select(&mut self, ix: Option<usize>) {
        let ix = ix.filter(|ix| *ix < self.docs.len());
        if self.selected == ix && self.lower == Lower::Document && self.editing.is_none() {
            return;
        }
        self.selected = ix;
        self.lower = Lower::Document;
        self.editing = None;
        self.confirm_delete = false;
        self.editor_stale = true;
    }

    pub fn selected_doc(&self) -> Option<&Doc> {
        self.docs.get(self.selected?)
    }

    /// The text the lower pane shows when nothing is being edited.
    pub fn lower_text(&self) -> String {
        match &self.lower {
            Lower::Explain(plan) => pretty(plan),
            Lower::Document => self.selected_doc().map(pretty).unwrap_or_default(),
        }
    }

    /// The columns the grid draws: the sample's, else the paths of the loaded documents.
    pub fn columns(&self) -> Vec<FieldStat> {
        match self.fields.is_empty() {
            true => kubiq_db::doc::sample_fields(&self.docs),
            false => self.fields.clone(),
        }
    }

    /// How many shapes the loaded documents have: distinct sets of top-level keys.
    pub fn shapes(&self) -> usize {
        doc_shapes(&self.docs)
    }

    /// `12 documents`, `50+ documents`.
    pub fn count_label(&self) -> String {
        let n = self.docs.len();
        let more = if self.has_more { "+" } else { "" };
        match n {
            1 if !self.has_more => "1 document".to_string(),
            _ => format!("{n}{more} documents"),
        }
    }
}

/// What an applied batch did, as a sentence.
pub fn applied_words(report: ApplyReport) -> String {
    let mut parts = Vec::new();
    for (n, word) in [
        (report.inserted, "inserted"),
        (report.replaced, "replaced"),
        (report.deleted, "deleted"),
    ] {
        if n > 0 {
            parts.push(format!("{n} {word}"));
        }
    }
    match parts.is_empty() {
        true => "Saved. Nothing changed.".to_string(),
        false => format!("Saved: {}.", parts.join(", ")),
    }
}

// ── The query inputs ────────────────────────────────────────────────

/// One extended-JSON object typed in a query input. Empty text is `None`. `what` names the input
/// in the error: `Filter: expected …`.
pub fn parse_object(what: &str, text: &str) -> Result<Option<Doc>, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    match serde_json::from_str::<Doc>(text) {
        Ok(doc @ Doc::Object(_)) => Ok(Some(doc)),
        Ok(_) => Err(format!("{what}: not a JSON object")),
        Err(error) => Err(format!("{what}: {error}")),
    }
}

/// An aggregation pipeline: a JSON array of stage objects. Empty text is the empty pipeline.
pub fn parse_pipeline(text: &str) -> Result<Vec<Doc>, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(Vec::new());
    }
    match serde_json::from_str::<Doc>(text) {
        Ok(Doc::Array(stages)) => match stages.iter().position(|stage| !stage.is_object()) {
            Some(at) => Err(format!("Pipeline: stage {} is not a JSON object", at + 1)),
            None => Ok(stages),
        },
        Ok(_) => Err("Pipeline: not a JSON array of stages".to_string()),
        Err(error) => Err(format!("Pipeline: {error}")),
    }
}

/// The `find` the three inputs make. An empty filter matches every document.
pub fn find_query(filter: &str, projection: &str, sort: &str) -> Result<DocQuery, String> {
    Ok(DocQuery::Find {
        filter: parse_object("Filter", filter)?.unwrap_or_else(|| serde_json::json!({})),
        projection: parse_object("Projection", projection)?,
        sort: parse_object("Sort", sort)?,
    })
}

/// The SQL query of the SQL input. An empty text reads every document.
pub fn sql_query(text: &str) -> DocQuery {
    let text = match text.trim() {
        "" => "SELECT * FROM c",
        text => text,
    };
    DocQuery::Sql {
        text: text.to_string(),
        params: Default::default(),
    }
}

// ── The grid ────────────────────────────────────────────────────────

/// The value at a dotted path, at most one level deep: `customer.name` reads `name` inside the
/// object `customer`. A top-level key that holds a `.` itself is read first.
pub fn lookup<'a>(doc: &'a Doc, path: &str) -> Option<&'a Doc> {
    let map = doc.as_object()?;
    if let Some(value) = map.get(path) {
        return Some(value);
    }
    let (outer, inner) = path.split_once('.')?;
    map.get(outer)?.as_object()?.get(inner)
}

/// One grid cell. An array is `[3 items]`, an object `{…}`, an extended-JSON wrapper its inner
/// value (`{"$oid": "65…"}` is `65…`), and a missing field `—`.
pub fn cell(doc: &Doc, path: &str) -> Value {
    match lookup(doc, path) {
        None => Value::Text("\u{2014}".to_string()),
        Some(value) => scalar(value),
    }
}

fn scalar(value: &Doc) -> Value {
    match value {
        Doc::Null => Value::Null,
        Doc::Bool(b) => Value::Bool(*b),
        Doc::Number(n) => match (n.as_i64(), n.as_f64()) {
            (Some(i), _) => Value::Int(i),
            (None, Some(f)) => Value::Float(f),
            _ => Value::Text(n.to_string()),
        },
        Doc::String(s) => Value::Text(s.clone()),
        Doc::Array(items) => Value::Text(match items.len() {
            1 => "[1 item]".to_string(),
            n => format!("[{n} items]"),
        }),
        Doc::Object(map) => {
            // An extended-JSON wrapper reads as what it wraps.
            if map.len() == 1
                && let Some((key, inner)) = map.iter().next()
                && key.starts_with('$')
                && kubiq_db::doc::type_name(value) != "object"
            {
                return match inner {
                    Doc::Object(_) | Doc::Array(_) => Value::Text(inner.to_string()),
                    _ => scalar(inner),
                };
            }
            Value::Text("{\u{2026}}".to_string())
        }
    }
}

/// The grid's rows and columns: one column per field path (its type names as the column's type),
/// one row per document.
pub fn result_set(fields: &[FieldStat], docs: &[Doc]) -> ResultSet {
    let columns = fields
        .iter()
        .map(|field| ColumnMeta::new(DbKind::MongoDb, &field.path, &field.types.join(" | ")))
        .collect();
    let rows = docs
        .iter()
        .map(|doc| fields.iter().map(|field| cell(doc, &field.path)).collect())
        .collect();
    ResultSet {
        columns,
        rows,
        truncated: false,
    }
}

/// How many distinct sets of top-level keys `docs` have.
pub fn doc_shapes(docs: &[Doc]) -> usize {
    docs.iter()
        .filter_map(Doc::as_object)
        .map(|map| map.keys().cloned().collect::<Vec<_>>())
        .collect::<BTreeSet<_>>()
        .len()
}

/// A document folded onto one line, cut at [`MAX_LINE_CHARS`].
pub fn json_line(doc: &Doc) -> String {
    let text = doc.to_string();
    match text.char_indices().nth(MAX_LINE_CHARS) {
        Some((at, _)) => format!("{}\u{2026}", &text[..at]),
        None => text,
    }
}

/// A document, pretty-printed.
pub fn pretty(doc: &Doc) -> String {
    serde_json::to_string_pretty(doc).unwrap_or_default()
}

// ── The edits ───────────────────────────────────────────────────────

/// A document's id: `_id` (MongoDB), else `id` (Cosmos DB).
pub fn doc_id(doc: &Doc) -> Option<&Doc> {
    let map = doc.as_object()?;
    map.get("_id").or_else(|| map.get("id"))
}

/// The partition key value of a document: the value at `path` (`/tenantId`, `/a/b`). `None`
/// without a path, or when the document has no value there.
pub fn partition_value(doc: &Doc, path: Option<&str>) -> Option<Doc> {
    let path = path?.trim_start_matches('/');
    if path.is_empty() {
        return None;
    }
    let mut at = doc;
    for part in path.split('/') {
        at = at.as_object()?.get(part)?;
    }
    Some(at.clone())
}

/// The edited text of a document as a JSON object.
fn parse_doc(text: &str) -> Result<Doc, String> {
    match serde_json::from_str::<Doc>(text.trim()) {
        Ok(doc @ Doc::Object(_)) => Ok(doc),
        Ok(_) => Err("Document: not a JSON object".to_string()),
        Err(error) => Err(format!("Document: {error}")),
    }
}

/// Save an edited document: a replace by the original's id. The id cannot change, and the
/// partition key value comes from the edited document.
pub fn replace_edit(
    original: &Doc,
    edited: &str,
    partition_key: Option<&str>,
) -> Result<DocEdit, String> {
    let doc = parse_doc(edited)?;
    let id = doc_id(original)
        .cloned()
        .ok_or_else(|| "Document: the original has no _id or id".to_string())?;
    if doc_id(&doc) != Some(&id) {
        return Err("Document: the id cannot change. Insert a new document instead.".to_string());
    }
    Ok(DocEdit::Replace {
        id,
        partition: partition_value(&doc, partition_key),
        doc,
    })
}

/// Save a new document.
pub fn insert_edit(text: &str) -> Result<DocEdit, String> {
    Ok(DocEdit::Insert {
        doc: parse_doc(text)?,
    })
}

/// Delete a document by its id.
pub fn delete_edit(doc: &Doc, partition_key: Option<&str>) -> Result<DocEdit, String> {
    let id = doc_id(doc)
        .cloned()
        .ok_or_else(|| "Document: no _id or id to delete by".to_string())?;
    Ok(DocEdit::Delete {
        id,
        partition: partition_value(doc, partition_key),
    })
}

/// What the Insert editor starts with: the id field the store expects, empty.
pub fn insert_template(caps: DocCaps) -> String {
    match caps.sql {
        true => "{\n  \"id\": \"\"\n}".to_string(),
        false => "{\n  \n}".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tab(kind: DbKind) -> DbDocsTab {
        DbDocsTab::new(DbConnId::generate(), CollRef::new("shop", "orders"), kind)
    }

    fn page(docs: Vec<Doc>, has_more: bool, continuation: Option<&str>) -> Box<DocPage> {
        Box::new(DocPage {
            docs,
            has_more,
            continuation: continuation.map(str::to_string),
            charge: Some(2.5),
            elapsed_ms: 7,
        })
    }

    #[test]
    fn a_docs_key_reads_back_and_keeps_a_colon_in_the_collection() {
        let conn = DbConnId::generate();
        let coll = CollRef::new("shop", "logs:2024");
        let key = db_docs_key(conn, &coll);
        assert!(key.starts_with("dbdoc:"));
        assert_eq!(db_docs_from_key(&key), Some((conn, coll)));
        assert_eq!(db_docs_from_key("dbsql:01J0"), None);
        assert_eq!(db_docs_from_key(&format!("dbdoc:{conn}:shop:")), None);
        assert_eq!(super::super::db_tab_label(&key), "logs:2024");
    }

    #[test]
    fn the_modes_follow_the_driver() {
        let mongo = tab(DbKind::MongoDb);
        assert_eq!(mongo.mode, DocMode::Find);
        assert_eq!(
            DocMode::offered(mongo.caps),
            vec![DocMode::Find, DocMode::Aggregate]
        );
        let cosmos = tab(DbKind::Cosmos);
        assert_eq!(cosmos.mode, DocMode::Sql);
        assert_eq!(DocMode::offered(cosmos.caps), vec![DocMode::Sql]);
        assert!(insert_template(cosmos.caps).contains("\"id\""));
    }

    #[test]
    fn a_later_page_appends_and_a_stale_reply_is_dropped() {
        let mut tab = tab(DbKind::MongoDb);
        let first = DbQueryId::generate();
        tab.begin_run(first, RunKind::First, find_query("", "", "").unwrap());
        assert!(tab.is_running());
        // A reply for another run changes nothing.
        assert!(!tab.accept_page(
            DbQueryId::generate(),
            Ok(page(vec![json!({})], false, None))
        ));
        assert!(tab.docs.is_empty() && tab.is_running());
        assert!(tab.accept_page(
            first,
            Ok(page(vec![json!({"_id": 1}), json!({"_id": 2})], true, None))
        ));
        assert_eq!(tab.docs.len(), 2);
        assert!(tab.has_more);
        assert_eq!(tab.count_label(), "2+ documents");
        // MongoDB pages by count.
        assert_eq!(tab.next_page().skip, 2);
        let more = DbQueryId::generate();
        let shown = tab.shown.clone().unwrap();
        tab.begin_run(more, RunKind::More, shown);
        assert!(tab.accept_page(more, Ok(page(vec![json!({"_id": 3})], false, None))));
        assert_eq!(tab.docs.len(), 3);
        assert!(!tab.has_more);
        assert_eq!(tab.charge, Some(5.0), "the charge adds up over the pages");
        // The reply came already: a second copy is stale.
        assert!(!tab.accept_page(more, Ok(page(vec![], false, None))));
        // A new first page replaces the documents and drops the selection.
        tab.select(Some(1));
        let again = DbQueryId::generate();
        tab.begin_run(again, RunKind::First, find_query("", "", "").unwrap());
        assert!(tab.accept_page(again, Ok(page(vec![json!({"_id": 9})], false, None))));
        assert_eq!(tab.docs.len(), 1);
        assert_eq!(tab.selected, None);
        assert_eq!(tab.charge, Some(2.5));
    }

    #[test]
    fn a_cosmos_page_carries_its_continuation() {
        let mut tab = tab(DbKind::Cosmos);
        let first = DbQueryId::generate();
        tab.begin_run(first, RunKind::First, sql_query(""));
        assert!(tab.accept_page(first, Ok(page(vec![json!({"id": "a"})], true, Some("tok")))));
        assert_eq!(tab.next_page().continuation.as_deref(), Some("tok"));
        assert_eq!(
            tab.shown,
            Some(DocQuery::Sql {
                text: "SELECT * FROM c".into(),
                params: Default::default()
            })
        );
    }

    #[test]
    fn a_failed_page_says_why_and_a_password_retries() {
        let mut tab = tab(DbKind::MongoDb);
        let id = DbQueryId::generate();
        tab.begin_run(id, RunKind::First, find_query("", "", "").unwrap());
        let failure = DbFailure {
            kind: DbFailureKind::NeedsPassword,
            message: "password needed".into(),
            position: None,
        };
        assert!(tab.accept_page(id, Err(failure)));
        assert!(tab.retry);
        assert_eq!(tab.note, Some(DocsNote::error("password needed")));
        assert!(!tab.is_running());
    }

    #[test]
    fn an_edit_is_dirty_only_while_its_text_differs() {
        let mut tab = tab(DbKind::Cosmos);
        assert!(!tab.close_blocked());
        // No edit: a text change is the read-only view's, not an edit.
        assert!(!tab.note_edit_text("{}"));
        assert!(!tab.edit_dirty());
        tab.begin_edit(Editing::Insert, "{\n}".into());
        assert!(!tab.note_edit_text("{\n}"), "the same text is clean");
        assert!(tab.note_edit_text("{\"a\": 1}"));
        assert!(tab.edit_dirty() && tab.close_blocked());
        assert!(!tab.note_edit_text("{\"a\": 2}"), "still dirty: no change");
        assert!(tab.note_edit_text("{\n}"), "back to the original text");
        assert!(!tab.close_blocked());
        tab.note_edit_text("x");
        // Cancel, Save and a dropped edit all clean the tab.
        tab.editing = None;
        assert!(!tab.close_blocked());
        // A new edit starts clean.
        tab.begin_edit(Editing::Replace(0), "y".into());
        assert!(!tab.edit_dirty());
        tab.note_edit_text("z");
        let apply = DbQueryId::generate();
        tab.apply_request = Some(apply);
        assert_eq!(
            tab.accept_applied(apply, Ok(ApplyReport::default())),
            Some(true)
        );
        assert!(!tab.close_blocked());
    }

    #[test]
    fn an_explain_refuses_while_an_edit_is_unsaved() {
        let mut tab = tab(DbKind::MongoDb);
        tab.caps.explain = true;
        tab.begin_edit(Editing::Insert, "{}".into());
        tab.note_edit_text("{\"a\": 1}");
        assert!(!tab.begin_explain(DbQueryId::generate()));
        assert_eq!(tab.explain_request, None);
        assert_eq!(tab.note, Some(DocsNote::error(EDIT_HOLDS)));
        tab.editing = None;
        assert!(tab.begin_explain(DbQueryId::generate()));
    }

    #[test]
    fn a_first_page_keeps_an_unsaved_edit_and_an_edit_waits_for_one() {
        let mut tab = tab(DbKind::MongoDb);
        tab.docs = vec![json!({"_id": 1}), json!({"_id": 2})];
        tab.select(Some(1));
        assert!(tab.begin_edit(Editing::Replace(1), "{\"_id\": 2}".into()));
        tab.note_edit_text("{\"_id\": 2, \"b\": 1}");
        // A first page in flight (sent before the edit): it lands without wiping the edit, and
        // the edit follows its document to its new place.
        let run = DbQueryId::generate();
        tab.run = Some((run, RunKind::First));
        let new = vec![json!({"_id": 2}), json!({"_id": 3})];
        assert!(tab.accept_page(run, Ok(page(new, false, None))));
        assert!(tab.edit_dirty());
        assert_eq!(tab.editing, Some(Editing::Replace(0)));
        assert_eq!(tab.selected, Some(0));
        // Its document gone from the page: the edit stays, and Save finds nothing to replace.
        let run = DbQueryId::generate();
        tab.run = Some((run, RunKind::First));
        assert!(tab.accept_page(run, Ok(page(vec![json!({"_id": 9})], false, None))));
        assert!(tab.edit_dirty());
        assert_eq!(tab.selected, None);
        // A clean edit goes with the old page, as before.
        tab.editing = None;
        assert!(tab.begin_edit(Editing::Insert, "{}".into()));
        let run = DbQueryId::generate();
        tab.begin_run(run, RunKind::First, find_query("", "", "").unwrap());
        assert!(tab.accept_page(run, Ok(page(vec![], false, None))));
        assert_eq!(tab.editing, None);
        // No edit starts while a first page is on its way.
        let run = DbQueryId::generate();
        tab.begin_run(run, RunKind::First, find_query("", "", "").unwrap());
        assert!(!tab.begin_edit(Editing::Insert, "{}".into()));
        assert_eq!(tab.editing, None);
        tab.accept_page(run, Ok(page(vec![], false, None)));
        assert!(tab.begin_edit(Editing::Insert, "{}".into()));
    }

    #[test]
    fn the_schema_reply_and_the_apply_reply_check_their_ids() {
        let mut tab = tab(DbKind::MongoDb);
        let id = DbQueryId::generate();
        tab.schema_request = Some(id);
        let fields = vec![FieldStat {
            path: "_id".into(),
            types: vec!["objectId".into()],
            present: 1,
        }];
        assert!(!tab.accept_schema(DbQueryId::generate(), Ok(fields.clone())));
        assert!(tab.fields.is_empty());
        assert!(tab.accept_schema(id, Ok(fields.clone())));
        assert_eq!(tab.columns(), fields);
        let apply = DbQueryId::generate();
        tab.apply_request = Some(apply);
        tab.editing = Some(Editing::Insert);
        assert_eq!(
            tab.accept_applied(DbQueryId::generate(), Ok(ApplyReport::default())),
            None
        );
        let report = ApplyReport {
            inserted: 1,
            ..Default::default()
        };
        assert_eq!(tab.accept_applied(apply, Ok(report)), Some(true));
        assert_eq!(tab.editing, None);
        assert_eq!(tab.note, Some(DocsNote::info("Saved: 1 inserted.")));
    }

    #[test]
    fn the_columns_flatten_one_level_and_summarise_arrays_and_objects() {
        let docs = vec![
            json!({"_id": {"$oid": "6575a1"}, "status": "open", "total": 142.0,
                   "customer": {"name": "Rossi", "addr": {"city": "Roma"}}, "items": [1, 2, 3]}),
            json!({"_id": {"$oid": "6575a0"}, "status": "open", "total": 310,
                   "items": [1], "at": {"$date": "2024-01-01T00:00:00Z"}}),
        ];
        let fields = kubiq_db::doc::sample_fields(&docs);
        let set = result_set(&fields, &docs);
        let names: Vec<&str> = set.columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names[0], "_id");
        assert!(names.contains(&"customer.name"));
        assert!(names.contains(&"customer.addr"));
        let col = |name: &str| names.iter().position(|n| *n == name).unwrap();
        assert_eq!(set.rows[0][col("_id")], Value::Text("6575a1".into()));
        assert_eq!(set.rows[0][col("items")], Value::Text("[3 items]".into()));
        assert_eq!(set.rows[1][col("items")], Value::Text("[1 item]".into()));
        assert_eq!(
            set.rows[0][col("customer.addr")],
            Value::Text("{\u{2026}}".into())
        );
        assert_eq!(
            set.rows[0][col("customer.name")],
            Value::Text("Rossi".into())
        );
        assert_eq!(
            set.rows[1][col("customer.name")],
            Value::Text("\u{2014}".into())
        );
        assert_eq!(set.rows[1][col("total")], Value::Int(310));
        assert_eq!(set.rows[0][col("total")], Value::Float(142.0));
        assert_eq!(
            set.rows[1][col("at")],
            Value::Text("2024-01-01T00:00:00Z".into())
        );
        // The total is an int in one document and a double in the other.
        assert_eq!(set.columns[col("total")].native_type, "double | int");
        assert_eq!(doc_shapes(&docs), 2);
        assert_eq!(doc_shapes(&docs[..1]), 1);
    }

    #[test]
    fn query_inputs_are_parsed_and_errors_name_the_input() {
        assert_eq!(
            find_query("", "", "").unwrap(),
            DocQuery::Find {
                filter: json!({}),
                projection: None,
                sort: None
            }
        );
        let q = find_query(
            r#"{ "total": { "$gt": 100 }, "_id": {"$oid": "6575a1"} }"#,
            r#"{"name": 1}"#,
            r#"{"_id": -1}"#,
        )
        .unwrap();
        let DocQuery::Find { filter, sort, .. } = q else {
            panic!("a find");
        };
        assert_eq!(filter["total"]["$gt"], json!(100));
        assert_eq!(sort, Some(json!({"_id": -1})));
        assert!(
            find_query("{ status: 1 }", "", "")
                .unwrap_err()
                .starts_with("Filter:")
        );
        assert!(
            find_query("", "[1]", "")
                .unwrap_err()
                .starts_with("Projection: not a JSON object")
        );
        assert!(find_query("", "", "{").unwrap_err().starts_with("Sort:"));
        assert_eq!(parse_pipeline("").unwrap(), Vec::<Doc>::new());
        assert_eq!(
            parse_pipeline(r#"[{"$match": {}}, {"$limit": 5}]"#)
                .unwrap()
                .len(),
            2
        );
        assert!(
            parse_pipeline(r#"{"$match": {}}"#)
                .unwrap_err()
                .contains("not a JSON array")
        );
        assert!(
            parse_pipeline(r#"[{"$match": {}}, 3]"#)
                .unwrap_err()
                .contains("stage 2")
        );
        assert!(parse_pipeline("[").unwrap_err().starts_with("Pipeline:"));
    }

    #[test]
    fn edits_are_addressed_by_id_and_partition() {
        let original = json!({"id": "a1", "tenantId": "t1", "n": 1});
        let edit = replace_edit(
            &original,
            r#"{"id": "a1", "tenantId": "t1", "n": 2}"#,
            Some("/tenantId"),
        )
        .unwrap();
        assert_eq!(
            edit,
            DocEdit::Replace {
                id: json!("a1"),
                doc: json!({"id": "a1", "tenantId": "t1", "n": 2}),
                partition: Some(json!("t1")),
            }
        );
        assert!(
            replace_edit(&original, r#"{"id": "b2"}"#, None)
                .unwrap_err()
                .contains("cannot change")
        );
        assert!(
            replace_edit(&original, "[]", None)
                .unwrap_err()
                .contains("not a JSON object")
        );
        let mongo = json!({"_id": {"$oid": "65"}, "a": 1});
        assert_eq!(
            delete_edit(&mongo, None).unwrap(),
            DocEdit::Delete {
                id: json!({"$oid": "65"}),
                partition: None
            }
        );
        assert!(delete_edit(&json!({"a": 1}), None).is_err());
        assert_eq!(
            partition_value(&json!({"a": {"b": 5}}), Some("/a/b")),
            Some(json!(5))
        );
        assert_eq!(
            insert_edit(r#"{"a": 1}"#).unwrap(),
            DocEdit::Insert {
                doc: json!({"a": 1})
            }
        );
        assert_eq!(
            applied_words(ApplyReport::default()),
            "Saved. Nothing changed."
        );
    }

    #[test]
    fn a_selection_follows_and_an_explain_takes_the_lower_pane() {
        let mut tab = tab(DbKind::MongoDb);
        tab.docs = vec![json!({"_id": 1, "a": "x"})];
        tab.select(Some(0));
        assert!(tab.lower_text().contains("\"a\": \"x\""));
        tab.select(Some(5));
        assert_eq!(tab.selected, None, "out of range selects nothing");
        let id = DbQueryId::generate();
        tab.explain_request = Some(id);
        assert!(tab.accept_explained(id, Ok(Box::new(json!({"queryPlanner": {}})))));
        assert!(tab.lower_text().contains("queryPlanner"));
        assert!(!tab.read_only(false));
        tab.locked = true;
        assert!(tab.read_only(false) && !tab.can_edit(false));
        assert!(json_line(&json!({"s": "y".repeat(1000)})).ends_with('\u{2026}'));
    }
}
