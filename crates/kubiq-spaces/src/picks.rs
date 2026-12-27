//! The instances that the user selected for a space: a connection, a project, an agent, a file.
//!
//! The dialog is one of Kubiq. The script says only that it wants one, and the answer of the user is
//! the permission for that one instance. The host sends the list and takes nothing that is not on it.
//!
//! A connection and a project are kept beside the grants, in [`FILE`]. Each one is bound to the ask
//! that it was selected for ([`crate::grants::Grants::stamp`]), so other code, another project and a
//! changed ask do not get it. The file is read for each check, so a removal holds at the next call.
//! An agent and a file are kept in the memory and go when the space closes.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::grants::{self, Grants};
use crate::manifest::hidden;
use crate::powers::{self, CallError, Code, Env, text};
use crate::proto::{Candidate, Chosen, FileSelect, Held, PickAsk, PickWhat};
use crate::{connections, secrets, workbench};

pub const FILE: &str = "picks.json";
/// The instances that one source of code keeps.
const HELD_CAP: usize = 200;
/// The files of one answer, and of one open space.
pub const FILES_PER_PICK: usize = 64;
pub const FILES_CAP: usize = 512;
const AGENTS_CAP: usize = 64;
/// The candidates of one dialog.
const CANDIDATES_CAP: usize = 1_000;
/// The longest text of the script in the dialog.
const REASON_CHARS: usize = 300;

/// The calls that open the dialog.
pub fn is_pick(op: &str) -> bool {
    matches!(
        op,
        "connections.pick" | "projects.pick" | "agents.pick" | "fs.pick" | "secrets.ask"
    )
}

/// What the user selects and the host keeps in a file.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Connection,
    Project,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
struct Kept {
    kind: Kind,
    id: String,
    /// The consent row that it belongs to, and [`Grants::stamp`] of it.
    row: String,
    stamp: String,
    label: String,
    #[serde(default)]
    detail: String,
}

impl Kept {
    fn key(&self) -> String {
        format!("{}:{}", self.stamp, self.id)
    }
    fn counts(&self, grants: &Grants) -> bool {
        grants.stamp(&self.row).as_ref() == Some(&self.stamp)
    }
}

/// A file or a folder that the user selected. The real path never leaves the host.
pub struct PickedFile {
    pub(crate) real: PathBuf,
    pub(crate) name: String,
    pub(crate) dir: bool,
    /// Decided when the user selected it, so a later ask changes nothing about it.
    pub(crate) write: bool,
}

#[derive(Default)]
struct Session {
    files: Vec<Arc<PickedFile>>,
    /// Each agent with its project.
    agents: Vec<(String, String)>,
}

#[derive(Default)]
pub struct Picks {
    dir: PathBuf,
    session: Mutex<Session>,
}

impl fmt::Debug for Picks {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Picks")
    }
}

/// One change of a file at a time, also from two windows.
static WRITING: Mutex<()> = Mutex::new(());

fn load(dir: &Path) -> Vec<Kept> {
    let bytes = std::fs::read(dir.join(FILE)).ok();
    bytes
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn change(dir: &Path, change: impl FnOnce(&mut Vec<Kept>)) -> std::io::Result<()> {
    let _one = WRITING.lock().unwrap_or_else(|e| e.into_inner());
    let mut all = load(dir);
    change(&mut all);
    let over = all.len().saturating_sub(HELD_CAP);
    all.drain(..over);
    std::fs::create_dir_all(dir)?;
    powers::write_atomic(&dir.join(FILE), &serde_json::to_vec_pretty(&all)?)
}

/// What the user selected before and what still counts, for the card.
pub fn held(dir: &Path, grants: &Grants) -> Vec<Held> {
    let counts = load(dir).into_iter().filter(|k| k.counts(grants));
    counts
        .map(|kept| Held {
            key: kept.key(),
            kind: match kept.kind {
                Kind::Connection => "Connection",
                Kind::Project => "Project",
            }
            .into(),
            label: kept.label,
            detail: kept.detail,
        })
        .collect()
}

/// Take one back.
pub fn forget(dir: &Path, key: &str) -> std::io::Result<()> {
    change(dir, |all| all.retain(|k| k.key() != key))
}

impl Picks {
    pub fn new(dir: PathBuf) -> Picks {
        Picks {
            dir,
            ..Picks::default()
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The ids that the user selected for the consent row `row`.
    pub fn ids(&self, grants: &Grants, kind: Kind, row: &str) -> Vec<String> {
        let all = load(&self.dir).into_iter();
        all.filter(|k| k.kind == kind && k.row == row && k.counts(grants))
            .map(|k| k.id)
            .collect()
    }

    /// The project of an agent that the user selected.
    pub fn agent(&self, id: &str) -> Option<String> {
        let session = self.session.lock().unwrap();
        let found = session.agents.iter().find(|(agent, _)| agent == id);
        found.map(|(_, project)| project.clone())
    }

    pub(crate) fn file(&self, n: usize) -> Option<Arc<PickedFile>> {
        self.session.lock().unwrap().files.get(n).cloned()
    }
}

/// An open dialog, with what only the host knows about its list.
pub(crate) struct Asking {
    pub ask: PickAsk,
    /// The row that allows it.
    row: String,
    /// What the script gets for each candidate, and the project of an agent.
    records: BTreeMap<String, (Value, String)>,
}

/// Check that the space may ask, and collect what there is to select. This may wait.
pub(crate) fn prepare(env: &Env, op: &str, args: &Value) -> Result<Asking, CallError> {
    let mut records = BTreeMap::new();
    let mut candidates = Vec::new();
    let mut add = |id: &str, label: &str, detail: String, record: Value, place: &str| {
        if candidates.len() < CANDIDATES_CAP {
            candidates.push(Candidate {
                id: id.into(),
                label: label.into(),
                detail,
            });
            records.insert(id.to_string(), (record, place.to_string()));
        }
    };
    let reason = words(args, "reason").or_else(|| words(args, "title"));
    let (what, gives, row) = match op {
        "connections.pick" => {
            let provider = text(args, "provider")?;
            let (spec, row) = connections::row(env, &provider)?;
            for c in connections::known(env)? {
                if c.provider == provider {
                    let place = c.instance.iter().chain([&c.account]);
                    let place: Vec<&str> = place.map(String::as_str).collect();
                    add(&c.id, &c.label, place.join(" · "), json!(c), "");
                }
            }
            let gives = connections::gives(spec);
            (PickWhat::Connection { provider }, gives, row)
        }
        "projects.pick" => {
            let (gives, row) = workbench::may_pick_project(env)?;
            for p in env.desk.projects()?.iter() {
                add(&p.id, &p.name, String::new(), json!(p), "");
            }
            (PickWhat::Project, gives, row.into())
        }
        "agents.pick" => {
            let row = workbench::may_message(env)?;
            for (project, agent) in workbench::agents_to_pick(env)? {
                let name = agent.title.as_ref().unwrap_or(&agent.name);
                let detail = format!("{} · {}", project.name, agent.harness);
                add(&agent.id, name, detail, json!(agent), &project.id);
            }
            let gives = "The space can then send texts to this agent until it closes. The agent acts on them as if you wrote them.";
            (PickWhat::Agent, gives.into(), row.into())
        }
        "fs.pick" => file_ask(env, args)?,
        "secrets.ask" => {
            let spec = secrets::may_ask(env, &text(args, "name")?)?;
            let what = PickWhat::Secret {
                name: spec.name.clone(),
                label: spec.label.clone(),
                hosts: spec.hosts.clone(),
            };
            let gives = format!(
                "Kubiq keeps the value and sends it to {} only. It does not give the value to the space. A service that got it can use it{}.",
                spec.hosts.join(", "),
                match spec.body {
                    true => ", and can keep it as a text that the space then reads",
                    false => "",
                }
            );
            (what, gives, grants::secret_key(&spec.name))
        }
        _ => return Err(CallError::fail(format!("unknown call `{op}`"))),
    };
    Ok(Asking {
        ask: PickAsk {
            what,
            gives,
            reason,
            candidates,
        },
        row,
        records,
    })
}

/// A text of the script for the dialog: on one line, with nothing that cannot be seen.
fn words(args: &Value, key: &str) -> Option<String> {
    let text = args.get(key)?.as_str()?.replace(['\n', '\t'], " ");
    let plain: String = text.chars().filter(|c| !hidden(*c)).collect();
    let short: String = plain.trim().chars().take(REASON_CHARS).collect();
    (!short.is_empty()).then_some(short)
}

fn file_ask(env: &Env, args: &Value) -> Result<(PickWhat, String, String), CallError> {
    let pick = may_open(env)?;
    let select = match args.get("kind") {
        None | Some(Value::Null) => FileSelect::File,
        Some(kind) => FileSelect::deserialize(kind).map_err(|_| {
            CallError::fail("fs: `kind` must be `file`, `files`, `folder` or `save`.")
        })?,
    };
    if select != FileSelect::Save && !pick.read {
        return Err(CallError::not_granted(
            "pick",
            "fs: this space may only ask where to save a file. Add `read = true` to `[permissions.pick]` in space.toml.",
        ));
    }
    let extensions = args.get("extensions").and_then(Value::as_array);
    let extensions = extensions.into_iter().flatten().filter_map(Value::as_str);
    let plain = |e: &&str| {
        !e.is_empty() && e.len() <= 16 && e.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.')
    };
    let extensions = extensions.map(|e| e.trim_start_matches('.')).filter(plain);
    let name = words(args, "name").filter(|n| !n.contains(['/', '\\']) && !n.starts_with('.'));
    let gives = match (select, pick.write) {
        (FileSelect::Save, _) => "The space can then write this file until it closes.",
        (FileSelect::Folder, false) => {
            "The space can then read all that is in this folder until it closes."
        }
        (FileSelect::Folder, true) => {
            "The space can then read and change all that is in this folder until it closes."
        }
        (_, false) => "The space can then read what you select until it closes.",
        (_, true) => "The space can then read and change what you select until it closes.",
    };
    let what = PickWhat::File {
        select,
        extensions: extensions.take(32).map(str::to_string).collect(),
        name,
    };
    Ok((what, gives.into(), grants::PICK.into()))
}

/// Did the user allow `[permissions.pick]`?
pub(crate) fn may_open(env: &Env) -> Result<&crate::manifest::Pick, CallError> {
    let Some(pick) = &env.manifest.permissions.pick else {
        return Err(CallError::not_granted(
            "pick",
            "fs: this space may not ask for files. Add `[permissions.pick]` to space.toml.",
        ));
    };
    if !env.grants.allowed(grants::PICK) {
        return Err(CallError::denied(
            "pick",
            "fs: the user does not let this space ask for files.",
        ));
    }
    Ok(pick)
}

/// Take the answer of the user. Each part of it is checked here, because it comes in a message.
pub(crate) fn accept(env: &Env, asking: &Asking, chosen: Chosen) -> Result<Value, CallError> {
    let Asking { ask, row, records } = asking;
    let Some(first) = chosen.0.first() else {
        return Ok(match ask.what {
            PickWhat::File { .. } => json!([]),
            PickWhat::Secret { .. } => json!(false),
            _ => Value::Null,
        });
    };
    let one = chosen.0.len() == 1;
    match &ask.what {
        PickWhat::File { select, .. } => {
            let most = match select {
                FileSelect::Files => FILES_PER_PICK,
                _ => 1,
            };
            if chosen.0.len() > most {
                return Err(CallError::new(
                    Code::TooLarge,
                    format!("fs: {most} is the limit for one selection."),
                ));
            }
            let write = env.manifest.permissions.pick.as_ref();
            let write = write.is_some_and(|p| p.write) || *select == FileSelect::Save;
            let found: Result<Vec<_>, _> = chosen
                .0
                .iter()
                .map(|path| look(Path::new(path), *select, write))
                .collect();
            let mut session = env.live.picks.session.lock().unwrap();
            let found = found?;
            if session.files.len() + found.len() > FILES_CAP {
                return Err(CallError::fail(format!(
                    "fs: a space holds {FILES_CAP} selected files at most."
                )));
            }
            let mut out = Vec::new();
            for (file, size) in found {
                let n = session.files.len();
                out.push(json!({
                    "path": format!("$picked/{n}/{}", file.name),
                    "name": file.name,
                    "size": size,
                    "dir": file.dir,
                }));
                session.files.push(Arc::new(file));
            }
            Ok(Value::Array(out))
        }
        PickWhat::Secret { name, .. } if one => {
            secrets::put(env, name, first)?;
            Ok(json!(true))
        }
        _ => {
            let offered = records.get(first).filter(|_| one);
            let (record, place) = offered.ok_or_else(|| {
                CallError::fail("The answer of the dialog is not one of the entries of its list.")
            })?;
            let kind = match ask.what {
                PickWhat::Connection { .. } => Kind::Connection,
                PickWhat::Agent => {
                    let mut session = env.live.picks.session.lock().unwrap();
                    session.agents.retain(|(agent, _)| agent != first);
                    let over = (session.agents.len() + 1).saturating_sub(AGENTS_CAP);
                    session.agents.drain(..over);
                    session.agents.push((first.clone(), place.clone()));
                    return Ok(record.clone());
                }
                _ => Kind::Project,
            };
            let named = ask.candidates.iter().find(|c| c.id == *first);
            let kept = Kept {
                kind,
                id: first.clone(),
                stamp: env.grants.stamp(row).unwrap_or_default(),
                row: row.clone(),
                label: named.map(|c| c.label.clone()).unwrap_or_default(),
                detail: named.map(|c| c.detail.clone()).unwrap_or_default(),
            };
            change(&env.live.picks.dir, |all| {
                all.retain(|k| k.key() != kept.key());
                all.push(kept);
            })
            .map_err(|e| CallError::fail(format!("The selection was not saved: {}", e.kind())))?;
            Ok(record.clone())
        }
    }
}

/// One selected path, as it is on the disk now. An error says nothing about the path.
fn look(path: &Path, select: FileSelect, write: bool) -> Result<(PickedFile, u64), CallError> {
    let bad = |why: &str| CallError::fail(format!("fs: the selection {why}"));
    let climbs = path.components().any(|c| matches!(c, Component::ParentDir));
    if !path.is_absolute() || climbs {
        return Err(bad("is not a full path."));
    }
    let gone = |e: std::io::Error| bad(&format!("cannot be opened: {}.", e.kind()));
    let (real, meta) = if select == FileSelect::Save {
        let parent = path.parent().ok_or_else(|| bad("names no file."))?;
        let name = path.file_name().ok_or_else(|| bad("names no file."))?;
        let real = parent.canonicalize().map_err(gone)?.join(name);
        let meta = real.symlink_metadata().ok();
        if meta.as_ref().is_some_and(|m| m.file_type().is_symlink()) {
            return Err(bad("is a link. A write never follows one."));
        }
        (real, meta)
    } else {
        let real = path.canonicalize().map_err(gone)?;
        let meta = std::fs::metadata(&real).map_err(gone)?;
        (real, Some(meta))
    };
    let dir = select == FileSelect::Folder;
    if let Some(meta) = &meta
        && (meta.is_dir() != dir || !(dir || meta.is_file()))
    {
        return Err(bad(match dir {
            true => "is not a folder.",
            false => "is not a file.",
        }));
    }
    let name = match real.file_name() {
        Some(name) => name.to_string_lossy().into_owned(),
        None => "root".into(),
    };
    let size = meta.filter(|_| !dir).map_or(0, |m| m.len());
    let file = PickedFile {
        real,
        name,
        dir,
        write,
    };
    Ok((file, size))
}
