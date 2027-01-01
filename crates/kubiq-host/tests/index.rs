//! The index worker, against real files: no coordinator and no watcher, just jobs on its queue.
//!
//! What is asserted here is the worker's own behaviour — that a build fills, that a change lands,
//! that a truncated burst rebuilds, that a drop forgets. Whether a candidate becomes a *hit* is
//! `tests/search.rs`, because the index never produces one (`D75`).

use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use kubiq_host::index::{Index, Job};
use kubiq_proto::ids::ProjectId;
use tempfile::TempDir;

/// Long enough for a build over a handful of small files on a loaded machine.
const PATIENCE: Duration = Duration::from_secs(5);

/// A project with two files, one holding the needle.
fn project() -> TempDir {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("a.txt"), "needle\n").unwrap();
    fs::write(dir.path().join("b.txt"), "nothing here\n").unwrap();
    dir
}

/// Wait for the worker to publish a reader for `project_id`.
fn wait_for_reader(index: &Index, project_id: ProjectId) -> kubiq_host::index::text::Reader {
    let deadline = Instant::now() + PATIENCE;
    loop {
        if let Some(reader) = index.reader(project_id).filter(|reader| reader.ready()) {
            return reader;
        }
        assert!(Instant::now() < deadline, "the index was never built");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Wait until `needle` resolves to exactly `want`, or give up.
///
/// Polling rather than a signal: a commit is debounced on purpose, so the worker deliberately does
/// not answer the instant it is told something.
fn wait_for_candidates(reader: &kubiq_host::index::text::Reader, needle: &str, want: &[&str]) {
    let deadline = Instant::now() + PATIENCE;
    let mut last = Vec::new();
    loop {
        if let Ok(Some((mut paths, _))) = reader.candidates(needle) {
            paths.sort();
            if paths == want {
                return;
            }
            last = paths;
        }
        if Instant::now() >= deadline {
            panic!("expected candidates {want:?} for {needle:?}, last saw {last:?}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn build(index: &Index, project_id: ProjectId, root: &Path, home: &Path) {
    build_at(index, project_id, root, home, false);
}

/// [`build`], at `full` when `symbols` is set.
fn build_at(index: &Index, project_id: ProjectId, root: &Path, home: &Path, symbols: bool) {
    index.submit(Job::Build {
        project_id,
        root: root.to_path_buf(),
        home: home.to_path_buf(),
        excludes: Vec::new(),
        symbols,
    });
}

/// Wait until the project's symbol table holds exactly `want` definitions named `name`, by file.
fn wait_for_symbol(index: &Index, project_id: ProjectId, name: &str, want: &[&str]) {
    let deadline = Instant::now() + PATIENCE;
    let mut last = Vec::new();
    loop {
        if let Some(table) = index.symbols(project_id) {
            let found: Vec<String> = table
                .read()
                .unwrap()
                .named(name)
                .into_iter()
                .map(|(path, _)| path)
                .collect();
            if found == want {
                return;
            }
            last = found;
        }
        if Instant::now() >= deadline {
            panic!("expected {name:?} in {want:?}, last saw {last:?}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn full_keeps_a_symbol_table_that_follows_changes_and_the_level() {
    let dir = project();
    fs::write(dir.path().join("a.rs"), "fn alpha() {}\n").unwrap();
    let home = TempDir::new().unwrap();
    let index = Index::start();
    let project_id = ProjectId::generate();

    // `light` keeps no table.
    build(&index, project_id, dir.path(), home.path());
    wait_for_reader(&index, project_id);
    assert!(index.symbols(project_id).is_none());

    // Moving to `full` builds one beside the open index.
    build_at(&index, project_id, dir.path(), home.path(), true);
    wait_for_symbol(&index, project_id, "alpha", &["a.rs"]);

    // A change is parsed again: the old name goes and the new one comes.
    fs::write(dir.path().join("a.rs"), "fn beta() {}\n").unwrap();
    index.submit(Job::Changed {
        project_id,
        root: dir.path().to_path_buf(),
        paths: vec!["a.rs".to_string()],
        truncated: false,
    });
    wait_for_symbol(&index, project_id, "beta", &["a.rs"]);
    wait_for_symbol(&index, project_id, "alpha", &[]);

    // Back to `light` drops the table and keeps the full-text index.
    build_at(&index, project_id, dir.path(), home.path(), false);
    let deadline = Instant::now() + PATIENCE;
    while index.symbols(project_id).is_some() {
        assert!(Instant::now() < deadline, "the table was never dropped");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(index.reader(project_id).is_some());
}

#[test]
fn a_build_fills_the_index_and_publishes_a_reader() {
    let dir = project();
    let home = TempDir::new().unwrap();
    let index = Index::start();
    let project_id = ProjectId::generate();

    // Before the build there is no reader at all, which is what makes a search walk.
    assert!(index.reader(project_id).is_none());

    build(&index, project_id, dir.path(), home.path());
    let reader = wait_for_reader(&index, project_id);

    wait_for_candidates(&reader, "needle", &["a.txt"]);
}

#[test]
fn a_gitignored_file_is_never_indexed() {
    let dir = project();
    // `ignore` only honours `.gitignore` inside an actual repository.
    fs::create_dir(dir.path().join(".git")).unwrap();
    fs::write(dir.path().join(".gitignore"), "secret.txt\n").unwrap();
    fs::write(dir.path().join("secret.txt"), "needle\n").unwrap();

    let home = TempDir::new().unwrap();
    let index = Index::start();
    let project_id = ProjectId::generate();
    build(&index, project_id, dir.path(), home.path());
    let reader = wait_for_reader(&index, project_id);

    // The index runs the same walk content search does, so the two can never disagree about what
    // a project's files are.
    wait_for_candidates(&reader, "needle", &["a.txt"]);
}

#[test]
fn a_changed_file_is_reindexed_and_a_deleted_one_is_dropped() {
    let dir = project();
    let home = TempDir::new().unwrap();
    let index = Index::start();
    let project_id = ProjectId::generate();
    build(&index, project_id, dir.path(), home.path());
    let reader = wait_for_reader(&index, project_id);
    wait_for_candidates(&reader, "needle", &["a.txt"]);

    // A file that gains the needle is found once its change is reported.
    fs::write(dir.path().join("b.txt"), "needle too\n").unwrap();
    index.submit(Job::Changed {
        project_id,
        root: dir.path().to_path_buf(),
        paths: vec!["b.txt".to_string()],
        truncated: false,
    });
    wait_for_candidates(&reader, "needle", &["a.txt", "b.txt"]);

    // A file that goes away stops being a candidate — the same delete-then-add path.
    fs::remove_file(dir.path().join("a.txt")).unwrap();
    index.submit(Job::Changed {
        project_id,
        root: dir.path().to_path_buf(),
        paths: vec!["a.txt".to_string()],
        truncated: false,
    });
    wait_for_candidates(&reader, "needle", &["b.txt"]);
}

#[test]
fn a_truncated_burst_rebuilds_from_the_tree() {
    let dir = project();
    let home = TempDir::new().unwrap();
    let index = Index::start();
    let project_id = ProjectId::generate();
    build(&index, project_id, dir.path(), home.path());
    let reader = wait_for_reader(&index, project_id);
    wait_for_candidates(&reader, "needle", &["a.txt"]);

    // Changes the watcher could not name: it dropped the list and said so.
    fs::write(dir.path().join("c.txt"), "needle three\n").unwrap();
    fs::remove_file(dir.path().join("a.txt")).unwrap();
    index.submit(Job::Changed {
        project_id,
        root: dir.path().to_path_buf(),
        paths: Vec::new(),
        truncated: true,
    });

    // The rebuild reads the tree rather than the burst, so it sees both changes.
    wait_for_candidates(&reader, "needle", &["c.txt"]);
}

#[test]
fn a_dropped_project_has_no_reader() {
    let dir = project();
    let home = TempDir::new().unwrap();
    let index = Index::start();
    let project_id = ProjectId::generate();
    build(&index, project_id, dir.path(), home.path());
    wait_for_reader(&index, project_id);

    index.submit(Job::Drop(project_id));

    let deadline = Instant::now() + PATIENCE;
    while index.reader(project_id).is_some() {
        assert!(Instant::now() < deadline, "the reader was never withdrawn");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_change_for_a_project_with_no_index_is_ignored() {
    let dir = project();
    let index = Index::start();
    let project_id = ProjectId::generate();

    // No build was ever asked for. A watcher may still be reporting — a level of `none` keeps the
    // watch and drops the index — and that must not resurrect one.
    index.submit(Job::Changed {
        project_id,
        root: dir.path().to_path_buf(),
        paths: vec!["a.txt".to_string()],
        truncated: false,
    });

    std::thread::sleep(Duration::from_millis(200));
    assert!(index.reader(project_id).is_none());
}

#[test]
fn a_second_build_keeps_the_index_that_is_already_answering() {
    let dir = project();
    let home = TempDir::new().unwrap();
    let index = Index::start();
    let project_id = ProjectId::generate();

    build(&index, project_id, dir.path(), home.path());
    let reader = wait_for_reader(&index, project_id);
    wait_for_candidates(&reader, "needle", &["a.txt"]);

    // A second window opening the same project must not tear down an index mid-answer.
    build(&index, project_id, dir.path(), home.path());
    std::thread::sleep(Duration::from_millis(200));
    assert!(index.reader(project_id).is_some_and(|r| r.ready()));
    wait_for_candidates(&reader, "needle", &["a.txt"]);
}

// ── The level ───────────────────────────────────────────────────
//
// What a level decides is what is *kept*, not what is noticed: the watcher runs at every level,
// including `None`. These pin the transitions the coordinator drives.

#[test]
fn dropping_to_none_and_coming_back_rebuilds() {
    let dir = project();
    let home = TempDir::new().unwrap();
    let index = Index::start();
    let project_id = ProjectId::generate();

    build(&index, project_id, dir.path(), home.path());
    let reader = wait_for_reader(&index, project_id);
    wait_for_candidates(&reader, "needle", &["a.txt"]);

    // The user turns indexing off: what was kept is given back.
    index.submit(Job::Drop(project_id));
    let deadline = Instant::now() + PATIENCE;
    while index.reader(project_id).is_some() {
        assert!(Instant::now() < deadline, "the reader was never withdrawn");
        std::thread::sleep(Duration::from_millis(20));
    }

    // And on again. A build after a drop is a cold build, not a resurrection of the old handle.
    build(&index, project_id, dir.path(), home.path());
    let reader = wait_for_reader(&index, project_id);
    wait_for_candidates(&reader, "needle", &["a.txt"]);
}

#[test]
fn an_index_left_on_disk_does_not_keep_a_file_that_went_away() {
    let dir = project();
    let home = TempDir::new().unwrap();
    let project_id = ProjectId::generate();

    // A first session builds one and goes away.
    {
        let index = Index::start();
        build(&index, project_id, dir.path(), home.path());
        let reader = wait_for_reader(&index, project_id);
        wait_for_candidates(&reader, "needle", &["a.txt"]);
    }

    // The project changes while nothing is watching it.
    fs::remove_file(dir.path().join("a.txt")).unwrap();
    fs::write(dir.path().join("c.txt"), "needle now here\n").unwrap();

    // The next session must not answer with `a.txt`: nothing walks a file that is not there, so
    // an index that merely wrote over what it found would keep it forever as a candidate that
    // cannot exist.
    let index = Index::start();
    build(&index, project_id, dir.path(), home.path());
    let reader = wait_for_reader(&index, project_id);
    wait_for_candidates(&reader, "needle", &["c.txt"]);
}

fn changed(index: &Index, project_id: ProjectId, root: &Path, paths: &[&str]) {
    index.submit(Job::Changed {
        project_id,
        root: root.to_path_buf(),
        paths: paths.iter().map(|path| path.to_string()).collect(),
        truncated: false,
    });
}

#[test]
fn a_directory_that_goes_or_comes_is_followed_by_the_table() {
    let dir = project();
    fs::create_dir_all(dir.path().join("pets/deep")).unwrap();
    fs::write(dir.path().join("pets/dog.rs"), "fn bark() {}\n").unwrap();
    fs::write(dir.path().join("pets/deep/cat.rs"), "fn bark() {}\n").unwrap();
    let home = TempDir::new().unwrap();
    let index = Index::start();
    let project_id = ProjectId::generate();
    build_at(&index, project_id, dir.path(), home.path(), true);
    wait_for_symbol(
        &index,
        project_id,
        "bark",
        &["pets/deep/cat.rs", "pets/dog.rs"],
    );

    // The watcher names only the directory.
    fs::rename(dir.path().join("pets"), dir.path().join("zoo")).unwrap();
    changed(&index, project_id, dir.path(), &["pets", "zoo"]);
    wait_for_symbol(
        &index,
        project_id,
        "bark",
        &["zoo/deep/cat.rs", "zoo/dog.rs"],
    );

    fs::remove_dir_all(dir.path().join("zoo")).unwrap();
    changed(&index, project_id, dir.path(), &["zoo"]);
    wait_for_symbol(&index, project_id, "bark", &[]);
}

#[test]
fn a_change_the_build_would_skip_stays_out() {
    let dir = project();
    fs::create_dir(dir.path().join(".git")).unwrap();
    fs::create_dir_all(dir.path().join("src/gen")).unwrap();
    fs::create_dir_all(dir.path().join(".cache")).unwrap();
    fs::write(dir.path().join("src/.gitignore"), "gen/\n").unwrap();
    fs::write(dir.path().join("src/main.rs"), "fn keep() {}\n").unwrap();
    let home = TempDir::new().unwrap();
    let index = Index::start();
    let project_id = ProjectId::generate();
    build_at(&index, project_id, dir.path(), home.path(), true);
    wait_for_symbol(&index, project_id, "keep", &["src/main.rs"]);

    // The watcher reads only the root `.gitignore` and shows hidden files; the build skips both.
    fs::write(dir.path().join("src/gen/out.rs"), "fn skip() {}\n").unwrap();
    fs::write(dir.path().join(".cache/c.rs"), "fn skip() {}\n").unwrap();
    fs::write(
        dir.path().join("src/main.rs"),
        "fn keep() {}\nfn skip() {}\n",
    )
    .unwrap();
    changed(
        &index,
        project_id,
        dir.path(),
        &["src/gen/out.rs", ".cache/c.rs", "src/main.rs"],
    );
    wait_for_symbol(&index, project_id, "skip", &["src/main.rs"]);
}

/// Many bursts that lost their names, one after the other, are not as many rebuilds. This is the
/// only test of this file that reads the counter, and the other tests lose names at most once.
#[test]
fn lost_events_that_wait_are_one_rebuild() {
    let dir = project();
    for n in 0..500 {
        fs::write(dir.path().join(format!("n{n}.txt")), "filler text\n").unwrap();
    }
    let home = TempDir::new().unwrap();
    let index = Index::start();
    let project_id = ProjectId::generate();
    build(&index, project_id, dir.path(), home.path());
    let reader = wait_for_reader(&index, project_id);
    wait_for_candidates(&reader, "needle", &["a.txt"]);

    let before = kubiq_proto::vitals::INDEX_BUILDS.get();
    fs::write(dir.path().join("late.txt"), "needle late\n").unwrap();
    for _ in 0..200 {
        index.submit(Job::Changed {
            project_id,
            root: dir.path().to_path_buf(),
            paths: Vec::new(),
            truncated: true,
        });
    }
    wait_for_candidates(&reader, "needle", &["a.txt", "late.txt"]);
    let builds = kubiq_proto::vitals::INDEX_BUILDS.get() - before;
    // The other tests of this file run beside this one, and each builds once or twice.
    assert!(builds < 50, "200 lost bursts caused {builds} builds");
}
