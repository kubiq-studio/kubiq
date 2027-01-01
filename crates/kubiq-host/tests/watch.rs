//! The filesystem watch, against real files: no coordinator, no project record, just a `Job` and a
//! `Mailbox` addressed at a plain bus client.

use std::fs;
use std::time::{Duration, Instant};

use kubiq_host::watch;
use kubiq_proto::bus::{self, To};
use kubiq_proto::ids::ProjectId;
use kubiq_proto::messages::Message;
use tempfile::TempDir;

/// Generous: a platform watcher's first event can lag the write by a lot on a loaded machine.
const PATIENCE: Duration = Duration::from_secs(5);

#[test]
fn a_new_file_is_reported_and_an_ignored_one_is_not() {
    let dir = TempDir::new().unwrap();
    // Production roots are canonical (`ProjectRecord.path`); a temp dir is not on macOS, where
    // `/var` resolves to `/private/var` and every event path would fail to strip the prefix.
    let root = dir.path().canonicalize().unwrap();
    fs::write(root.join(".gitignore"), "secret.txt\n").unwrap();

    let (hub, host) = bus::hub();
    let client = hub.connect();
    let project_id = ProjectId::generate();
    let _watcher = watch::start(watch::Job {
        project_id,
        root: root.clone(),
        excludes: Vec::new(),
        index: None,
        reply_to: host.mailbox(To::Client(client.id())),
    })
    .expect("the watch to start");

    fs::write(root.join("secret.txt"), "no").unwrap();
    fs::write(root.join("seen.txt"), "yes").unwrap();

    // Keep reading until the file we expect is named — the ignored write may have produced its own
    // (empty-`changed`) flush first, but must never appear in one.
    let deadline = Instant::now() + PATIENCE;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match client
            .from_host()
            .recv_timeout(left)
            .expect("the watcher to name the changed file")
        {
            Message::ProjectFilesChanged {
                project_id: named,
                changed,
                ..
            } => {
                assert_eq!(named, project_id);
                assert!(
                    !changed.iter().any(|path| path == "secret.txt"),
                    "a .gitignore'd file must not be reported: {changed:?}"
                );
                if changed.iter().any(|path| path == "seen.txt") {
                    return;
                }
            }
            other => panic!("unexpected message from the watcher: {other:?}"),
        }
    }
}

// ── The index feed ──────────────────────────────────────────────
//
// The watcher is the only thing that sees a change while a project is open, and the coordinator
// never sees `ProjectFilesChanged` at all, so the index has to be fed from here. These pin the
// feed itself; what the index does with a batch is `tests/index.rs`.

/// A change reaches the index as well as the interface, in the same flush.
#[test]
fn a_change_is_told_to_the_index_too() {
    let dir = TempDir::new().unwrap();
    let root = dir.path().canonicalize().unwrap();

    let (hub, host) = bus::hub();
    let client = hub.connect();
    let project_id = ProjectId::generate();
    let (to_index, at_index) = flume::unbounded();

    let _watcher = watch::start(watch::Job {
        project_id,
        root: root.clone(),
        excludes: Vec::new(),
        index: Some(to_index),
        reply_to: host.mailbox(To::Client(client.id())),
    })
    .expect("the watch to start");

    fs::write(root.join("seen.txt"), "hello").unwrap();

    let deadline = Instant::now() + PATIENCE;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let job = at_index
            .recv_timeout(left)
            .expect("the index to be told about the change");
        match job {
            kubiq_host::index::Job::Changed {
                project_id: told,
                paths,
                truncated,
                ..
            } => {
                assert_eq!(told, project_id);
                assert!(!truncated);
                if paths.iter().any(|path| path == "seen.txt") {
                    return;
                }
            }
            _ => panic!("a file change must arrive as a Changed job"),
        }
    }
}

/// An ignored file is not told to the index either — the interface and the index see one list.
#[test]
fn an_ignored_change_reaches_neither() {
    let dir = TempDir::new().unwrap();
    let root = dir.path().canonicalize().unwrap();
    fs::write(root.join(".gitignore"), "secret.txt\n").unwrap();

    let (hub, host) = bus::hub();
    let client = hub.connect();
    let (to_index, at_index) = flume::unbounded();

    let _watcher = watch::start(watch::Job {
        project_id: ProjectId::generate(),
        root: root.clone(),
        excludes: Vec::new(),
        index: Some(to_index),
        reply_to: host.mailbox(To::Client(client.id())),
    })
    .expect("the watch to start");

    fs::write(root.join("secret.txt"), "no").unwrap();
    fs::write(root.join("seen.txt"), "yes").unwrap();

    let deadline = Instant::now() + PATIENCE;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let Ok(job) = at_index.recv_timeout(left) else {
            panic!("the index should have been told about seen.txt");
        };
        if let kubiq_host::index::Job::Changed { paths, .. } = job {
            assert!(
                !paths.iter().any(|path| path == "secret.txt"),
                "an ignored file must not reach the index: {paths:?}"
            );
            if paths.iter().any(|path| path == "seen.txt") {
                return;
            }
        }
    }
}

/// A nested repository's plumbing is a repository move, and never a named file.
///
/// `classify` used to match `.git/` at the project root only, so `sub/.git/HEAD` leaked into
/// `changed` as an ordinary path — which the contract says never happens.
#[test]
fn a_nested_git_write_raises_repository_and_names_no_file() {
    let dir = TempDir::new().unwrap();
    let root = dir.path().canonicalize().unwrap();
    fs::create_dir_all(root.join("sub/.git")).unwrap();

    let (hub, host) = bus::hub();
    let client = hub.connect();
    let project_id = ProjectId::generate();
    let _watcher = watch::start(watch::Job {
        project_id,
        root: root.clone(),
        excludes: Vec::new(),
        index: None,
        reply_to: host.mailbox(To::Client(client.id())),
    })
    .expect("the watch to start");

    fs::write(root.join("sub/.git/HEAD"), "ref: refs/heads/main\n").unwrap();

    let deadline = Instant::now() + PATIENCE;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match client
            .from_host()
            .recv_timeout(left)
            .expect("the watcher to report the repository move")
        {
            Message::ProjectFilesChanged {
                changed,
                repository,
                ..
            } => {
                assert!(
                    !changed.iter().any(|path| path.contains(".git")),
                    "git plumbing leaked into changed: {changed:?}"
                );
                if repository {
                    return;
                }
            }
            other => panic!("unexpected message from the watcher: {other:?}"),
        }
    }
}

/// A project that never goes quiet still reports. An ignored directory under a build writes without
/// a 150ms gap for as long as the build runs, and every one of those events is dropped by the
/// watch — so a window measured from the last event alone would hold a real change back until the
/// noise stopped, which is a tree that needs a manual refresh to show what an agent just wrote.
#[test]
fn a_change_is_reported_while_an_ignored_directory_keeps_churning() {
    let dir = TempDir::new().unwrap();
    let root = dir.path().canonicalize().unwrap();
    fs::create_dir(root.join("target")).unwrap();

    let (hub, host) = bus::hub();
    let client = hub.connect();
    let project_id = ProjectId::generate();
    let _watcher = watch::start(watch::Job {
        project_id,
        root: root.clone(),
        // The application-wide excludes the coordinator merges in, as the watch receives them.
        excludes: vec!["target".to_string()],
        index: None,
        reply_to: host.mailbox(To::Client(client.id())),
    })
    .expect("the watch to start");

    // The build, as far as the watcher is concerned: events with no gap in them, none of them
    // reportable. It outlasts the deadline below, so nothing the test asserts can be waiting for
    // the noise to stop.
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let churn = std::thread::spawn({
        let root = root.clone();
        let stop = stop.clone();
        move || {
            let mut n = 0u32;
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                let _ = fs::write(root.join(format!("target/o{n}")), "x");
                n += 1;
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    });

    // One real change, made while the churn is already running.
    std::thread::sleep(Duration::from_millis(300));
    fs::write(root.join("seen.txt"), "yes").unwrap();

    // Deliberately shorter than `PATIENCE`: what is under test is that the batch goes out while the
    // project is still busy, not that it goes out eventually.
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut named = false;
    while !named {
        let left = deadline.saturating_duration_since(Instant::now());
        match client.from_host().recv_timeout(left) {
            Ok(Message::ProjectFilesChanged { changed, .. }) => {
                assert!(
                    !changed.iter().any(|path| path.starts_with("target/")),
                    "an excluded path must not be reported: {changed:?}"
                );
                named = changed.iter().any(|path| path == "seen.txt");
            }
            Ok(other) => panic!("expected a change, got {other:?}"),
            Err(_) => panic!("the change waited for the churn to stop instead of being reported"),
        }
    }

    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    churn.join().unwrap();
}

// ── What the watch does not keep fresh ──────────────────────────
//
// A listing names the folders the live watch drops, so the explorer can mark them. These pin the
// marks against a real watch; nothing is marked while no watch runs.

/// An ignored folder is marked, only the topmost one, and a folder past the entry ceiling is
/// marked with how many entries it holds.
#[test]
fn a_listing_names_the_topmost_folders_the_watch_drops() {
    use kubiq_host::files;
    use kubiq_proto::files::Unwatched;

    let dir = TempDir::new().unwrap();
    let root = dir.path().canonicalize().unwrap();
    fs::write(root.join(".gitignore"), "build/\n").unwrap();
    fs::create_dir_all(root.join("build/out/deep")).unwrap();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::create_dir_all(root.join("many")).unwrap();
    for n in 0..2_001 {
        fs::write(root.join(format!("many/{n}.txt")), "").unwrap();
    }

    let unmarked = files::listing(&root, "", 1).unwrap();
    assert!(unmarked[0].unwatched.is_empty(), "no watch, no marks");

    let (hub, host) = bus::hub();
    let client = hub.connect();
    let watcher = watch::start(watch::Job {
        project_id: ProjectId::generate(),
        root: root.clone(),
        excludes: Vec::new(),
        index: None,
        reply_to: host.mailbox(To::Client(client.id())),
    })
    .expect("the watch to start");

    let top = files::listing(&root, "", 1).unwrap();
    assert_eq!(
        top[0].unwatched,
        vec![("build".to_string(), Unwatched::Ignored)]
    );

    // Inside the marked folder nothing is marked again.
    let inside = files::listing(&root, "build", 2).unwrap();
    assert!(
        inside.iter().all(|listing| listing.unwatched.is_empty()),
        "{inside:?}"
    );

    let many = files::listing(&root, "many", 1).unwrap();
    assert!(many[0].truncated);
    assert_eq!(
        many[0].unwatched,
        vec![("many".to_string(), Unwatched::TooMany { count: 2_001 })]
    );

    drop(watcher);
    let after = files::listing(&root, "", 1).unwrap();
    assert!(
        after[0].unwatched.is_empty(),
        "a dropped watch marks nothing"
    );
}

// ── What does not count as a change ─────────────────────────────

/// Start a watch on `root` that feeds a channel in place of the index.
#[cfg(feature = "index")]
fn watched(
    root: &std::path::Path,
) -> (
    watch::Watcher,
    flume::Receiver<kubiq_host::index::Job>,
    bus::Client,
) {
    let (hub, host) = bus::hub();
    let client = hub.connect();
    let (to_index, at_index) = flume::unbounded();
    let watcher = watch::start(watch::Job {
        project_id: ProjectId::generate(),
        root: root.to_path_buf(),
        excludes: Vec::new(),
        index: Some(to_index),
        reply_to: host.mailbox(To::Client(client.id())),
    })
    .expect("the watch to start");
    (watcher, at_index, client)
}

/// Every path that the index is told of until nothing came for a second, and whether it was told
/// that names were lost.
#[cfg(feature = "index")]
fn told(
    at_index: &flume::Receiver<kubiq_host::index::Job>,
) -> (std::collections::BTreeSet<String>, bool) {
    let mut named = std::collections::BTreeSet::new();
    let mut lost = false;
    while let Ok(job) = at_index.recv_timeout(Duration::from_secs(2)) {
        if let kubiq_host::index::Job::Changed {
            paths, truncated, ..
        } = job
        {
            named.extend(paths);
            lost |= truncated;
        }
    }
    (named, lost)
}

/// The index opens every file that it reads. Were an open a change, one rebuild would cause the
/// next, and the processor would never rest.
#[cfg(feature = "index")]
#[test]
fn a_read_is_not_a_change() {
    let dir = TempDir::new().unwrap();
    let root = dir.path().canonicalize().unwrap();
    for n in 0..200 {
        fs::write(root.join(format!("f{n}.rs")), "fn a() {}\n").unwrap();
    }
    // FSEvents can still report what was written just before the watch.
    std::thread::sleep(Duration::from_secs(1));
    let (_watcher, at_index, client) = watched(&root);
    let _ = told(&at_index);
    while client.from_host().try_recv().is_ok() {}

    for n in 0..200 {
        fs::read(root.join(format!("f{n}.rs"))).unwrap();
    }
    let (named, lost) = told(&at_index);
    assert!(
        named.is_empty() && !lost,
        "reads reached the index: {named:?}"
    );
    assert!(
        client.from_host().try_recv().is_err(),
        "reads reached the interface"
    );
}

/// A burst too large for the interface still names its files to the index, so the index reads those
/// and not the whole project. Hidden files are not in the index, so it hears of none.
#[cfg(feature = "index")]
#[test]
fn a_burst_names_its_files_to_the_index_and_leaves_out_hidden_ones() {
    let dir = TempDir::new().unwrap();
    let root = dir.path().canonicalize().unwrap();
    fs::create_dir_all(root.join(".cache/out")).unwrap();
    let (_watcher, at_index, client) = watched(&root);

    for n in 0..300 {
        fs::write(root.join(format!(".cache/out/{n}.o")), "x").unwrap();
        fs::write(root.join(format!("f{n}.rs")), "fn a() {}\n").unwrap();
    }
    let (named, lost) = told(&at_index);
    assert!(!lost, "no event was lost, so no rebuild is needed");
    let want: std::collections::BTreeSet<String> = (0..300).map(|n| format!("f{n}.rs")).collect();
    assert_eq!(named, want);

    let truncated = client.from_host().try_iter().any(|message| {
        matches!(message, Message::ProjectFilesChanged { truncated: true, changed, .. } if changed.is_empty())
    });
    assert!(
        truncated,
        "the interface is told that the burst is too large"
    );
}
