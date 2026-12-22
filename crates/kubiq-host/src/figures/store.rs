//! The figures on disk: `sessions/<agent id>/figures/<fig id>.json`, one file per figure.
//!
//! **No path comes from the model.** An agent is named by the key its URL carries, which the host
//! minted, and a figure by a [`FigureId`], whose strict form has no separator.

use std::io;
use std::path::PathBuf;

use kubiq_proto::figure::{FigureId, FigureRecord, FigureState, Format};
use serde::{Deserialize, Serialize};

use crate::atomic::write_atomic;

/// How much work a brief is worth, which decides the model.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Detail {
    /// The fast model, where a definition names one.
    Simple,
    #[default]
    Rich,
}

/// What a brief asked for beside its text, kept so that *Retry* can ask for the same again.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Commission {
    #[serde(default)]
    pub detail: Detail,
    /// Files of the project, as the agent named them. Confined again at each read.
    #[serde(default)]
    pub files: Vec<String>,
    #[serde(default)]
    pub format: Option<Format>,
}

/// One figure as the host keeps it: what a window gets, and what only the host needs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stored {
    pub figure: FigureRecord,
    /// The agent that drew it, by its MCP key.
    pub owner: String,
    /// How many revisions have shown. It counts on when the oldest revision is dropped.
    #[serde(default)]
    pub version: u64,
    /// How many calls this figure took, the failed ones included.
    #[serde(default)]
    pub attempts: u32,
    /// The estimated tokens of every source written for it.
    #[serde(default)]
    pub source_tokens: u64,
    /// It was held back once for its findings, so it is never held back again.
    #[serde(default)]
    pub held_back: bool,
    /// Present where a background agent draws it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commission: Option<Commission>,
}

impl Stored {
    pub fn new(owner: &str, title: String) -> Self {
        Self {
            figure: FigureRecord {
                id: FigureId::generate(),
                title,
                state: FigureState::Ready,
                revisions: Vec::new(),
                brief: None,
                model: None,
            },
            owner: owner.to_string(),
            version: 0,
            attempts: 0,
            source_tokens: 0,
            held_back: false,
            commission: None,
        }
    }

    /// Whether a window may have it. A figure whose only attempt was held back may not. A card that
    /// waits for a background agent, or that failed, may.
    pub fn shown(&self) -> bool {
        self.version > 0 || self.figure.state != FigureState::Ready
    }
}

pub struct Store {
    sessions: PathBuf,
}

impl Store {
    pub fn new(sessions: PathBuf) -> Self {
        Self { sessions }
    }

    fn dir(&self, agent: &str) -> PathBuf {
        self.sessions.join(agent).join("figures")
    }

    fn path(&self, agent: &str, id: &FigureId) -> PathBuf {
        self.dir(agent).join(format!("{id}.json"))
    }

    /// One figure. `None` when there is none, or when its file does not read, which is logged.
    pub fn load(&self, agent: &str, id: &FigureId) -> Option<Stored> {
        let path = self.path(agent, id);
        let bytes = std::fs::read(&path).ok()?;
        serde_json::from_slice(&bytes)
            .inspect_err(|error| tracing::warn!("{} does not read: {error}", path.display()))
            .ok()
    }

    pub fn save(&self, agent: &str, stored: &Stored) -> io::Result<()> {
        let bytes = serde_json::to_vec(stored).map_err(io::Error::other)?;
        write_atomic(&self.path(agent, &stored.figure.id), &bytes)
    }

    /// The ids of an agent's figures, oldest first: a ULID sorts by the time it was made.
    pub fn ids(&self, agent: &str) -> Vec<FigureId> {
        let Ok(entries) = std::fs::read_dir(self.dir(agent)) else {
            return Vec::new();
        };
        let mut ids: Vec<FigureId> = entries
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name();
                FigureId::parse(name.to_str()?.strip_suffix(".json")?)
            })
            .collect();
        ids.sort();
        ids
    }

    pub fn count(&self, agent: &str) -> usize {
        self.ids(agent).len()
    }

    /// Copy every figure of `from` to `to`. Best effort: a figure that does not copy is a card a
    /// fork's history lacks, not a fork that fails.
    pub fn copy(&self, from: &str, to: &str) {
        for id in self.ids(from) {
            let Some(mut stored) = self.load(from, &id) else {
                continue;
            };
            stored.owner = to.to_string();
            if let Err(error) = self.save(to, &stored) {
                tracing::warn!(figure = %id, "a figure was not copied to the fork: {error}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kubiq_proto::figure::{Drawn, Format};

    #[test]
    fn a_figure_round_trips_and_a_stray_file_is_not_one() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::new(root.path().join("sessions"));
        let mut stored = Stored::new("agent", "Title".to_string());
        let mut drawn = Drawn::source_only(Format::Svg, "<svg/>".to_string());
        drawn.width = 12.5;
        stored.figure.revisions.push(drawn);
        stored.version = 1;
        store.save("agent", &stored).unwrap();
        let dir = root.path().join("sessions/agent/figures");
        std::fs::write(dir.join("fig_nope.json"), "{}").unwrap();
        std::fs::write(dir.join("notes.txt"), "").unwrap();

        assert_eq!(store.ids("agent"), vec![stored.figure.id.clone()]);
        assert_eq!(store.load("agent", &stored.figure.id), Some(stored));
        assert_eq!(store.count("another"), 0);
    }

    #[test]
    fn a_file_that_does_not_read_is_no_figure() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::new(root.path().to_path_buf());
        let id = FigureId::generate();
        let path = store.path("agent", &id);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "{").unwrap();
        assert_eq!(store.load("agent", &id), None);
    }
}
