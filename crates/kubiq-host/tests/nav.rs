//! The nav worker, against real files: no coordinator, just a `Job` and a `Mailbox` addressed at a
//! plain bus client. Every lookup runs twice — once with a symbol table (`full`) and once without
//! (`light` and `none`) — and both must give the same answer.

use std::fs;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use kubiq_host::index::symbols::Table;
use kubiq_host::nav::{self, Job, Request};
use kubiq_proto::bus::{self, To};
use kubiq_proto::ids::{NavId, PaneId};
use kubiq_proto::messages::Message;
use kubiq_proto::nav::{KindHint, NavHit, NavRole, NavTarget};
use tempfile::TempDir;

const PATIENCE: Duration = Duration::from_secs(10);

/// A small project in four languages.
fn project() -> TempDir {
    let dir = TempDir::new().unwrap();
    let files: &[(&str, &str)] = &[
        (
            "src/app/main.ts",
            "import { Dog } from '../zoo/dog';\n\
             function make() {}\n\
             const d: Dog = new Dog();\n\
             d.bark();\n\
             // bark at night\n",
        ),
        (
            "src/zoo/dog.ts",
            "export class Animal {\n  bark() {}\n}\n\
             export class Dog extends Animal {\n  run() {}\n}\n\
             export function make() {}\n",
        ),
        ("src/other/cat.ts", "export class Cat {\n  bark() {}\n}\n"),
        ("src/app/near.ts", "export function make() {}\n"),
        ("lib/far.js", "function make() {}\n"),
        (
            "lib/make.py",
            "def make():\n    pass\n\nclass Thing:\n    pass\n",
        ),
        ("lib/thing.py", "def Thing():\n    pass\n"),
        (
            "src/rs/shapes.rs",
            "struct Circle;\nimpl Circle {\n    fn area(&self) {}\n}\n\n\
             struct Square;\nimpl Square {\n    fn area(&self) {}\n}\n\n\
             trait Shape {\n    fn name(&self) {}\n}\nimpl Shape for Square {}\n\n\
             fn name() {}\n",
        ),
        ("README.md", "Call bark to make noise.\n"),
    ];
    for (rel, body) in files {
        let path = dir.path().join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, body).unwrap();
    }
    dir
}

/// The symbol table a project at `full` would keep.
fn table(root: &Path) -> Arc<RwLock<Table>> {
    let mut table = Table::default();
    for entry in ignore::WalkBuilder::new(root).build().flatten() {
        if !entry.file_type().is_some_and(|kind| kind.is_file()) {
            continue;
        }
        let rel = entry
            .path()
            .strip_prefix(root)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let body = fs::read_to_string(entry.path()).ok();
        table.put(&rel, body.as_deref());
    }
    Arc::new(RwLock::new(table))
}

fn job(root: &Path, full: bool, request: Request) -> (Job, bus::Client) {
    let (hub, host) = bus::hub();
    let client = hub.connect();
    let root = root.canonicalize().unwrap();
    let job = Job {
        pane_id: PaneId::generate(),
        nav_id: NavId::generate(),
        table: full.then(|| table(&root)),
        root,
        excludes: Vec::new(),
        index: None,
        cancel: Arc::new(AtomicBool::new(false)),
        reply_to: host.mailbox(To::Client(client.id())),
        request,
    };
    (job, client)
}

/// Run a definition lookup at both levels, check they agree, and answer `path:line` per candidate.
fn definitions(
    root: &Path,
    from: &str,
    name: &str,
    hint: KindHint,
    receiver: Option<&str>,
    qualifier: Option<&str>,
) -> Vec<String> {
    let mut answers = Vec::new();
    for full in [true, false] {
        let request = Request::Definition {
            path: from.to_string(),
            name: name.to_string(),
            kind_hint: hint,
            receiver: receiver.map(str::to_string),
            qualifier: qualifier.map(str::to_string),
        };
        let (job, client) = job(root, full, request);
        nav::run(&job);
        match client.from_host().recv_timeout(PATIENCE).unwrap() {
            Message::DefinitionsFound {
                pane_id,
                nav_id,
                candidates,
                partial,
            } => {
                assert_eq!((pane_id, nav_id), (job.pane_id, job.nav_id));
                assert!(!partial);
                answers.push(places(&candidates));
            }
            other => panic!("expected DefinitionsFound, got {other:?}"),
        }
    }
    assert_eq!(answers[0], answers[1], "the table and the search disagree");
    answers.remove(0)
}

fn places(targets: &[NavTarget]) -> Vec<String> {
    targets
        .iter()
        .map(|t| format!("{}:{}", t.path, t.line))
        .collect()
}

#[test]
fn candidates_rank_same_file_import_directory_family_rest() {
    let dir = project();
    let found = definitions(
        dir.path(),
        "src/app/main.ts",
        "make",
        KindHint::Call,
        None,
        None,
    );
    assert_eq!(
        found,
        vec![
            "src/app/main.ts:2",
            "src/zoo/dog.ts:7",
            "src/app/near.ts:1",
            "lib/far.js:1",
            "lib/make.py:1",
        ]
    );
}

#[test]
fn a_receiver_narrows_to_its_type_then_its_supertypes() {
    let dir = project();
    let all = definitions(
        dir.path(),
        "src/app/main.ts",
        "bark",
        KindHint::Call,
        None,
        None,
    );
    assert_eq!(all.len(), 2);
    let narrowed = definitions(
        dir.path(),
        "src/app/main.ts",
        "bark",
        KindHint::Call,
        Some("Dog"),
        None,
    );
    assert_eq!(narrowed, vec!["src/zoo/dog.ts:2"]);
    // An unknown receiver falls back to the name match.
    let unknown = definitions(
        dir.path(),
        "src/app/main.ts",
        "bark",
        KindHint::Call,
        Some("Nobody"),
        None,
    );
    assert_eq!(unknown.len(), 2);
}

#[test]
fn a_qualifier_and_a_trait_impl_narrow_rust_methods() {
    let dir = project();
    let from = "src/rs/shapes.rs";
    let area = definitions(
        dir.path(),
        from,
        "area",
        KindHint::Call,
        None,
        Some("Square"),
    );
    assert_eq!(area, vec!["src/rs/shapes.rs:8"]);
    // `Square` has no `name` of its own; `impl Shape for Square` makes `Shape` its supertype.
    let name = definitions(
        dir.path(),
        from,
        "name",
        KindHint::Call,
        Some("Square"),
        None,
    );
    assert_eq!(name, vec!["src/rs/shapes.rs:12"]);
}

#[test]
fn the_kind_hint_prefers_and_never_empties() {
    let dir = project();
    let from = "lib/make.py";
    let ty = definitions(dir.path(), from, "Thing", KindHint::Type, None, None);
    assert_eq!(ty, vec!["lib/make.py:4"]);
    let call = definitions(dir.path(), from, "Thing", KindHint::Call, None, None);
    assert_eq!(call, vec!["lib/thing.py:1"]);
    // No class named `make`: the type hint falls back to every `make`.
    let fallback = definitions(dir.path(), from, "make", KindHint::Type, None, None);
    assert_eq!(fallback.len(), 5);
}

/// Every hit of a references search, in order, and its `truncated`.
fn references(root: &Path, name: &str, text_matches: bool) -> (Vec<NavHit>, bool) {
    let request = Request::References {
        name: name.to_string(),
        text_matches,
    };
    let (job, client) = job(root, false, request);
    nav::run(&job);
    let mut hits = Vec::new();
    loop {
        match client.from_host().recv_timeout(PATIENCE).unwrap() {
            Message::ReferencesBatch { hits: batch, .. } => hits.extend(batch),
            Message::ReferencesFinished { truncated, .. } => return (hits, truncated),
            other => panic!("unexpected {other:?}"),
        }
    }
}

#[test]
fn references_are_classified_and_text_is_dropped_unless_asked() {
    let dir = project();
    let (hits, truncated) = references(dir.path(), "bark", false);
    assert!(!truncated);
    let seen: Vec<_> = hits
        .iter()
        .map(|h| (h.path.as_str(), h.line, h.role))
        .collect();
    assert_eq!(
        seen,
        vec![
            ("src/app/main.ts", 4, NavRole::Reference),
            ("src/other/cat.ts", 2, NavRole::Definition),
            ("src/zoo/dog.ts", 2, NavRole::Definition),
        ]
    );
    let call = &hits[0];
    assert_eq!(call.line_text, "d.bark();");
    assert_eq!(
        &call.line_text[call.col as usize..call.col as usize + 4],
        "bark"
    );
    assert_eq!(call.mark, (call.col, call.col + 4));

    let (all, _) = references(dir.path(), "bark", true);
    let text: Vec<_> = all
        .iter()
        .filter(|h| h.role == NavRole::Text)
        .map(|h| (h.path.as_str(), h.line))
        .collect();
    assert_eq!(text, vec![("README.md", 1), ("src/app/main.ts", 5)]);
}

#[test]
fn symbols_match_by_prefix_at_every_level() {
    let dir = project();
    for full in [true, false] {
        let request = Request::Symbols {
            query: "bar".to_string(),
        };
        let (job, client) = job(dir.path(), full, request);
        nav::run(&job);
        match client.from_host().recv_timeout(PATIENCE).unwrap() {
            Message::SymbolsListed { symbols, .. } => {
                let names: Vec<_> = symbols.iter().map(|s| s.name.as_str()).collect();
                assert_eq!(names, vec!["bark", "bark"], "full: {full}");
                assert_eq!(symbols[0].container.as_deref(), Some("Cat"));
            }
            other => panic!("expected SymbolsListed, got {other:?}"),
        }
    }
}

#[test]
fn a_cancelled_references_search_still_finishes() {
    let dir = project();
    let request = Request::References {
        name: "bark".to_string(),
        text_matches: false,
    };
    let (job, client) = job(dir.path(), false, request);
    job.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    nav::run(&job);
    match client.from_host().recv_timeout(PATIENCE).unwrap() {
        Message::ReferencesFinished { truncated, .. } => assert!(!truncated),
        other => panic!("expected ReferencesFinished, got {other:?}"),
    }
}

/// Every batch of a references search, and its `truncated`.
fn reference_batches(root: &Path, name: &str) -> (Vec<Vec<NavHit>>, bool) {
    let request = Request::References {
        name: name.to_string(),
        text_matches: false,
    };
    let (job, client) = job(root, false, request);
    nav::run(&job);
    let mut batches = Vec::new();
    loop {
        match client.from_host().recv_timeout(PATIENCE).unwrap() {
            Message::ReferencesBatch { hits, .. } => batches.push(hits),
            Message::ReferencesFinished { truncated, .. } => return (batches, truncated),
            other => panic!("unexpected {other:?}"),
        }
    }
}

#[test]
fn a_minified_line_travels_as_a_window_in_bounded_batches() {
    let dir = TempDir::new().unwrap();
    // One line, megabytes wide in spirit: many calls on it, and each hit carries a short window.
    let line = "x=bark();".repeat(900);
    fs::write(
        dir.path().join("min.js"),
        format!("function bark(){{}}\n{line}\n"),
    )
    .unwrap();
    let (batches, truncated) = reference_batches(dir.path(), "bark");
    assert!(!truncated);
    let hits: Vec<NavHit> = batches.iter().flatten().cloned().collect();
    assert_eq!(hits.len(), 901);
    // The file's hits do not all travel in one frame.
    assert!(batches.len() > 1);
    assert!(batches.iter().all(|batch| batch.len() <= nav::BATCH_HITS));
    for hit in &hits {
        assert!(hit.line_text.len() <= kubiq_proto::nav::HIT_LINE_BYTES);
        assert_eq!(
            &hit.line_text[hit.mark.0 as usize..hit.mark.1 as usize],
            "bark"
        );
    }
    // `col` stays the column in the file's line, where a jump goes.
    let last = hits.last().unwrap();
    assert_eq!(last.col as usize, line.rfind("bark").unwrap());
}

#[test]
fn truncated_is_set_only_when_an_occurrence_is_left_out() {
    let dir = TempDir::new().unwrap();
    let body = "bark();\n".repeat(nav::MAX_FILE_HITS);
    let files = nav::MAX_REFERENCES / nav::MAX_FILE_HITS;
    for at in 0..files {
        fs::write(dir.path().join(format!("f{at}.js")), &body).unwrap();
    }
    // Exactly the ceiling: nothing was dropped.
    let (batches, truncated) = reference_batches(dir.path(), "bark");
    assert_eq!(
        batches.iter().map(Vec::len).sum::<usize>(),
        nav::MAX_REFERENCES
    );
    assert!(!truncated);
    // One more occurrence past it is.
    fs::write(dir.path().join("z.js"), "bark();\n").unwrap();
    let (_, truncated) = reference_batches(dir.path(), "bark");
    assert!(truncated);
}

#[test]
fn one_file_answers_at_most_its_own_ceiling() {
    let dir = TempDir::new().unwrap();
    let body = "bark();\n".repeat(nav::MAX_FILE_HITS + 1);
    fs::write(dir.path().join("a.js"), body).unwrap();
    let (batches, truncated) = reference_batches(dir.path(), "bark");
    assert_eq!(
        batches.iter().map(Vec::len).sum::<usize>(),
        nav::MAX_FILE_HITS
    );
    assert!(truncated);
}

/// A full-text index over every file under `root`, as the `light` level keeps one.
fn text_index(root: &Path, home: &Path) -> kubiq_host::index::text::Reader {
    let mut text = kubiq_host::index::text::Text::open(home).unwrap();
    for entry in ignore::WalkBuilder::new(root).build().flatten() {
        if !entry.file_type().is_some_and(|kind| kind.is_file()) {
            continue;
        }
        let rel = kubiq_host::index::relative(root, entry.path());
        let body = fs::read_to_string(entry.path()).unwrap();
        text.put(&rel, Some(&body));
    }
    text.commit().unwrap();
    text.set_ready(true);
    text.reader()
}

#[test]
fn the_index_level_does_not_cut_candidates_before_the_whole_word_check() {
    let dir = TempDir::new().unwrap();
    // More files than content search's candidate ceiling hold `dogs`, and sort first. Only the
    // last file defines `dog` as a whole word.
    for at in 0..2_100 {
        fs::write(dir.path().join(format!("a{at:05}.rs")), "fn dogs() {}\n").unwrap();
    }
    fs::write(dir.path().join("z.rs"), "fn dog() {}\n").unwrap();
    let home = TempDir::new().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let reader = text_index(&root, home.path());
    let request = Request::Definition {
        path: "a00000.rs".to_string(),
        name: "dog".to_string(),
        kind_hint: KindHint::Any,
        receiver: None,
        qualifier: None,
    };
    let (mut job, client) = job(&root, false, request);
    job.index = Some(reader);
    nav::run(&job);
    match client.from_host().recv_timeout(PATIENCE).unwrap() {
        Message::DefinitionsFound {
            candidates,
            partial,
            ..
        } => {
            assert_eq!(places(&candidates), vec!["z.rs:1"]);
            assert!(!partial);
        }
        other => panic!("expected DefinitionsFound, got {other:?}"),
    }
}

#[test]
fn a_lookup_past_the_parse_ceiling_says_it_is_partial() {
    let dir = TempDir::new().unwrap();
    for at in 0..=nav::MAX_PARSED {
        fs::write(dir.path().join(format!("a{at:05}.rs")), "fn dog() {}\n").unwrap();
    }
    let request = Request::Symbols {
        query: "dog".to_string(),
    };
    let (job, client) = job(dir.path(), false, request);
    nav::run(&job);
    match client.from_host().recv_timeout(PATIENCE).unwrap() {
        Message::SymbolsListed {
            symbols, partial, ..
        } => {
            assert_eq!(symbols.len(), nav::MAX_SYMBOLS);
            assert!(partial);
        }
        other => panic!("expected SymbolsListed, got {other:?}"),
    }
}

#[test]
fn a_table_answer_never_names_a_file_that_is_gone() {
    let dir = project();
    let request = Request::Definition {
        path: "src/app/main.ts".to_string(),
        name: "Cat".to_string(),
        kind_hint: KindHint::Any,
        receiver: None,
        qualifier: None,
    };
    let (job, client) = job(dir.path(), true, request);
    // The table still holds it; the file is gone.
    fs::remove_file(dir.path().join("src/other/cat.ts")).unwrap();
    nav::run(&job);
    match client.from_host().recv_timeout(PATIENCE).unwrap() {
        Message::DefinitionsFound { candidates, .. } => assert!(candidates.is_empty()),
        other => panic!("expected DefinitionsFound, got {other:?}"),
    }
}

#[test]
fn a_php_variable_is_found_with_or_without_its_dollar() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("a.php"), "<?php\n$dog = 1;\necho $dog;\n").unwrap();
    let bare = references(dir.path(), "dog", false).0;
    let dollar = references(dir.path(), "$dog", false).0;
    assert_eq!(bare.len(), 2);
    assert_eq!(bare, dollar);
}

// ── the worker's completion signal ──────────────────────────────────

#[test]
fn the_worker_sets_the_flag_once_it_has_answered() {
    let dir = project();
    let workers = nav::Nav::start();
    for request in [
        Request::Symbols {
            query: "bar".to_string(),
        },
        Request::References {
            name: "bark".to_string(),
            text_matches: false,
        },
    ] {
        let (job, client) = job(dir.path(), false, request);
        let cancel = job.cancel.clone();
        workers.submit(job);
        loop {
            match client.from_host().recv_timeout(PATIENCE).unwrap() {
                Message::SymbolsListed { .. } | Message::ReferencesFinished { .. } => break,
                Message::ReferencesBatch { .. } => {}
                other => panic!("unexpected {other:?}"),
            }
        }
        // The coordinator reaps an entry whose flag is set, so a finished request must set it.
        let deadline = std::time::Instant::now() + PATIENCE;
        while !cancel.load(std::sync::atomic::Ordering::Relaxed) {
            assert!(
                std::time::Instant::now() < deadline,
                "the flag was never set"
            );
            std::thread::yield_now();
        }
    }
}

// ── the agents' tools (`kubiq-nav`) ─────────────────────────────────

mod agent_tools {
    use super::*;
    use kubiq_host::mcp::code_nav::answer;
    use kubiq_host::nav::Scope;
    use serde_json::{Value, json};

    fn scope(root: &Path, full: bool) -> Scope {
        let root = root.canonicalize().unwrap();
        Scope {
            table: full.then(|| table(&root)),
            root,
            excludes: Vec::new(),
            index: None,
        }
    }

    fn places(candidates: &Value) -> Vec<String> {
        candidates
            .as_array()
            .unwrap()
            .iter()
            .map(|c| format!("{}:{}", c["path"].as_str().unwrap(), c["line"]))
            .collect()
    }

    #[test]
    fn find_definition_answers_what_the_window_answers_at_every_level() {
        let dir = project();
        let window = definitions(
            dir.path(),
            "src/app/main.ts",
            "make",
            KindHint::Call,
            None,
            None,
        );
        for full in [true, false] {
            let found = answer(
                "find_definition",
                &json!({"name": "make", "path": "src/app/main.ts", "kind": "call"}),
                scope(dir.path(), full),
            )
            .unwrap();
            assert_eq!(places(&found["candidates"]), window, "full: {full}");
            assert_eq!(found["partial"], false);
            let first = &found["candidates"][0];
            assert_eq!(first["kind"], "function");
            assert_eq!(first["name"], "make");
            assert!(first["col"].is_u64());
        }
        // A receiver narrows as the window's does.
        let narrowed = answer(
            "find_definition",
            &json!({"name": "bark", "receiver": "Dog"}),
            scope(dir.path(), true),
        )
        .unwrap();
        assert_eq!(places(&narrowed["candidates"]), vec!["src/zoo/dog.ts:2"]);
        assert_eq!(narrowed["candidates"][0]["container"], "Animal");
    }

    #[test]
    fn find_references_groups_by_file_and_says_when_it_is_cut() {
        let dir = project();
        let found = answer(
            "find_references",
            &json!({"name": "bark"}),
            scope(dir.path(), false),
        )
        .unwrap();
        assert_eq!(found["total"], 3);
        assert_eq!(found["truncated"], false);
        let files = found["files"].as_array().unwrap();
        let paths: Vec<_> = files.iter().map(|f| f["path"].as_str().unwrap()).collect();
        assert_eq!(
            paths,
            vec!["src/app/main.ts", "src/other/cat.ts", "src/zoo/dog.ts"]
        );
        let call = &files[0]["hits"][0];
        assert_eq!(call["line"], 4);
        assert_eq!(call["line_text"], "d.bark();");
        assert_eq!(call["role"], "reference");
        assert_eq!(files[2]["hits"][0]["role"], "definition");

        let with_text = answer(
            "find_references",
            &json!({"name": "bark", "text_matches": true}),
            scope(dir.path(), false),
        )
        .unwrap();
        assert_eq!(with_text["total"], 5);

        let cut = answer(
            "find_references",
            &json!({"name": "bark", "limit": 1}),
            scope(dir.path(), false),
        )
        .unwrap();
        assert_eq!(cut["total"], 1);
        assert_eq!(cut["truncated"], true);
    }

    #[test]
    fn project_symbols_lists_matches_up_to_the_limit() {
        let dir = project();
        for full in [true, false] {
            let listed = answer(
                "project_symbols",
                &json!({"query": "bar"}),
                scope(dir.path(), full),
            )
            .unwrap();
            let names: Vec<_> = listed["symbols"]
                .as_array()
                .unwrap()
                .iter()
                .map(|s| s["name"].as_str().unwrap())
                .collect();
            assert_eq!(names, vec!["bark", "bark"], "full: {full}");
            assert_eq!(listed["symbols"][0]["kind"], "method");
            assert_eq!(listed["partial"], false);
        }
        let one = answer(
            "project_symbols",
            &json!({"query": "bar", "limit": 1}),
            scope(dir.path(), true),
        )
        .unwrap();
        assert_eq!(one["symbols"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn a_bad_call_is_refused_with_a_reason() {
        let dir = project();
        let refused = |tool: &str, arguments: Value| {
            answer(tool, &arguments, scope(dir.path(), false)).unwrap_err()
        };
        assert!(refused("find_definition", json!({})).contains("name is required"));
        assert!(refused("find_definition", json!({"name": "x", "kind": "y"})).contains("kind"));
        assert!(refused("find_references", json!({"name": "x", "limit": 0})).contains("limit"));
        assert!(refused("project_symbols", json!({"query": 3})).contains("query"));
        assert!(refused("grep", json!({})).contains("unknown tool"));
    }
}
