//! The harness conversations kept on disk, and Kubiq's own track of the ones it ran.
//!
//! "Session" here is the library's sense: a resumable harness conversation, named by the
//! harness's own id. It is not a Kubiq session.
//!
//! Two halves. [`list`] asks every harness's own store through
//! `agent_manager::harness::Harness::list_sessions`, for the user's own home and for each
//! account's home. [`HistoryTracks`] is Kubiq's track of the conversations it ran, one file per
//! project, keyed by harness and harness session id. It holds what the harness store does not:
//! the agent, the definition, the naming pass's title and summary, and the launch options (model,
//! thinking level, mode, MCP servers, skills, policies and grants). Unlike a
//! [`crate::conversation_record::ConversationRecord`], no collector removes a row when its
//! conversation ends. The files are `<config root>/harness-history/<project id>.json`. They sit
//! in the config root, so nothing lands in the user's repository. Forgetting a project deletes
//! its file.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use agent_manager::harness;
use agent_manager::history::HarnessSession;
use agent_manager::home::HomeStore;
use chrono::{DateTime, Utc};
use kubiq_proto::history::{HistoryEntry, HistoryTrack};
use kubiq_proto::ids::ProjectId;
use serde::{Deserialize, Serialize};

use crate::atomic::{preserve_aside, write_atomic};

/// The directory of the per-project track files, under the config root.
pub const DIR: &str = "harness-history";
/// The single track file an earlier Kubiq wrote, under the config root. [`HistoryTracks::open`]
/// splits it by project once and removes it.
pub const LEGACY_FILE: &str = "harness-history.json";
/// The most entries one listing answers.
pub const LIST_CAP: usize = 200;
/// The most rows one project's track keeps. The oldest go first.
const TRACK_CAP: usize = 500;
/// The file format this Kubiq writes and reads.
const VERSION: u32 = 1;

/// What Kubiq knows about one harness conversation it ran.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TrackRow {
    pub agent_type: String,
    pub harness_session_id: String,
    /// The account the run asked for. `None` is the user's own home.
    #[serde(default)]
    pub account: Option<String>,
    #[serde(default)]
    pub project_id: Option<ProjectId>,
    /// Where the conversation ran.
    #[serde(default)]
    pub cwd: PathBuf,
    /// Kubiq's title: a rename, the naming pass or the harness's own title.
    #[serde(default)]
    pub title: Option<String>,
    /// The model the conversation last ran on.
    #[serde(default)]
    pub model: Option<String>,
    /// When Kubiq last wrote this row, Unix milliseconds.
    #[serde(default)]
    pub seen_ms: i64,
    #[serde(default)]
    pub track: HistoryTrack,
    /// The read-write folders the launch was granted. Host-side only: the wire track does not
    /// carry them. A resume grants them again.
    #[serde(default)]
    pub grants: Vec<String>,
}

impl TrackRow {
    fn new(agent_type: &str, harness_session_id: &str) -> Self {
        TrackRow {
            agent_type: agent_type.to_string(),
            harness_session_id: harness_session_id.to_string(),
            account: None,
            project_id: None,
            cwd: PathBuf::new(),
            title: None,
            model: None,
            seen_ms: 0,
            track: HistoryTrack::default(),
            grants: Vec::new(),
        }
    }

    fn is(&self, agent_type: &str, harness_session_id: &str) -> bool {
        self.agent_type == agent_type && self.harness_session_id == harness_session_id
    }
}

#[derive(Serialize, Deserialize)]
struct TrackFile {
    version: u32,
    #[serde(default)]
    rows: Vec<TrackRow>,
}

/// One track file read into memory. The rows are newest first.
struct Loaded {
    rows: Vec<TrackRow>,
    /// `false` for a file of a newer version: its rows are kept in memory only.
    writable: bool,
}

/// Read one track file. A missing file is an empty track. A file that does not parse is moved
/// aside. A file of a newer version is read but not written.
fn load(path: &Path) -> Loaded {
    match std::fs::read(path) {
        Err(_) => Loaded {
            rows: Vec::new(),
            writable: true,
        },
        Ok(bytes) => match serde_json::from_slice::<TrackFile>(&bytes) {
            Ok(file) if file.version > VERSION => {
                tracing::warn!(
                    path = %path.display(),
                    version = file.version,
                    "the harness history track is from a newer Kubiq; it is not written"
                );
                Loaded {
                    rows: file.rows,
                    writable: false,
                }
            }
            Ok(file) => Loaded {
                rows: file.rows,
                writable: true,
            },
            Err(error) => {
                tracing::warn!(path = %path.display(), "the harness history track does not parse: {error}");
                if let Err(error) = preserve_aside(path, Utc::now()) {
                    tracing::warn!("the harness history track was not moved aside: {error}");
                }
                Loaded {
                    rows: Vec::new(),
                    writable: true,
                }
            }
        },
    }
}

/// Write one track file whole. `true` when it reached the disk.
fn save(path: &Path, rows: &[TrackRow]) -> bool {
    let file = TrackFile {
        version: VERSION,
        rows: rows.to_vec(),
    };
    match serde_json::to_vec_pretty(&file) {
        Ok(bytes) => match write_atomic(path, &bytes) {
            Ok(()) => true,
            Err(error) => {
                tracing::warn!(path = %path.display(), "the harness history track was not written: {error}");
                false
            }
        },
        Err(error) => {
            tracing::warn!("the harness history track did not serialise: {error}");
            false
        }
    }
}

/// Kubiq's track of the harness conversations it ran, one file per project.
///
/// Each project's file is read on first use, held in memory and written whole through
/// [`write_atomic`] on each change. Shared as an `Arc` because the naming thread and the listing
/// thread read and write it too. A file that does not parse is moved aside. A file of a newer
/// version is left alone, and this track then keeps that project's rows in memory only.
pub struct HistoryTracks {
    /// `<config root>/harness-history`. `None` writes nothing.
    dir: Option<PathBuf>,
    projects: Mutex<HashMap<ProjectId, Loaded>>,
}

impl HistoryTracks {
    /// The track under `root`. A missing directory is an empty track. The single file of an
    /// earlier Kubiq is split by project here, once.
    pub fn open(root: &Path) -> Self {
        let dir = root.join(DIR);
        migrate(&root.join(LEGACY_FILE), &dir);
        HistoryTracks {
            dir: Some(dir),
            projects: Mutex::new(HashMap::new()),
        }
    }

    /// A track that writes nothing.
    pub fn memory() -> Self {
        HistoryTracks {
            dir: None,
            projects: Mutex::new(HashMap::new()),
        }
    }

    /// Delete one project's track, in memory and on disk. Called when the catalogue forgets the
    /// project.
    pub fn forget(&self, project_id: ProjectId) {
        self.lock().remove(&project_id);
        let Some(dir) = &self.dir else {
            return;
        };
        let path = file_for(dir, project_id);
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                tracing::warn!(path = %path.display(), "the harness history track was not removed: {error}")
            }
        }
    }

    /// Every row of one project, newest first.
    pub fn rows(&self, project_id: ProjectId) -> Vec<TrackRow> {
        let mut projects = self.lock();
        self.loaded(&mut projects, project_id).rows.clone()
    }

    /// The row for one harness conversation of one project.
    pub fn get(
        &self,
        project_id: ProjectId,
        agent_type: &str,
        harness_session_id: &str,
    ) -> Option<TrackRow> {
        let mut projects = self.lock();
        self.loaded(&mut projects, project_id)
            .rows
            .iter()
            .find(|row| row.is(agent_type, harness_session_id))
            .cloned()
    }

    /// Change the row for one harness conversation of one project, or add it, then write that
    /// project's file. `seen_ms` is set to `now_ms`, and `project_id` to the project.
    pub fn update(
        &self,
        project_id: ProjectId,
        agent_type: &str,
        harness_session_id: &str,
        now_ms: i64,
        change: impl FnOnce(&mut TrackRow),
    ) {
        if harness_session_id.is_empty() {
            return;
        }
        let mut projects = self.lock();
        let loaded = self.loaded(&mut projects, project_id);
        let at = loaded
            .rows
            .iter()
            .position(|row| row.is(agent_type, harness_session_id));
        let mut row = match at {
            Some(at) => loaded.rows.remove(at),
            None => TrackRow::new(agent_type, harness_session_id),
        };
        let before = row.clone();
        change(&mut row);
        row.project_id = Some(project_id);
        let changed = row != before || at.is_none();
        row.seen_ms = now_ms;
        loaded.rows.insert(0, row);
        loaded.rows.truncate(TRACK_CAP);
        if !changed || !loaded.writable {
            return;
        }
        if let Some(dir) = &self.dir {
            save(&file_for(dir, project_id), &loaded.rows);
        }
    }

    /// One project's track, read from its file on first use.
    fn loaded<'a>(
        &self,
        projects: &'a mut HashMap<ProjectId, Loaded>,
        project_id: ProjectId,
    ) -> &'a mut Loaded {
        projects
            .entry(project_id)
            .or_insert_with(|| match &self.dir {
                Some(dir) => load(&file_for(dir, project_id)),
                None => Loaded {
                    rows: Vec::new(),
                    writable: true,
                },
            })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<ProjectId, Loaded>> {
        self.projects
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// One project's track file.
fn file_for(dir: &Path, project_id: ProjectId) -> PathBuf {
    dir.join(format!("{project_id}.json"))
}

/// Split the single track file of an earlier Kubiq into the per-project files, then remove it.
///
/// Each row goes to its project's file, after the rows that file already holds, at most
/// [`TRACK_CAP`] of them. A row with no project is dropped. The old file is removed only when
/// every project's file was written, so a failed split runs again on the next open. A row the
/// project's file already holds is not added twice. An old file of a newer version is left
/// alone. An old file that does not parse is moved aside.
fn migrate(legacy: &Path, dir: &Path) {
    if !legacy.exists() {
        return;
    }
    let old = load(legacy);
    if !old.writable {
        return;
    }
    let mut by_project: HashMap<ProjectId, Vec<TrackRow>> = HashMap::new();
    for row in old.rows {
        if let Some(project_id) = row.project_id {
            by_project.entry(project_id).or_default().push(row);
        }
    }
    let mut split = true;
    for (project_id, rows) in by_project {
        let path = file_for(dir, project_id);
        let mut loaded = load(&path);
        if !loaded.writable {
            split = false;
            continue;
        }
        for row in rows {
            if !loaded
                .rows
                .iter()
                .any(|kept| kept.is(&row.agent_type, &row.harness_session_id))
            {
                loaded.rows.push(row);
            }
        }
        loaded.rows.truncate(TRACK_CAP);
        split &= save(&path, &loaded.rows);
    }
    if !split {
        tracing::warn!(path = %legacy.display(), "the harness history track was not split by project; it is kept");
        return;
    }
    match std::fs::remove_file(legacy) {
        Ok(()) => {
            tracing::info!(path = %legacy.display(), "split the harness history track by project")
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            tracing::warn!(path = %legacy.display(), "the old harness history track was not removed: {error}")
        }
    }
}

/// One store to ask: a harness, and the config home its sessions are in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub agent_type: String,
    /// `None` is the user's own home.
    pub account: Option<String>,
    pub home: Option<PathBuf>,
}

/// The stores to ask: the user's own home for every harness in `harnesses`, and each account's
/// home that exists on disk, for a harness that runs from a shared home (`D194`). A harness that
/// keeps its sessions in the per-run directory has no other store to ask.
pub fn sources(harnesses: &[String], accounts: &[String], homes: &HomeStore) -> Vec<Source> {
    let mut out = Vec::new();
    for id in harnesses {
        let Some(found) = harness::resolve(id) else {
            continue;
        };
        out.push(Source {
            agent_type: id.clone(),
            account: None,
            home: None,
        });
        if !found.shares_home() {
            continue;
        }
        for account in accounts {
            if let Some(home) = homes.home(account, id).filter(|home| home.is_dir()) {
                out.push(Source {
                    agent_type: id.clone(),
                    account: Some(account.clone()),
                    home: Some(home),
                });
            }
        }
    }
    out
}

/// Ask every store for the conversations under `root`, and join Kubiq's track. Slow: it reads
/// many files and an ACP harness may start its agent to answer. Run it off the coordinator.
pub fn list(sources: &[Source], root: &Path, tracks: &[TrackRow]) -> Vec<HistoryEntry> {
    let mut found = Vec::new();
    for source in sources {
        let Some(found_harness) = harness::resolve(&source.agent_type) else {
            continue;
        };
        match found_harness.list_sessions(source.home.as_deref(), root) {
            Ok(sessions) => found.extend(
                sessions
                    .into_iter()
                    .map(|session| (source.agent_type.clone(), source.account.clone(), session)),
            ),
            Err(error) => tracing::warn!(
                harness = %source.agent_type,
                account = ?source.account,
                "the harness's sessions were not listed: {error:#}"
            ),
        }
    }
    join(found, root, tracks)
}

/// Map each harness answer onto the wire, join the track, drop duplicates, newest first, at most
/// [`LIST_CAP`]. A session that ran outside `root` is dropped: a resume from the project could
/// not reach it.
pub fn join(
    found: Vec<(String, Option<String>, HarnessSession)>,
    root: &Path,
    tracks: &[TrackRow],
) -> Vec<HistoryEntry> {
    let mut entries: Vec<HistoryEntry> = found
        .into_iter()
        .filter_map(|(agent_type, account, session)| {
            let rel = session.cwd.strip_prefix(root).ok()?;
            let rel_path =
                (!rel.as_os_str().is_empty()).then(|| rel.to_string_lossy().into_owned());
            let mut entry = HistoryEntry {
                agent_type,
                harness_session_id: session.id,
                account,
                rel_path,
                title: session.title,
                model: session.model,
                updated_at: DateTime::from_timestamp_millis(session.updated_at_ms)
                    .unwrap_or_default(),
                context_tokens: session.context_tokens,
                context_window: session.context_window,
                kubiq: None,
            };
            if let Some(row) = tracks.iter().find(|row| {
                row.agent_type == entry.agent_type
                    && row.harness_session_id == entry.harness_session_id
            }) {
                entry.title = row.title.clone().or(entry.title);
                entry.model = entry.model.or_else(|| row.model.clone());
                entry.kubiq = Some(row.track.clone());
            }
            Some(entry)
        })
        .collect();
    entries.sort_by_key(|entry| std::cmp::Reverse(entry.updated_at));
    let mut seen = HashSet::new();
    entries
        .retain(|entry| seen.insert((entry.agent_type.clone(), entry.harness_session_id.clone())));
    entries.truncate(LIST_CAP);
    entries
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(id: &str, cwd: &Path, at: i64) -> HarnessSession {
        HarnessSession {
            id: id.to_string(),
            cwd: cwd.to_path_buf(),
            title: Some(format!("harness {id}")),
            model: None,
            updated_at_ms: at,
            context_tokens: Some(10),
            context_window: None,
        }
    }

    #[test]
    fn the_join_maps_dedupes_sorts_and_prefers_kubiqs_title() {
        let root = Path::new("/p");
        let mut row = TrackRow::new("claude-code", "b");
        row.title = Some("ours".to_string());
        row.model = Some("opus".to_string());
        row.track.summary = Some("five words".to_string());
        row.track.skills = vec!["review".to_string()];
        row.track.policies = vec!["offline".to_string()];
        row.grants = vec!["/shared".to_string()];
        let found = vec![
            ("claude-code".to_string(), None, session("a", root, 1_000)),
            (
                "claude-code".to_string(),
                Some("work".to_string()),
                session("b", &root.join("sub/dir"), 3_000),
            ),
            ("claude-code".to_string(), None, session("b", root, 2_000)),
            (
                "codex".to_string(),
                None,
                session("c", Path::new("/elsewhere"), 4_000),
            ),
        ];
        let entries = join(found, root, &[row]);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].harness_session_id, "b");
        assert_eq!(entries[0].account.as_deref(), Some("work"));
        assert_eq!(entries[0].rel_path.as_deref(), Some("sub/dir"));
        assert_eq!(entries[0].title.as_deref(), Some("ours"));
        assert_eq!(entries[0].model.as_deref(), Some("opus"));
        assert_eq!(entries[0].updated_at.timestamp_millis(), 3_000);
        assert_eq!(
            entries[0]
                .kubiq
                .as_ref()
                .and_then(|track| track.summary.as_deref()),
            Some("five words")
        );
        let track = entries[0].kubiq.as_ref().unwrap();
        assert_eq!(track.skills, vec!["review".to_string()]);
        assert_eq!(track.policies, vec!["offline".to_string()]);
        assert_eq!(entries[1].harness_session_id, "a");
        assert_eq!(entries[1].rel_path, None);
        assert_eq!(entries[1].title.as_deref(), Some("harness a"));
        assert!(entries[1].kubiq.is_none());
    }

    #[test]
    fn the_track_survives_a_reopen_and_moves_a_corrupt_file_aside() {
        let dir = tempfile::tempdir().unwrap();
        let project = ProjectId::generate();
        let other = ProjectId::generate();
        let tracks = HistoryTracks::open(dir.path());
        tracks.update(project, "codex", "s1", 5, |row| {
            row.title = Some("first".to_string())
        });
        tracks.update(project, "codex", "s1", 6, |row| {
            row.track.mode = Some("auto".to_string());
            row.track.mcps = vec!["github".to_string()];
            row.grants = vec!["/shared".to_string()];
        });
        tracks.update(project, "codex", "", 7, |row| {
            row.title = Some("ignored".to_string())
        });
        tracks.update(other, "codex", "s2", 8, |row| {
            row.title = Some("elsewhere".to_string())
        });
        assert!(
            dir.path()
                .join(DIR)
                .join(format!("{project}.json"))
                .is_file()
        );
        assert!(dir.path().join(DIR).join(format!("{other}.json")).is_file());

        let reopened = HistoryTracks::open(dir.path());
        let row = reopened.get(project, "codex", "s1").unwrap();
        assert_eq!(row.title.as_deref(), Some("first"));
        assert_eq!(row.track.mode.as_deref(), Some("auto"));
        assert_eq!(row.track.mcps, vec!["github".to_string()]);
        assert_eq!(row.grants, vec!["/shared".to_string()]);
        assert_eq!(row.project_id, Some(project));
        assert_eq!(row.seen_ms, 6);
        assert_eq!(reopened.rows(project).len(), 1);
        assert!(reopened.get(project, "codex", "s2").is_none());
        assert_eq!(reopened.rows(other).len(), 1);

        let path = dir.path().join(DIR).join(format!("{project}.json"));
        std::fs::write(&path, b"{ not json").unwrap();
        let broken = HistoryTracks::open(dir.path());
        assert!(broken.rows(project).is_empty());
        let aside = std::fs::read_dir(dir.path().join(DIR))
            .unwrap()
            .flatten()
            .any(|entry| entry.file_name().to_string_lossy().contains(".corrupt-"));
        assert!(aside);
    }

    #[test]
    fn forgetting_a_project_deletes_its_track() {
        let dir = tempfile::tempdir().unwrap();
        let project = ProjectId::generate();
        let tracks = HistoryTracks::open(dir.path());
        tracks.update(project, "codex", "s1", 5, |row| {
            row.title = Some("first".to_string())
        });
        let path = dir.path().join(DIR).join(format!("{project}.json"));
        assert!(path.is_file());
        tracks.forget(project);
        assert!(!path.exists());
        assert!(tracks.rows(project).is_empty());
        tracks.forget(project);
    }

    #[test]
    fn the_old_single_file_is_split_by_project_and_removed() {
        let dir = tempfile::tempdir().unwrap();
        let first = ProjectId::generate();
        let second = ProjectId::generate();
        let row = |id: &str, project: Option<ProjectId>| {
            let mut row = TrackRow::new("claude-code", id);
            row.project_id = project;
            row.title = Some(format!("title {id}"));
            row
        };
        // The second project already holds `b`: the split keeps the newer row and adds `c`.
        let held = HistoryTracks::open(dir.path());
        held.update(second, "claude-code", "b", 9, |row| {
            row.title = Some("kept".to_string())
        });
        let old = TrackFile {
            version: VERSION,
            rows: vec![
                row("a", Some(first)),
                row("b", Some(second)),
                row("c", Some(second)),
                row("orphan", None),
            ],
        };
        let legacy = dir.path().join(LEGACY_FILE);
        std::fs::write(&legacy, serde_json::to_vec(&old).unwrap()).unwrap();

        let tracks = HistoryTracks::open(dir.path());
        assert!(!legacy.exists());
        let first_rows = tracks.rows(first);
        assert_eq!(first_rows.len(), 1);
        assert_eq!(first_rows[0].harness_session_id, "a");
        let second_rows = tracks.rows(second);
        let ids: Vec<&str> = second_rows
            .iter()
            .map(|row| row.harness_session_id.as_str())
            .collect();
        assert_eq!(ids, vec!["b", "c"]);
        assert_eq!(second_rows[0].title.as_deref(), Some("kept"));
        let files = std::fs::read_dir(dir.path().join(DIR)).unwrap().count();
        assert_eq!(files, 2);

        // A newer Kubiq's single file is left where it is.
        let newer = TrackFile {
            version: VERSION + 1,
            rows: vec![row("d", Some(first))],
        };
        std::fs::write(&legacy, serde_json::to_vec(&newer).unwrap()).unwrap();
        let tracks = HistoryTracks::open(dir.path());
        assert!(legacy.exists());
        assert!(tracks.get(first, "claude-code", "d").is_none());
    }

    #[test]
    fn sources_name_the_native_home_and_each_existing_account_home() {
        let dir = tempfile::tempdir().unwrap();
        let homes = HomeStore::new(dir.path());
        let shared = harness::all()
            .into_iter()
            .find(|found| found.shares_home())
            .expect("a built-in harness shares a home");
        let id = shared.id();
        std::fs::create_dir_all(dir.path().join("work").join(&id)).unwrap();
        let found = sources(
            &[id.clone(), "no-such-harness".to_string()],
            &["work".to_string(), "absent".to_string()],
            &homes,
        );
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].account, None);
        assert_eq!(found[1].account.as_deref(), Some("work"));
        assert_eq!(found[1].home, Some(dir.path().join("work").join(&id)));
    }
}
