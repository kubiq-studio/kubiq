//! A project's task-source binding and its link table, as one TOML file.
//!
//! `<project data dir>/tasksrc.toml`, found through [`ProjectDirs`] exactly as `tasks.toml` and
//! `kb.toml` are, and already named in `project_dir::GITIGNORE` as a file that travels with the
//! project — it holds references and no material, so a teammate's clone gets a working binding and
//! no credential (`R1`).
//!
//! Two conventions meet here, and both matter:
//!
//! - **[`crate::kb::store`]'s versioned file**: `version` at the top, one atomic write, a missing
//!   file read as an empty default rather than as an error. A project with no binding is the
//!   ordinary case, not a failure.
//! - **`D179`'s unknown-field retention**: a key this build does not know is copied forward on
//!   save instead of being dropped. R1 files the whole layer here *because* `tasks.toml` has no
//!   such bag; a sidecar that repeated the mistake would have answered nothing. A Studio build, or
//!   a later slice, can add a field beside a binding and a plain base can load, edit and save the
//!   file without erasing it.
//!
//! The file holds one binding for each project provider, the way the project works with their items
//! ([`Work`]), the link of each task, and the branches a person linked by hand. A file from before
//! the last three has none of them, and reads with their defaults.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use kubiq_proto::ids::{BindingId, ProjectId, TaskId};
use kubiq_proto::providers::{ItemRef, Way, Work};
use kubiq_proto::tasksrc::RemoteItemId;

use super::{Binding, TaskLink};
use crate::atomic::write_atomic;
use crate::store::project_dir::ProjectDirs;

/// The format this Kubiq writes and understands.
pub const TASKSRC_VERSION: u32 = 1;

/// The file's name under the project's data directory.
pub const TASKSRC_FILE: &str = "tasksrc.toml";

/// Every TOML key a [`Binding`] this build emits can carry. `D179`'s `known_fields`: anything else
/// found on a stored binding belongs to somebody else and is copied forward. Kept in step with the
/// struct by hand, the same obligation `store/file.rs` and `store/mission.rs` carry.
const BINDING_FIELDS: &[&str] = &[
    "id",
    "provider",
    "connection",
    "container",
    "lanes",
    "kinds",
    "priorities",
    "filter",
    "direction",
    "authority",
    "poll",
    "auto_import",
    "setup",
];

/// The same, for a link row. Keyed by `task` rather than `id`, because a link row *is* the pair
/// and has no identity apart from it.
const LINK_FIELDS: &[&str] = &[
    "binding",
    "task",
    "item",
    "container",
    "revision",
    "hash",
    // The task's own side of the per-field hash, and what differs right now (`D188`). Both are
    // this build's fields, so both belong here or the retention would resurrect a cleared one.
    "local",
    "drift",
    "synced_at",
    "state",
    "way",
    "changed",
];

/// The keys of a [`BranchLink`].
const BRANCH_FIELDS: &[&str] = &["binding", "item", "branch"];

/// The keys of the `[work]` table.
const WORK_FIELDS: &[&str] = &["way", "steps"];

/// The keys of a [`Tried`].
const TRIED_FIELDS: &[&str] = &["binding", "task"];

/// A step whose child item was asked for, and nobody knows what came of it. It is written before
/// the call, so an answer that is lost, or a Kubiq that stops, does not make a second child.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tried {
    pub binding: BindingId,
    pub task: TaskId,
}

/// A branch that a person linked to an item by hand.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BranchLink {
    pub binding: BindingId,
    pub item: RemoteItemId,
    pub branch: String,
}

/// The whole file: the bindings, how the project works with them, and the link tables.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TasksrcFile {
    pub version: u32,
    /// One for each project provider.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bindings: Vec<Binding>,
    /// One row per linked task. Pruned on load against nothing here — the worker prunes rows whose
    /// task no longer exists, because only it can see the task list (`R1`'s stated cost).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<TaskLink>,
    #[serde(default)]
    pub work: Work,
    /// The hand-made links between an item and a branch. One for each item.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub branches: Vec<BranchLink>,
    /// The steps with a call for a child item whose end is not known.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tried: Vec<Tried>,
    /// The tasks that had the text of an item and lost their link. The text stays, so the mark does
    /// too. [`save`] keeps this list.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub remote_text: Vec<TaskId>,
}

impl TasksrcFile {
    /// An empty file at this build's version — what a project with no binding reads as.
    pub fn empty() -> Self {
        Self {
            version: TASKSRC_VERSION,
            bindings: Vec::new(),
            links: Vec::new(),
            work: Work::default(),
            branches: Vec::new(),
            tried: Vec::new(),
            remote_text: Vec::new(),
        }
    }

    /// The binding a link row belongs to.
    pub fn binding(&self, id: BindingId) -> Option<&Binding> {
        self.bindings.iter().find(|held| held.id == id)
    }

    /// The binding that the older one-board messages speak about: the first one. `None` is a
    /// project nobody has bound, which is most of them.
    pub fn only_binding(&self) -> Option<&Binding> {
        self.bindings.first()
    }

    pub fn link(&self, task: TaskId) -> Option<&TaskLink> {
        self.links.iter().find(|row| row.task == task)
    }

    /// File a link row, replacing whatever was there for that task. One row per task: a task
    /// linked to two items in two bindings is not a thing the board can draw, and R4 is why.
    pub fn put_link(&mut self, row: TaskLink) {
        self.links.retain(|held| held.task != row.task);
        self.tried.retain(|held| held.task != row.task);
        self.links.push(row);
    }

    /// Add a binding, or replace the one with its id in place.
    pub fn put_binding(&mut self, binding: Binding) {
        match self.bindings.iter_mut().find(|held| held.id == binding.id) {
            Some(held) => *held = binding,
            None => self.bindings.push(binding),
        }
    }

    /// Drop a binding with its link rows. Answers the tasks that lost their link. The tasks
    /// themselves are not touched.
    pub fn drop_binding(&mut self, id: BindingId) -> Vec<TaskId> {
        self.bindings.retain(|held| held.id != id);
        self.branches.retain(|held| held.binding != id);
        self.tried.retain(|held| held.binding != id);
        let gone = self
            .links
            .iter()
            .filter(|row| row.binding == id)
            .map(|row| row.task)
            .collect();
        self.links.retain(|row| row.binding != id);
        gone
    }

    /// The link of the mission or the copy that stands for an item. A mission wins over a copy,
    /// and the newest mission wins over one that is finished.
    pub fn link_of(&self, item: &ItemRef) -> Option<&TaskLink> {
        self.links
            .iter()
            .filter(|row| row.binding == item.provider && row.item == item.item)
            .max_by_key(|row| row.way != Way::Copy)
    }

    /// The branch that a person linked to an item.
    pub fn branch_of(&self, item: &ItemRef) -> Option<&str> {
        self.branches
            .iter()
            .find(|row| row.binding == item.provider && row.item == item.item)
            .map(|row| row.branch.as_str())
    }

    /// Link an item to a branch by hand, or drop that link with `None`.
    pub fn put_branch(&mut self, item: &ItemRef, branch: Option<String>) {
        self.branches
            .retain(|row| row.binding != item.provider || row.item != item.item);
        if let Some(branch) = branch {
            self.branches.push(BranchLink {
                binding: item.provider,
                item: item.item.clone(),
                branch,
            });
        }
    }
}

/// Which tasks of a project have the text of a work item, for everything that shows a task to an
/// agent. Other people wrote that text. The default one reads no file and names no task.
#[derive(Clone, Default)]
pub struct RemoteText(Option<Arc<ProjectDirs>>);

impl RemoteText {
    pub fn new(root: PathBuf) -> Self {
        Self(Some(Arc::new(ProjectDirs::new(root))))
    }

    /// The copies, and the missions that were made for an item, also after their link is gone. A
    /// step with a child item is the planner's own text, so it is not one of them.
    pub fn of(&self, project: ProjectId) -> HashSet<TaskId> {
        let Some(dirs) = &self.0 else {
            return HashSet::new();
        };
        let file = load(&path(dirs, project));
        with_text(&file).chain(file.remote_text.clone()).collect()
    }
}

/// The linked tasks that have the text of an item.
fn with_text(file: &TasksrcFile) -> impl Iterator<Item = TaskId> {
    file.links
        .iter()
        .filter(|row| row.way != Way::Live)
        .map(|row| row.task)
}

/// `<project data dir>/tasksrc.toml` — on the shared side, beside `tasks/`, wherever the project's
/// data went.
pub fn path(dirs: &ProjectDirs, project: ProjectId) -> PathBuf {
    dirs.data(project).tasksrc()
}

/// A project's binding and link table.
///
/// A missing file is a project nobody bound, which is an empty default rather than an error —
/// [`crate::kb::store::load`]'s own convention.
///
/// **A file that this build cannot read is left alone and read as empty**, one from a newer Kubiq
/// too. Believing half of it would be worse than not reading it, and [`save`] refuses to write
/// over it.
pub fn load(path: &Path) -> TasksrcFile {
    read(path).unwrap_or_else(|why| {
        tracing::warn!("{why}");
        TasksrcFile::empty()
    })
}

/// The file, or why it cannot be read.
pub fn read(path: &Path) -> Result<TasksrcFile, String> {
    let why = match std::fs::read_to_string(path) {
        Ok(raw) => match parse(&raw) {
            Ok(file) => return Ok(file),
            Err(why) => why,
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(TasksrcFile::empty());
        }
        Err(error) => error.to_string(),
    };
    Err(format!(
        "{} cannot be read, so Kubiq does not change it: {why}. Repair the file, or move it away.",
        path.display()
    ))
}

/// The parse, split out so it can be exercised without a disk: what a file means is a pure
/// function of its bytes.
pub fn parse(raw: &str) -> Result<TasksrcFile, String> {
    let file: TasksrcFile = toml::from_str(raw).map_err(|error| {
        let line = error
            .span()
            .map_or(1, |span| raw[..span.start].matches('\n').count() + 1);
        format!("line {line}: {}", error.message().replace('\n', " "))
    })?;
    if file.version > TASKSRC_VERSION {
        return Err(format!(
            "it is version {}, and this Kubiq understands {TASKSRC_VERSION}",
            file.version
        ));
    }
    Ok(file)
}

/// Write the whole file, atomically, keeping every key this build does not know.
///
/// The retention is the reason this is not two lines. The fresh document is serialised, the file
/// that is there is re-read, and any key on a matching row — matched by `id` for a binding and by
/// `task` for a link — that is **not** one of this build's own is copied onto the fresh row. A key
/// that *is* one of ours is never copied forward even when the fresh row omits it: an omitted
/// `Option` is a value this save cleared, not one it forgot, and resurrecting it would undo the
/// edit (`D179`, `store/mission.rs`'s own reasoning). Unknown keys at the top level are kept the
/// same way.
///
/// It refuses to write over a file that this build cannot read. A task that had the text of an item
/// in the old file, and has no such link in the new one, goes to [`TasksrcFile::remote_text`].
pub fn save(path: &Path, file: &TasksrcFile) -> std::io::Result<()> {
    let held =
        read(path).map_err(|why| std::io::Error::new(std::io::ErrorKind::InvalidData, why))?;
    let existing = std::fs::read_to_string(path).unwrap_or_default();
    let linked: HashSet<TaskId> = with_text(file).collect();
    let mut remote_text = file.remote_text.clone();
    remote_text.extend(with_text(&held));
    let mut seen = linked;
    remote_text.retain(|task| seen.insert(*task));
    let fresh = TasksrcFile {
        version: TASKSRC_VERSION,
        bindings: file.bindings.clone(),
        links: file.links.clone(),
        work: file.work,
        branches: file.branches.clone(),
        tried: file.tried.clone(),
        remote_text,
    };
    let toml::Value::Table(mut document) = toml::Value::try_from(&fresh)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?
    else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "a task source serialises as a table",
        ));
    };

    if let Ok(old) = existing.parse::<toml::Table>() {
        merge_rows(&mut document, &old, "bindings", &["id"], BINDING_FIELDS);
        merge_rows(&mut document, &old, "links", &["task"], LINK_FIELDS);
        merge_rows(
            &mut document,
            &old,
            "branches",
            &["binding", "item"],
            BRANCH_FIELDS,
        );
        merge_rows(
            &mut document,
            &old,
            "tried",
            &["binding", "task"],
            TRIED_FIELDS,
        );
        if let (Some(toml::Value::Table(fresh)), Some(toml::Value::Table(old))) =
            (document.get_mut("work"), old.get("work"))
        {
            merge_unknown(fresh, old, WORK_FIELDS);
        }
        for (key, value) in &old {
            if matches!(
                key.as_str(),
                "version" | "bindings" | "links" | "work" | "branches" | "tried" | "remote_text"
            ) {
                continue;
            }
            document.entry(key.clone()).or_insert_with(|| value.clone());
        }
    }

    let body = toml::to_string_pretty(&document)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    write_atomic(path, body.as_bytes())
}

/// Copy every unknown key of an old row onto the fresh row with the same key values.
///
/// `store/file.rs::merge_unknown_fields` does this for the catalogue keyed by `id`; a link row has
/// no id of its own, so the key column is a parameter here rather than assumed.
fn merge_rows(
    document: &mut toml::Table,
    old: &toml::Table,
    array_key: &str,
    key_fields: &[&str],
    known_fields: &[&str],
) {
    let Some(toml::Value::Array(old_rows)) = old.get(array_key) else {
        return;
    };
    let Some(toml::Value::Array(fresh_rows)) = document.get_mut(array_key) else {
        return;
    };
    for row in fresh_rows {
        let toml::Value::Table(table) = row else {
            continue;
        };
        let found = old_rows.iter().find_map(|value| match value {
            toml::Value::Table(old)
                if key_fields
                    .iter()
                    .all(|key| table.contains_key(*key) && old.get(*key) == table.get(*key)) =>
            {
                Some(old)
            }
            _ => None,
        });
        if let Some(found) = found {
            merge_unknown(table, found, known_fields);
        }
    }
}

fn merge_unknown(fresh: &mut toml::Table, old: &toml::Table, known_fields: &[&str]) {
    for (name, value) in old {
        if !known_fields.contains(&name.as_str()) {
            fresh.entry(name.clone()).or_insert_with(|| value.clone());
        }
    }
}

/// The default lane map a freshly bound board gets, matched by lane **name**.
///
/// `R5` says match by id, and the stored map is id-keyed from the moment it is written. A
/// *default* has no ids to match against: a board nobody has bound yet is a list of names, and the
/// names everybody uses are the same three. So the seeding is by name, once, at bind time — and
/// from then on the map is ids and a rename at the remote costs nothing.
///
/// The other four Kubiq lanes start unbound deliberately. A board with no "In review" list should
/// not acquire one by guess, and an unmapped column simply never receives a pulled task.
pub fn default_lane_names() -> BTreeMap<&'static str, kubiq_proto::work::Status> {
    use kubiq_proto::work::Status;
    BTreeMap::from([
        ("to do", Status::Backlog),
        ("doing", Status::InProgress),
        ("done", Status::Done),
    ])
}

/// Seed a binding's lane map from the lanes a freshly bound container actually has.
///
/// Case-insensitive and whitespace-trimmed, because "To Do" and "to do" are the same list to
/// everybody but a string comparison. A lane whose name is not one of the three is left unmapped.
pub fn seed_lanes(binding: &mut Binding, lanes: &[kubiq_proto::tasksrc::RemoteLane]) {
    let defaults = default_lane_names();
    for lane in lanes {
        let name = lane.name.trim().to_ascii_lowercase();
        if let Some(status) = defaults.get(name.as_str()) {
            binding.lanes.insert(lane.id.to_string(), *status);
        }
    }
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use kubiq_proto::ids::ConnectionId;
    use kubiq_proto::tasksrc::{
        RemoteContainerId, RemoteItemId, RemoteLane, RemoteLaneId, Revision,
    };
    use kubiq_proto::work::Status;

    use super::*;
    use crate::tasksrc::{Direction, LinkState};

    fn file() -> TasksrcFile {
        let binding = Binding::new(
            "trello",
            ConnectionId::generate(),
            RemoteContainerId::new("board1"),
        );
        let link = TaskLink {
            binding: binding.id,
            task: TaskId::generate(),
            item: RemoteItemId::new("card1"),
            container: RemoteContainerId::new("board1"),
            revision: Revision::new("2026-09-01T00:00:00.000Z"),
            hash: BTreeMap::from([("title".to_string(), "abc".to_string())]),
            local: BTreeMap::from([("title".to_string(), "abc".to_string())]),
            drift: Vec::new(),
            synced_at: Utc::now(),
            state: LinkState::Linked,
            way: kubiq_proto::providers::Way::Copy,
            changed: false,
        };
        TasksrcFile {
            version: TASKSRC_VERSION,
            bindings: vec![binding],
            links: vec![link],
            ..TasksrcFile::empty()
        }
    }

    #[test]
    fn a_project_nobody_bound_reads_as_empty_rather_than_as_an_error() {
        let dir = tempfile::tempdir().expect("a directory");
        let loaded = load(&dir.path().join(TASKSRC_FILE));
        assert_eq!(loaded, TasksrcFile::empty());
        assert!(loaded.only_binding().is_none());
    }

    #[test]
    fn a_binding_and_its_links_round_trip() {
        let dir = tempfile::tempdir().expect("a directory");
        let path = dir.path().join(TASKSRC_FILE);
        let mut original = file();
        original.bindings[0].direction = Direction::TwoWay;
        original.bindings[0]
            .lanes
            .insert("list-a".into(), Status::Done);
        save(&path, &original).expect("it writes");

        let loaded = load(&path);
        assert_eq!(loaded, original);
        assert_eq!(loaded.only_binding().expect("a binding").provider, "trello");
        assert!(loaded.link(original.links[0].task).is_some());
    }

    /// `D179`. The whole reason the layer is filed in a sidecar is that `tasks.toml` drops what it
    /// does not know; a sidecar that did the same would have answered nothing.
    #[test]
    fn a_key_this_build_does_not_know_survives_a_load_edit_and_save() {
        let dir = tempfile::tempdir().expect("a directory");
        let path = dir.path().join(TASKSRC_FILE);
        let original = file();
        save(&path, &original).expect("it writes");

        // A later build — or a Studio one — writes a field beside the binding, beside a link row,
        // and at the top level.
        let raw = std::fs::read_to_string(&path).expect("it reads back");
        let raw = raw
            .replace("[[bindings]]", "[[bindings]]\nstudio_squad = \"green\"")
            .replace("[[links]]", "[[links]]\nstudio_seen_at = \"yesterday\"");
        std::fs::write(&path, format!("studio_epoch = 7\n{raw}")).expect("it writes");

        // This build loads it, changes something of its own, and writes it back.
        let mut loaded = load(&path);
        loaded.bindings[0].poll = 900;
        save(&path, &loaded).expect("it writes again");

        let after = std::fs::read_to_string(&path).expect("it reads back");
        assert!(after.contains("studio_squad"), "{after}");
        assert!(after.contains("studio_seen_at"), "{after}");
        assert!(after.contains("studio_epoch"), "{after}");
        assert!(after.contains("poll = 900"), "{after}");
    }

    /// A field this build *does* know is never copied forward, because an omitted value is one
    /// this save cleared rather than one it forgot.
    #[test]
    fn clearing_a_known_field_is_not_undone_by_the_retention() {
        let dir = tempfile::tempdir().expect("a directory");
        let path = dir.path().join(TASKSRC_FILE);
        let mut original = file();
        original.bindings[0]
            .lanes
            .insert("list-a".into(), Status::Done);
        save(&path, &original).expect("it writes");

        let mut loaded = load(&path);
        loaded.bindings[0].lanes.clear();
        save(&path, &loaded).expect("it writes again");

        assert!(load(&path).bindings[0].lanes.is_empty());
    }

    #[test]
    fn a_file_with_one_binding_and_no_work_table_still_loads() {
        let dir = tempfile::tempdir().expect("a directory");
        let path = dir.path().join(TASKSRC_FILE);
        let original = file();
        save(&path, &original).expect("it writes");
        let mut raw: toml::Table = std::fs::read_to_string(&path).unwrap().parse().unwrap();
        raw.remove("work");
        std::fs::write(&path, raw.to_string()).unwrap();
        assert_eq!(load(&path), original);
    }

    #[test]
    fn several_bindings_the_way_and_a_branch_round_trip_with_unknown_keys() {
        let dir = tempfile::tempdir().expect("a directory");
        let path = dir.path().join(TASKSRC_FILE);
        let mut held = file();
        let first = held.bindings[0].id;
        held.put_binding(Binding::new(
            "other",
            ConnectionId::generate(),
            RemoteContainerId::new("two"),
        ));
        held.work.way = Way::Live;
        let item = ItemRef {
            provider: first,
            item: RemoteItemId::new("card1"),
        };
        held.put_branch(&item, Some("fix/one".into()));
        save(&path, &held).expect("it writes");
        let raw = std::fs::read_to_string(&path).unwrap();
        let raw = raw
            .replace("[work]", "[work]\nstudio_pace = 3")
            .replace("[[branches]]", "[[branches]]\nstudio_by = \"ada\"");
        std::fs::write(&path, raw).unwrap();

        let loaded = load(&path);
        assert_eq!(loaded, held);
        save(&path, &loaded).expect("it writes again");
        let after = std::fs::read_to_string(&path).unwrap();
        assert!(after.contains("studio_pace = 3"), "{after}");
        assert!(after.contains("studio_by"), "{after}");

        let mut loaded = load(&path);
        assert_eq!(loaded.branch_of(&item), Some("fix/one"));
        assert_eq!(loaded.drop_binding(first), vec![held.links[0].task]);
        assert_eq!(loaded.bindings.len(), 1);
        assert!(loaded.links.is_empty() && loaded.branches.is_empty());
    }

    #[test]
    fn a_file_that_this_build_cannot_read_is_left_alone() {
        let dir = tempfile::tempdir().expect("a directory");
        let path = dir.path().join(TASKSRC_FILE);
        let newer = format!("version = {}\n", TASKSRC_VERSION + 1);
        for raw in [newer.as_str(), "version = 1\n[[links"] {
            std::fs::write(&path, raw).unwrap();
            assert_eq!(load(&path), TasksrcFile::empty());
            let why = save(&path, &file()).expect_err("it is refused").to_string();
            assert!(why.contains(TASKSRC_FILE), "{why}");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), raw);
        }
    }

    /// A binding from before the settings of a project provider. It reads with the defaults, and it
    /// stays in step.
    #[test]
    fn a_binding_with_no_setup_loads_as_before() {
        let original = file();
        let mut raw = toml::Table::try_from(&original).unwrap();
        let bindings = raw["bindings"].as_array_mut().unwrap();
        bindings[0].as_table_mut().unwrap().remove("setup");
        let loaded = parse(&raw.to_string()).expect("it reads");
        assert_eq!(loaded, original);
        assert!(loaded.bindings[0].setup.keep_in_step);
    }

    /// The task keeps the text of the item when its link goes, whatever takes the link away.
    #[test]
    fn a_task_that_lost_its_link_keeps_its_mark() {
        let root = tempfile::tempdir().expect("a directory");
        let project = ProjectId::generate();
        let path = path(&ProjectDirs::new(root.path().to_path_buf()), project);
        let mut held = file();
        let task = held.links[0].task;
        save(&path, &held).expect("it writes");
        held.drop_binding(held.bindings[0].id);
        // Two times, because the second one does not see the old link.
        for _ in 0..2 {
            save(&path, &held).expect("it writes");
            held = load(&path);
        }
        let marked = RemoteText::new(root.path().to_path_buf()).of(project);
        assert_eq!(marked, HashSet::from([task]));
    }

    #[test]
    fn the_default_trello_map_is_seeded_by_name_and_stored_by_id() {
        let mut binding = Binding::new(
            "trello",
            ConnectionId::generate(),
            RemoteContainerId::new("board1"),
        );
        let lanes = vec![
            RemoteLane {
                id: RemoteLaneId::new("l1"),
                name: "To Do".into(),
                position: Some(1),
            },
            RemoteLane {
                id: RemoteLaneId::new("l2"),
                name: "doing".into(),
                position: Some(2),
            },
            RemoteLane {
                id: RemoteLaneId::new("l3"),
                name: "Done".into(),
                position: Some(3),
            },
            RemoteLane {
                id: RemoteLaneId::new("l4"),
                name: "Icebox".into(),
                position: Some(4),
            },
        ];
        seed_lanes(&mut binding, &lanes);

        assert_eq!(
            binding.status_of(&RemoteLaneId::new("l1")),
            Some(Status::Backlog)
        );
        assert_eq!(
            binding.status_of(&RemoteLaneId::new("l2")),
            Some(Status::InProgress)
        );
        assert_eq!(
            binding.status_of(&RemoteLaneId::new("l3")),
            Some(Status::Done)
        );
        // A list nobody named stays unbound, and the other four Kubiq lanes with it.
        assert_eq!(binding.status_of(&RemoteLaneId::new("l4")), None);
        assert_eq!(binding.lanes.len(), 3);
    }
}
