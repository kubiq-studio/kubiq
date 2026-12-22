//! *Save to project*: the page as files a person can keep, in `canvas/<slug of the title>/`.
//!
//! - `page/` holds the files of the page, and `data.json` its data.
//! - `<slug>.html` is the page with its libraries inside. It opens in any browser without Kubiq.
//!
//! **The saved page keeps its walls.** The code of the agent runs in a sandboxed frame under the
//! same policy and the same prelude as in Kubiq (`D295`), because both come from the files that the
//! interface serves. The two differences: a library is a `data:` module, because there is no server,
//! and the outer page of the file does the part of the chrome that the page needs. The browser
//! still ignores `frame-ancestors` in a file, and the attribute of the frame states the sandbox.
//!
//! **Nothing is written outside the project.** Each folder on the way is made or checked one at a
//! time, and a link among them is refused.

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use kubiq_proto::canvas::{CanvasDoc, CanvasId, Pack};
use serde_json::{Value, json};

use super::store::page_path;
use super::{At, Canvases, NO_CANVAS, bundle};
use crate::atomic::write_atomic_with;
use crate::web_assets::WebAssets;

const PRELUDE: &str = include_str!("../../../kubiq/assets/web/canvas/prelude.js");
const STAGE: &str = include_str!("../../../kubiq/assets/web/canvas/stage.js");
const STAGE_PAGE: &str = include_str!("../../../kubiq/assets/web/canvas/stage.html");
const POLICY: &str = include_str!("../../../kubiq/assets/web/canvas/stage-policy.txt");
/// The page around the stage in a saved file.
const SHELL: &str = include_str!("shell.html");

/// The file that says which canvas a folder belongs to.
const MARK: &str = "canvas.json";
/// How many folders of one name there can be.
const FOLDERS_MAX: usize = 50;

impl Canvases {
    /// Save the page that the user sees. Answers the folder, relative to the project.
    pub(super) fn save_to(
        &self,
        at: &At,
        project: &Path,
        packs: &Mutex<WebAssets>,
    ) -> Result<String, String> {
        let (title, doc) = {
            let files = self.files(at.agent);
            let stored = self.load(&files, at).ok_or(NO_CANVAS)?;
            let doc = self
                .inner
                .store
                .doc(&files.agent, &at.id, stored.record.current);
            (
                stored.record.title,
                doc.ok_or("The canvas has no page yet.")?,
            )
        };
        // All of it is made before the first file is written.
        let html = stand_alone(&title, &doc, packs)?;
        let slug: String = crate::mcp::slug(&title).chars().take(60).collect();
        let slug = match slug.trim_matches('-') {
            "" => "canvas",
            slug => slug,
        };
        let project = std::fs::canonicalize(project)
            .map_err(|error| format!("Kubiq could not open the project folder: {error}"))?;
        let home = folder(&project, "canvas")?;
        let (name, dir) = own_folder(&home, slug, at)?;
        swap_page(&dir, &doc)?;
        write(&dir, "data.json", &pretty(&doc.data))?;
        write(&dir, &format!("{slug}.html"), &html)?;
        Ok(format!("canvas/{name}"))
    }
}

fn pretty(value: &Value) -> String {
    let mut text = serde_json::to_string_pretty(value).unwrap_or_default();
    text.push('\n');
    text
}

fn write(dir: &Path, name: &str, text: &str) -> Result<(), String> {
    // The rename takes the place of a link and does not follow it.
    write_atomic_with(&dir.join(name), text.as_bytes(), None)
        .map_err(|error| format!("Kubiq could not write {name}: {error}"))
}

/// `dir/name` as a real folder. `dir` is one already.
fn folder(dir: &Path, name: &str) -> Result<PathBuf, String> {
    let path = dir.join(name);
    match std::fs::create_dir(&path) {
        Ok(()) => return Ok(path),
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
        Err(error) => return Err(format!("Kubiq could not make the folder {name}: {error}")),
    }
    match std::fs::symlink_metadata(&path) {
        Ok(found) if found.is_dir() => Ok(path),
        _ => Err(format!(
            "{} is a link or a file, so Kubiq does not write there.",
            path.display()
        )),
    }
}

/// Put the files of the page in `dir/page`, in place of all that a save before it left there. The new
/// folder is complete before the old one moves, and the old one comes back if the swap fails.
fn swap_page(dir: &Path, doc: &CanvasDoc) -> Result<(), String> {
    let page = dir.join("page");
    if std::fs::symlink_metadata(&page).is_ok() {
        folder(dir, "page")?;
    }
    // A name of its own, so nothing is there and no link can wait for it.
    let own = CanvasId::generate();
    let (new, old) = (format!(".page-new-{own}"), format!(".page-old-{own}"));
    let (new, old) = (folder(dir, &new)?, dir.join(old));
    let swapped = write_page(&new, doc).and_then(|()| {
        let failed = |error| format!("Kubiq could not replace the folder page: {error}");
        let had = std::fs::symlink_metadata(&page).is_ok();
        if had {
            std::fs::rename(&page, &old).map_err(failed)?;
        }
        std::fs::rename(&new, &page).map_err(|error| {
            if had && let Err(error) = std::fs::rename(&old, &page) {
                tracing::error!(
                    "the page before this one stays at {}: {error}",
                    old.display()
                );
            }
            failed(error)
        })
    });
    // Neither follows a link.
    let rest = if swapped.is_ok() { &old } else { &new };
    if let Err(error) = std::fs::remove_dir_all(rest)
        && error.kind() != ErrorKind::NotFound
    {
        tracing::warn!("{} stays: {error}", rest.display());
    }
    swapped
}

fn write_page(page: &Path, doc: &CanvasDoc) -> Result<(), String> {
    for (path, text) in &doc.files {
        page_path(path)?;
        let mut parts: Vec<&str> = path.split('/').collect();
        let file = parts.pop().unwrap_or_default();
        let mut dir = page.to_path_buf();
        for part in parts {
            dir = folder(&dir, part)?;
        }
        write(&dir, file, text)?;
    }
    Ok(())
}

/// The folder of this canvas: the one it had before, or the first name that is free. A folder that
/// something else made stays as it is. A fork has the ids of its first conversation, so the mark names
/// the conversation too.
fn own_folder(home: &Path, slug: &str, at: &At) -> Result<(String, PathBuf), String> {
    let mark = pretty(&json!({"agent": at.agent, "canvas": at.id}));
    for n in 1..=FOLDERS_MAX {
        let name = match n {
            1 => slug.to_string(),
            n => format!("{slug}-{n}"),
        };
        let path = home.join(&name);
        if std::fs::symlink_metadata(&path).is_err() {
            let path = folder(home, &name)?;
            write(&path, MARK, &mark)?;
            return Ok((name, path));
        }
        let real = std::fs::symlink_metadata(&path).is_ok_and(|found| found.is_dir());
        if real && std::fs::read_to_string(path.join(MARK)).is_ok_and(|held| held == mark) {
            return Ok((name, path));
        }
    }
    Err(format!(
        "The project has {FOLDERS_MAX} folders with the name canvas/{slug} already."
    ))
}

/// The page in one file.
fn stand_alone(title: &str, doc: &CanvasDoc, web: &Mutex<WebAssets>) -> Result<String, String> {
    let mut imports = serde_json::Map::new();
    let mut licences = String::new();
    let packs = Pack::ALL
        .iter()
        .filter(|pack| **pack == Pack::Core || doc.packs.contains(pack));
    for pack in packs {
        let files = bundle::files(web, *pack)?;
        add_pack(*pack, &files, &mut imports)?;
        for (path, body) in files.iter().filter(|(path, _)| is_licence(path)) {
            licences.push_str(&format!(
                "<script type=\"text/plain\" data-licence=\"{}\">\n{}\n</script>\n",
                attribute(&format!("{}/{path}", pack.name())),
                // Nothing reads it but a person, so the end tag loses its meaning here.
                String::from_utf8_lossy(body).replace("</", "<\\/")
            ));
        }
    }
    let head = format!(
        "<head>\n<meta http-equiv=\"Content-Security-Policy\" content=\"{}\">\n\
         <meta http-equiv=\"x-dns-prefetch-control\" content=\"off\">",
        attribute(&policy(false))
    );
    let stage = fill(
        STAGE_PAGE,
        &[
            ("<head>", &head),
            ("__KUBIQ_PRELUDE__", PRELUDE),
            ("__KUBIQ_STAGE__", STAGE),
            (
                "__KUBIQ_IMPORT_MAP__",
                &in_script(&json!({"imports": imports})),
            ),
        ],
    );
    let scene = json!({"files": doc.files, "data": doc.data});
    Ok(fill(
        SHELL,
        &[
            ("__TITLE__", &attribute(title)),
            ("__POLICY__", &attribute(&policy(true))),
            ("__SCENE__", &in_script(&scene)),
            ("__STAGE__", &attribute(&stage)),
            ("__LICENCES__", &licences),
        ],
    ))
}

/// Put each value in the place of its name, in one pass, so that a value which holds a name stays
/// as it is.
fn fill(template: &str, values: &[(&str, &str)]) -> String {
    let mut out = String::new();
    let mut rest = template;
    loop {
        let next = values
            .iter()
            .filter_map(|(name, value)| Some((rest.find(name)?, *name, *value)))
            .min_by_key(|(at, ..)| *at);
        let Some((at, name, value)) = next else {
            out.push_str(rest);
            return out;
        };
        out.push_str(&rest[..at]);
        out.push_str(value);
        rest = &rest[at + name.len()..];
    }
}

/// The policy of the stage as one line for a `meta` element. The `outer` page has the same one
/// without Trusted Types, which its own script does not need: a frame made from text inherits it,
/// and its `frame-src` stops the stage from leaving for another address.
fn policy(outer: bool) -> String {
    let lines: Vec<String> = POLICY
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        // A policy in a page cannot state these two.
        .filter(|line| !line.starts_with("frame-ancestors") && !line.starts_with("sandbox"))
        .filter(|line| !outer || !line.contains("trusted-types"))
        .map(|line| line.replace("{packs}", "data:"))
        .collect();
    lines.join("; ")
}

fn is_licence(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path).to_lowercase();
    ["licen", "copying", "notice"]
        .iter()
        .any(|word| name.contains(word))
}

/// The scripts of one pack as `data:` modules in an import map. A `data:` module has no folder, so
/// a script that imports another file of its pack by a relative path gets that file's name in the
/// map instead.
fn add_pack(
    pack: Pack,
    files: &BTreeMap<String, Vec<u8>>,
    imports: &mut serde_json::Map<String, Value>,
) -> Result<(), String> {
    let map: Value = files
        .get("importmap.json")
        .and_then(|bytes| serde_json::from_slice(bytes).ok())
        .unwrap_or_default();
    let names = map["imports"].as_object().ok_or_else(|| {
        format!(
            "The libraries of the pack \"{}\" have no import map.",
            pack.name()
        )
    })?;
    let own = |path: &str| format!("kubiq-pack/{}/{path}", pack.name());
    let mut wanted: Vec<String> = Vec::new();
    for (name, path) in names {
        let path = path.as_str().unwrap_or_default();
        let path = path.strip_prefix("./").unwrap_or(path);
        let Some(body) = files.get(path) else {
            continue;
        };
        imports.insert(name.clone(), module(path, body, files, &own, &mut wanted));
    }
    let mut done = std::collections::HashSet::new();
    while let Some(path) = wanted.pop() {
        if done.insert(path.clone()) {
            let url = module(&path, &files[&path], files, &own, &mut wanted);
            imports.insert(own(&path), url);
        }
    }
    Ok(())
}

fn module(
    path: &str,
    body: &[u8],
    files: &BTreeMap<String, Vec<u8>>,
    own: &impl Fn(&str) -> String,
    wanted: &mut Vec<String>,
) -> Value {
    let text = String::from_utf8_lossy(body);
    let text = relink(path, &text, files, own, wanted);
    Value::String(format!(
        "data:text/javascript;base64,{}",
        base64(text.as_bytes())
    ))
}

/// `text` with each quoted relative path of another file of the pack replaced by that file's name.
fn relink(
    path: &str,
    text: &str,
    files: &BTreeMap<String, Vec<u8>>,
    own: &impl Fn(&str) -> String,
    wanted: &mut Vec<String>,
) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(['"', '\'']) {
        let quote = rest.as_bytes()[at] as char;
        let (before, after) = rest.split_at(at + 1);
        out.push_str(before);
        rest = after;
        if !(after.starts_with("./") || after.starts_with("../")) {
            continue;
        }
        let Some(end) = after.find(quote) else {
            continue;
        };
        if let Some(found) = beside(path, &after[..end]).filter(|it| files.contains_key(it)) {
            out.push_str(&own(&found));
            wanted.push(found);
            rest = &after[end..];
            // The closing quote opens nothing.
            out.push(quote);
            rest = &rest[1..];
        }
    }
    out.push_str(rest);
    out
}

/// The path that `relative` names from the file `path`.
fn beside(path: &str, relative: &str) -> Option<String> {
    let mut parts: Vec<&str> = path.split('/').collect();
    parts.pop();
    for part in relative.split('/') {
        match part {
            "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

/// JSON that cannot end the script element it is in.
fn in_script(value: &Value) -> String {
    value.to_string().replace('<', "\\u003c")
}

/// Text for a double-quoted attribute, and for an element.
fn attribute(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// The `base64` crate is behind features that a canvas does not need.
fn base64(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for three in bytes.chunks(3) {
        let mut word = [0u8; 4];
        word[1..=three.len()].copy_from_slice(three);
        let bits = u32::from_be_bytes(word);
        for n in 0..4 {
            match n <= three.len() {
                true => out.push(DIGITS[(bits >> (18 - 6 * n) & 63) as usize] as char),
                false => out.push('='),
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use kubiq_proto::work::AgentId;

    use super::*;

    #[test]
    fn base64_pads_as_it_should() {
        for (text, coded) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
        ] {
            assert_eq!(base64(text.as_bytes()), coded);
        }
    }

    #[test]
    fn a_saved_page_keeps_the_policy_of_the_stage() {
        let inner = policy(false);
        for rule in [
            "default-src 'none'",
            "connect-src 'none'",
            "form-action 'none'",
            "frame-src 'none'",
            "webrtc 'block'",
            "require-trusted-types-for 'script'",
            "trusted-types default kubiq-document",
        ] {
            assert!(inner.contains(rule), "{rule}");
        }
        assert!(!inner.contains('{') && !inner.contains("http"), "{inner}");
        assert!(policy(true).contains("frame-src 'none'"));
        assert!(!policy(true).contains("trusted-types"));
        // They stand in a script element as they are.
        assert!(!PRELUDE.contains("</script") && !STAGE.contains("</script"));
    }

    #[test]
    fn a_module_that_imports_its_neighbour_finds_it_in_the_map() {
        let files: BTreeMap<String, Vec<u8>> = [
            (
                "importmap.json",
                r#"{"imports": {"lib": "./js/lib.js", "gone": "./no.js"}}"#,
            ),
            (
                "js/lib.js",
                r#"import{a}from"./part.js";import '../other.js';const s="./not.js""#,
            ),
            ("js/part.js", r#"export const a = 1"#),
            ("other.js", r#"import("./js/part.js")"#),
        ]
        .into_iter()
        .map(|(path, text)| (path.to_string(), text.as_bytes().to_vec()))
        .collect();
        let mut imports = serde_json::Map::new();
        add_pack(Pack::Core, &files, &mut imports).unwrap();
        let mut names: Vec<&str> = imports.keys().map(String::as_str).collect();
        names.sort();
        assert_eq!(
            names,
            [
                "kubiq-pack/core/js/part.js",
                "kubiq-pack/core/other.js",
                "lib"
            ]
        );
        let own = |path: &str| format!("p/{path}");
        let lib = String::from_utf8_lossy(&files["js/lib.js"]).into_owned();
        assert_eq!(
            relink("js/lib.js", &lib, &files, &own, &mut Vec::new()),
            r#"import{a}from"p/js/part.js";import 'p/other.js';const s="./not.js""#
        );
        assert!(add_pack(Pack::Core, &BTreeMap::new(), &mut imports).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_on_the_way_is_refused_and_a_foreign_folder_stays() {
        let project = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), project.path().join("canvas")).unwrap();
        assert!(
            folder(project.path(), "canvas")
                .unwrap_err()
                .contains("a link")
        );

        let at = |id: &CanvasId| At {
            agent: AgentId::generate(),
            id: id.clone(),
        };
        let id = CanvasId::generate();
        let mine = at(&id);
        std::fs::create_dir(project.path().join("flow")).unwrap();
        std::os::unix::fs::symlink(outside.path(), project.path().join("flow-2")).unwrap();
        let (name, dir) = own_folder(project.path(), "flow", &mine).unwrap();
        assert_eq!(name, "flow-3");
        let again = own_folder(project.path(), "flow", &mine).unwrap();
        assert_eq!(again.0, "flow-3");
        // The same canvas in a fork.
        let fork = own_folder(project.path(), "flow", &at(&id)).unwrap();
        assert_eq!(fork.0, "flow-4");

        // A link in the place of a file is replaced and not followed.
        let target = outside.path().join("target");
        std::fs::write(&target, "mine").unwrap();
        std::os::unix::fs::symlink(&target, dir.join("a.js")).unwrap();
        write(&dir, "a.js", "new").unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "mine");
        assert_eq!(std::fs::read_to_string(dir.join("a.js")).unwrap(), "new");
        assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn a_new_page_replaces_the_whole_old_one_or_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("mine"), "mine").unwrap();
        let doc = |files: &[(&str, &str)]| CanvasDoc {
            files: files
                .iter()
                .map(|(path, text)| (path.to_string(), text.to_string()))
                .collect(),
            ..Default::default()
        };
        let read = |path: &str| std::fs::read_to_string(dir.path().join("page").join(path));
        let names = |path: &Path| std::fs::read_dir(path).unwrap().count();
        swap_page(
            dir.path(),
            &doc(&[("index.html", "1"), ("a.js", "file"), ("b.js", "")]),
        )
        .unwrap();
        std::os::unix::fs::symlink(outside.path(), dir.path().join("page/link")).unwrap();
        // A file becomes a folder, one goes away, and what a link names stays.
        swap_page(dir.path(), &doc(&[("index.html", "2"), ("a.js/c.js", "3")])).unwrap();
        assert_eq!(
            (read("index.html").unwrap(), read("a.js/c.js").unwrap()),
            ("2".into(), "3".into())
        );
        assert_eq!(names(&dir.path().join("page")), 2);
        assert_eq!(names(outside.path()), 1);

        // A write that fails keeps the old page and leaves nothing beside it.
        swap_page(
            dir.path(),
            &doc(&[("a.js", "file"), ("a.js/b.js", ""), ("index.html", "4")]),
        )
        .unwrap_err();
        assert_eq!(read("index.html").unwrap(), "2");
        assert_eq!(names(dir.path()), 1);

        std::fs::remove_dir_all(dir.path().join("page")).unwrap();
        std::os::unix::fs::symlink(outside.path(), dir.path().join("page")).unwrap();
        let refused = swap_page(dir.path(), &doc(&[("index.html", "5")])).unwrap_err();
        assert!(refused.contains("a link"), "{refused}");
        assert_eq!(names(outside.path()), 1);
    }
}
