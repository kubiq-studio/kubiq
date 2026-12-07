//! The per-project index: what a project contains, kept so a question about it need not re-read
//! every byte.
//!
//! Two halves. The full-text half answers *which files could match a query*, and never what
//! matched — [`crate::search`] reads the candidates back and produces the hits, so the index is a
//! shortcut into the existing search rather than a second one beside it (`D75`). The symbol half,
//! kept only at the `full` level, is [`symbols::Table`]: the definitions each file declares, which
//! [`crate::nav`] answers a go-to-definition from.
//!
//! One thread, one unbounded queue, and one open index per project, on the shape
//! [`crate::search`] and [`crate::watch`] already proved. The thread owns every [`text::Text`],
//! so a writer is never shared and never locked; what leaves it is a [`text::Reader`], which
//! carries no writer and cannot block the thread that is indexing.
//!
//! Whether a project has an index at all is the user's choice, per project, defaulting from an
//! application-wide setting. Nothing here decides that: the coordinator resolves the level and
//! either sends a [`Job::Build`] or does not.

pub mod admit;
pub mod ceiling;
pub mod symbols;
pub mod text;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::thread;

use kubiq_proto::ids::ProjectId;

/// The handle the coordinator holds. Dropping it ends the thread.
pub struct Index {
    jobs: flume::Sender<Job>,
    /// Read handles, published by the worker as each project's index opens.
    ///
    /// A map beside the queue rather than a reply on it: a search needs the reader *now*, on the
    /// coordinator's own thread, and asking the index thread for it would put a request behind
    /// whatever build is in flight — which is exactly the wait this design exists to avoid.
    readers: Arc<Mutex<HashMap<ProjectId, text::Reader>>>,
    /// Symbol tables, published by the worker once each is complete. The same reasoning as
    /// `readers`: the nav worker takes a handle without queueing behind a build.
    tables: Tables,
}

/// The published symbol tables, one per project indexed at `full`.
type Tables = Arc<Mutex<HashMap<ProjectId, Arc<RwLock<symbols::Table>>>>>;

/// What the index thread is asked to do.
pub enum Job {
    /// Build a project's index from nothing, or open the one already on disk.
    Build {
        project_id: ProjectId,
        /// The project's folder — what is indexed.
        root: PathBuf,
        /// The host-owned directory the index lives in, outside the project's folder.
        home: PathBuf,
        /// Application-wide and per-project excludes, already merged by the coordinator.
        excludes: Vec<String>,
        /// Keep a symbol table too — the `full` level. A second `Build` for an open project with
        /// this changed builds or drops the table and leaves the full-text index alone.
        symbols: bool,
    },
    /// Files changed under a project the watcher is watching.
    Changed {
        project_id: ProjectId,
        root: PathBuf,
        /// Project-relative paths. A path that no longer exists is a delete.
        paths: Vec<String>,
        /// The watcher dropped the names — what changed is unknown, so the index is rebuilt.
        truncated: bool,
    },
    /// Forget this project's index and delete it from disk. What a level of `none` means, and
    /// what closing a project does.
    Drop(ProjectId),
}

impl Index {
    /// Start the worker. It ends when the coordinator that holds this drops it.
    pub fn start() -> Self {
        let (jobs, queue) = flume::unbounded::<Job>();
        let readers: Arc<Mutex<HashMap<ProjectId, text::Reader>>> = Arc::default();
        let tables: Tables = Arc::default();
        let published = Published {
            readers: readers.clone(),
            tables: tables.clone(),
        };

        thread::Builder::new()
            .name("kubiq-index".to_string())
            .spawn(move || worker(queue, published))
            .expect("the index thread");

        Self {
            jobs,
            readers,
            tables,
        }
    }

    /// Queue a job. Never blocks — the queue is unbounded.
    pub fn submit(&self, job: Job) {
        if self.jobs.send(job).is_err() {
            tracing::error!("the index thread has gone; a request was dropped");
        }
    }

    /// A sender the watcher can keep, so a change reaches the index without the coordinator
    /// relaying it.
    ///
    /// The watch thread pushes `ProjectFilesChanged` straight to its client and the coordinator
    /// never sees it, so there is nothing for it to forward. One extra send beside that push is
    /// cheaper than a second watch, and the watcher's own 150ms debounce has already coalesced
    /// the burst.
    pub fn sender(&self) -> flume::Sender<Job> {
        self.jobs.clone()
    }

    /// A read handle on one project's index, if it has one.
    ///
    /// `None` means no index — never an error, and never a reason to refuse a search. The caller
    /// puts it on the [`crate::search::Job`] and the worker walks when it is absent.
    pub fn reader(&self, project_id: ProjectId) -> Option<text::Reader> {
        self.readers.lock().ok()?.get(&project_id).cloned()
    }

    /// A project's symbol table, if it keeps one and the build has finished.
    ///
    /// `None` is the answer below `full`, and while a table builds. The nav worker then answers
    /// from a whole-word search and a parse of the files it names.
    pub fn symbols(&self, project_id: ProjectId) -> Option<Arc<RwLock<symbols::Table>>> {
        self.tables.lock().ok()?.get(&project_id).cloned()
    }
}

/// What the worker publishes for other threads to read.
struct Published {
    readers: Arc<Mutex<HashMap<ProjectId, text::Reader>>>,
    tables: Tables,
}

impl Published {
    fn table(&self, project_id: ProjectId, table: Option<Arc<RwLock<symbols::Table>>>) {
        if let Ok(mut tables) = self.tables.lock() {
            match table {
                Some(table) => tables.insert(project_id, table),
                None => tables.remove(&project_id),
            };
        }
    }
}

/// One project's open index, and what it still owes a commit.
struct Open {
    text: text::Text,
    root: PathBuf,
    excludes: Vec<String>,
    /// Paths written since the last commit. Committing is the expensive part of an incremental
    /// update, and an editor saving a file produces a burst rather than one event.
    pending: usize,
    /// The symbol table, at the `full` level only. The same handle is published.
    table: Option<Arc<RwLock<symbols::Table>>>,
}

fn worker(queue: flume::Receiver<Job>, published: Published) {
    let mut open: HashMap<ProjectId, Open> = HashMap::new();

    loop {
        match queue.recv_timeout(ceiling::COMMIT_QUIET) {
            Ok(job) => {
                handle(job, &mut open, &published);
                // A burst that never goes quiet must still land, so a big change is not held back
                // by the user continuing to work.
                for entry in open.values_mut() {
                    if entry.pending >= ceiling::COMMIT_PENDING {
                        commit(entry);
                    }
                }
            }
            // The queue went quiet: land whatever is outstanding.
            Err(flume::RecvTimeoutError::Timeout) => {
                for entry in open.values_mut() {
                    if entry.pending > 0 {
                        commit(entry);
                    }
                }
            }
            Err(flume::RecvTimeoutError::Disconnected) => break,
        }
    }
}

fn handle(job: Job, open: &mut HashMap<ProjectId, Open>, published: &Published) {
    match job {
        Job::Build {
            project_id,
            root,
            home,
            excludes,
            symbols,
        } => {
            if let Some(existing) = open.get_mut(&project_id) {
                // Already open. A second Build is a level change or a reopen, not a reason to
                // throw away an index that is already answering. Only the symbol half follows the
                // level: `light` and `full` differ by the table alone.
                match (symbols, existing.table.is_some()) {
                    (true, false) => {
                        let table = Arc::new(RwLock::new(build_symbols(
                            project_id,
                            &existing.root,
                            &existing.excludes,
                        )));
                        published.table(project_id, Some(table.clone()));
                        existing.table = Some(table);
                    }
                    (false, true) => {
                        published.table(project_id, None);
                        existing.table = None;
                    }
                    _ => {}
                }
                return;
            }
            // A build is a whole walk anyway, so what is known of nested repositories is renewed.
            crate::search::walk::invalidate(&root);
            match build(project_id, &root, &home, &excludes) {
                Ok(text) => {
                    if let Ok(mut readers) = published.readers.lock() {
                        readers.insert(project_id, text.reader());
                    }
                    let table = symbols.then(|| {
                        Arc::new(RwLock::new(build_symbols(project_id, &root, &excludes)))
                    });
                    published.table(project_id, table.clone());
                    open.insert(
                        project_id,
                        Open {
                            text,
                            root,
                            excludes,
                            pending: 0,
                            table,
                        },
                    );
                }
                Err(error) => {
                    // No index for this project, so every search walks. That is the behaviour
                    // before any index existed, which is why this is a warning and not an error
                    // anybody is shown.
                    tracing::warn!(project = %project_id, %error, "the index could not be built; searches will walk");
                }
            }
        }

        Job::Changed {
            project_id,
            root,
            paths,
            truncated,
        } => {
            let Some(entry) = open.get_mut(&project_id) else {
                return;
            };
            if truncated {
                // The watcher dropped the names, so what changed is unknown. Rebuilding is the
                // only honest answer, and searches walk while it runs — the same fallback the
                // explorer takes on the same signal.
                tracing::debug!(project = %project_id, "a truncated burst; rebuilding the index");
                entry.text.set_ready(false);
                if entry.text.clear().is_ok() {
                    let root = entry.root.clone();
                    let excludes = entry.excludes.clone();
                    fill(&mut entry.text, &root, &excludes);
                    entry.text.set_ready(true);
                }
                // The table is rebuilt the same way, and unpublished while it is: the nav worker
                // falls back to the search for as long as that takes.
                if entry.table.is_some() {
                    published.table(project_id, None);
                    let table = Arc::new(RwLock::new(build_symbols(
                        project_id,
                        &entry.root,
                        &entry.excludes,
                    )));
                    published.table(project_id, Some(table.clone()));
                    entry.table = Some(table);
                }
                entry.pending = 0;
                return;
            }
            // The build's own rules, so a change never brings in a file the build left out.
            let mut admit = admit::Admit::new(&root, &entry.excludes);
            for rel in paths {
                let rel = rel.replace('\\', "/");
                let abs = root.join(&rel);
                match std::fs::metadata(&abs) {
                    // A directory that appeared, or was moved in: what is under it is read again.
                    Ok(meta) if meta.is_dir() => {
                        entry.pending += rescan(entry, &root, &rel, &mut admit);
                    }
                    Ok(_) => {
                        let body = if admit.admits(&rel, false) {
                            read_indexable(&abs)
                        } else {
                            None
                        };
                        entry.text.put(&rel, body.as_deref());
                        if let Some(table) = &entry.table
                            && let Ok(mut table) = table.write()
                        {
                            table.put(&rel, body.as_deref());
                        }
                        entry.pending += 1;
                    }
                    // Gone: a file, or a whole directory and everything the table held under it.
                    Err(_) => {
                        entry.text.put(&rel, None);
                        if let Some(table) = &entry.table
                            && let Ok(mut table) = table.write()
                        {
                            for gone in table.files_under(&rel) {
                                entry.text.put(&gone, None);
                                table.put(&gone, None);
                            }
                        }
                        entry.pending += 1;
                    }
                }
            }
        }

        Job::Drop(project_id) => {
            if let Ok(mut readers) = published.readers.lock() {
                readers.remove(&project_id);
            }
            published.table(project_id, None);
            open.remove(&project_id);
            // The directory goes with it. It is derived data, and a project nobody has open
            // should not be paying disk for an index nobody is asking.
        }
    }
}

fn commit(entry: &mut Open) {
    if let Err(error) = entry.text.commit() {
        // The batch is lost, so what is on disk no longer matches what the index believes. A
        // stale index cannot invent a hit — every candidate is re-read — so the cost is a missed
        // file until it is touched again, not a wrong answer.
        tracing::warn!(%error, "an index commit failed; its batch was dropped");
    }
    entry.pending = 0;
}

/// Open a project's index and fill it, answering a handle ready to be consulted.
fn build(
    project_id: ProjectId,
    root: &std::path::Path,
    home: &std::path::Path,
    excludes: &[String],
) -> Result<text::Text, String> {
    let started = std::time::Instant::now();
    std::fs::create_dir_all(home).map_err(|error| error.to_string())?;
    let mut text = text::Text::open(home).map_err(|error| error.to_string())?;

    // Emptied first, even when a stamped index was already on disk. The walk writes over every
    // file it finds, but nothing visits a file that was *deleted* while the project was closed,
    // so its document would survive as a candidate that no longer exists — a wasted read on every
    // query naming it, for as long as the project lives.
    //
    // Nothing is lost by this today: there is no per-file reuse, so a build re-reads and
    // re-tokenises the whole tree either way and the kept directory saved only its own creation.
    //
    // ponytail: whole rebuild per open. Key each document by modification time and length — the
    // walk already yields both — and reuse the ones that match, deleting only what the walk did
    // not see. Worth it when a cold start on a large project is slow enough to notice.
    if let Err(error) = text.clear() {
        tracing::warn!(%error, "the stale index could not be emptied; rebuilding cold");
    }
    fill(&mut text, root, excludes);
    text.set_ready(true);

    tracing::info!(
        project = %project_id,
        files = text.len(),
        elapsed_ms = started.elapsed().as_millis(),
        "the index is built"
    );
    Ok(text)
}

/// Walk the project and write every file the rules allow.
///
/// The walk is [`crate::search::walk::builder`] — the same one content search runs, so the index
/// and the search can never disagree about what a project's files are.
///
/// Past [`ceiling::FILES`] it keeps the first files in path order — the same files
/// [`build_symbols`] keeps, so the two halves always hold the same part of the project.
fn fill(text: &mut text::Text, root: &std::path::Path, excludes: &[String]) {
    let (ready, capped) = first_files(walk_files(root, root, excludes, |_, body| body));
    if capped {
        tracing::warn!(
            ceiling = ceiling::FILES,
            "the file ceiling was hit; the rest of the project is not indexed"
        );
    }
    text.set_capped(capped);
    for (rel, body) in &ready {
        text.put(rel, Some(body));
    }

    if let Err(error) = text.commit() {
        tracing::warn!(%error, "the index could not be committed after a build");
    }
}

/// A project's symbol table, from nothing. The parse runs on the walk's threads, so a cold build
/// costs one parse of each file spread over the cores.
fn build_symbols(
    project_id: ProjectId,
    root: &std::path::Path,
    excludes: &[String],
) -> symbols::Table {
    let started = std::time::Instant::now();
    let (ready, capped) = first_files(walk_files(root, root, excludes, |rel, body| {
        symbols::FileSyms::of(rel, &body)
    }));
    let mut table = symbols::Table::default();
    table.set_truncated(capped);
    for (rel, parsed) in ready {
        table.set(&rel, Some(parsed));
    }
    tracing::info!(
        project = %project_id,
        files = table.len(),
        elapsed_ms = started.elapsed().as_millis(),
        "the symbol table is built"
    );
    table
}

/// What a walk found, sorted by path, cut at [`ceiling::FILES`], and whether the cut dropped any.
///
/// The parallel walk visits files in no fixed order, so the cut is made on the sorted list: a
/// project past the ceiling keeps the same files on every build, in both halves of the index.
fn first_files<T>(found: flume::Receiver<(String, T)>) -> (Vec<(String, T)>, bool) {
    let mut files: Vec<(String, T)> = found.drain().collect();
    files.sort_by(|a, b| a.0.cmp(&b.0));
    let capped = files.len() > ceiling::FILES;
    files.truncate(ceiling::FILES);
    (files, capped)
}

/// Read again everything under the project-relative directory `rel`: a directory that appeared or
/// was moved in brings files no event named. What the table held under it and the walk no longer
/// finds is removed. Answers how many paths were written.
fn rescan(entry: &mut Open, root: &Path, rel: &str, admit: &mut admit::Admit) -> usize {
    let found: Vec<(String, String)> = if admit.admits(rel, true) {
        walk_files(root, &root.join(rel), &entry.excludes, |_, body| body)
            .drain()
            .collect()
    } else {
        Vec::new()
    };
    let kept: HashSet<&str> = found.iter().map(|(path, _)| path.as_str()).collect();
    let mut written = 0;
    if let Some(table) = &entry.table
        && let Ok(mut table) = table.write()
    {
        for gone in table.files_under(rel) {
            if !kept.contains(gone.as_str()) {
                entry.text.put(&gone, None);
                table.put(&gone, None);
                written += 1;
            }
        }
        for (path, body) in &found {
            table.put(path, Some(body));
        }
    }
    for (path, body) in &found {
        entry.text.put(path, Some(body));
        written += 1;
    }
    written
}

/// A path under `root` as the index keys it: project-relative and forward-slashed on every
/// platform, the way the watcher reports a change.
pub fn relative(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .components()
        .map(|part| part.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

/// Walk `start` — the project's folder or a directory in it — and hand every file the rules allow
/// to `each` with its project-relative path, on the walk's own threads.
///
/// Read in parallel, consumed on the caller's thread: the reads are what the time goes on, and the
/// writer is not shared. A bounded channel would deadlock against a walker that cannot yield, so
/// the walk collects and the caller drains what this answers.
fn walk_files<T: Send>(
    root: &Path,
    start: &Path,
    excludes: &[String],
    each: impl Fn(&str, String) -> T + Sync,
) -> flume::Receiver<(String, T)> {
    let (found, ready) = flume::unbounded::<(String, T)>();
    let walks = match crate::search::walk::walks(root, start, &[], excludes) {
        Ok(walks) => walks,
        Err(error) => {
            tracing::warn!(%error, "the index walk could not start");
            return ready;
        }
    };
    let root = root.to_path_buf();
    let each = &each;
    for builder in walks {
        builder.build_parallel().run(|| {
            let found = found.clone();
            let root = root.clone();
            Box::new(move |entry| {
                let Ok(entry) = entry else {
                    return ignore::WalkState::Continue;
                };
                if !entry.file_type().is_some_and(|kind| kind.is_file()) {
                    return ignore::WalkState::Continue;
                }
                let len = entry.metadata().map(|meta| meta.len()).unwrap_or(u64::MAX);
                if let Some(body) = read_indexable_with_len(entry.path(), len) {
                    let rel = relative(&root, entry.path());
                    let value = each(&rel, body);
                    let _ = found.send((rel, value));
                }
                ignore::WalkState::Continue
            })
        });
    }
    ready
}

/// A file's text, if it is one worth indexing. `None` covers gone, unreadable, too big and binary
/// — all of which mean the same thing here: the index has nothing to say about it.
fn read_indexable(path: &std::path::Path) -> Option<String> {
    let len = std::fs::metadata(path).ok()?.len();
    read_indexable_with_len(path, len)
}

fn read_indexable_with_len(path: &std::path::Path, len: u64) -> Option<String> {
    if !text::indexable(path, len) {
        return None;
    }
    std::fs::read_to_string(path).ok()
}
