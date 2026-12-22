//! Cross-source quick-open (`inbox-unified-explorer` §8.3): what the explorer's filter finds when
//! it searches more than the project files.
//!
//! **A prefix chooses the sources.** `f:` searches files, `k:` KB documents, `t:` tables, `a:` API
//! requests, `q:`
//! query store files, and `*` every source. With no prefix the filter searches the sources the
//! explorer draws. The Explorer lens is the exception: there it searches the project files alone
//! (`AppState::quick_scope`). When the scope is the project files alone, the filter stays the tree
//! filter it always was. Every other scope draws a flat list of hits in place of the sections.
//!
//! **Only what the window holds is searched.** The file tree, the KB trees and the database tree
//! are what the explorer has listed so far. The query store is the listing the host sent. Nothing
//! here asks the host for more.
//!
//! The functions are free and name no window, so the rules are tested without one.

use kubiq_proto::ids::DbConnId;

use crate::state::kb::KbDocKey;
use crate::state::node::RootKind;

/// How many hits one source offers. Enough to find the one meant. A longer query narrows it.
pub const SOURCE_MAX: usize = 50;

/// What the typed text asks for: which sources, and the text to match in them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scope {
    pub roots: Vec<RootKind>,
    pub needle: String,
    /// Whether the text started with a prefix.
    pub prefixed: bool,
}

impl Scope {
    /// Whether the scope draws a flat list of hits rather than the filtered file tree: any prefix,
    /// or a scope wider than the project files.
    pub fn is_cross_source(&self) -> bool {
        self.prefixed || self.roots != [RootKind::Files]
    }
}

/// Read the filter's text. `shown` is the roots the explorer draws, which a text with no prefix
/// searches.
pub fn scope(text: &str, shown: &[RootKind]) -> Scope {
    let text = text.trim_start();
    let prefixed = |roots: Vec<RootKind>, rest: &str| Scope {
        roots,
        needle: rest.trim().to_string(),
        prefixed: true,
    };
    if let Some(rest) = text.strip_prefix('*') {
        return prefixed(RootKind::ALL.to_vec(), rest);
    }
    for (prefix, root) in [
        ("f:", RootKind::Files),
        ("k:", RootKind::Kb),
        ("t:", RootKind::Data),
        ("q:", RootKind::Queries),
        ("a:", RootKind::Apis),
    ] {
        if let Some(rest) = text.strip_prefix(prefix) {
            return prefixed(vec![root], rest);
        }
    }
    Scope {
        roots: shown.to_vec(),
        needle: text.trim().to_string(),
        prefixed: false,
    }
}

/// What a hit opens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// A project file or folder, by its `rel_path`.
    File { path: String, is_dir: bool },
    /// A KB document.
    Doc(KbDocKey),
    /// A table or a view: the database tree's node id under its connection.
    Table { conn: DbConnId, id: String },
    /// A file of the query store, by its path in the store.
    Query(String),
    /// A request of an API source.
    Api(kubiq_proto::api::ApiFile),
}

/// One line of the hit list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub root: RootKind,
    pub label: String,
    /// Where the hit lives: its folder, its source, its schema.
    pub detail: String,
    pub target: Target,
}

/// A table or a view the database tree has listed.
#[derive(Clone, Debug)]
pub struct TableEntry {
    pub conn: DbConnId,
    pub id: String,
    pub name: String,
    /// The connection, database and schema it sits in, as the hit's detail.
    pub place: String,
}

/// A KB document the KB tree has listed.
#[derive(Clone, Debug)]
pub struct DocEntry {
    pub key: KbDocKey,
    pub source: String,
}

/// Every source's candidates, as the window holds them.
#[derive(Clone, Debug, Default)]
pub struct Candidates {
    /// Name, path and whether it is a folder: the file tree's rows for the needle.
    pub files: Vec<(String, String, bool)>,
    pub docs: Vec<DocEntry>,
    pub tables: Vec<TableEntry>,
    pub queries: Vec<String>,
    pub requests: Vec<ApiEntry>,
}

/// A request that an API source has listed.
#[derive(Clone, Debug)]
pub struct ApiEntry {
    pub file: kubiq_proto::api::ApiFile,
    /// The method and the name, `POST Create order`.
    pub name: String,
    /// The source and the folder it sits in, as the hit's detail.
    pub place: String,
}

/// The hits for a scope, source by source in the explorer's order. A needle shorter than `min`
/// finds nothing, as the tree filter does.
pub fn hits(scope: &Scope, candidates: &Candidates, min: usize) -> Vec<Hit> {
    let needle = scope.needle.to_lowercase();
    if needle.chars().count() < min {
        return Vec::new();
    }
    let matches = |text: &str| text.to_lowercase().contains(&needle);
    let mut out = Vec::new();
    for root in RootKind::ALL {
        if !scope.roots.contains(&root) {
            continue;
        }
        let found: Vec<Hit> = match root {
            RootKind::Files => candidates
                .files
                .iter()
                .filter(|(name, _, _)| matches(name))
                .map(|(name, path, is_dir)| Hit {
                    root,
                    label: name.clone(),
                    detail: parent(path),
                    target: Target::File {
                        path: path.clone(),
                        is_dir: *is_dir,
                    },
                })
                .take(SOURCE_MAX)
                .collect(),
            RootKind::Kb => candidates
                .docs
                .iter()
                .filter(|doc| matches(&doc.key.path))
                .map(|doc| Hit {
                    root,
                    label: doc.key.name().to_string(),
                    detail: join(&doc.source, &parent(&doc.key.path)),
                    target: Target::Doc(doc.key.clone()),
                })
                .take(SOURCE_MAX)
                .collect(),
            RootKind::Data => candidates
                .tables
                .iter()
                .filter(|table| matches(&table.name))
                .map(|table| Hit {
                    root,
                    label: table.name.clone(),
                    detail: table.place.clone(),
                    target: Target::Table {
                        conn: table.conn,
                        id: table.id.clone(),
                    },
                })
                .take(SOURCE_MAX)
                .collect(),
            RootKind::Queries => candidates
                .queries
                .iter()
                .filter(|path| matches(path))
                .map(|path| Hit {
                    root,
                    label: path.rsplit('/').next().unwrap_or(path).to_string(),
                    detail: join("Queries", &parent(path)),
                    target: Target::Query(path.clone()),
                })
                .take(SOURCE_MAX)
                .collect(),
            // The stores are listed on demand, so nothing of them is known to search.
            RootKind::Storage => Vec::new(),
            RootKind::Apis => candidates
                .requests
                .iter()
                .filter(|entry| matches(&entry.name))
                .map(|entry| Hit {
                    root,
                    label: entry.name.clone(),
                    detail: entry.place.clone(),
                    target: Target::Api(entry.file.clone()),
                })
                .take(SOURCE_MAX)
                .collect(),
        };
        out.extend(found);
    }
    out
}

/// The folder a path sits in. Empty at the top level.
fn parent(path: &str) -> String {
    path.rsplit_once('/')
        .map(|(up, _)| up.to_string())
        .unwrap_or_default()
}

fn join(head: &str, tail: &str) -> String {
    match tail.is_empty() {
        true => head.to_string(),
        false => format!("{head}/{tail}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kubiq_proto::ids::KbSourceId;

    const LENS_ALL: &[RootKind] = &RootKind::ALL;

    #[test]
    fn a_prefix_chooses_the_source() {
        let shown = [RootKind::Files];
        for (text, root) in [
            ("f:main", RootKind::Files),
            ("k:main", RootKind::Kb),
            ("t: main", RootKind::Data),
            ("q:main", RootKind::Queries),
        ] {
            let scope = scope(text, &shown);
            assert_eq!(scope.roots, vec![root], "{text}");
            assert_eq!(scope.needle, "main", "{text}");
            assert!(scope.is_cross_source(), "{text}");
        }
        let every = scope("*main", &shown);
        assert_eq!(every.roots, RootKind::ALL.to_vec());
        assert_eq!(every.needle, "main");
    }

    #[test]
    fn no_prefix_searches_what_the_explorer_draws() {
        let files = scope("main", &[RootKind::Files]);
        assert_eq!(files.roots, vec![RootKind::Files]);
        assert!(
            !files.is_cross_source(),
            "the files alone keep the tree filter"
        );
        let kb = scope("main", &[RootKind::Files, RootKind::Kb]);
        assert_eq!(kb.roots, vec![RootKind::Files, RootKind::Kb]);
        assert!(kb.is_cross_source());
        // A colon later in the text is not a prefix.
        assert!(!scope("src/k:x", &[RootKind::Files]).prefixed);
    }

    fn candidates() -> Candidates {
        let source = KbSourceId::generate();
        Candidates {
            files: vec![
                ("orders.rs".into(), "src/orders.rs".into(), false),
                ("src".into(), "src".into(), true),
            ],
            docs: vec![DocEntry {
                key: KbDocKey::new(source, "guide/orders.md"),
                source: "handbook".into(),
            }],
            tables: vec![TableEntry {
                conn: DbConnId::generate(),
                id: "c/d:shop/s:public/g:Tables/o:orders".into(),
                name: "orders".into(),
                place: "main/shop/public".into(),
            }],
            queries: vec!["reports/orders.sql".into(), "other.sql".into()],
            requests: Vec::new(),
        }
    }

    #[test]
    fn hits_come_source_by_source_in_the_scope() {
        let all = hits(&scope("orders", LENS_ALL), &candidates(), 3);
        let roots: Vec<RootKind> = all.iter().map(|hit| hit.root).collect();
        assert_eq!(
            roots,
            [
                RootKind::Files,
                RootKind::Kb,
                RootKind::Data,
                RootKind::Queries
            ]
        );
        assert_eq!(all[1].detail, "handbook/guide");
        assert_eq!(all[2].detail, "main/shop/public");
        assert_eq!(all[3].target, Target::Query("reports/orders.sql".into()));

        let tables = hits(&scope("t:ord", LENS_ALL), &candidates(), 3);
        assert_eq!(tables.len(), 1);
        assert!(matches!(tables[0].target, Target::Table { .. }));

        let kb_lens = hits(
            &scope("orders", &[RootKind::Files, RootKind::Kb]),
            &candidates(),
            3,
        );
        assert_eq!(kb_lens.len(), 2, "the lens's sources only");
    }

    #[test]
    fn a_short_needle_finds_nothing() {
        assert!(hits(&scope("k:or", LENS_ALL), &candidates(), 3).is_empty());
    }
}
