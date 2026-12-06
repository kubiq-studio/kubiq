//! Code navigation across a project, as the window holds it: the occurrences of one name as they
//! stream in, the References panel that lists them, and the project symbols the navigator offers.
//!
//! Data and small mutators only. The requests go out and the replies come in through
//! `app/code_nav.rs`. Every list is keyed by the [`NavId`] the window minted for it, and a reply
//! that names another id is not this list's.

use kubiq_proto::ids::{NavId, ProjectId};
use kubiq_proto::nav::{NavHit, NavRole, NavTarget, SymbolKind};

/// The occurrences of one name across a project, in the order the host sent them.
#[derive(Clone, Debug)]
pub struct ProjectHits {
    pub nav_id: NavId,
    pub project: ProjectId,
    pub name: String,
    /// Whether the request asked for text matches too.
    pub text_matches: bool,
    pub hits: Vec<NavHit>,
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
            finished: false,
            truncated: false,
        }
    }

    /// The first `limit` hits in the order a list grouped by file draws them.
    pub fn shown(&self, limit: usize) -> Vec<&NavHit> {
        by_file(&self.hits, |_| true)
            .into_iter()
            .flat_map(|(_, list)| list)
            .take(limit)
            .collect()
    }

    /// How many hits have each role: definitions, references, text matches.
    pub fn counts(&self) -> (usize, usize, usize) {
        self.hits
            .iter()
            .fold((0, 0, 0), |(d, r, t), hit| match hit.role {
                NavRole::Definition => (d + 1, r, t),
                NavRole::Reference => (d, r + 1, t),
                NavRole::Text => (d, r, t + 1),
            })
    }
}

/// Hits grouped by file, the files in the order their first hit arrived, each file's hits in the
/// order given. Only the hits `keep` accepts.
pub fn by_file<'a>(
    hits: impl IntoIterator<Item = &'a NavHit>,
    keep: impl Fn(&NavHit) -> bool,
) -> Vec<(&'a str, Vec<&'a NavHit>)> {
    let mut groups: Vec<(&str, Vec<&NavHit>)> = Vec::new();
    for hit in hits.into_iter().filter(|hit| keep(hit)) {
        match groups.iter_mut().find(|(path, _)| *path == hit.path) {
            Some((_, list)) => list.push(hit),
            None => groups.push((hit.path.as_str(), vec![hit])),
        }
    }
    groups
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
}

impl Default for ReferencesState {
    fn default() -> Self {
        Self {
            query: None,
            show_definitions: true,
            show_references: true,
            show_text: false,
        }
    }
}

impl ReferencesState {
    /// Whether the filters draw a hit of this role.
    pub fn shows(&self, role: NavRole) -> bool {
        match role {
            NavRole::Definition => self.show_definitions,
            NavRole::Reference => self.show_references,
            NavRole::Text => self.show_text,
        }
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
}

/// The right-click menu of an outline row: the definition's name, and where the pointer went down.
#[derive(Clone, Debug)]
pub struct OutlineMenu {
    pub name: String,
    pub x: f32,
    pub y: f32,
}

/// The navigator's project symbols: the last query sent and what came back for it.
#[derive(Debug, Default)]
pub struct SymbolsState {
    /// The request in flight or answered last, and the project and query it was for.
    pub asked: Option<(NavId, ProjectId, String)>,
    pub symbols: Vec<NavTarget>,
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
    fn hits_group_by_file_in_arrival_order() {
        let hits = [
            hit("b.rs", 1, NavRole::Reference),
            hit("a.rs", 2, NavRole::Definition),
            hit("b.rs", 3, NavRole::Text),
        ];
        let all = by_file(&hits, |_| true);
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].0, "b.rs");
        assert_eq!(all[0].1.len(), 2);
        let state = ReferencesState::default();
        let shown = by_file(&hits, |h| state.shows(h.role));
        assert_eq!(shown[0].1.len(), 1, "text matches are off by default");
    }
}
