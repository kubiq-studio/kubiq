//! The payload of a share: the path it names, what is in it, and the zip archive of it.
//!
//! Every path is built with `std::path`, so a separator, a drive prefix and a UNC root are the
//! platform's business. Only a zip entry name is written by hand, and it always uses `/`.
//!
//! - **The path is canonicalised** and must stay inside the canonical project root, so a symbolic
//!   link on the way, or the path itself being one, cannot lead out of the project.
//! - **Below it, only regular files and folders are read.** A symbolic link, a FIFO, a socket and
//!   a device are skipped, in the count and in the archive alike.
//! - **A `.git` entry is skipped**: a repository's history is not part of a shared folder.
//! - **An unreadable folder or file below the path is skipped**, and the share goes on.
//! - **An error is plain English**: it names the path as the user wrote it, and says what went
//!   wrong without an OS error code.

use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime};

use zip::CompressionMethod;
use zip::write::SimpleFileOptions;

/// What an I/O failure means, in words for the user.
pub fn plain(error: &io::Error) -> &'static str {
    match error.kind() {
        io::ErrorKind::NotFound => "does not exist",
        io::ErrorKind::PermissionDenied => "cannot be read: permission denied",
        _ => "cannot be read",
    }
}

/// A file name Windows reserves for a device, with or without an extension.
fn is_device_name(segment: &str) -> bool {
    let stem = segment.split('.').next().unwrap_or_default().trim_end();
    let upper = stem.to_ascii_uppercase();
    matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((upper.starts_with("COM") || upper.starts_with("LPT"))
            && upper.len() == 4
            && upper.as_bytes()[3].is_ascii_digit()
            && upper.as_bytes()[3] != b'0')
}

/// Join a project-relative path to `root`, by its words alone. Both separators are accepted, so a
/// path a window wrote on another platform still joins. Refused: `..`, a `:` anywhere (on
/// Windows a drive or an alternate data stream), a Windows device name, and a segment that ends in
/// a dot or a space. The same answer on every platform is the predictable one.
pub fn join(root: &Path, rel_path: &str) -> Result<PathBuf, String> {
    let mut path = root.to_path_buf();
    for segment in rel_path.split(['/', '\\']) {
        let mut components = Path::new(segment).components();
        let ok =
            !segment.contains(':') && !is_device_name(segment) && !segment.ends_with(['.', ' '])
                || segment == ".";
        match (components.next(), components.next()) {
            (None, _) | (Some(Component::CurDir), None) => {}
            (Some(Component::Normal(name)), None) if ok => path.push(name),
            _ => return Err(format!("{rel_path} is not a path inside the project")),
        }
    }
    Ok(path)
}

/// Resolve a project-relative path to the real path it names: [`join`], then canonicalise it and
/// the root, and refuse a result outside the root. A symbolic link inside the project that leads
/// to another place inside the project is followed.
pub fn resolve(root: &Path, rel_path: &str) -> Result<PathBuf, String> {
    let joined = join(root, rel_path)?;
    let root = fs::canonicalize(root).map_err(|e| format!("the project folder {}", plain(&e)))?;
    let path = fs::canonicalize(&joined).map_err(|e| format!("{rel_path} {}", plain(&e)))?;
    if !path.starts_with(&root) {
        return Err(format!("{rel_path} leads out of the project"));
    }
    Ok(path)
}

/// Whether `path` is a folder. Anything but a regular file or a folder (a FIFO, a socket, a
/// device, a symbolic link) is refused, because reading it could block or leave the project.
pub fn is_dir(path: &Path, rel_path: &str) -> Result<bool, String> {
    let meta = fs::symlink_metadata(path).map_err(|e| format!("{rel_path} {}", plain(&e)))?;
    if meta.is_dir() {
        Ok(true)
    } else if meta.is_file() {
        Ok(false)
    } else {
        Err(format!("{rel_path} is not a regular file or a folder"))
    }
}

/// What a share of one path would send.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    /// Regular files, the path itself when it is one.
    pub files: u64,
    /// Folders below the path, not counting the path itself.
    pub folders: u64,
    /// The files' total size.
    pub bytes: u64,
    pub is_dir: bool,
}

/// Count what is at `path`, a path [`resolve`] answered. The walk stops once `bytes` passes
/// `limit`, so a payload that is too large costs no more than the limit to find out.
pub fn summarize(path: &Path, rel_path: &str, limit: u64) -> Result<Summary, String> {
    if !is_dir(path, rel_path)? {
        let len = fs::symlink_metadata(path)
            .map_err(|e| format!("{rel_path} {}", plain(&e)))?
            .len();
        return Ok(Summary {
            files: 1,
            bytes: len,
            ..Summary::default()
        });
    }
    let mut summary = Summary {
        is_dir: true,
        ..Summary::default()
    };
    walk(path, &mut |entry| {
        match entry {
            Entry::Folder(_) => summary.folders += 1,
            Entry::File(_, len) => {
                summary.files += 1;
                summary.bytes += len;
            }
        }
        summary.bytes <= limit
    })
    .map_err(|e| format!("{rel_path} {}", plain(&e)))?;
    Ok(summary)
}

/// One thing below a walked folder.
enum Entry<'a> {
    Folder(&'a Path),
    /// A regular file and its length when the walk saw it.
    File(&'a Path, u64),
}

/// Visit every regular file and folder below `root` in name order, folders before their
/// contents. `visit` stops the walk by answering `false`. Symbolic links, special files and `.git`
/// are skipped. Only `root` itself failing to list is an error: a folder below it that cannot be
/// listed is skipped.
fn walk(root: &Path, visit: &mut impl FnMut(Entry) -> bool) -> io::Result<bool> {
    let mut entries: Vec<_> = fs::read_dir(root)?.filter_map(Result::ok).collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        if entry.file_name().eq_ignore_ascii_case(".git") {
            continue;
        }
        let path = entry.path();
        // `symlink_metadata` never follows a link, so a link reads as a link.
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.is_dir() {
            if !visit(Entry::Folder(&path)) {
                return Ok(false);
            }
            match walk(&path, visit) {
                Ok(true) => {}
                Ok(false) => return Ok(false),
                Err(error) => {
                    tracing::debug!("a shared folder below the payload was skipped: {error}")
                }
            }
        } else if meta.is_file() && !visit(Entry::File(&path, meta.len())) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// The zip entry name of `path`: its components below `base`, joined with `/` whatever the
/// platform. `None` for a path not below `base`, and for a name a zip reader could misread: one
/// with a `\`, a `:` or a control character in it.
pub fn entry_name(base: &Path, path: &Path) -> Option<String> {
    let parts: Vec<String> = path
        .strip_prefix(base)
        .ok()?
        .components()
        .map(|component| match component {
            Component::Normal(name) => Some(name.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect::<Option<_>>()?;
    let name = parts.join("/");
    let unsafe_char = |c: char| c == '\\' || c == ':' || c.is_control();
    (!parts.is_empty() && !name.contains(unsafe_char)).then_some(name)
}

/// The name a share shows for `path`: its last component, or `fallback` when it has none.
pub fn display_name(path: &Path, fallback: &str) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| fallback.to_string())
}

/// Why packing stopped before the end.
#[derive(Debug, PartialEq, Eq)]
pub enum Stop {
    /// `progress` answered `false`.
    Cancelled,
    /// The files read so far passed the limit. Holds the bytes read.
    TooLarge(u64),
    /// Something failed, in words for the user.
    Failed(String),
}

/// Zip `path`, a path [`resolve`] answered, into `out`. A folder becomes a folder entry of its
/// own name with its contents below it; a file becomes one entry. Each file is read only up to
/// the length the walk saw, and packing stops once that total passes `limit`. `progress`
/// receives the bytes packed so far and stops the packing by answering `false`. An entry whose
/// name [`entry_name`] refuses, or whose name another entry already took, is skipped, and so is a
/// file that cannot be opened. `out` is closed when this returns.
pub fn zip_to(
    path: &Path,
    out: File,
    limit: u64,
    mut progress: impl FnMut(u64) -> bool,
) -> Result<(), Stop> {
    let failed = |_: zip::result::ZipError| Stop::Failed("the archive could not be written".into());
    let mut archive = zip::ZipWriter::new(out);
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    // The entries are named below the path's parent, so they start with its own name.
    let base = path.parent().unwrap_or(path);
    let mut names = HashSet::new();
    let mut done = 0u64;
    let mut buffer = vec![0u8; 64 * 1024];
    let mut add_file = |archive: &mut zip::ZipWriter<File>,
                        names: &mut HashSet<String>,
                        file: &Path,
                        len: u64|
     -> Result<(), Stop> {
        let Some(entry) = entry_name(base, file).filter(|name| names.insert(name.clone())) else {
            return Ok(());
        };
        let Ok(input) = File::open(file) else {
            return Ok(());
        };
        archive.start_file(entry, options).map_err(failed)?;
        let mut input = input.take(len);
        loop {
            let read = match input.read(&mut buffer) {
                Ok(0) => return Ok(()),
                Ok(read) => read,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => return Ok(()),
            };
            archive
                .write_all(&buffer[..read])
                .map_err(|_| Stop::Failed("the archive could not be written".into()))?;
            done += read as u64;
            if done > limit {
                return Err(Stop::TooLarge(done));
            }
            if !progress(done) {
                return Err(Stop::Cancelled);
            }
        }
    };
    let meta = fs::symlink_metadata(path)
        .map_err(|e| Stop::Failed(format!("the payload {}", plain(&e))))?;
    if meta.is_dir() {
        let name = display_name(path, "share");
        archive
            .add_directory(format!("{name}/"), options)
            .map_err(failed)?;
        let mut stop = None;
        walk(path, &mut |entry| {
            let step = match entry {
                Entry::Folder(folder) => match entry_name(base, folder) {
                    Some(entry) if names.insert(entry.clone()) => archive
                        .add_directory(format!("{entry}/"), options)
                        .map_err(failed),
                    _ => Ok(()),
                },
                Entry::File(file, len) => add_file(&mut archive, &mut names, file, len),
            };
            match step {
                Ok(()) => true,
                Err(reason) => {
                    stop = Some(reason);
                    false
                }
            }
        })
        .map_err(|e| Stop::Failed(format!("the payload {}", plain(&e))))?;
        if let Some(stop) = stop {
            return Err(stop);
        }
    } else {
        add_file(&mut archive, &mut names, path, meta.len())?;
    }
    // `finish` hands the file back, and dropping it here closes the handle before anyone else
    // opens or deletes the file: Windows refuses to delete a file that is still open.
    let file = archive.finish().map_err(failed)?;
    drop(file);
    Ok(())
}

/// The prefix of every temporary archive, which [`sweep_stale`] looks for.
const TEMP_PREFIX: &str = "kubiq-share-";

/// A temporary archive in the platform's temp folder, deleted when this is dropped.
pub struct TempFile(PathBuf);

impl TempFile {
    /// Create a new, empty temporary archive whose name carries `tag`. It is created fresh (an
    /// existing file of that name is an error, not a file to write into), and on Unix only its
    /// owner may read it.
    pub fn create(tag: &str) -> Result<(Self, File), String> {
        let path = std::env::temp_dir().join(format!("{TEMP_PREFIX}{tag}.zip"));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options
            .open(&path)
            .map_err(|e| format!("the temporary archive {}", plain(&e)))?;
        Ok((Self(path), file))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

/// Every handle on the file must be closed by now, or Windows refuses the delete.
impl Drop for TempFile {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_file(&self.0)
            && error.kind() != io::ErrorKind::NotFound
        {
            tracing::warn!("a share's temporary archive was not deleted: {error}");
        }
    }
}

/// Delete the temporary archives a host that ended without cleaning up left behind: every
/// `kubiq-share-*.zip` regular file in `dir` (the temp folder) last written more than
/// `older_than` ago. The age keeps an archive another running host is still uploading. Answers
/// how many went.
pub fn sweep_stale(dir: &Path, older_than: Duration) -> usize {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let now = SystemTime::now();
    let mut swept = 0;
    for entry in entries.filter_map(Result::ok) {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with(TEMP_PREFIX) || !name.ends_with(".zip") {
            continue;
        }
        let stale = fs::symlink_metadata(entry.path()).is_ok_and(|meta| {
            meta.is_file()
                && meta
                    .modified()
                    .ok()
                    .and_then(|at| now.duration_since(at).ok())
                    .is_some_and(|age| age >= older_than)
        });
        if stale && fs::remove_file(entry.path()).is_ok() {
            swept += 1;
        }
    }
    swept
}
