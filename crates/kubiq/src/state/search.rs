//! The search panel's state: the query, its options, and the results so far.

use kubiq_proto::ids::{ProjectId, SearchId};
use kubiq_proto::search::{LineHit, SearchError};

/// One project's search state, owned by [`crate::app::OpenProject`].
///
/// The query field is the window's, one entity in [`crate::app::AppState`]. The text in it is the
/// project's, so a switch writes this `text` into the field.
#[derive(Default)]
pub struct SearchState {
    /// What the query field holds for this project.
    pub text: String,
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub regex: bool,
    /// The in-flight search, if any.
    pub active: Option<ActiveSearch>,
    /// Results grouped by file, in arrival order.
    pub results: Vec<FileResult>,
    /// How many files the walker has seen.
    pub files_seen: usize,
    /// Total hits across all files.
    pub total_hits: usize,
    /// Whether any ceiling was hit.
    pub truncated: bool,
    /// Whether the search is done.
    pub finished: bool,
    /// The error that stopped the search, if any.
    pub error: Option<SearchError>,
}

/// The search currently in flight.
pub struct ActiveSearch {
    pub search_id: SearchId,
    pub project_id: ProjectId,
}

/// One file's results, accumulated from batches.
pub struct FileResult {
    pub rel_path: String,
    pub hits: Vec<LineHit>,
    pub truncated: bool,
}

impl SearchState {
    /// Clear results and reset for a new search. The text and the options stay.
    pub fn reset(&mut self) {
        self.active = None;
        self.results.clear();
        self.files_seen = 0;
        self.total_hits = 0;
        self.truncated = false;
        self.finished = false;
        self.error = None;
    }
}
