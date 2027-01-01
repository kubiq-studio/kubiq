//! What changed on disk in an open project, said without being asked.
//!
//! One recursive `notify` watcher per open project plus one debounce thread, the same shape
//! `crate::search` uses: a [`Job`] carries the root, the project's excludes and the [`Mailbox`] to
//! answer on, and the worker ends when the handle the coordinator holds is dropped.
//!
//! Two scopes out of one recursive watch, filtered rather than watched selectively — a selective
//! watch would have to be re-registered every time a directory appears:
//!
//! - anything under a `.git/` — the project's own, a nested clone's, or a submodule's git
//!   directory — never reaches `changed`; if it is `HEAD`, `MERGE_HEAD`, `index` or under
//!   `refs/`, it sets `repository` on the next flush instead
//! - everything else is dropped if the project's ignore rules exclude it
//!
//! A read is not a change. Linux reports each open and close of a file, and the index opens every
//! file that it reads, so an access event is dropped before anything else looks at it.
//!
//! Events are coalesced by path over a 150ms quiet window, and the batch is bounded like a search
//! batch: past 64 paths it is sent with `truncated`, and the reader re-lists the subtree instead of
//! patching the named paths. The index gets the names of such a batch all the same, because to read
//! the named files again costs less than to read the whole project.
//!
//! The quiet window is a floor and not the only trigger: a project under a build writes into
//! `target/` without a 150ms gap for as long as the build runs, and every one of those events is
//! dropped here rather than reported — so a window measured from the last event alone would hold a
//! real change back until the noise stopped. A change waits [`LATEST`] at the very most.
//!
//! An event that says the platform dropped events (`need_rescan`) names no path, and is flushed as
//! a burst that the index cannot follow by name either. The rules a live watch applies are kept in [`LIVE`], so a listing can name the folders
//! the watch drops ([`live_rules`], `DirListing::unwatched`).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use kubiq_proto::bus::Mailbox;
use kubiq_proto::ids::ProjectId;
use kubiq_proto::messages::Message;
use kubiq_proto::vitals;
use notify::{RecursiveMode, Watcher as _};

/// How long a project has to be quiet before its changes are sent. An editor saving a directory
/// emits a burst of creates and renames; this collapses it to one change per path.
const QUIET: Duration = Duration::from_millis(150);

/// Paths per message, before the batch is called a burst instead of a list. Search's own bound.
const BOUND: usize = 64;

/// The longest a change waits, however busy the project stays. `QUIET` still decides when nothing
/// is happening; this is what a stream of events with no gap in it cannot outlast.
const LATEST: Duration = Duration::from_millis(1_200);

/// One project's watch, addressed.
pub struct Job {
    pub project_id: ProjectId,
    /// The project root, canonical — `notify` reports canonical paths, and `changed` is relative
    /// to this.
    pub root: PathBuf,
    /// Application-wide and per-project excludes, already merged by the coordinator, as the
    /// search job's are.
    pub excludes: Vec<String>,
    /// Where the same batch also goes, when the project keeps an index.
    ///
    /// A second destination rather than a relay through the coordinator: the push below goes
    /// straight from this thread to its client, so the coordinator never sees a change and has
    /// nothing to forward. The 150ms debounce has already coalesced the burst, so this is one
    /// extra send per flush and never one per event.
    #[cfg(feature = "index")]
    pub index: Option<flume::Sender<crate::index::Job>>,
    pub reply_to: Mailbox,
}

/// A live watch. Dropping it stops the watcher and ends the debounce thread.
pub struct Watcher {
    /// Held only to be dropped: dropping it closes the event channel, which is what ends the
    /// thread below.
    _watcher: notify::RecommendedWatcher,
    /// This watch's slot in [`LIVE`], removed on drop.
    id: u64,
}

impl Drop for Watcher {
    fn drop(&mut self) {
        if let Ok(mut live) = LIVE.lock() {
            live.retain(|(id, _)| *id != self.id);
        }
    }
}

/// The rules of every live watch, by watch, so a listing can say which folders the watch drops
/// (`DirListing::unwatched`). The rules the listing reads are the ones the watch applies, so the
/// two cannot disagree.
static LIVE: Mutex<Vec<(u64, Arc<Rules>)>> = Mutex::new(Vec::new());

static NEXT_ID: AtomicU64 = AtomicU64::new(0);

/// The rules of a live watch on `root`, or `None` when nothing watches it.
pub(crate) fn live_rules(root: &Path) -> Option<Arc<Rules>> {
    let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let live = LIVE.lock().ok()?;
    live.iter()
        .find(|(_, rules)| rules.root == root)
        .map(|(_, rules)| Arc::clone(rules))
}

/// Replace a live watch's rules. A watch already dropped is not put back.
fn publish(id: u64, rules: &Arc<Rules>) {
    if let Ok(mut live) = LIVE.lock()
        && let Some(slot) = live.iter_mut().find(|(at, _)| *at == id)
    {
        slot.1 = Arc::clone(rules);
    }
}

/// Start watching `job.root`. Fails only if the platform watcher refuses the root.
pub fn start(mut job: Job) -> notify::Result<Watcher> {
    // `notify` reports canonical paths, and `classify` strips this root off them: a root reached
    // through a symlink — `/tmp`, `/var` and a home under one on macOS — would strip nothing and
    // every event would be dropped. Canonicalise once, here, rather than trust the catalogue's
    // spelling.
    if let Ok(canonical) = job.root.canonicalize() {
        job.root = canonical;
    }
    let (events, queue) = flume::unbounded::<notify::Event>();
    let project_id = job.project_id;
    let mut watcher = notify::recommended_watcher(move |result: notify::Result<notify::Event>| {
        match result {
            Ok(event) => {
                let _ = events.send(event);
            }
            // The platform watcher could not follow part of the tree — on Linux, the inotify
            // watch limit (`MaxFilesWatch`). What it cannot follow it does not name.
            Err(error) => {
                tracing::warn!(project = %project_id, %error, "the filesystem watch lost part of the tree");
            }
        }
    })?;
    watcher.watch(&job.root, RecursiveMode::Recursive)?;
    // D253: a linked worktree keeps its `HEAD` and index in an admin dir outside its folder, and its
    // branches in the common dir's `refs/`. Both are watched too, so a commit there refreshes the
    // Git screen. A watch that will not start costs only that refresh.
    let outside = outside_git_dirs(&job.root);
    for (dir, mode) in &outside {
        if let Err(error) = watcher.watch(dir, *mode) {
            tracing::debug!("no watch on {}: {error}", dir.display());
        }
    }
    let outside: Vec<PathBuf> = outside.into_iter().map(|(dir, _)| dir).collect();
    // An open: what is known of nested repositories starts again.
    crate::search::walk::invalidate(&job.root);

    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let rules = Arc::new(Rules::load(&job.root, &job.excludes));
    if let Ok(mut live) = LIVE.lock() {
        live.push((id, Arc::clone(&rules)));
    }

    thread::Builder::new()
        .name(format!("kubiq-watch-{}", job.project_id))
        .spawn(move || debounce(job, id, rules, queue, outside))
        .expect("the watch thread");

    Ok(Watcher {
        _watcher: watcher,
        id,
    })
}

/// The git directories of a linked worktree that sit outside its folder (D253): its admin dir,
/// watched alone, and the common dir's `refs/`, watched with what is under it. Empty for anything
/// else.
#[cfg(feature = "git")]
fn outside_git_dirs(root: &Path) -> Vec<(PathBuf, RecursiveMode)> {
    match crate::git::worktree::outside_dirs(root) {
        Some((admin, refs)) => vec![
            (canonical_or(admin), RecursiveMode::NonRecursive),
            (canonical_or(refs), RecursiveMode::Recursive),
        ],
        None => Vec::new(),
    }
}

#[cfg(not(feature = "git"))]
fn outside_git_dirs(_root: &Path) -> Vec<(PathBuf, RecursiveMode)> {
    Vec::new()
}

#[cfg(feature = "git")]
fn canonical_or(path: PathBuf) -> PathBuf {
    path.canonicalize().unwrap_or(path)
}

/// Whether an event outside the root, in one of `outside`, is a repository move: `HEAD`, `index`
/// or `MERGE_HEAD` in the admin dir, or anything under `refs/`.
fn outside_move(outside: &[PathBuf], path: &Path) -> bool {
    outside.iter().any(|dir| {
        path.strip_prefix(dir).is_ok_and(|rest| {
            dir.file_name().is_some_and(|name| name == "refs")
                || rest.file_name().is_some_and(|name| {
                    matches!(name.to_str(), Some("HEAD" | "MERGE_HEAD" | "index"))
                })
        })
    })
}

/// Accumulate until the project goes quiet, then send. Ends when the watcher is dropped.
fn debounce(
    job: Job,
    id: u64,
    mut rules: Arc<Rules>,
    queue: flume::Receiver<notify::Event>,
    outside: Vec<PathBuf>,
) {
    let mut batch = Batch::default();
    // When the oldest change still held was noticed. `None` means there is nothing to send.
    let mut since: Option<Instant> = None;

    loop {
        // Never wait past what the oldest held change is owed, so a project that keeps emitting
        // events cannot keep the batch from going out.
        let wait = match since {
            Some(first) => QUIET.min(LATEST.saturating_sub(first.elapsed())),
            None => QUIET,
        };
        match queue.recv_timeout(wait) {
            Ok(event) => {
                vitals::WATCH_EVENTS.add(1);
                // The platform dropped events (FSEvents `MustScanSubDirs`, an inotify queue
                // overflow). Such an event names no path, so nothing below would see it: it is a
                // burst, and the reader re-lists everything it shows.
                if event.need_rescan() {
                    batch.lost = true;
                    since = since.or_else(|| Some(Instant::now()));
                } else if !is_read(&event.kind) {
                    // A `.git` appearing or going is a repository nested or un-nested: the list is
                    // renewed. Plumbing moving inside one is not, and costs no rescan.
                    if matches!(
                        event.kind,
                        notify::EventKind::Create(_) | notify::EventKind::Remove(_)
                    ) && event
                        .paths
                        .iter()
                        .any(|path| path.file_name().is_some_and(|name| name == ".git"))
                    {
                        crate::search::walk::invalidate(&job.root);
                        rules = Arc::new(Rules::load(&job.root, &job.excludes));
                        publish(id, &rules);
                    }
                    for path in &event.paths {
                        if !outside.is_empty() && !path.starts_with(&job.root) {
                            if outside_move(&outside, path) {
                                batch.repository = true;
                                since = since.or_else(|| Some(Instant::now()));
                            }
                            continue;
                        }
                        match classify(&job.root, path, rules.for_path(path)) {
                            Some(Change::Repository) => batch.repository = true,
                            Some(Change::File(rel)) => {
                                batch.changed.insert(rel);
                            }
                            None => continue,
                        }
                        since = since.or_else(|| Some(Instant::now()));
                    }
                }
                // The project is not going quiet, and the oldest change has waited long enough.
                if since.is_some_and(|first| first.elapsed() >= LATEST) {
                    since = None;
                    if !flush(&job, std::mem::take(&mut batch)) {
                        return;
                    }
                }
            }
            Err(flume::RecvTimeoutError::Timeout) => {
                if since.take().is_some() && !flush(&job, std::mem::take(&mut batch)) {
                    return;
                }
            }
            Err(flume::RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// Whether an event says only that something looked at a file. The close of a file that was open
/// for writing is an access event too, and it is a change.
fn is_read(kind: &notify::EventKind) -> bool {
    use notify::event::{AccessKind, AccessMode};
    matches!(kind, notify::EventKind::Access(access)
        if *access != AccessKind::Close(AccessMode::Write))
}

/// What one watch holds until it sends.
#[derive(Default)]
struct Batch {
    changed: HashSet<String>,
    /// The platform dropped events, so `changed` is not the whole of what changed.
    lost: bool,
    repository: bool,
}

/// What one watch drops: the project's own ignore rules, and those of every repository nested in
/// it — the root's `.gitignore` very often lists them, and a change inside one is a project file
/// all the same.
pub(crate) struct Rules {
    /// The project root, canonical.
    root: PathBuf,
    ignore: Option<ignore::gitignore::Gitignore>,
    nested: Vec<(PathBuf, Option<ignore::gitignore::Gitignore>)>,
}

impl Rules {
    /// `root` must be canonical, as `notify` reports paths.
    pub(crate) fn load(root: &Path, excludes: &[String]) -> Self {
        let nested = crate::search::walk::nested_repos(root, excludes)
            .unwrap_or_default()
            .into_iter()
            .map(|repo| {
                let rules = ignore(&repo, excludes);
                (repo, rules)
            })
            .collect();
        Rules {
            root: root.to_path_buf(),
            ignore: ignore(root, excludes),
            nested,
        }
    }

    /// The rules of the innermost nested repository holding `path`, else the project's own.
    fn for_path(&self, path: &Path) -> Option<&ignore::gitignore::Gitignore> {
        self.nested
            .iter()
            .filter(|(repo, _)| path.starts_with(repo))
            .max_by_key(|(repo, _)| repo.as_os_str().len())
            .map_or(self.ignore.as_ref(), |(_, rules)| rules.as_ref())
    }

    /// Whether the watch drops a change to the project-relative folder `rel_path`, or to anything
    /// under it. The root never is.
    pub(crate) fn drops_dir(&self, rel_path: &str) -> bool {
        if rel_path.is_empty() {
            return false;
        }
        if under_git_dir(rel_path).is_some() {
            return true;
        }
        let path = self.root.join(rel_path);
        self.for_path(&path)
            .is_some_and(|ignore| ignore.matched_path_or_any_parents(&path, true).is_ignore())
    }
}

/// Send one batch. `false` means the window has gone and there is nothing left to tell.
fn flush(job: &Job, batch: Batch) -> bool {
    vitals::WATCH_BATCHES.add(1);
    let names: Vec<String> = batch.changed.into_iter().collect();
    // The index is told before the interface, and its failure is not the interface's problem: an
    // index thread that has gone means searches walk, which is what they did before one existed.
    // Only a file change matters — repository plumbing moving changes no file's content.
    notify_index(job, &names, batch.lost);

    // More names than the window can use: say so and drop them.
    let truncated = batch.lost || names.len() >= BOUND;
    job.reply_to.send(Message::ProjectFilesChanged {
        project_id: job.project_id,
        changed: if truncated { Vec::new() } else { names },
        truncated,
        repository: batch.repository,
    })
}

/// Tell the index what changed. `lost` is the one case in which it has to read the whole project.
///
/// A hidden path is not named: the walk that fills the index never enters one, at any depth, so the
/// index holds nothing there. The interface does hear of it, because the explorer shows it.
#[cfg(feature = "index")]
fn notify_index(job: &Job, names: &[String], lost: bool) {
    let Some(index) = &job.index else {
        return;
    };
    let paths: Vec<String> = names
        .iter()
        .filter(|rel| !rel.split('/').any(|part| part.starts_with('.')))
        .cloned()
        .collect();
    if !paths.is_empty() || lost {
        let _ = index.send(crate::index::Job::Changed {
            project_id: job.project_id,
            root: job.root.clone(),
            paths,
            truncated: lost,
        });
    }
}

/// Without `index` there is no index thread to tell.
#[cfg(not(feature = "index"))]
fn notify_index(_job: &Job, _names: &[String], _lost: bool) {}

enum Change {
    /// A project file, as a project-relative forward-slashed path.
    File(String),
    /// Repository plumbing moved.
    Repository,
}

/// What one event path means, or nothing if it is neither.
fn classify(
    root: &Path,
    path: &Path,
    ignore: Option<&ignore::gitignore::Gitignore>,
) -> Option<Change> {
    let rel = path.strip_prefix(root).ok()?;
    let rel: String = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/");
    if rel.is_empty() {
        return None;
    }

    // A `.git` **anywhere** under the project, not only at its root: a nested clone's plumbing
    // (`sub/.git/HEAD`) and a submodule's git directory (`.git/modules/sub/HEAD`) are both
    // repository moves, and neither is ever a project file. The repository *above* the project
    // keeps its `.git` outside the watched root, so a change there is still undetected (`G125`).
    if let Some(inner) = under_git_dir(&rel) {
        return plumbing(inner).then_some(Change::Repository);
    }

    if let Some(ignore) = ignore
        && ignore
            .matched_path_or_any_parents(path, path.is_dir())
            .is_ignore()
    {
        return None;
    }
    Some(Change::File(rel))
}

/// What is left of `rel` after the first `.git` component, or `None` if there is not one.
///
/// The `.git` directory itself answers `Some("")`, which is not a plumbing move.
fn under_git_dir(rel: &str) -> Option<&str> {
    let mut rest = rel;
    loop {
        let (head, tail) = match rest.split_once('/') {
            Some((head, tail)) => (head, tail),
            None => (rest, ""),
        };
        if head == ".git" {
            return Some(tail);
        }
        if tail.is_empty() {
            return None;
        }
        rest = tail;
    }
}

/// Whether a path inside a git directory is one the refresh cares about.
///
/// `HEAD`, `MERGE_HEAD`, `index` and anything under a `refs/` — at the top of the git directory,
/// or under `modules/<name>/` where a submodule's own HEAD actually lands. Everything else in
/// there (`objects/`, `index.lock`, `logs/`) says nothing the interface would redraw for.
fn plumbing(inner: &str) -> bool {
    if inner.is_empty() {
        return false;
    }
    let tail = inner.rsplit('/').next().unwrap_or(inner);
    matches!(tail, "HEAD" | "MERGE_HEAD" | "index") || inner.split('/').any(|part| part == "refs")
}

/// The project's ignore rules, as one matcher.
///
// ponytail: the root `.gitignore` plus the merged excludes, and nothing else — no nested
// `.gitignore`, no `.ignore`, no global excludesfile, and hidden files are not ignored the way
// `search::walk`'s `WalkBuilder` defaults ignore them. A change under an ignored nested directory
// therefore still reaches the interface, which re-lists and finds nothing new. Upgrade path: the
// `ignore` crate's `WalkBuilder` cannot answer per-path questions, so this becomes a stack of
// `Gitignore` matchers built per directory, or `ignore`'s own `dir` internals if they are ever
// exposed.
fn ignore(root: &Path, excludes: &[String]) -> Option<ignore::gitignore::Gitignore> {
    let mut builder = ignore::gitignore::GitignoreBuilder::new(root);
    builder.add(root.join(".gitignore"));
    for exclude in excludes {
        if let Err(error) = builder.add_line(None, exclude) {
            tracing::warn!(%exclude, %error, "an exclude the watcher could not compile");
        }
    }
    match builder.build() {
        Ok(ignore) => Some(ignore),
        Err(error) => {
            tracing::warn!(%error, "no ignore rules for this watch; every change will be reported");
            None
        }
    }
}
