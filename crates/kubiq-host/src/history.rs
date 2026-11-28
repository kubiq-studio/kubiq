//! The harness conversations kept on disk, and Kubiq's own track of the ones it ran.
//!
//! "Session" here is the library's sense: a resumable harness conversation, named by the
//! harness's own id. It is not a Kubiq session.
//!
//! Two halves. [`list`] asks every harness's own store through
//! `agent_manager::harness::Harness::list_sessions`, for the user's own home and for each
//! account's home. [`HistoryTracks`] is Kubiq's file of the conversations it ran, keyed by
//! harness and harness session id. It holds what the harness store does not: the agent, the
//! definition, the naming pass's title and summary, the thinking level and the mode. Unlike a
//! [`crate::conversation_record::ConversationRecord`], no collector removes a row when its
//! conversation ends. The file is `<config root>/harness-history.json`.

use std::collections::HashSet;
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

/// The track's file name, under the config root.
pub const FILE: &str = "harness-history.json";
/// The most entries one listing answers.
pub const LIST_CAP: usize = 200;
/// The most rows the track keeps. The oldest go first.
const TRACK_CAP: usize = 2000;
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
        }
    }
}

#[derive(Serialize, Deserialize)]
struct TrackFile {
    version: u32,
    #[serde(default)]
    rows: Vec<TrackRow>,
}

/// Kubiq's track of the harness conversations it ran.
///
/// One JSON file, held in memory and written whole through [`write_atomic`] on each change.
/// Shared as an `Arc` because the naming thread and the listing thread read and write it too.
/// A file that does not parse is moved aside. A file of a newer version is left alone, and
/// this track then keeps its rows in memory only.
pub struct HistoryTracks {
    path: Option<PathBuf>,
    rows: Mutex<Vec<TrackRow>>,
}

impl HistoryTracks {
    /// The track under `root`. A missing file is an empty track.
    pub fn open(root: &Path) -> Self {
        let path = root.join(FILE);
        let (rows, writable) = match std::fs::read(&path) {
            Err(_) => (Vec::new(), true),
            Ok(bytes) => match serde_json::from_slice::<TrackFile>(&bytes) {
                Ok(file) if file.version > VERSION => {
                    tracing::warn!(
                        path = %path.display(),
                        version = file.version,
                        "the harness history track is from a newer Kubiq; it is not written"
                    );
                    (file.rows, false)
                }
                Ok(file) => (file.rows, true),
                Err(error) => {
                    tracing::warn!(path = %path.display(), "the harness history track does not parse: {error}");
                    if let Err(error) = preserve_aside(&path, Utc::now()) {
                        tracing::warn!("the harness history track was not moved aside: {error}");
                    }
                    (Vec::new(), true)
                }
            },
        };
        HistoryTracks {
            path: writable.then_some(path),
            rows: Mutex::new(rows),
        }
    }

    /// A track that writes nothing.
    pub fn memory() -> Self {
        HistoryTracks {
            path: None,
            rows: Mutex::new(Vec::new()),
        }
    }

    /// Every row, newest first.
    pub fn rows(&self) -> Vec<TrackRow> {
        self.lock().clone()
    }

    /// The row for one harness conversation.
    pub fn get(&self, agent_type: &str, harness_session_id: &str) -> Option<TrackRow> {
        self.lock()
            .iter()
            .find(|row| {
                row.agent_type == agent_type && row.harness_session_id == harness_session_id
            })
            .cloned()
    }

    /// Change the row for one harness conversation, or add it, then write the file. `seen_ms`
    /// is set to `now_ms`.
    pub fn update(
        &self,
        agent_type: &str,
        harness_session_id: &str,
        now_ms: i64,
        change: impl FnOnce(&mut TrackRow),
    ) {
        if harness_session_id.is_empty() {
            return;
        }
        let mut rows = self.lock();
        let at = rows.iter().position(|row| {
            row.agent_type == agent_type && row.harness_session_id == harness_session_id
        });
        let mut row = match at {
            Some(at) => rows.remove(at),
            None => TrackRow::new(agent_type, harness_session_id),
        };
        let before = row.clone();
        change(&mut row);
        let changed = row != before || at.is_none();
        row.seen_ms = now_ms;
        rows.insert(0, row);
        rows.truncate(TRACK_CAP);
        if !changed {
            return;
        }
        let Some(path) = &self.path else {
            return;
        };
        let file = TrackFile {
            version: VERSION,
            rows: rows.clone(),
        };
        match serde_json::to_vec_pretty(&file) {
            Ok(bytes) => {
                if let Err(error) = write_atomic(path, &bytes) {
                    tracing::warn!(path = %path.display(), "the harness history track was not written: {error}");
                }
            }
            Err(error) => tracing::warn!("the harness history track did not serialise: {error}"),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<TrackRow>> {
        self.rows
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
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
        assert_eq!(entries[1].harness_session_id, "a");
        assert_eq!(entries[1].rel_path, None);
        assert_eq!(entries[1].title.as_deref(), Some("harness a"));
        assert!(entries[1].kubiq.is_none());
    }

    #[test]
    fn the_track_survives_a_reopen_and_moves_a_corrupt_file_aside() {
        let dir = tempfile::tempdir().unwrap();
        let tracks = HistoryTracks::open(dir.path());
        tracks.update("codex", "s1", 5, |row| {
            row.title = Some("first".to_string())
        });
        tracks.update("codex", "s1", 6, |row| {
            row.track.mode = Some("auto".to_string())
        });
        tracks.update("codex", "", 7, |row| {
            row.title = Some("ignored".to_string())
        });
        let reopened = HistoryTracks::open(dir.path());
        let row = reopened.get("codex", "s1").unwrap();
        assert_eq!(row.title.as_deref(), Some("first"));
        assert_eq!(row.track.mode.as_deref(), Some("auto"));
        assert_eq!(row.seen_ms, 6);
        assert_eq!(reopened.rows().len(), 1);

        std::fs::write(dir.path().join(FILE), b"{ not json").unwrap();
        let broken = HistoryTracks::open(dir.path());
        assert!(broken.rows().is_empty());
        let aside = std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .any(|entry| entry.file_name().to_string_lossy().contains(".corrupt-"));
        assert!(aside);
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
