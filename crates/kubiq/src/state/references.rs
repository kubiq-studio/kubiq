//! Code navigation across a project, as the window holds it: the occurrences of one name as they
//! stream in, the References panel that lists them, and the project symbols the navigator offers.
//!
//! Data and small mutators only. The requests go out and the replies come in through
//! `app/code_nav.rs`. Every list is keyed by the [`NavId`] the window minted for it, and a reply
//! that names another id is not this list's.

use std::collections::HashMap;

use kubiq_proto::ids::{NavId, ProjectId};
use kubiq_proto::nav::{NavHit, NavRole, NavTarget, SymbolKind};

/// The index of a role in a `[usize; 3]` count: definitions, references, text matches.
fn slot(role: NavRole) -> usize {
    match role {
        NavRole::Definition => 0,
        NavRole::Reference => 1,
        NavRole::Text => 2,
    }
}

/// The hits of one file, as indices into [`ProjectHits::hits`], and how many have each role.
#[derive(Clone, Debug)]
pub struct FileHits {
    pub path: String,
    pub hits: Vec<usize>,
    pub counts: [usize; 3],
}

/// The occurrences of one name across a project, in the order the host sent them, grouped by file
/// as they arrive. The files are in the order their first hit arrived. A render reads the groups
/// and the counts, and never groups again.
#[derive(Clone, Debug)]
pub struct ProjectHits {
    pub nav_id: NavId,
    pub project: ProjectId,
    pub name: String,
    /// Whether the request asked for text matches too.
    pub text_matches: bool,
    hits: Vec<NavHit>,
    groups: Vec<FileHits>,
    group_of: HashMap<String, usize>,
    counts: [usize; 3],
    /// The file [`Self::shown`] draws first.
    lead: Option<String>,
    /// `ReferencesFinished` arrived.
    pub finished: bool,
    /// The host hit its occurrence ceiling.
    pub truncated: bool,
}

impl ProjectHits {
    pub fn new(nav_id: NavId, project: ProjectId, name: String, text_matches: bool) -> Self {
        Self {
            nav_id,
            project,
            name,
            text_matches,
            hits: Vec::new(),
            groups: Vec::new(),
            group_of: HashMap::new(),
            counts: [0; 3],
            lead: None,
            finished: false,
            truncated: false,
        }
    }

    /// Keep the hits of `path` first, whatever order they arrive in: the file the reader is in
    /// must not fall past the popover's limit. Called before the first batch.
    pub fn lead_with(&mut self, path: String) {
        self.lead = Some(path);
    }

    /// Add one batch. Each hit goes to its file's group.
    pub fn extend(&mut self, batch: impl IntoIterator<Item = NavHit>) {
        for hit in batch {
            let index = self.hits.len();
            let role = slot(hit.role);
            let group = match self.group_of.get(&hit.path) {
                Some(&group) => group,
                None => {
                    self.group_of.insert(hit.path.clone(), self.groups.len());
                    self.groups.push(FileHits {
                        path: hit.path.clone(),
                        hits: Vec::new(),
                        counts: [0; 3],
                    });
                    self.groups.len() - 1
                }
            };
            let file = &mut self.groups[group];
            file.hits.push(index);
            file.counts[role] += 1;
            self.counts[role] += 1;
            self.hits.push(hit);
        }
    }

    /// Every hit, in arrival order.
    pub fn hits(&self) -> &[NavHit] {
        &self.hits
    }

    /// The files, in the order their first hit arrived.
    pub fn groups(&self) -> &[FileHits] {
        &self.groups
    }

    /// The hit at an index a [`FileHits`] holds.
    pub fn hit(&self, index: usize) -> &NavHit {
        &self.hits[index]
    }

    pub fn len(&self) -> usize {
        self.hits.len()
    }

    pub fn is_empty(&self) -> bool {
        self.hits.is_empty()
    }

    /// The first `limit` hits in the order a list grouped by file draws them, the leading file
    /// first ([`Self::lead_with`]).
    pub fn shown(&self, limit: usize) -> impl Iterator<Item = &NavHit> {
        let leads = |group: &&FileHits| Some(&group.path) == self.lead.as_ref();
        self.groups
            .iter()
            .filter(leads)
            .chain(self.groups.iter().filter(move |group| !leads(group)))
            .flat_map(|group| group.hits.iter().map(|&index| &self.hits[index]))
            .take(limit)
    }

    /// How many hits have each role: definitions, references, text matches.
    pub fn counts(&self) -> (usize, usize, usize) {
        let [d, r, t] = self.counts;
        (d, r, t)
    }
}

/// The References panel: one query at a time, and which roles it shows.
#[derive(Debug)]
pub struct ReferencesState {
    /// The query on screen. `None` before the first one.
    pub query: Option<ProjectHits>,
    pub show_definitions: bool,
    pub show_references: bool,
    /// Off by default. Turning it on asks again with `text_matches`.
    pub show_text: bool,
    /// The path filter, lower case. A file whose path does not contain it is hidden. Empty shows
    /// every file.
    pub path_filter: String,
    /// The hit the last F4 or shift-F4 stopped on: path, line and column. The panel marks it.
    pub current: Option<(String, u32, u32)>,
    /// Set when `current` moved, so the next frame scrolls its row into view once.
    pub scroll_to_current: std::cell::Cell<bool>,
}

impl Default for ReferencesState {
    fn default() -> Self {
        Self {
            query: None,
            show_definitions: true,
            show_references: true,
            show_text: false,
            path_filter: String::new(),
            current: None,
            scroll_to_current: Default::default(),
        }
    }
}

impl ReferencesState {
    /// Whether the path filter lets this file through.
    pub fn shows_path(&self, path: &str) -> bool {
        self.path_filter.is_empty() || path.to_lowercase().contains(&self.path_filter)
    }

    /// Set the path filter from the field's text.
    pub fn set_path_filter(&mut self, text: &str) {
        self.path_filter = text.trim().to_lowercase();
    }

    /// How many hits of each role the role and path filters leave: definitions, references,
    /// text matches.
    pub fn counts(&self, query: &ProjectHits) -> (usize, usize, usize) {
        let mut sum = [0usize; 3];
        for group in query.groups().iter().filter(|g| self.shows_path(&g.path)) {
            for (total, n) in sum.iter_mut().zip(group.counts) {
                *total += n;
            }
        }
        (sum[0], sum[1], sum[2])
    }

    /// The hits the panel draws, in its order: by file, then by arrival, under every filter.
    /// At most `limit`, the panel's own ceiling.
    pub fn visible<'a>(
        &'a self,
        query: &'a ProjectHits,
        limit: usize,
    ) -> impl Iterator<Item = &'a NavHit> {
        query
            .groups()
            .iter()
            .filter(|group| self.shows_path(&group.path))
            .flat_map(|group| group.hits.iter().map(|&index| query.hit(index)))
            .filter(|hit| self.shows(hit.role))
            .take(limit)
    }

    /// The hit one step from the current one in the visible order, wrapping at the ends. With no
    /// current hit, or one the filters hide, the first (forward) or the last (back). `None` when
    /// nothing is visible.
    pub fn step(&self, forward: bool, limit: usize) -> Option<&NavHit> {
        let query = self.query.as_ref()?;
        let hits: Vec<&NavHit> = self.visible(query, limit).collect();
        let at = self.current.as_ref().and_then(|(path, line, col)| {
            hits.iter()
                .position(|h| h.path == *path && h.line == *line && h.col == *col)
        });
        let next = match (at, forward) {
            (Some(i), true) => (i + 1) % hits.len(),
            (Some(i), false) => (i + hits.len() - 1) % hits.len(),
            (None, true) => 0,
            (None, false) => hits.len().checked_sub(1)?,
        };
        hits.get(next).copied()
    }

    /// Whether the filters draw a hit of this role.
    pub fn shows(&self, role: NavRole) -> bool {
        match role {
            NavRole::Definition => self.show_definitions,
            NavRole::Reference => self.show_references,
            NavRole::Text => self.show_text,
        }
    }

    /// How many hits of `file` the filters draw.
    pub fn shown_in(&self, file: &FileHits) -> usize {
        if !self.shows_path(&file.path) {
            return 0;
        }
        [NavRole::Definition, NavRole::Reference, NavRole::Text]
            .into_iter()
            .filter(|role| self.shows(*role))
            .map(|role| file.counts[slot(role)])
            .sum()
    }

    /// The query this reply belongs to, when it is the one on screen.
    pub fn live(&mut self, nav_id: NavId) -> Option<&mut ProjectHits> {
        self.query.as_mut().filter(|query| query.nav_id == nav_id)
    }
}

/// A go to definition the buffer could not answer, waiting on the host's `DefinitionsFound`.
#[derive(Clone, Debug)]
pub struct PendingDefinition {
    pub nav_id: NavId,
    pub project: ProjectId,
    /// The tab the gesture was made in.
    pub key: String,
    pub name: String,
    /// The name, as a byte range of the buffer. The candidates popover hangs below it.
    pub word: std::ops::Range<usize>,
    /// The caret when the request went out. An answer that finds it moved is dropped.
    pub caret: usize,
}

/// The right-click menu of an outline row: the definition's name, and where the pointer went down.
#[derive(Clone, Debug)]
pub struct OutlineMenu {
    pub name: String,
    pub x: f32,
    pub y: f32,
}

/// The navigator's project symbols: the request in flight, and the last answer with the query it
/// answers.
#[derive(Debug, Default)]
pub struct SymbolsState {
    /// The request in flight, and the project and query it is for.
    pub asked: Option<(NavId, ProjectId, String)>,
    /// The project and query [`Self::symbols`] answers.
    pub answered: Option<(ProjectId, String)>,
    pub symbols: Vec<NavTarget>,
    /// Bumped on every keystroke and on close. A debounced ask that finds it changed is dropped.
    pub generation: u64,
}

impl SymbolsState {
    /// The answer for `query` in `project`, and nothing for any other query.
    pub fn for_query(&self, project: ProjectId, query: &str) -> &[NavTarget] {
        match &self.answered {
            Some((p, q)) if *p == project && q == query => &self.symbols,
            _ => &[],
        }
    }
}

/// The one or two characters drawn beside a definition. The code engine's sigils, for the wire's
/// copy of its kinds.
pub fn sigil(kind: SymbolKind) -> &'static str {
    let kind = match kind {
        SymbolKind::Function => kubiq_code::DefKind::Function,
        SymbolKind::Method => kubiq_code::DefKind::Method,
        SymbolKind::Class => kubiq_code::DefKind::Class,
        SymbolKind::Interface => kubiq_code::DefKind::Interface,
        SymbolKind::Type => kubiq_code::DefKind::Type,
        SymbolKind::Module => kubiq_code::DefKind::Module,
        SymbolKind::Constant => kubiq_code::DefKind::Constant,
        SymbolKind::Macro => kubiq_code::DefKind::Macro,
        SymbolKind::Property => kubiq_code::DefKind::Property,
        SymbolKind::Heading => kubiq_code::DefKind::Heading,
        SymbolKind::Other => kubiq_code::DefKind::Other,
    };
    kind.sigil()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(path: &str, line: u32, role: NavRole) -> NavHit {
        NavHit {
            path: path.to_string(),
            line,
            col: 0,
            range: (0, 1),
            line_text: "x".to_string(),
            mark: (0, 1),
            role,
        }
    }

    #[test]
    fn step_walks_the_visible_hits_and_wraps() {
        let mut list = ProjectHits::new(NavId::generate(), ProjectId::generate(), "x".into(), true);
        list.extend([
            hit("src/b.rs", 1, NavRole::Reference),
            hit("tests/a.rs", 2, NavRole::Reference),
            hit("src/b.rs", 3, NavRole::Reference),
        ]);
        let mut state = ReferencesState {
            query: Some(list),
            ..Default::default()
        };
        let walk = |state: &mut ReferencesState, forward: bool| {
            let hit = state.step(forward, 100).map(|h| (h.path.clone(), h.line));
            state.current = hit.as_ref().map(|(p, l)| (p.clone(), *l, 0));
            hit
        };
        assert_eq!(walk(&mut state, true), Some(("src/b.rs".into(), 1)));
        assert_eq!(walk(&mut state, true), Some(("src/b.rs".into(), 3)));
        assert_eq!(walk(&mut state, true), Some(("tests/a.rs".into(), 2)));
        assert_eq!(
            walk(&mut state, true),
            Some(("src/b.rs".into(), 1)),
            "wraps"
        );
        assert_eq!(walk(&mut state, false), Some(("tests/a.rs".into(), 2)));
        state.set_path_filter(" SRC ");
        assert_eq!(walk(&mut state, true), Some(("src/b.rs".into(), 1)));
        assert_eq!(state.counts(state.query.as_ref().unwrap()), (0, 2, 0));
        state.set_path_filter("nothing");
        assert_eq!(walk(&mut state, true), None);
    }

    #[test]
    fn hits_group_by_file_in_arrival_order() {
        let mut list = ProjectHits::new(NavId::generate(), ProjectId::generate(), "x".into(), true);
        list.extend([
            hit("b.rs", 1, NavRole::Reference),
            hit("a.rs", 2, NavRole::Definition),
        ]);
        list.extend([hit("b.rs", 3, NavRole::Text)]);
        let all = list.groups();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].path, "b.rs");
        assert_eq!(all[0].hits, vec![0, 2]);
        assert_eq!(list.counts(), (1, 1, 1));
        let lines: Vec<u32> = list.shown(10).map(|h| h.line).collect();
        assert_eq!(lines, vec![1, 3, 2]);
        let mut led = list.clone();
        led.lead_with("a.rs".into());
        let lines: Vec<u32> = led.shown(2).map(|h| h.line).collect();
        assert_eq!(lines, vec![2, 1], "the reader's own file comes first");
        let state = ReferencesState::default();
        assert_eq!(
            state.shown_in(&all[0]),
            1,
            "text matches are off by default"
        );
    }
}
