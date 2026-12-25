//! The files of one space: a folder under development or the verified bytes of a package.
//!
//! Every reader of a space's files goes through here: the module loader, `fs` on `$bundle`, and the
//! HTML origin. A path is relative, uses `/`, and never leaves the bundle.

use std::collections::BTreeMap;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use crate::manifest::{self, Manifest};
pub use crate::paths::{join, normalize};
use crate::proto::Source;
use crate::signing::Signer;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub dir: bool,
    pub size: u64,
}

#[derive(Debug)]
pub enum Bundle {
    /// `root` is canonical.
    Folder { root: PathBuf },
    Package {
        path: PathBuf,
        /// The hash of the whole package file.
        sha256: String,
        /// Who signed it. The signature is checked.
        signer: Option<Signer>,
        /// `space.id`, which the signature covers.
        id: String,
        files: BTreeMap<String, Arc<Vec<u8>>>,
    },
}

fn refused(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, what.to_string())
}

/// The real path of `rel` under `root`, when it exists and is inside. `root` must be canonical.
/// A symbolic link that leaves the root is refused, because the real path is what is checked.
pub fn confine(root: &Path, rel: &str) -> io::Result<PathBuf> {
    let rel = normalize(rel).ok_or_else(|| refused("the path leaves its root"))?;
    let real = root.join(rel).canonicalize()?;
    if !real.starts_with(root) {
        return Err(refused("the path leaves its root through a link"));
    }
    Ok(real)
}

/// As `confine`, for a file that may not exist yet. Its folder must exist inside the root, and the
/// name itself must not be a link.
pub fn confine_new(root: &Path, rel: &str) -> io::Result<PathBuf> {
    let rel = normalize(rel).ok_or_else(|| refused("the path leaves its root"))?;
    let full = root.join(&rel);
    let name = full
        .file_name()
        .ok_or_else(|| refused("the path names no file"))?
        .to_owned();
    let parent = full.parent().unwrap_or(root).canonicalize()?;
    if !parent.starts_with(root) {
        return Err(refused("the path leaves its root through a link"));
    }
    let target = parent.join(name);
    if target
        .symlink_metadata()
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
    {
        return Err(refused("the path is a link"));
    }
    Ok(target)
}

impl Bundle {
    pub fn folder(path: &Path) -> io::Result<Bundle> {
        let root = path.canonicalize()?;
        if !root.is_dir() {
            return Err(io::Error::new(io::ErrorKind::NotFound, "not a folder"));
        }
        Ok(Bundle::Folder { root })
    }

    /// Open a folder or a package, by what the path is.
    pub fn open(path: &Path) -> anyhow::Result<Bundle> {
        if path.is_dir() {
            Ok(Bundle::folder(path)?)
        } else {
            crate::package::open(path)
        }
    }

    pub fn source(&self) -> Source {
        match self {
            Bundle::Folder { .. } => Source::Folder,
            Bundle::Package { .. } => Source::Package,
        }
    }

    /// Which code this is, for the answers and the data that belong to it.
    ///
    /// A signed package is its signer and its id, so an update of the same author is the same code.
    /// Without a signature a package is its bytes. A folder is its place, because its bytes change
    /// with each save.
    pub fn identity(&self) -> String {
        match self {
            Bundle::Folder { root } => format!("folder:{}", root.to_string_lossy()),
            Bundle::Package {
                signer: Some(signer),
                id,
                ..
            } => format!("signer:{}:{id}", signer.fingerprint()),
            Bundle::Package { sha256, .. } => format!("package:{sha256}"),
        }
    }

    pub fn signer(&self) -> Option<&Signer> {
        match self {
            Bundle::Folder { .. } => None,
            Bundle::Package { signer, .. } => signer.as_ref(),
        }
    }

    /// The folder, or the package file.
    pub fn path(&self) -> &Path {
        match self {
            Bundle::Folder { root } => root,
            Bundle::Package { path, .. } => path,
        }
    }

    pub fn read(&self, rel: &str) -> io::Result<Vec<u8>> {
        match self {
            Bundle::Folder { root } => {
                let real = confine(root, rel)?;
                if !real.is_file() {
                    return Err(io::Error::new(io::ErrorKind::NotFound, "not a file"));
                }
                std::fs::read(real)
            }
            Bundle::Package { files, .. } => normalize(rel)
                .and_then(|r| files.get(&r))
                .map(|b| b.as_ref().clone())
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no such file")),
        }
    }

    /// The plain path of the file that `rel` leads to, after every link. A reader that lets only
    /// some folders through checks this name too.
    pub fn real(&self, rel: &str) -> Option<String> {
        match self {
            Bundle::Folder { root } => {
                let real = confine(root, rel).ok()?;
                let rel = real.strip_prefix(root).ok()?;
                let parts: Option<Vec<&str>> =
                    rel.components().map(|c| c.as_os_str().to_str()).collect();
                real.is_file().then_some(parts?.join("/"))
            }
            Bundle::Package { files, .. } => normalize(rel).filter(|r| files.contains_key(r)),
        }
    }

    pub fn read_text(&self, rel: &str) -> io::Result<String> {
        String::from_utf8(self.read(rel)?)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "the file is not UTF-8"))
    }

    pub fn is_file(&self, rel: &str) -> bool {
        match self {
            Bundle::Folder { root } => confine(root, rel).map(|p| p.is_file()).unwrap_or(false),
            Bundle::Package { files, .. } => normalize(rel)
                .map(|r| files.contains_key(&r))
                .unwrap_or(false),
        }
    }

    pub fn exists(&self, rel: &str) -> bool {
        match self {
            Bundle::Folder { root } => confine(root, rel).is_ok(),
            Bundle::Package { .. } => self.is_file(rel) || self.list(rel).is_ok(),
        }
    }

    pub fn list(&self, rel: &str) -> io::Result<Vec<Entry>> {
        let mut out = Vec::new();
        match self {
            Bundle::Folder { root } => {
                for e in std::fs::read_dir(confine(root, rel)?)? {
                    let e = e?;
                    let meta = e.metadata()?;
                    out.push(Entry {
                        name: e.file_name().to_string_lossy().into_owned(),
                        dir: meta.is_dir(),
                        size: if meta.is_dir() { 0 } else { meta.len() },
                    });
                }
            }
            Bundle::Package { files, .. } => {
                let dir = normalize(rel).ok_or_else(|| refused("the path leaves its root"))?;
                let prefix = if dir.is_empty() {
                    String::new()
                } else {
                    format!("{dir}/")
                };
                let mut seen: BTreeMap<String, Entry> = BTreeMap::new();
                for (name, bytes) in files.range(prefix.clone()..) {
                    let Some(rest) = name.strip_prefix(&prefix) else {
                        break;
                    };
                    match rest.split_once('/') {
                        Some((d, _)) => {
                            seen.entry(d.into()).or_insert(Entry {
                                name: d.into(),
                                dir: true,
                                size: 0,
                            });
                        }
                        None => {
                            seen.insert(
                                rest.into(),
                                Entry {
                                    name: rest.into(),
                                    dir: false,
                                    size: bytes.len() as u64,
                                },
                            );
                        }
                    }
                }
                if seen.is_empty() && !dir.is_empty() {
                    return Err(io::Error::new(io::ErrorKind::NotFound, "no such folder"));
                }
                out.extend(seen.into_values());
            }
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }

    pub fn manifest(&self) -> anyhow::Result<Manifest> {
        let text = self
            .read_text(manifest::FILE)
            .map_err(|e| anyhow::anyhow!("cannot read {}: {e}", manifest::FILE))?;
        Manifest::parse(&text).map_err(|e| anyhow::anyhow!("{}: {e}", manifest::FILE))
    }
}

/// True for a path component that never belongs in a package and never triggers a reload.
pub fn ignored(component: &str) -> bool {
    component.starts_with('.')
        || component == "node_modules"
        || component == "target"
        || component.ends_with(".kubiqspace")
}

/// Is any component of this relative path one that `ignored` names?
pub fn ignored_path(rel: &Path) -> bool {
    rel.components().any(|c| match c {
        Component::Normal(n) => ignored(&n.to_string_lossy()),
        _ => true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_paths() {
        assert_eq!(normalize("a/./b//c").as_deref(), Some("a/b/c"));
        assert_eq!(normalize("../a"), None);
        assert_eq!(normalize("/etc/passwd"), None);
        assert_eq!(normalize("a\\b"), None);
        assert_eq!(join("src/a/b.ts", "../c").as_deref(), Some("src/c"));
        assert_eq!(join("src/a.ts", "../../c"), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_out_of_the_folder_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        std::fs::write(out.path().join("secret"), "s").unwrap();
        std::fs::write(dir.path().join("ok.txt"), "ok").unwrap();
        std::os::unix::fs::symlink(out.path().join("secret"), dir.path().join("link")).unwrap();
        std::os::unix::fs::symlink(out.path(), dir.path().join("dir")).unwrap();
        let b = Bundle::folder(dir.path()).unwrap();
        assert_eq!(b.read("ok.txt").unwrap(), b"ok");
        assert!(b.read("link").is_err());
        assert!(b.read("dir/secret").is_err());
        assert!(b.read("../x").is_err());
        assert!(!b.is_file("link"));
    }
}
