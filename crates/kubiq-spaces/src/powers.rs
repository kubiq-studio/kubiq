//! The powers of a space over the machine: `fs`, `http` and `proc`. Each call checks the grant here,
//! in Rust. The power over Kubiq itself is in `workbench.rs`.
//!
//! Nothing in the script can skip a check, because the script only names what it wants. A call runs
//! on a worker thread and answers with a value or with a `CallError`.

use std::io::{Read, Write};
use std::net::IpAddr;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::api::Line;
use crate::bundle::Bundle;
use crate::dialogs::Dialogs;
use crate::grants::{Grants, HostPattern, odd_number, public};
use crate::manifest::{Manifest, Proc};
use crate::picks::PickedFile;
use crate::programs::Ready;
use crate::scopes::SpaceScope;
use crate::services::{Live, Services};
use crate::workbench::{self, Desk};

pub const FILE_CAP: u64 = 16 << 20;
pub const HTTP_BODY_CAP: u64 = 8 << 20;
pub const HTTP_SEND_CAP: usize = 4 << 20;
pub const HTTP_TIMEOUT_MS: u64 = 30_000;
pub const HTTP_TIMEOUT_MAX_MS: u64 = 120_000;
pub const HTTP_REDIRECTS: usize = 5;
pub const PROC_OUTPUT_CAP: usize = 4 << 20;
pub const PROC_STDIN_CAP: usize = 4 << 20;
pub const PROC_TIMEOUT_MS: u64 = 30_000;
pub const PROC_TIMEOUT_MAX_MS: u64 = 600_000;
pub use crate::manifest::PROC_MAX_ARGS;

/// What a power needs to know about the instance. One for each loaded runtime.
#[derive(Debug)]
pub struct Env {
    pub bundle: Arc<Bundle>,
    pub manifest: Manifest,
    /// The version of the API that the space runs on.
    pub line: &'static Line,
    pub grants: Grants,
    /// `$data`. Created on the first write.
    pub data: PathBuf,
    /// `$project`, when the interface gave one.
    pub project: Option<PathBuf>,
    pub home: Option<PathBuf>,
    /// Kubiq itself, behind its own checks.
    pub desk: Desk,
    /// The services of the application for the powers of API 0.5.
    pub services: Services,
    /// What the open space holds, also after a reload: the selected instances and its agents.
    pub live: Arc<Live>,
    /// The dialogs of Kubiq for the calls of this runtime.
    pub dialogs: Arc<Dialogs>,
}

/// What went wrong, for a script that acts on it: `error.code`. The words of `message` can change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Code {
    /// The user said no.
    Denied,
    /// The manifest does not ask for this, so nobody could say yes.
    NotGranted,
    NotFound,
    Timeout,
    TooLarge,
    Failed,
}

impl Code {
    pub fn as_str(self) -> &'static str {
        match self {
            Code::Denied => "denied",
            Code::NotGranted => "not-granted",
            Code::NotFound => "not-found",
            Code::Timeout => "timeout",
            Code::TooLarge => "too-large",
            Code::Failed => "failed",
        }
    }
}

/// A refusal or a failure, as the script sees it: `name` is the error class.
#[derive(Debug, Clone, PartialEq)]
pub struct CallError {
    pub name: &'static str,
    pub code: Code,
    pub permission: Option<String>,
    pub message: String,
}

impl CallError {
    pub fn new(code: Code, message: impl Into<String>) -> CallError {
        CallError {
            name: "Error",
            code,
            permission: None,
            message: message.into(),
        }
    }
    pub fn fail(message: impl Into<String>) -> CallError {
        CallError::new(Code::Failed, message)
    }
    fn permission(code: Code, permission: &str, message: impl Into<String>) -> CallError {
        CallError {
            name: "PermissionError",
            code,
            permission: Some(permission.into()),
            message: message.into(),
        }
    }
    /// The user said no.
    pub fn denied(permission: &str, message: impl Into<String>) -> CallError {
        CallError::permission(Code::Denied, permission, message)
    }
    /// The manifest does not ask for it.
    pub fn not_granted(permission: &str, message: impl Into<String>) -> CallError {
        CallError::permission(Code::NotGranted, permission, message)
    }
    pub fn to_json(&self) -> Value {
        json!({
            "name": self.name,
            "code": self.code.as_str(),
            "permission": self.permission,
            "message": self.message,
        })
    }
}

type Answer = Result<Value, CallError>;

pub(crate) fn text(args: &Value, key: &str) -> Result<String, CallError> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| CallError::fail(format!("`{key}` must be a string")))
}

/// Run one power call. `op` is `fs.read`, `http.fetch` and so on.
pub fn run(env: &Env, op: &str, args: &Value) -> Answer {
    call(env, op, args).map_err(|e| explain(env, op, e))
}

/// Say in a refusal that the settings turned the scope off. Without it the author looks for a
/// question that nobody asked.
pub fn explain(env: &Env, op: &str, mut error: CallError) -> CallError {
    if error.code != Code::Denied {
        return error;
    }
    // A selected file and a connection between two powers: the refusal knows best.
    let power = error.permission.as_deref().unwrap_or_default();
    let needs: &[SpaceScope] = match op {
        // The user cancelled, and no scope says more about it.
        _ if power == "dialog" => &[],
        _ if power == "pick" => &[SpaceScope::FsPick],
        _ if power == "secrets" => &[SpaceScope::Secrets],
        op if op.starts_with("fs.") => &[SpaceScope::FsRead, SpaceScope::FsWrite],
        "http.fetch" => &[SpaceScope::Http],
        op if op.starts_with("proc.") => &[SpaceScope::Proc, SpaceScope::ProcStream],
        op if op.starts_with("connections.") => {
            &[SpaceScope::Connections, SpaceScope::ConnectionsWrite]
        }
        op if op.starts_with("secrets.") => &[SpaceScope::Secrets],
        op if op.starts_with("oidc.") => &[SpaceScope::Oidc],
        op if op.starts_with("shell.") => &[SpaceScope::Shell],
        op if op.starts_with("tools.") => &[SpaceScope::ToolsRead, SpaceScope::ToolsWrite],
        "agents.start" => &[
            SpaceScope::Projects,
            SpaceScope::AgentsStart,
            SpaceScope::AgentsHeadless,
        ],
        op if op.starts_with("agents.") => &[
            SpaceScope::Projects,
            SpaceScope::ProjectsAll,
            SpaceScope::AgentsRead,
            SpaceScope::AgentsMessage,
        ],
        "projects.pick" => &[SpaceScope::Projects, SpaceScope::ProjectsAll],
        "kubiq.agents" => &[
            SpaceScope::Projects,
            SpaceScope::ProjectsAll,
            SpaceScope::AgentsRead,
            SpaceScope::AgentsMessage,
        ],
        op if op.starts_with("kubiq.") => &[
            SpaceScope::Projects,
            SpaceScope::ProjectsAll,
            SpaceScope::TasksRead,
            SpaceScope::TasksWrite,
            SpaceScope::AgentsRead,
        ],
        _ => &[],
    };
    if let Some(off) = needs.iter().find(|s| env.grants.is_off(**s)) {
        error.message = format!(
            "{op}: the scope `{}` is off in the settings of this space or of all spaces.",
            off.id()
        );
    }
    error
}

fn call(env: &Env, op: &str, args: &Value) -> Answer {
    match op {
        "scopes.list" => Ok(json!({ "scopes": env.grants.scope_states() })),
        "fs.read" => fs_read(env, &text(args, "path")?),
        "fs.write" => fs_write(env, &text(args, "path")?, text(args, "text")?.as_bytes()),
        "fs.readBytes" => fs_read_bytes(env, &text(args, "path")?),
        "fs.writeBytes" => fs_write_bytes(env, &text(args, "path")?, &text(args, "base64")?),
        "fs.list" => fs_list(env, &text(args, "path")?),
        "fs.exists" => fs_exists(env, &text(args, "path")?),
        "http.fetch" => http_fetch(env, args),
        "proc.exec" => proc_exec(env, args),
        op if op.starts_with("kubiq.") => workbench::run(env, op, args),
        op if op.starts_with("connections.") => crate::connections::run(env, op, args),
        op if op.starts_with("secrets.") => crate::secrets::run(env, op, args),
        op if op.starts_with("oidc.") => crate::oidc::run(env, op, args),
        op if op.starts_with("shell.") => crate::shell::run(env, op, args),
        op if op.starts_with("tools.") => crate::tools::run(env, op, args),
        op if op.starts_with("agents.") => crate::agent_runs::run(env, op, args),
        _ => Err(CallError::fail(format!("unknown call `{op}`"))),
    }
}

// ── fs ──────────────────────────────────────────────────────────────────────────────────────────

/// Write through a temporary file in the same folder, so a reader sees the old or the new text.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    replace(path, bytes, None)
}

/// As [`write_atomic`]. The new file gets the mode of the old one before it has a byte in it.
fn replace(path: &Path, bytes: &[u8], mode: Option<std::fs::Permissions>) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = dir.join(format!(
        ".{name}.{}.tmp",
        std::process::id() as u64 ^ nonce()
    ));
    let result = (|| {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        if let Some(mode) = mode {
            // Never the bits that give a program the rights of its owner.
            #[cfg(unix)]
            let mode = {
                use std::os::unix::fs::PermissionsExt;
                std::fs::Permissions::from_mode(mode.mode() & 0o777)
            };
            f.set_permissions(mode)?;
        }
        f.write_all(bytes)?;
        f.sync_all()?;
        std::fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

fn nonce() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    t.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ N.fetch_add(1, Ordering::Relaxed)
}

enum Place {
    /// Inside the bundle, by its plain relative path.
    Bundle(String),
    /// A real path that passed the lexical checks.
    Disk { path: PathBuf, root: Root },
}

/// What a path on the disk is checked against.
#[derive(Clone)]
enum Root {
    /// `$data`.
    Data,
    /// The roots of `[[permissions.fs]]`.
    Granted,
    /// `$picked/<n>`: a file or a folder that the user selected.
    Picked(Arc<PickedFile>),
}

/// The folder in a project where Kubiq keeps its own files. Some of them say what runs without a
/// question: the policy of a notebook, the evidence and the saved variables of a runbook.
const OWN_FOLDER: &str = ".kubiq";
const OWN_FILES: &str = "`.kubiq` holds the files of Kubiq. Only Kubiq and the user change them.";

fn is_own(name: &std::ffi::OsStr) -> bool {
    // Some systems compare names without case.
    name.to_string_lossy().to_lowercase() == OWN_FOLDER
}

/// Refuse a change of `path` for a space when it is in [`OWN_FOLDER`], by its name or through a
/// link, also when it is not there yet. Every power that writes, makes, renames or removes a file asks
/// here. `base` is the project or the source that the call works in, and only what is under it counts:
/// the source itself can be a clone that Kubiq keeps in that folder.
pub fn not_own(base: Option<&Path>, path: &Path) -> Result<(), String> {
    let root = base.and_then(|base| base.canonicalize().ok());
    let under = |path: &Path| {
        let mut bases = [base, root.as_deref()].into_iter().flatten();
        let rest = bases.find_map(|base| path.strip_prefix(base).ok());
        let mut parts = rest.unwrap_or(path).components();
        parts.any(|part| matches!(part, Component::Normal(name) if is_own(name)))
    };
    // The deepest part that is there says where the rest will be.
    let real = path.ancestors().find_map(|part| part.canonicalize().ok());
    // The folder itself can be a link to a folder with another name.
    let linked = root.as_ref().map(|root| root.join(OWN_FOLDER));
    let linked = linked.and_then(|own| own.canonicalize().ok());
    let inside =
        |real: &PathBuf| under(real) || linked.as_ref().is_some_and(|own| real.starts_with(own));
    match under(path) || real.as_ref().is_some_and(inside) {
        true => Err(OWN_FILES.into()),
        false => Ok(()),
    }
}

/// [`not_own`] for a rename or a removal of a whole folder: nothing under it may be of Kubiq either.
pub fn not_own_tree(base: Option<&Path>, path: &Path) -> Result<(), String> {
    not_own(base, path)?;
    let mut folders = vec![path.to_path_buf()];
    while let Some(folder) = folders.pop() {
        // A link in the tree goes, and what it leads to stays.
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            if is_own(&entry.file_name()) {
                return Err(OWN_FILES.into());
            }
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                folders.push(entry.path());
            }
        }
    }
    Ok(())
}

/// [`not_own`] for the power `fs`. `$data` is of the space, wherever Kubiq keeps it.
fn fs_not_own(env: &Env, path: &Path, root: &Root, shown: &str) -> Result<(), CallError> {
    if matches!(root, Root::Data) {
        return Ok(());
    }
    not_own(env.project.as_deref(), path).map_err(|why| {
        CallError::not_granted("fs", format!("fs: not allowed: write `{shown}`. {why}"))
    })
}

fn fs_denied(env: &Env, real: &Path, path: &str, write: bool) -> CallError {
    let mode = if write { "write" } else { "read" };
    if roots(env, false)
        .iter()
        .any(|(root, w)| real.starts_with(root) && (*w || !write))
    {
        return CallError::denied("fs", format!("fs: denied by the user: {mode} `{path}`."));
    }
    let line = if write { ", write = true" } else { "" };
    CallError::not_granted(
        "fs",
        format!(
            "fs: not allowed in the manifest: {mode} `{path}`. Add `[[permissions.fs]]` with `root = \"<a folder that holds it>\"{line}` to space.toml."
        ),
    )
}

fn no_climb(path: &Path, shown: &str) -> Result<(), CallError> {
    if path.components().any(|c| matches!(c, Component::ParentDir)) || shown.contains('\0') {
        return Err(CallError::fail(format!(
            "fs: `{shown}` holds `..`. Write the path without it."
        )));
    }
    Ok(())
}

fn place(env: &Env, path: &str) -> Result<Place, CallError> {
    let (root, rest) = match path.split_once('/') {
        Some((r, rest)) if r.starts_with('$') => (r, rest),
        None if path.starts_with('$') => (path, ""),
        _ => ("", path),
    };
    let disk = |base: &Path, rest: &str, root: Root| -> Result<Place, CallError> {
        let rel = Path::new(rest);
        no_climb(rel, path)?;
        if rel.is_absolute() {
            return Err(CallError::fail(format!(
                "fs: `{path}` is not a path under its root."
            )));
        }
        Ok(Place::Disk {
            path: base.join(rel),
            root,
        })
    };
    match root {
        "$bundle" => crate::paths::normalize(rest)
            .map(Place::Bundle)
            .ok_or_else(|| CallError::fail(format!("fs: `{path}` is outside the bundle."))),
        "$data" => disk(&env.data, rest, Root::Data),
        "$project" => match &env.project {
            Some(p) => disk(p, rest, Root::Granted),
            None => Err(CallError::fail(
                "fs: this instance has no project, so `$project` names nothing.",
            )),
        },
        "$home" => match &env.home {
            Some(h) => disk(h, rest, Root::Granted),
            None => Err(CallError::fail("fs: the home folder is unknown.")),
        },
        "$picked" => {
            let (n, rest) = rest.split_once('/').unwrap_or((rest, ""));
            let (name, inner) = rest.split_once('/').unwrap_or((rest, ""));
            let file = n.parse().ok().and_then(|n| env.live.picks.file(n));
            // The name is a part of the path. The number alone opens nothing, and a file has nothing
            // under it.
            let file = file.filter(|f| f.name == name && (f.dir || inner.is_empty()));
            let file = file.ok_or_else(|| {
                CallError::new(
                    Code::NotFound,
                    format!("fs: `{path}` is not a file that the user selected. Use a path of `fs.pick`."),
                )
            })?;
            no_climb(Path::new(inner), path)?;
            if inner.trim_matches('/').is_empty() {
                return Ok(Place::Disk {
                    path: file.real.clone(),
                    root: Root::Picked(file),
                });
            }
            let real = file.real.clone();
            disk(&real, inner, Root::Picked(file))
        }
        "" if Path::new(path).is_absolute() => {
            no_climb(Path::new(path), path)?;
            Ok(Place::Disk {
                path: PathBuf::from(path),
                root: Root::Granted,
            })
        }
        // A bare relative path is the instance's own data.
        "" => disk(&env.data, path, Root::Data),
        other => Err(CallError::fail(format!(
            "fs: `{other}` is not a root. Use $bundle, $data, $project, $home, $picked or an absolute path."
        ))),
    }
}

/// The roots the user allowed, or the ones the user denied: real paths, with their write flag.
fn roots(env: &Env, allowed: bool) -> Vec<(PathBuf, bool)> {
    let mut out = Vec::new();
    for fs in &env.manifest.permissions.fs {
        let mode = if fs.write { "write" } else { "read" };
        if env.grants.allowed(&format!("fs:{}:{mode}", fs.root)) != allowed {
            continue;
        }
        let base = if let Some(rest) = fs.root.strip_prefix("$project") {
            env.project
                .as_ref()
                .map(|p| p.join(rest.trim_start_matches('/')))
        } else if let Some(rest) = fs.root.strip_prefix("$home") {
            env.home
                .as_ref()
                .map(|p| p.join(rest.trim_start_matches('/')))
        } else {
            Some(PathBuf::from(&fs.root))
        };
        if let Some(real) = base.and_then(|b| b.canonicalize().ok()) {
            out.push((real, fs.write));
        }
    }
    out
}

/// Check a real path against its root.
fn covered(env: &Env, real: &Path, root: &Root, write: bool, shown: &str) -> Result<(), CallError> {
    if let Root::Picked(file) = root {
        let pick = crate::picks::may_open(env)?;
        let inside = match file.dir {
            true => real.starts_with(&file.real),
            false => real == file.real,
        };
        return match () {
            _ if !inside => Err(CallError::fail(format!(
                "fs: `{shown}` leaves what the user selected through a link."
            ))),
            _ if write && !file.write => Err(CallError::not_granted(
                "pick",
                format!(
                    "fs: `{shown}` was selected to read. Add `write = true` to `[permissions.pick]` in space.toml, or use `kind: \"save\"`."
                ),
            )),
            _ if !write && !pick.read => Err(CallError::not_granted(
                "pick",
                format!(
                    "fs: not allowed in the manifest: read `{shown}`. Add `read = true` to `[permissions.pick]` in space.toml."
                ),
            )),
            _ => Ok(()),
        };
    }
    if matches!(root, Root::Data) {
        let root = env
            .data
            .canonicalize()
            .map_err(|e| CallError::fail(format!("fs: $data: {e}")))?;
        return if real.starts_with(root) {
            Ok(())
        } else {
            Err(CallError::fail(format!(
                "fs: `{shown}` leaves $data through a link."
            )))
        };
    }
    if roots(env, true)
        .iter()
        .any(|(root, w)| real.starts_with(root) && (*w || !write))
    {
        Ok(())
    } else {
        Err(fs_denied(env, real, shown, write))
    }
}

fn io(path: &str, e: std::io::Error) -> CallError {
    let code = match e.kind() {
        std::io::ErrorKind::NotFound => Code::NotFound,
        _ => Code::Failed,
    };
    CallError::new(code, format!("fs: `{path}`: {e}"))
}

/// The real path of something that exists, after the grant check.
fn existing(env: &Env, path: &Path, root: &Root, shown: &str) -> Result<PathBuf, CallError> {
    if matches!(root, Root::Data) {
        let _ = std::fs::create_dir_all(&env.data);
    }
    match path.canonicalize() {
        Ok(real) => covered(env, &real, root, false, shown).map(|_| real),
        Err(e) => {
            // Answer "not found" only for a place the space may read. The deepest folder that
            // exists says whether it may.
            let mut up = match root {
                // Nothing round a selected file is open. The file itself says if it may be read.
                Root::Picked(file) if !file.dir => {
                    covered(env, path, root, false, shown)?;
                    None
                }
                _ => path.parent(),
            };
            while let Some(dir) = up {
                if let Ok(real) = dir.canonicalize() {
                    covered(env, &real, root, false, shown)?;
                    break;
                }
                up = dir.parent();
            }
            Err(io(shown, e))
        }
    }
}

/// The path the system has for an open file or folder, where the system can tell.
///
/// The check of a path and the open of it are two steps. A folder of the path that becomes a link
/// between them leads the open somewhere else. This is the place the open really reached.
#[cfg(target_os = "linux")]
fn opened_path(file: &std::fs::File) -> Option<PathBuf> {
    use std::os::fd::AsRawFd;
    std::fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd())).ok()
}

#[cfg(not(target_os = "linux"))]
fn opened_path(_: &std::fs::File) -> Option<PathBuf> {
    None
}

/// Refuse an open file or folder that is not at the real path that was checked.
fn same_place(file: &std::fs::File, checked: &Path, shown: &str) -> Result<(), CallError> {
    match opened_path(file) {
        Some(now) if now != checked => Err(CallError::fail(format!(
            "fs: `{shown}` changed while it was opened."
        ))),
        _ => Ok(()),
    }
}

/// A folder that was checked, held open, and the path that leads into it from now on.
///
/// On Linux the path goes through the open folder, so a later step cannot reach another folder
/// that a link put under the same name. Elsewhere it is the checked path itself.
fn held(real: &Path, shown: &str) -> Result<(Option<std::fs::File>, PathBuf), CallError> {
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        let folder = open_checked(real, shown)?;
        if opened_path(&folder).is_some() {
            let through = PathBuf::from(format!("/proc/self/fd/{}", folder.as_raw_fd()));
            return Ok((Some(folder), through));
        }
    }
    let _ = shown;
    Ok((None, real.to_path_buf()))
}

/// Open something that exists for reading. The open never waits and never follows a last link.
fn open_checked(real: &Path, shown: &str) -> Result<std::fs::File, CallError> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
    }
    let file = options.open(real).map_err(|e| io(shown, e))?;
    same_place(&file, real, shown)?;
    Ok(file)
}

fn fs_bytes(env: &Env, path: &str) -> Result<Vec<u8>, CallError> {
    Ok(match place(env, path)? {
        Place::Bundle(rel) => env.bundle.read(&rel).map_err(|e| io(path, e))?,
        Place::Disk { path: p, root } => {
            let real = existing(env, &p, &root, path)?;
            let meta = std::fs::metadata(&real).map_err(|e| io(path, e))?;
            if !meta.is_file() {
                return Err(CallError::fail(format!("fs: `{path}` is not a file.")));
            }
            let file = open_checked(&real, path)?;
            // The size is read from the open file, and the read stops at the limit whatever the
            // size says. A file can grow, and some files state no size at all.
            let meta = file.metadata().map_err(|e| io(path, e))?;
            if !meta.is_file() {
                return Err(CallError::fail(format!("fs: `{path}` is not a file.")));
            }
            let mut bytes = Vec::new();
            let read = file.take(FILE_CAP + 1).read_to_end(&mut bytes);
            if meta.len() > FILE_CAP || bytes.len() as u64 > FILE_CAP {
                return Err(CallError::new(
                    Code::TooLarge,
                    format!("fs: `{path}` is larger than {} MiB.", FILE_CAP >> 20),
                ));
            }
            read.map_err(|e| io(path, e))?;
            bytes
        }
    })
}

fn fs_read(env: &Env, path: &str) -> Answer {
    String::from_utf8(fs_bytes(env, path)?)
        .map(Value::String)
        .map_err(|_| CallError::fail(format!("fs: `{path}` is not UTF-8 text.")))
}

/// Bytes go between the host and the script as base64, because a call is JSON.
fn fs_read_bytes(env: &Env, path: &str) -> Answer {
    use base64::Engine;
    let bytes = fs_bytes(env, path)?;
    Ok(base64::prelude::BASE64_STANDARD.encode(bytes).into())
}

fn fs_write_bytes(env: &Env, path: &str, text: &str) -> Answer {
    use base64::Engine;
    let bytes = base64::prelude::BASE64_STANDARD.decode(text);
    let bytes = bytes.map_err(|_| CallError::fail("fs: the bytes are not valid."))?;
    fs_write(env, path, &bytes)
}

fn fs_write(env: &Env, path: &str, bytes: &[u8]) -> Answer {
    if bytes.len() as u64 > FILE_CAP {
        return Err(CallError::new(
            Code::TooLarge,
            format!("fs: what you write is larger than {} MiB.", FILE_CAP >> 20),
        ));
    }
    match place(env, path)? {
        Place::Bundle(_) => Err(CallError::not_granted(
            "fs",
            "fs: $bundle is read-only. Write to $data.",
        )),
        Place::Disk { path: p, root } => {
            let parent = p
                .parent()
                .ok_or_else(|| CallError::fail("fs: the path names no file."))?;
            let name = p
                .file_name()
                .ok_or_else(|| CallError::fail("fs: the path names no file."))?;
            if matches!(root, Root::Data) {
                // Only `$data` grows folders on demand. A granted root must hold the folder.
                std::fs::create_dir_all(&env.data).map_err(|e| io(path, e))?;
                let real = env.data.canonicalize().map_err(|e| io(path, e))?;
                let rel = parent.strip_prefix(&env.data).unwrap_or(Path::new(""));
                let mut at = real.clone();
                for part in rel.components() {
                    at.push(part);
                    if !at.exists() {
                        std::fs::create_dir(&at).map_err(|e| io(path, e))?;
                    }
                    let now = at.canonicalize().map_err(|e| io(path, e))?;
                    if !now.starts_with(&real) {
                        return Err(CallError::fail(format!(
                            "fs: `{path}` leaves $data through a link."
                        )));
                    }
                    at = now;
                }
            }
            // First by the given path, because its folder can be missing.
            fs_not_own(env, &p, &root, path)?;
            let parent = parent.canonicalize().map_err(|e| io(path, e))?;
            let target = parent.join(name);
            fs_not_own(env, &target, &root, path)?;
            covered(env, &target, &root, true, path)?;
            // The folder was checked. Every step from here goes through it as it is now open.
            let (_folder, through) = held(&parent, path)?;
            let target = through.join(name);
            let old = target.symlink_metadata().ok();
            if let Some(meta) = &old {
                if meta.file_type().is_symlink() {
                    return Err(CallError::fail(format!(
                        "fs: `{path}` is a link. A write never follows one."
                    )));
                }
                if meta.is_dir() {
                    return Err(CallError::fail(format!("fs: `{path}` is a folder.")));
                }
            }
            replace(&target, bytes, old.map(|m| m.permissions())).map_err(|e| io(path, e))?;
            Ok(Value::Null)
        }
    }
}

fn fs_list(env: &Env, path: &str) -> Answer {
    let entries = match place(env, path)? {
        Place::Bundle(rel) => env.bundle.list(&rel).map_err(|e| io(path, e))?,
        Place::Disk { path: p, root } => {
            let real = existing(env, &p, &root, path)?;
            // The list is read through the folder that was checked, where the system can do that.
            let (_folder, through) = held(&real, path)?;
            let mut out = Vec::new();
            for e in std::fs::read_dir(through).map_err(|e| io(path, e))? {
                let e = e.map_err(|e| io(path, e))?;
                // `metadata` does not follow a link, so a link shows as a small file.
                let meta = e.metadata().map_err(|e| io(path, e))?;
                out.push(crate::bundle::Entry {
                    name: e.file_name().to_string_lossy().into_owned(),
                    dir: meta.is_dir(),
                    size: if meta.is_dir() { 0 } else { meta.len() },
                });
            }
            out.sort_by(|a, b| a.name.cmp(&b.name));
            out
        }
    };
    Ok(Value::Array(
        entries
            .into_iter()
            .map(|e| json!({"name": e.name, "dir": e.dir, "size": e.size}))
            .collect(),
    ))
}

fn fs_exists(env: &Env, path: &str) -> Answer {
    match place(env, path)? {
        Place::Bundle(rel) => Ok(Value::Bool(env.bundle.exists(&rel))),
        Place::Disk { path: p, root } => match existing(env, &p, &root, path) {
            Ok(_) => Ok(Value::Bool(true)),
            Err(e) if e.name == "PermissionError" => Err(e),
            Err(_) => Ok(Value::Bool(false)),
        },
    }
}

// ── http ────────────────────────────────────────────────────────────────────────────────────────

/// The place of one request, after the check of its URL.
pub(crate) struct Target {
    pub host: String,
    pub port: u16,
    /// The matching pattern names a local address on purpose.
    pub local: bool,
    pub https: bool,
}

/// Do requests of this process go through a proxy?
pub fn proxied() -> bool {
    ureq::Proxy::try_from_env().is_some()
}

/// Check one URL against the granted hosts. Called for the first URL and for every redirect.
fn http_allowed(env: &Env, url: &str) -> Result<Target, CallError> {
    use ureq::http::Uri;
    let bad = |why: &str| CallError::fail(format!("http: `{url}` {why}"));
    let uri: Uri = url.parse().map_err(|_| bad("is not a URL."))?;
    let default_port = match uri.scheme_str() {
        Some("https") => 443,
        Some("http") => 80,
        _ => return Err(bad("must start with http:// or https://.")),
    };
    let authority = uri.authority().ok_or_else(|| bad("has no host."))?;
    if authority.as_str().contains('@') {
        return Err(bad(
            "holds a user name or a password. Send credentials in a header.",
        ));
    }
    let host = authority
        .host()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_ascii_lowercase();
    // Before any pattern: a proxy would read such a host by rules that this check does not know.
    if odd_number(&host) {
        return Err(bad(
            "has a host that is a number and not a plain address. Write the address as `127.0.0.1` or `[::1]`.",
        ));
    }
    let port = authority.port_u16().unwrap_or(default_port);
    let shown = if port == default_port {
        host.clone()
    } else {
        format!("{host}:{port}")
    };
    let hosts = env
        .manifest
        .permissions
        .http
        .as_ref()
        .map(|h| h.hosts.as_slice())
        .unwrap_or(&[]);
    let mut refused = false;
    for entry in hosts {
        let Some(pattern) = HostPattern::parse(entry) else {
            continue;
        };
        if !pattern.matches(&host, port, default_port) {
            continue;
        }
        if !env.grants.allowed(&format!("http:{entry}")) {
            refused = true;
            continue;
        }
        let local = pattern.local();
        if !local
            && (host == "localhost"
                || host.ends_with(".localhost")
                || host
                    .parse::<IpAddr>()
                    .map(|ip| !public(ip))
                    .unwrap_or(false))
        {
            continue;
        }
        return Ok(Target {
            host,
            port,
            local,
            https: default_port == 443,
        });
    }
    Err(if refused {
        CallError::denied(
            "http",
            format!("http: the host `{shown}` was denied by the user."),
        )
    } else {
        CallError::not_granted(
            "http",
            format!(
                "http: not allowed in the manifest: the host `{shown}`. Add `hosts = [\"{shown}\"]` under `[permissions.http]` in space.toml."
            ),
        )
    })
}

/// Refuses a name that resolves to a loopback, private or link-local address. It runs inside the
/// client, on the addresses the client then connects to, so a second DNS answer cannot differ.
#[derive(Debug)]
struct PublicOnly;

impl ureq::unversioned::resolver::Resolver for PublicOnly {
    fn resolve(
        &self,
        uri: &ureq::http::Uri,
        config: &ureq::config::Config,
        timeout: ureq::unversioned::transport::NextTimeout,
    ) -> Result<ureq::unversioned::resolver::ResolvedSocketAddrs, ureq::Error> {
        let addrs = ureq::unversioned::resolver::DefaultResolver::default()
            .resolve(uri, config, timeout)?;
        if addrs.iter().any(|a| !public(a.ip())) {
            return Err(ureq::Error::Io(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "the host resolves to a local or private address",
            )));
        }
        Ok(addrs)
    }
}

/// A failure of the client for one address.
fn http_error(url: &str, e: ureq::Error) -> CallError {
    let code = match &e {
        ureq::Error::Timeout(_) => Code::Timeout,
        ureq::Error::Io(e) if e.kind() == std::io::ErrorKind::TimedOut => Code::Timeout,
        ureq::Error::HostNotFound => Code::NotFound,
        _ => Code::Failed,
    };
    CallError::new(code, format!("http: `{url}`: {e}"))
}

/// What a script says about a request, beside its address.
pub(crate) struct HttpParts {
    pub method: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<String>,
    /// In milliseconds.
    pub timeout: u64,
}

/// Read the parts of a request and check them. `power` starts each error.
pub(crate) fn http_parts(args: &Value, power: &str) -> Result<HttpParts, CallError> {
    let method = args
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or("GET")
        .to_ascii_uppercase();
    if !["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE", "OPTIONS"].contains(&method.as_str()) {
        return Err(CallError::fail(format!(
            "{power}: the method `{method}` is not allowed."
        )));
    }
    let body = args.get("body").and_then(Value::as_str).map(str::to_string);
    if body.as_ref().is_some_and(|b| b.len() > HTTP_SEND_CAP) {
        return Err(CallError::new(
            Code::TooLarge,
            format!(
                "{power}: the body is larger than {} MiB.",
                HTTP_SEND_CAP >> 20
            ),
        ));
    }
    let mut headers: Vec<(String, String)> = Vec::new();
    if let Some(map) = args.get("headers").and_then(Value::as_object) {
        for (k, v) in map {
            let lower = k.to_ascii_lowercase();
            let hop = [
                "host",
                "content-length",
                "transfer-encoding",
                "connection",
                "upgrade",
                "te",
            ];
            if hop.contains(&lower.as_str()) || lower.starts_with("proxy-") {
                return Err(CallError::fail(format!(
                    "{power}: the header `{k}` is set by the host."
                )));
            }
            let v = v
                .as_str()
                .map(str::to_string)
                .unwrap_or_else(|| v.to_string());
            headers.push((k.clone(), v));
        }
    }
    let timeout = args
        .get("timeoutMs")
        .and_then(Value::as_u64)
        .unwrap_or(HTTP_TIMEOUT_MS)
        .clamp(1, HTTP_TIMEOUT_MAX_MS);
    Ok(HttpParts {
        method,
        headers,
        body,
        timeout,
    })
}

fn http_fetch(env: &Env, args: &Value) -> Answer {
    let answer = http_hops(env, args);
    // A server can say back what it got, now or in a later call, also in a redirect. So the address
    // and an error count too.
    env.live.sent.clean_answer(answer)
}

/// The request and its redirects.
fn http_hops(env: &Env, args: &Value) -> Answer {
    use ureq::http;
    let mut url = text(args, "url")?;
    let HttpParts {
        mut method,
        mut headers,
        mut body,
        timeout,
    } = http_parts(args, "http")?;
    let deadline = Instant::now() + Duration::from_millis(timeout);

    let mut first_host: Option<String> = None;
    for _hop in 0..=HTTP_REDIRECTS {
        if crate::secrets::in_url(&url) {
            return Err(CallError::fail(
                "secrets: a mark is in the URL. Put it in a header.",
            ));
        }
        let target = http_allowed(env, &url)?;
        let origin = format!("{}:{}", target.host, target.port);
        if first_host.as_ref().is_some_and(|h| *h != origin) {
            // Credentials of the first host do not follow a redirect to another one.
            headers.retain(|(k, _)| {
                !["authorization", "cookie"].contains(&k.to_ascii_lowercase().as_str())
            });
        }
        first_host.get_or_insert(origin);
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(CallError::new(
                Code::Timeout,
                format!("http: `{url}` timed out after {timeout} ms."),
            ));
        }
        let uri: http::Uri = url.parse().map_err(|_| CallError::fail("http: bad URL"))?;
        let proxy = if target.local {
            None
        } else {
            ureq::Proxy::try_from_env().filter(|p| !p.is_no_proxy(&uri))
        };
        let through_proxy = proxy.is_some();
        let config = ureq::Agent::config_builder()
            .max_redirects(0)
            .max_redirects_will_error(false)
            .http_status_as_error(false)
            .timeout_global(Some(left))
            .proxy(proxy)
            .user_agent("kubiq-space")
            .build();
        // Behind a proxy the proxy resolves the name, so only the literal check above applies.
        let agent = if target.local || through_proxy {
            ureq::Agent::new_with_config(config)
        } else {
            ureq::Agent::with_parts(
                config,
                ureq::unversioned::transport::DefaultConnector::default(),
                PublicOnly,
            )
        };
        // The value of a secret goes in for this hop only, so the next one is checked again.
        let filled = crate::secrets::fill(env, &target, &headers, body.as_deref())?;
        let mut request = http::Request::builder().method(method.as_str()).uri(uri);
        for (k, v) in &filled.headers {
            request = request.header(k.as_str(), v.as_str());
        }
        let sent = match (&filled.body, method.as_str()) {
            (Some(b), m) if m != "GET" && m != "HEAD" => {
                request.body(b.clone().into_bytes()).map(|r| agent.run(r))
            }
            _ => request.body(()).map(|r| agent.run(r)),
        };
        let mut response = sent
            .map_err(|e| CallError::fail(format!("http: {e}")))?
            .map_err(|e| http_error(&url, e))?;
        let status = response.status().as_u16();
        if matches!(status, 301 | 302 | 303 | 307 | 308)
            && let Some(location) = response
                .headers()
                .get("location")
                .and_then(|l| l.to_str().ok())
        {
            let next = absolute(&url, location)
                .ok_or_else(|| CallError::fail(format!("http: bad redirect to `{location}`.")))?;
            if loses_tls(&url, &next) {
                return Err(CallError::fail(format!(
                    "http: `{url}` redirects from https to `{next}`. The request was stopped."
                )));
            }
            url = next;
            if matches!(status, 301..=303) && method != "HEAD" {
                method = "GET".into();
                body = None;
                headers.retain(|(k, _)| !k.to_ascii_lowercase().starts_with("content-"));
            }
            continue;
        }
        let mut out = serde_json::Map::new();
        for (k, v) in response.headers() {
            let v = String::from_utf8_lossy(v.as_bytes()).into_owned();
            match out.get_mut(k.as_str()) {
                Some(Value::String(old)) => {
                    old.push_str(", ");
                    old.push_str(&v);
                }
                _ => {
                    out.insert(k.as_str().to_string(), Value::String(v));
                }
            }
        }
        let mut bytes = Vec::new();
        response
            .body_mut()
            .with_config()
            // The limit of the client is above the cap, so the cap answers with its own words.
            .limit(HTTP_BODY_CAP + 2)
            .reader()
            .take(HTTP_BODY_CAP + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| http_error(&url, e.into()))?;
        if bytes.len() as u64 > HTTP_BODY_CAP {
            return Err(CallError::new(
                Code::TooLarge,
                format!(
                    "http: the answer is larger than {} MiB.",
                    HTTP_BODY_CAP >> 20
                ),
            ));
        }
        return Ok(json!({
            "status": status,
            "url": url,
            "headers": out,
            "body": String::from_utf8_lossy(&bytes),
        }));
    }
    Err(CallError::fail(format!(
        "http: more than {HTTP_REDIRECTS} redirects."
    )))
}

/// Would this redirect send in the open what went out encrypted?
fn loses_tls(from: &str, to: &str) -> bool {
    let tls = |url: &str| {
        url.get(..8)
            .is_some_and(|s| s.eq_ignore_ascii_case("https://"))
    };
    tls(from) && !tls(to)
}

/// Resolve a `Location` header against the URL that sent it.
fn absolute(base: &str, location: &str) -> Option<String> {
    if location.starts_with("http://") || location.starts_with("https://") {
        return Some(location.to_string());
    }
    let (scheme, rest) = base.split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    if let Some(l) = location.strip_prefix("//") {
        return Some(format!("{scheme}://{l}"));
    }
    if location.starts_with('/') {
        return Some(format!("{scheme}://{authority}{location}"));
    }
    let path = rest[authority.len()..]
        .split(['?', '#'])
        .next()
        .unwrap_or("/");
    let dir = path.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
    Some(format!("{scheme}://{authority}{dir}/{location}"))
}

// ── proc ────────────────────────────────────────────────────────────────────────────────────────

/// The row and the arguments of a call, when the manifest and the user allow exactly this one.
/// `proc.exec` and `proc.spawn` both come through here. `stream` is for the second one.
pub(crate) fn proc_row<'a>(
    env: &'a Env,
    args: &Value,
    stream: bool,
) -> Result<(&'a Proc, Vec<String>), CallError> {
    let name = text(args, "name")?;
    let given: Vec<String> = match args.get("args") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(a)) => a
            .iter()
            .map(|v| {
                v.as_str()
                    .map(str::to_string)
                    .ok_or_else(|| CallError::fail("proc: every argument must be a string"))
            })
            .collect::<Result<_, _>>()?,
        Some(_) => return Err(CallError::fail("proc: `args` must be an array of strings")),
    };
    let Some(spec) = env
        .manifest
        .permissions
        .proc
        .iter()
        .find(|p| p.name == name)
    else {
        return Err(CallError::not_granted(
            "proc",
            format!(
                "proc: not allowed in the manifest: the command `{name}`. Add `[[permissions.proc]]` with `name = \"{name}\"`, `program` and `args` to space.toml."
            ),
        ));
    };
    if !env.grants.allowed(&format!("proc:{name}")) {
        return Err(CallError::denied(
            "proc",
            format!("proc: the command `{name}` was denied by the user."),
        ));
    }
    if stream && !spec.stream {
        return Err(CallError::not_granted(
            "proc",
            format!(
                "proc: not allowed in the manifest: `{name}` with no time limit. Add `stream = true` to the `[[permissions.proc]]` named `{name}` in space.toml, or use `proc.exec`."
            ),
        ));
    }
    let mismatch = |i: usize, why: String| {
        CallError::not_granted(
            "proc",
            format!(
                "proc: argument {} of `{name}` {why}. Change `args` of the `[[permissions.proc]]` named `{name}` in space.toml.",
                i + 1
            ),
        )
    };
    let max = spec.max_args.unwrap_or(PROC_MAX_ARGS).min(PROC_MAX_ARGS);
    if given.len() > max {
        return Err(mismatch(
            max,
            format!("is over the limit of {max} arguments"),
        ));
    }
    if given.len() < spec.args.len() {
        return Err(mismatch(given.len(), "is missing".into()));
    }
    for (i, arg) in given.iter().enumerate() {
        if arg.contains('\0') {
            return Err(CallError::fail("proc: an argument holds a NUL."));
        }
        let Some(expr) = spec.args.get(i).or(spec.extra_args.as_ref()) else {
            return Err(mismatch(i, "is one more than the command takes".into()));
        };
        // The expression is anchored at both ends here, so `get` never matches `get; rm`.
        let re = crate::manifest::arg_pattern(expr)
            .map_err(|e| CallError::fail(format!("proc: bad expression `{expr}`: {e}")))?;
        if !re.is_match(arg) {
            return Err(mismatch(i, format!("(`{arg}`) does not match `{expr}`")));
        }
    }
    Ok((spec, given))
}

/// The program of a row, ready to start with a clean environment and in a group of its own.
pub(crate) fn proc_command(env: &Env, spec: &Proc, given: &[String]) -> Command {
    let mut command = kubiq_process::command(&spec.program);
    command.args(given).stdin(Stdio::null());
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    // The program sees where to find programs, the variables that the row names, and nothing else
    // of the host: no token and no key.
    command.env_clear();
    let named = spec.env.iter().map(String::as_str);
    for key in [
        "PATH",
        "HOME",
        "LANG",
        "LC_ALL",
        "TZ",
        "TMPDIR",
        "SystemRoot",
    ]
    .into_iter()
    .chain(named)
    {
        if let Some(v) = std::env::var_os(key) {
            command.env(key, v);
        }
    }
    let _ = std::fs::create_dir_all(&env.data);
    command.current_dir(env.project.as_deref().unwrap_or(&env.data));
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Its own group, so a stop reaches the children it started too.
        command.process_group(0);
    }
    command
}

/// Why a program did not start.
pub(crate) fn proc_start_error(program: &str, e: std::io::Error) -> CallError {
    let code = match e.kind() {
        std::io::ErrorKind::NotFound => Code::NotFound,
        _ => Code::Failed,
    };
    CallError::new(code, format!("proc: cannot start `{program}`: {e}"))
}

fn proc_exec(env: &Env, args: &Value) -> Answer {
    let (spec, given) = proc_row(env, args, false)?;
    let ready = Ready {
        name: spec.name.clone(),
        program: spec.program.clone(),
        command: proc_command(env, spec, &given),
    };
    run_to_end(ready, spec.timeout_ms, args)
}

/// The program of `proc.spawn`.
pub(crate) fn proc_ready(env: &Env, args: &Value) -> Result<Ready, CallError> {
    let (spec, given) = proc_row(env, args, true)?;
    Ok(Ready {
        name: spec.name.clone(),
        program: spec.program.clone(),
        command: proc_command(env, spec, &given),
    })
}

/// Run a program that passed every check to its end, with `timeoutMs` and `stdin` of the call.
/// `limit` is the time of its row in the manifest.
pub(crate) fn run_to_end(ready: Ready, limit: Option<u64>, args: &Value) -> Answer {
    let Ready {
        name,
        program,
        mut command,
    } = ready;
    let timeout = args
        .get("timeoutMs")
        .and_then(Value::as_u64)
        .or(limit)
        .unwrap_or(PROC_TIMEOUT_MS)
        .clamp(
            1,
            limit
                .unwrap_or(PROC_TIMEOUT_MAX_MS)
                .min(PROC_TIMEOUT_MAX_MS),
        );
    let stdin = args
        .get("stdin")
        .and_then(Value::as_str)
        .map(str::to_string);
    if stdin.as_ref().is_some_and(|s| s.len() > PROC_STDIN_CAP) {
        return Err(CallError::new(
            Code::TooLarge,
            format!("proc: `stdin` is larger than {} MiB.", PROC_STDIN_CAP >> 20),
        ));
    }

    if stdin.is_some() {
        command.stdin(Stdio::piped());
    }
    let mut child = command.spawn().map_err(|e| proc_start_error(&program, e))?;
    let kill = |child: &mut std::process::Child| {
        #[cfg(unix)]
        unsafe {
            libc::killpg(child.id() as libc::pid_t, libc::SIGKILL);
        }
        let _ = child.kill();
    };

    if let (Some(text), Some(mut pipe)) = (stdin, child.stdin.take()) {
        std::thread::spawn(move || {
            let _ = pipe.write_all(text.as_bytes());
        });
    }
    let drain = |pipe: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut kept = Vec::new();
            let mut over = false;
            let Some(mut pipe) = pipe else {
                return (kept, over);
            };
            let mut buf = [0u8; 8192];
            while let Ok(n) = pipe.read(&mut buf) {
                if n == 0 {
                    break;
                }
                let room = PROC_OUTPUT_CAP.saturating_sub(kept.len());
                kept.extend_from_slice(&buf[..n.min(room)]);
                over |= n > room;
            }
            (kept, over)
        })
    };
    let out = drain(
        child
            .stdout
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    );
    let err = drain(
        child
            .stderr
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    );

    let deadline = Instant::now() + Duration::from_millis(timeout);
    let mut wait = Duration::from_millis(1);
    // A child of the program may still hold the pipes. `reap` stops the group with the program.
    let status = loop {
        match crate::programs::reap(&mut child) {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() >= deadline => {
                kill(&mut child);
                let _ = child.wait();
                return Err(CallError::new(
                    Code::Timeout,
                    format!("proc: `{name}` was stopped after {timeout} ms."),
                ));
            }
            Ok(None) => {
                std::thread::sleep(wait);
                wait = (wait * 2).min(Duration::from_millis(20));
            }
            Err(e) => return Err(CallError::fail(format!("proc: `{name}`: {e}"))),
        }
    };
    let (stdout, over_out) = out.join().unwrap_or_default();
    let (stderr, over_err) = err.join().unwrap_or_default();
    let mut stderr = String::from_utf8_lossy(&stderr).into_owned();
    if over_out || over_err {
        stderr.push_str(&format!("\n[output cut at {} MiB]", PROC_OUTPUT_CAP >> 20));
    }
    Ok(json!({
        "code": status.code().unwrap_or(-1),
        "stdout": String::from_utf8_lossy(&stdout),
        "stderr": stderr,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_redirect_does_not_leave_tls() {
        let next = |base: &str, to: &str| loses_tls(base, &absolute(base, to).unwrap());
        assert!(next("https://a.example/x", "http://a.example/x"));
        assert!(next("HTTPS://a.example/x", "http://b.example/"));
        assert!(!next("https://a.example/x", "//b.example/"));
        assert!(!next("https://a.example/x", "y"));
        assert!(!next("http://a.example/x", "http://a.example/y"));
    }
}
