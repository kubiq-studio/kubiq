//! The canvases on disk: `sessions/<agent id>/canvas/<canvas id>/`.
//!
//! - `canvas.json` holds everything but the pages: the record, the comments and the messages that
//!   wait for the agent.
//! - `revisions/<number>.json` holds one whole [`CanvasDoc`], its data included.
//!
//! **`canvas.json` is what counts.** A new page is written first and `canvas.json` after it, so a
//! crash between the two leaves a file that nothing names, and the next revision takes its place.
//!
//! **No path comes from the model.** The files of a page are keys inside a JSON file here. They
//! become paths only in `super::save`, and [`page_path`] accepted each one before that.

use std::io;
use std::path::PathBuf;

use kubiq_proto::canvas::{
    CanvasComment, CanvasDoc, CanvasId, CanvasRecord, CanvasState, DATA_BYTES_MAX, ENTRY_FILE,
    FILES_BYTES_MAX, FILES_MAX, Pack, REVISIONS_MAX, RevisionInfo,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::atomic::write_atomic;

/// The kinds of file a page has. Each one is text.
const EXTENSIONS: &[&str] = &[
    "html", "css", "js", "mjs", "json", "svg", "csv", "md", "txt",
];
const PATH_MAX: usize = 120;

/// One canvas as the host keeps it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stored {
    pub record: CanvasRecord,
    /// The conversation it belongs to, by its MCP key.
    pub owner: String,
    pub brief: String,
    #[serde(default)]
    pub comments: Vec<CanvasComment>,
    /// The messages that no turn has answered yet, each as the prompt text it becomes.
    #[serde(default)]
    pub pending: Vec<String>,
    /// How many revisions there were. It counts on when the oldest is dropped.
    #[serde(default)]
    pub last_revision: u64,
    /// The revision that the agent knows. It differs from the current one after the user went back.
    #[serde(default)]
    pub agent_revision: u64,
}

impl Stored {
    pub fn new(owner: &str, title: String, brief: String, packs: Vec<Pack>) -> Self {
        Self {
            record: CanvasRecord {
                id: CanvasId::generate(),
                title,
                state: CanvasState::Idle,
                status: String::new(),
                revisions: Vec::new(),
                current: 0,
                packs,
                waiting: 0,
                model: None,
                saves: 0,
            },
            owner: owner.to_string(),
            brief,
            comments: Vec::new(),
            pending: Vec::new(),
            last_revision: 0,
            agent_revision: 0,
        }
    }

    pub fn closed(&self) -> bool {
        self.record.state == CanvasState::Closed
    }
}

/// Whether `path` can name a file of a page. The error is for the agent.
pub fn page_path(path: &str) -> Result<(), String> {
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.');
    let part = |part: &str| {
        !part.is_empty()
            && !part.starts_with('.')
            && !part.ends_with('.')
            && part.chars().all(plain)
    };
    if path.len() > PATH_MAX || !path.split('/').all(part) {
        return Err(format!(
            "\"{}\" is not a path of a page. Give a relative path of letters, digits, `-`, `_` and \
             `.`, with no part that starts with a dot.",
            super::clip(path, PATH_MAX)
        ));
    }
    let name = path.rsplit('/').next().unwrap_or(path);
    match name.rsplit_once('.') {
        Some((_, extension)) if EXTENSIONS.contains(&extension) => Ok(()),
        _ => Err(format!(
            "\"{path}\": a page has only text files: {}.",
            EXTENSIONS.join(", ")
        )),
    }
}

/// Whether the files and the data are inside the limits. The error is for the agent.
pub fn check(doc: &CanvasDoc) -> Result<(), String> {
    for path in doc.files.keys() {
        page_path(path)?;
    }
    if !doc.files.contains_key(ENTRY_FILE) {
        return Err(format!("the page needs the file {ENTRY_FILE}"));
    }
    // One name for one file, also on a disk that ignores case, and no file that is a folder too.
    let names: Vec<String> = doc.files.keys().map(|it| it.to_lowercase()).collect();
    for (at, name) in names.iter().enumerate() {
        let clash = |other: &String| other == name || other.starts_with(&format!("{name}/"));
        if names.iter().enumerate().any(|(i, it)| i != at && clash(it)) {
            return Err(format!("two files of the page have the name \"{name}\""));
        }
    }
    if doc.files.len() > FILES_MAX {
        return Err(format!("a page has {FILES_MAX} files at most"));
    }
    let size: usize = doc
        .files
        .iter()
        .map(|(path, text)| path.len() + text.len())
        .sum();
    if size > FILES_BYTES_MAX {
        return Err(format!(
            "the files of a page have {} KB at most, and these have {}",
            FILES_BYTES_MAX / 1024,
            size.div_ceil(1024)
        ));
    }
    check_data(&doc.data)
}

pub fn check_data(data: &Value) -> Result<(), String> {
    if data.to_string().len() > DATA_BYTES_MAX {
        return Err(format!("`data` has {} KB at most", DATA_BYTES_MAX / 1024));
    }
    Ok(())
}

pub struct Store {
    sessions: PathBuf,
}

impl Store {
    pub fn new(sessions: PathBuf) -> Self {
        Self { sessions }
    }

    fn home(&self, agent: &str) -> PathBuf {
        self.sessions.join(agent).join("canvas")
    }

    fn dir(&self, agent: &str, id: &CanvasId) -> PathBuf {
        self.home(agent).join(id.as_str())
    }

    fn page(&self, agent: &str, id: &CanvasId, number: u64) -> PathBuf {
        self.dir(agent, id)
            .join("revisions")
            .join(format!("{number}.json"))
    }

    /// One canvas. `None` when there is none, or when its file does not read, which is logged.
    pub fn load(&self, agent: &str, id: &CanvasId) -> Option<Stored> {
        read(self.dir(agent, id).join("canvas.json"))
    }

    pub fn save(&self, agent: &str, stored: &Stored) -> io::Result<()> {
        let bytes = serde_json::to_vec(stored).map_err(io::Error::other)?;
        let dir = self.dir(agent, &stored.record.id);
        write_atomic(&dir.join("canvas.json"), &bytes)
    }

    /// The page of one revision.
    pub fn doc(&self, agent: &str, id: &CanvasId, number: u64) -> Option<CanvasDoc> {
        read(self.page(agent, id, number))
    }

    pub fn save_doc(&self, agent: &str, id: &CanvasId, doc: &CanvasDoc) -> io::Result<()> {
        let bytes = serde_json::to_vec(doc).map_err(io::Error::other)?;
        write_atomic(&self.page(agent, id, doc.revision), &bytes)
    }

    /// Add `doc` as the newest revision and show it. The caller saves `stored` right after, and
    /// then takes the pages of the revisions this answers away with [`Self::drop_docs`].
    pub fn add(
        &self,
        agent: &str,
        stored: &mut Stored,
        doc: &mut CanvasDoc,
        at: i64,
        note: String,
    ) -> io::Result<Vec<u64>> {
        doc.revision = stored.last_revision + 1;
        self.save_doc(agent, &stored.record.id, doc)?;
        stored.last_revision = doc.revision;
        stored.agent_revision = doc.revision;
        stored.record.current = doc.revision;
        stored.record.packs = doc.packs.clone();
        stored.record.revisions.push(RevisionInfo {
            number: doc.revision,
            at,
            note,
        });
        let over = stored.record.revisions.len().saturating_sub(REVISIONS_MAX);
        let dropped = stored.record.revisions.drain(..over);
        Ok(dropped.map(|it| it.number).collect())
    }

    pub fn drop_docs(&self, agent: &str, id: &CanvasId, numbers: &[u64]) {
        for number in numbers {
            let _ = std::fs::remove_file(self.page(agent, id, *number));
        }
    }

    /// The ids of an agent's canvases, oldest first: a ULID sorts by the time it was made.
    pub fn ids(&self, agent: &str) -> Vec<CanvasId> {
        let Ok(entries) = std::fs::read_dir(self.home(agent)) else {
            return Vec::new();
        };
        let mut ids: Vec<CanvasId> = entries
            .flatten()
            .filter_map(|entry| CanvasId::parse(entry.file_name().to_str()?))
            .collect();
        ids.sort();
        ids
    }

    /// Take away the directory of a deleted conversation, which a write in flight brought back.
    pub fn remove(&self, agent: &str) {
        let _ = std::fs::remove_dir_all(self.sessions.join(agent));
    }
}

fn read<T: serde::de::DeserializeOwned>(path: PathBuf) -> Option<T> {
    let bytes = std::fs::read(&path).ok()?;
    serde_json::from_slice(&bytes)
        .inspect_err(|error| tracing::warn!("{} does not read: {error}", path.display()))
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(files: &[(&str, &str)]) -> CanvasDoc {
        CanvasDoc {
            files: files
                .iter()
                .map(|(path, text)| (path.to_string(), text.to_string()))
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn a_path_of_a_page_stays_inside_it() {
        for good in ["index.html", "js/app.js", "a-b/c_d.v2.css", "data.json"] {
            assert_eq!(page_path(good), Ok(()), "{good}");
        }
        for bad in [
            "",
            "/etc/passwd.txt",
            "../a.js",
            "a/../b.js",
            "a//b.js",
            "./a.js",
            ".env.txt",
            "a/.git/x.js",
            "a\\b.js",
            "C:/a.js",
            "a.js\0",
            "a b.js",
            "run.sh",
            "Makefile",
            "a.js.",
            &format!("{}.js", "x".repeat(200)),
        ] {
            assert!(page_path(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_page_has_limits() {
        assert_eq!(check(&page(&[("index.html", "x")])), Ok(()));
        let refused = |doc: &CanvasDoc| check(doc).unwrap_err();
        assert!(refused(&page(&[("a.js", "")])).contains(ENTRY_FILE));
        let big = "x".repeat(FILES_BYTES_MAX);
        assert!(refused(&page(&[("index.html", &big)])).contains("KB at most"));
        let mut many = page(&[("index.html", "")]);
        for n in 0..FILES_MAX {
            many.files.insert(format!("{n}.js"), String::new());
        }
        assert!(refused(&many).contains("files at most"));
        assert!(refused(&page(&[("index.html", ""), ("Index.html", "")])).contains("two files"));
        assert!(
            refused(&page(&[
                ("index.html", ""),
                ("a.js", ""),
                ("a.js/b.js", "")
            ]))
            .contains("two files")
        );
        let mut data = page(&[("index.html", "")]);
        data.data = Value::String("x".repeat(DATA_BYTES_MAX));
        assert!(refused(&data).contains("`data`"));
    }

    #[test]
    fn a_canvas_round_trips_and_keeps_its_newest_revisions() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::new(root.path().to_path_buf());
        let mut stored = Stored::new("agent", "T".into(), "B".into(), Vec::new());
        let id = stored.record.id.clone();
        for _ in 0..REVISIONS_MAX + 2 {
            let mut doc = page(&[("index.html", "x")]);
            let dropped = store
                .add("agent", &mut stored, &mut doc, 1, String::new())
                .unwrap();
            store.save("agent", &stored).unwrap();
            store.drop_docs("agent", &id, &dropped);
        }
        std::fs::create_dir_all(root.path().join("agent/canvas/can_nope")).unwrap();

        assert_eq!(store.ids("agent"), vec![id.clone()]);
        assert_eq!(store.load("agent", &id), Some(stored.clone()));
        let record = &stored.record;
        assert_eq!(record.revisions.len(), REVISIONS_MAX);
        assert_eq!((record.revisions[0].number, record.current), (3, 52));
        assert!(store.doc("agent", &id, 2).is_none());
        assert!(store.doc("agent", &id, 3).is_some());
        assert!(store.load("another", &id).is_none());
    }
}
