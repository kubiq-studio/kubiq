//! What a build carries: the guide for authors, and the example spaces.

use std::path::{Path, PathBuf};

include!(concat!(env!("OUT_DIR"), "/assets.rs"));

/// The pages that an agent may read: the guide, the types of the API, the schema of the manifest and
/// the text files of the examples.
pub fn pages() -> Vec<(&'static str, &'static str)> {
    let guide = GUIDE
        .iter()
        .filter_map(|(name, data)| Some((*name, std::str::from_utf8(data).ok()?)));
    let line = crate::api::newest(crate::api::lines());
    guide
        .chain(line.types.iter().copied())
        .chain([("space.schema.json", crate::manifest_edit::SCHEMA)])
        .chain(
            EXAMPLE_PAGES
                .iter()
                .filter_map(|(name, at)| Some((*name, std::str::from_utf8(EXAMPLES[*at].1).ok()?))),
        )
        .collect()
}

/// One page by its name. A link of the guide is relative, so the last part of a name is enough when
/// only one page has it.
pub fn page(name: &str) -> Option<(&'static str, &'static str)> {
    let name = name.trim_start_matches("./").trim_start_matches("../");
    let pages = pages();
    if let Some(page) = pages.iter().find(|(n, _)| *n == name) {
        return Some(*page);
    }
    let mut ends = pages
        .iter()
        .filter(|(n, _)| n.rsplit('/').next() == Some(name));
    match (ends.next(), ends.next()) {
        (Some(page), None) => Some(*page),
        _ => None,
    }
}

/// Write the examples of this build under `root` and give their folder. A build with other examples
/// has another folder, so a file of an old one never stays between the new ones.
pub fn write_examples(root: &Path) -> std::io::Result<PathBuf> {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    for (name, data) in EXAMPLES {
        hash.update(name.as_bytes());
        hash.update((data.len() as u64).to_le_bytes());
        hash.update(data);
    }
    let folder = root.join(&crate::grants::hex(&hash.finalize())[..16]);
    if folder.is_dir() {
        return Ok(folder);
    }
    // It gets its name at the end, so nobody sees a half of it.
    let work = root.join(format!(".new-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&work);
    for (name, data) in EXAMPLES {
        let file = work.join(name);
        std::fs::create_dir_all(file.parent().unwrap_or(&work))?;
        std::fs::write(file, data)?;
    }
    match std::fs::rename(&work, &folder) {
        // Another window was faster.
        Err(_) if folder.is_dir() => {
            let _ = std::fs::remove_dir_all(&work);
            Ok(folder)
        }
        done => done.map(|_| folder),
    }
}
