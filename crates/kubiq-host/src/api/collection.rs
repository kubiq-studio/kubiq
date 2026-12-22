//! A collection's folder: its tree, its environments, and each change to a file in it.
//!
//! Every path goes through [`crate::files::path`], the containment check of the file family: `..`
//! and an absolute path are refused, and a symlink that leads outside the folder is refused.

use std::io::Read as _;
use std::path::{Component, Path, PathBuf};

use kubiq_http::edit::{self, Edit};
use kubiq_http::model::{Environment, Group};
use kubiq_http::{COLLECTION_FILE, ENVIRONMENTS_DIR, FOLDER_FILE, curl, read};
use kubiq_proto::api::{ApiFound, ApiNode, ItemKind, NewItem, OpenedFile, SaveRefusal};
use kubiq_proto::files::{FileError, PathOp};
use sha2::{Digest as _, Sha256};

use crate::atomic::write_atomic_with;
use crate::files::path::{child, resolve, resolve_for_write, resolve_inside};

/// The largest file that is read as a part of a collection.
const MAX_FILE: u64 = 4 * 1024 * 1024;
/// How deep the item walk goes, and how many entries it looks at.
const MAX_DEPTH: usize = 16;
const MAX_ENTRIES: usize = 10_000;
/// The same for the search for collections in a project.
const FIND_DEPTH: usize = 8;
const FIND_ENTRIES: usize = 200_000;
/// The longest file name made from an item's name, without its extension.
const MAX_SLUG: usize = 60;

/// `rel` with only its plain components, joined with `/`.
pub fn clean(rel: &str) -> Result<String, String> {
    let mut parts = Vec::new();
    for component in Path::new(rel).components() {
        match component {
            Component::Normal(name) => parts.push(name.to_string_lossy().into_owned()),
            Component::CurDir => {}
            _ => return Err("That path leaves the collection.".into()),
        }
    }
    Ok(parts.join("/"))
}

fn is_yaml(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.ends_with(".yml") || name.ends_with(".yaml")
}

/// A name that the item walk does not look at.
fn skipped(name: &str) -> bool {
    name.starts_with('.')
        || name == "node_modules"
        || name == ENVIRONMENTS_DIR
        || name == FOLDER_FILE
        || name == COLLECTION_FILE
}

fn stem(name: &str) -> &str {
    name.rsplit_once('.').map_or(name, |(stem, _)| stem)
}

fn split(rel: &str) -> (&str, &str) {
    rel.rsplit_once('/').unwrap_or(("", rel))
}

fn said(error: FileError) -> String {
    match error {
        FileError::Missing => "The file is not there any more.".into(),
        FileError::WrongKind => "That is not a file.".into(),
        FileError::Refused(why) | FileError::Denied(why) | FileError::Failed(why) => why,
        FileError::Conflict => "A file with that name exists.".into(),
    }
}

fn read_capped(path: &Path) -> Result<String, String> {
    let file = std::fs::File::open(path).map_err(|error| error.to_string())?;
    if !file.metadata().is_ok_and(|meta| meta.is_file()) {
        return Err("That is not a file.".into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_FILE + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() as u64 > MAX_FILE {
        return Err("The file is larger than 4 MB.".into());
    }
    String::from_utf8(bytes).map_err(|_| "The file is not UTF-8 text.".into())
}

/// The text of a file of the collection. `None` is no such file.
pub fn text(root: &Path, rel: &str) -> Result<Option<String>, String> {
    match resolve(root, rel) {
        Ok(path) => read_capped(&path).map(Some),
        Err(FileError::Missing) => Ok(None),
        Err(error) => Err(said(error)),
    }
}

/// `folder.yml` of `folder`, or `opencollection.yml` for the collection. No file is the defaults.
/// A file that cannot be read is an error, because a send without its headers is a wrong send.
pub fn group(root: &Path, folder: Option<&str>) -> Result<Group, String> {
    let rel = folder.map_or(COLLECTION_FILE.to_string(), |f| child(f, FOLDER_FILE));
    match text(root, &rel)? {
        Some(text) => read::group(&text).map_err(|error| format!("{rel}: {error}")),
        None => Ok(Group::default()),
    }
}

/// The folders above an item, outermost first.
pub fn folders_of(rel: &str) -> Vec<String> {
    rel.match_indices('/')
        .map(|(at, _)| rel[..at].to_string())
        .collect()
}

pub fn revision(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

// ── the tree ────────────────────────────────────────────────────────

/// The items, and why the list is not complete.
pub fn items(root: &Path) -> (Vec<ApiNode>, Option<String>) {
    match resolve(root, COLLECTION_FILE) {
        Ok(path) if path.is_file() => {}
        _ if !root.is_dir() => return (Vec::new(), Some("The folder is not there.".into())),
        _ => {
            let why = format!("The folder has no {COLLECTION_FILE}.");
            return (Vec::new(), Some(why));
        }
    }
    let mut budget = MAX_ENTRIES;
    let mut deep = false;
    let nodes = walk(root, "", 0, &mut budget, &mut deep);
    let problem = (budget == 0 || deep)
        .then(|| "The collection is too large. Some items are not listed.".to_string());
    (nodes, problem)
}

fn walk(root: &Path, rel: &str, depth: usize, budget: &mut usize, deep: &mut bool) -> Vec<ApiNode> {
    let mut found: Vec<(Option<i64>, ApiNode)> = Vec::new();
    for (name, is_dir) in entries(&root.join(rel)) {
        if *budget == 0 {
            break;
        }
        *budget -= 1;
        if skipped(&name) {
            continue;
        }
        let path = child(rel, &name);
        if is_dir {
            if depth + 1 >= MAX_DEPTH {
                *deep = true;
                continue;
            }
            // A collection inside this one is a source of its own.
            if root.join(&path).join(COLLECTION_FILE).is_file() {
                continue;
            }
            let children = walk(root, &path, depth + 1, budget, deep);
            let marked = root.join(&path).join(FOLDER_FILE).is_file();
            if children.is_empty() && !marked {
                continue;
            }
            let (group, problem) = match group(root, Some(&path)) {
                Ok(group) => (group, None),
                Err(why) => (Group::default(), Some(why)),
            };
            found.push((
                group.seq,
                ApiNode {
                    path,
                    name: if group.name.is_empty() {
                        name
                    } else {
                        group.name
                    },
                    kind: ItemKind::Folder,
                    method: None,
                    problem,
                    children,
                },
            ));
        } else if is_yaml(&name) {
            let head = read_capped(&root.join(&path))
                .and_then(|text| read::head(&text).map_err(|error| error.to_string()));
            let node = |name, kind, method, problem| ApiNode {
                path,
                name,
                kind,
                method,
                problem,
                children: Vec::new(),
            };
            let fallback = stem(&name).to_string();
            found.push(match head {
                Ok(head) => {
                    let name = if head.name.is_empty() {
                        fallback
                    } else {
                        head.name
                    };
                    // Only a folder on disk is a folder.
                    let kind = match head.kind {
                        ItemKind::Folder => ItemKind::Other,
                        kind => kind,
                    };
                    (head.seq, node(name, kind, head.method, None))
                }
                Err(why) => (None, node(fallback, ItemKind::Other, None, Some(why))),
            });
        }
    }
    found.sort_by_cached_key(|(seq, node)| {
        (
            node.kind != ItemKind::Folder,
            seq.is_none(),
            seq.unwrap_or_default(),
            node.name.to_lowercase(),
            node.path.clone(),
        )
    });
    found.into_iter().map(|(_, node)| node).collect()
}

/// The names in a folder, sorted, and whether each is a folder. A symlink is not followed.
fn entries(dir: &Path) -> Vec<(String, bool)> {
    let mut out: Vec<(String, bool)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let kind = entry.file_type().ok()?;
            let name = entry.file_name().into_string().ok()?;
            (kind.is_dir() || kind.is_file()).then_some((name, kind.is_dir()))
        })
        .collect();
    out.sort();
    out
}

/// One file of `environments/`.
pub struct EnvFile {
    pub path: String,
    /// The name in the file, or the file's own when it gives none.
    pub name: String,
    pub read: Result<Environment, String>,
}

pub fn environments(root: &Path) -> Vec<EnvFile> {
    // `resolve` keeps a linked `environments` folder inside the collection.
    let Ok(dir) = resolve(root, ENVIRONMENTS_DIR) else {
        return Vec::new();
    };
    entries(&dir)
        .into_iter()
        .filter(|(name, is_dir)| !is_dir && is_yaml(name) && !name.starts_with('.'))
        .take(MAX_ENTRIES)
        .map(|(name, _)| {
            let read = read_capped(&dir.join(&name))
                .and_then(|text| read::environment(&text).map_err(|error| error.to_string()));
            EnvFile {
                path: child(ENVIRONMENTS_DIR, &name),
                name: match &read {
                    Ok(env) if !env.name.is_empty() => env.name.clone(),
                    _ => stem(&name).to_string(),
                },
                read,
            }
        })
        .collect()
}

/// The name of the environment in the file `rel`, when `rel` is one.
pub fn environment_at(root: &Path, rel: &str) -> Option<String> {
    environments(root)
        .into_iter()
        .find(|env| env.path == rel)
        .map(|env| env.name)
}

/// As [`environment_at`], and only when the file parses.
pub fn environment_named(root: &Path, rel: &str) -> Option<String> {
    environments(root)
        .into_iter()
        .find(|env| env.path == rel && env.read.is_ok())
        .map(|env| env.name)
}

/// The collections in a project's folder: `(name, path)`, with the project's own ignore rules.
pub fn find(project: &Path) -> Result<Vec<ApiFound>, String> {
    let mut walk = crate::search::walk::builder(project, project, &[], &[])?;
    walk.max_depth(Some(FIND_DEPTH))
        .follow_links(false)
        .filter_entry(|entry| {
            !matches!(
                entry.file_name().to_str(),
                Some(".git" | "node_modules" | "target")
            )
        });
    let mut out = Vec::new();
    for entry in walk.build().take(FIND_ENTRIES).filter_map(Result::ok) {
        if entry.file_name() != COLLECTION_FILE || !entry.path().is_file() {
            continue;
        }
        let Some(dir) = entry.path().parent() else {
            continue;
        };
        let rel = dir
            .strip_prefix(project)
            .unwrap_or(dir)
            .to_string_lossy()
            .replace('\\', "/");
        let name = read_capped(entry.path())
            .ok()
            .and_then(|text| read::group(&text).ok())
            .map(|group| group.name)
            .filter(|name| !name.is_empty())
            .or_else(|| dir.file_name().map(|n| n.to_string_lossy().into_owned()))
            .unwrap_or_default();
        out.push(ApiFound {
            name,
            path: if rel.is_empty() { ".".into() } else { rel },
        });
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(out)
}

// ── one file ────────────────────────────────────────────────────────

/// A path that the editor may read or write: a YAML file, and not a hidden one.
fn document(rel: &str) -> Result<String, String> {
    let rel = clean(rel)?;
    let hidden = rel
        .split('/')
        .any(|part| part.starts_with('.') || part == "node_modules");
    if hidden || !is_yaml(&rel) {
        return Err("That is not a file of the collection.".into());
    }
    Ok(rel)
}

pub fn open(root: &Path, rel: &str) -> Result<OpenedFile, String> {
    let text = text(root, &document(rel)?)?.ok_or("The file is not there any more.")?;
    Ok(OpenedFile {
        revision: revision(&text),
        text,
    })
}

/// Write a file that exists, if it still holds what `base` names. The new revision.
pub fn save(root: &Path, rel: &str, new: &str, base: &str) -> Result<String, SaveRefusal> {
    let held = open(root, rel).map_err(SaveRefusal::Failed)?;
    if held.text == new {
        return Ok(held.revision);
    }
    if held.revision != base {
        return Err(SaveRefusal::Changed(held));
    }
    document(rel)
        .and_then(|rel| replace(root, &rel, new))
        .map_err(SaveRefusal::Failed)?;
    Ok(revision(new))
}

/// Write over a file that exists, with the mode it has.
fn replace(root: &Path, rel: &str, text: &str) -> Result<(), String> {
    let path = resolve_for_write(root, rel).map_err(said)?;
    let mode = std::fs::metadata(&path).ok().map(|meta| meta.permissions());
    write_atomic_with(&path, text.as_bytes(), mode).map_err(|error| error.to_string())
}

/// Write a file that must not exist.
fn write_new(root: &Path, rel: &str, text: &str) -> Result<(), String> {
    let path = resolve_for_write(root, rel).map_err(said)?;
    // The empty file takes the name, so two creations never write over each other.
    std::fs::File::create_new(&path).map_err(|error| error.to_string())?;
    write_atomic_with(&path, text.as_bytes(), None).map_err(|error| {
        let _ = std::fs::remove_file(&path);
        error.to_string()
    })
}

/// Make a folder a collection, when it is not one.
pub fn ensure(root: &Path, name: &str) -> Result<(), String> {
    match resolve(root, COLLECTION_FILE) {
        Ok(_) => Ok(()),
        Err(FileError::Missing) if root.is_dir() => {
            write_new(root, COLLECTION_FILE, &edit::new_collection(name))
        }
        Err(FileError::Missing) => Err("The collection's folder is not there.".into()),
        Err(error) => Err(said(error)),
    }
}

/// A file name from an item's name: its letters and digits, and `-` for the rest.
fn slug(name: &str, fallback: &str) -> String {
    let mut out = String::new();
    for c in name.chars().flat_map(char::to_lowercase) {
        if out.chars().count() >= MAX_SLUG {
            break;
        }
        if c.is_alphanumeric() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    let out = out.trim_end_matches('-').to_string();
    // Names that the format or Windows keeps for itself.
    let device = matches!(out.as_str(), "con" | "prn" | "aux" | "nul")
        || (out.len() == 4
            && (out.starts_with("com") || out.starts_with("lpt"))
            && out.ends_with(|c: char| c.is_ascii_digit()));
    if out.is_empty() {
        fallback.to_string()
    } else if device
        || [ENVIRONMENTS_DIR, "folder", "opencollection", "node_modules"].contains(&out.as_str())
    {
        format!("{out}-{fallback}")
    } else {
        out
    }
}

/// The first free path for `slug` in `dir`.
fn free(root: &Path, dir: &str, slug: &str, extension: &str) -> String {
    (1u32..)
        .map(|n| match n {
            1 => child(dir, &format!("{slug}{extension}")),
            n => child(dir, &format!("{slug}-{n}{extension}")),
        })
        .find(|rel| root.join(rel).symlink_metadata().is_err())
        .unwrap_or_default()
}

fn named(name: &str) -> Result<&str, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("The item needs a name.".into());
    }
    if name.chars().count() > 200 || name.chars().any(char::is_control) {
        return Err("That name is too long, or it has a control character.".into());
    }
    Ok(name)
}

fn next_seq(root: &Path, dir: &str) -> i64 {
    entries(&root.join(dir))
        .into_iter()
        .filter(|(name, _)| !skipped(name))
        .filter_map(|(name, is_dir)| {
            let rel = child(dir, &name);
            if is_dir {
                group(root, Some(&rel)).ok()?.seq
            } else if is_yaml(&name) {
                read::head(&read_capped(&root.join(&rel)).ok()?).ok()?.seq
            } else {
                None
            }
        })
        .max()
        .unwrap_or_default()
        .saturating_add(1)
}

/// Make an item. The path of the file, or of the folder.
pub fn create(
    root: &Path,
    folder: &str,
    item: NewItem,
    name: &str,
    text: Option<&str>,
) -> Result<String, String> {
    let name = named(name)?;
    let dir = match item {
        NewItem::Environment => ENVIRONMENTS_DIR.to_string(),
        _ => clean(folder)?,
    };
    if item == NewItem::Environment {
        if environments(root).iter().any(|env| env.name == name) {
            return Err(format!("The collection has an environment named {name}."));
        }
        crate::files::path::resolve_for_create(root, &child(&dir, "new.yml")).map_err(said)?;
    } else if dir.split('/').any(skipped) {
        return Err("That is not a folder of the collection.".into());
    }
    let parent = resolve(root, &dir).map_err(said)?;
    if !parent.is_dir() {
        return Err("That is not a folder of the collection.".into());
    }
    match item {
        NewItem::Folder => {
            let rel = free(root, &dir, &slug(name, "folder"), "");
            let path = resolve_for_write(root, &rel).map_err(said)?;
            let seq = next_seq(root, &dir);
            std::fs::create_dir(&path).map_err(|error| error.to_string())?;
            write_new(
                root,
                &child(&rel, FOLDER_FILE),
                &edit::new_folder(name, seq),
            )?;
            Ok(rel)
        }
        NewItem::Request | NewItem::Environment => {
            let (kind, text) = if item == NewItem::Request {
                let seq = next_seq(root, &dir);
                let text = match text {
                    Some(text) => given(text, name, seq)?,
                    None => edit::new_request(name, "GET", "", seq),
                };
                ("request", text)
            } else {
                let text = match text {
                    Some(text) => name_environment(text, name)?,
                    None => edit::new_environment(name),
                };
                ("environment", text)
            };
            let rel = free(root, &dir, &slug(name, kind), ".yml");
            write_new(root, &rel, &text)?;
            Ok(rel)
        }
    }
}

/// The text a person gave for a new request, under its name: a curl command, or a file's own text.
fn given(text: &str, name: &str, seq: i64) -> Result<String, String> {
    if curl::is_curl(text) {
        let mut request = curl::parse(text)?;
        request.name = name.to_string();
        request.seq = Some(seq);
        return Ok(edit::write_request(&request));
    }
    edit::apply(text, &Edit::Name(name.to_string())).map_err(|error| error.to_string())
}

/// An environment file's text with another name. The engine's own edit writes `info.name`, and an
/// environment has its name at the top level. The new text must read as the old one with only that
/// change, so a layout this cannot edit is refused.
fn name_environment(text: &str, name: &str) -> Result<String, String> {
    let mut expected = read::environment(text).map_err(|error| error.to_string())?;
    // A JSON string is a YAML string.
    let line = format!("name: {}", serde_json::Value::from(name));
    let mut found = false;
    let mut lines: Vec<&str> = text
        .split('\n')
        .map(|held| {
            if !found && held.starts_with("name:") {
                found = true;
                &line
            } else {
                held
            }
        })
        .collect();
    if !found {
        lines.insert(0, &line);
    }
    let new = lines.join("\n");
    expected.name = name.to_string();
    if read::environment(&new).as_ref() != Ok(&expected) {
        return Err(edit::EditError::Layout.to_string());
    }
    Ok(new)
}

/// What a path names, for a change to the item itself.
enum Item {
    Request,
    Folder,
    Environment,
}

/// The item at `rel`. The collection's own folder and its metadata files are not items, and a
/// symlink is not one: the change would land on its target.
fn item(root: &Path, rel: &str) -> Result<(String, Item), String> {
    const NOT_ONE: &str = "That is not an item of the collection.";
    let rel = clean(rel)?;
    if rel.is_empty() {
        return Err("That is the collection's own folder.".into());
    }
    let parts: Vec<&str> = rel.split('/').collect();
    let environment = parts.len() == 2 && parts[0] == ENVIRONMENTS_DIR;
    let named = if environment { &parts[1..] } else { &parts[..] };
    if named.iter().any(|part| skipped(part)) {
        return Err(NOT_ONE.into());
    }
    let path = resolve_inside(root, &rel).map_err(said)?;
    let link = root
        .join(&rel)
        .symlink_metadata()
        .map_err(|error| error.to_string())?
        .is_symlink();
    let kind = if link {
        return Err(NOT_ONE.into());
    } else if path.is_dir() && !environment {
        Item::Folder
    } else if path.is_file() && is_yaml(&rel) {
        if environment {
            Item::Environment
        } else {
            Item::Request
        }
    } else {
        return Err(NOT_ONE.into());
    };
    Ok((rel, kind))
}

/// Change an item's name in its file, then the file's or the folder's own name. The old and the
/// new path.
pub fn rename(root: &Path, rel: &str, name: &str) -> Result<(String, String), String> {
    let name = named(name)?;
    let (rel, item) = item(root, rel)?;
    let file = match item {
        Item::Folder => child(&rel, FOLDER_FILE),
        _ => rel.clone(),
    };
    if matches!(item, Item::Environment)
        && environments(root)
            .iter()
            .any(|env| env.name == name && env.path != rel)
    {
        return Err(format!("The collection has an environment named {name}."));
    }
    match text(root, &file)? {
        Some(held) => {
            let new = match item {
                Item::Environment => name_environment(&held, name)?,
                _ => edit::apply(&held, &Edit::Name(name.to_string()))
                    .map_err(|error| error.to_string())?,
            };
            if new != held {
                replace(root, &file, &new)?;
            }
        }
        // A folder can have no `folder.yml`.
        None => {
            let seq = next_seq(root, split(&rel).0);
            write_new(root, &file, &edit::new_folder(name, seq))?;
        }
    }

    let (dir, leaf) = split(&rel);
    let (held, extension, fallback) = match item {
        Item::Folder => (leaf, "", "folder"),
        Item::Request => (stem(leaf), ".yml", "request"),
        Item::Environment => (stem(leaf), ".yml", "environment"),
    };
    let slug = slug(name, fallback);
    // `get-order-2` is already the name of a second *Get order*.
    let same = held.strip_prefix(slug.as_str()).is_some_and(|rest| {
        rest.is_empty()
            || rest
                .strip_prefix('-')
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    });
    if same {
        return Ok((rel.clone(), rel));
    }
    let to = free(root, dir, &slug, extension);
    crate::files::edit(root, &rel, Some(&to), PathOp::Move, false).map_err(said)?;
    Ok((rel, to))
}

/// Remove an item: to the platform's trash, or outright. The path it had.
pub fn delete(root: &Path, rel: &str, trash: bool) -> Result<String, String> {
    let (rel, _) = item(root, rel)?;
    let op = if trash { PathOp::Trash } else { PathOp::Delete };
    crate::files::edit(root, &rel, None, op, false).map_err(said)?;
    Ok(rel)
}

/// A file that a body sends: inside the collection's folder, and at most `left` bytes.
pub fn body_file(root: &Path, rel: &str, left: &mut u64) -> Result<Vec<u8>, String> {
    let path: PathBuf =
        resolve_inside(root, rel).map_err(|error| format!("{rel}: {}", said(error)))?;
    let file = std::fs::File::open(&path).map_err(|error| format!("{rel}: {error}"))?;
    if !file.metadata().is_ok_and(|meta| meta.is_file()) {
        return Err(format!("{rel}: That is not a file."));
    }
    let mut bytes = Vec::new();
    file.take(*left + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("{rel}: {error}"))?;
    *left = left
        .checked_sub(bytes.len() as u64)
        .ok_or_else(|| format!("{rel}: The body is larger than Kubiq sends."))?;
    Ok(bytes)
}
