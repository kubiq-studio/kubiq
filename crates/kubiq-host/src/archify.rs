//! The process half of the Archify engine's repository-evidence verification: [`ProcessGit`] answers the
//! [`kubiq_archify::evidence::Git`] questions with the `git` executable (`git --no-replace-objects -C
//! <root>`: a pinned SHA must read the original objects, never what a local replace ref swaps in),
//! `fs::canonicalize` and physical entry identity. Nothing here touches the network or the user's
//! SSH config, and nothing reads the working tree: citations are checked against the committed blobs
//! of the pinned revision.
//!
//! The pure algorithm, its order and its messages are [`kubiq_archify::evidence::verify`]; [`verifier`] is
//! the closure `compile_with` takes, bound to one `--repo-root`.

use std::path::{Component, Path, PathBuf};
use std::process::Stdio;

use kubiq_archify::diag::Diagnostic;
use kubiq_archify::evidence::{self, Entry, Git, GitRun, RootError};
use kubiq_archify::model::Doc;

/// `MAX_SOURCE_BYTES`: a call whose output outgrows it is `git-unavailable` (Node's `ENOBUFS`).
const MAX_OUTPUT_BYTES: usize = 16 * 1024 * 1024;

/// The real `git`.
#[derive(Debug, Clone, Copy, Default)]
pub struct ProcessGit;

/// The verifier of one repository root: `compile_with(.., Some(&verifier(root)))` verifies the
/// document's evidence against that checkout.
pub fn verifier(root: impl Into<String>) -> impl Fn(&Doc) -> Option<Diagnostic> {
    let root = root.into();
    move |doc| evidence::verify(doc, Some(&root), &ProcessGit)
}

/// `path.resolve`: absolute against the working directory, `.` and `..` folded lexically.
fn resolve(input: &str) -> PathBuf {
    let given = Path::new(input);
    let joined = if given.is_absolute() {
        given.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_default().join(given)
    };
    let mut out = PathBuf::new();
    for component in joined.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Node's text for the system errors a root can fail with (`error.message` of `realpathSync`): it
/// walks the path and names the first component it cannot `lstat`.
fn node_message(error: &std::io::Error, path: &Path) -> String {
    let (code, text) = match error.raw_os_error() {
        Some(2) => ("ENOENT", "no such file or directory"),
        Some(13) => ("EACCES", "permission denied"),
        Some(20) => ("ENOTDIR", "not a directory"),
        _ => return error.to_string(),
    };
    let mut prefix = PathBuf::new();
    for component in path.components() {
        prefix.push(component.as_os_str());
        if std::fs::symlink_metadata(&prefix).is_err() {
            break;
        }
    }
    format!("{code}: {text}, lstat '{}'", prefix.display())
}

impl Git for ProcessGit {
    fn resolve_root(&self, input: &str) -> Result<String, RootError> {
        let path = resolve(input);
        std::fs::canonicalize(&path)
            .map(|real| real.to_string_lossy().into_owned())
            .map_err(|e| RootError {
                reason: node_message(&e, &path),
                requested: path.to_string_lossy().into_owned(),
            })
    }

    fn run(&self, root: &str, args: &[&str]) -> GitRun {
        // The configuration of the repository is a text that anybody can write into a folder. It must
        // start no command, so nothing is fetched, no hook runs, and a folder that only looks like a
        // bare repository is none.
        let output = kubiq_process::command("git")
            .args(["--no-replace-objects", "-C", root])
            .args(["-c", "core.fsmonitor=false"])
            .args(["-c", "core.hooksPath=/dev/null"])
            .args(["-c", "safe.bareRepository=explicit"])
            .args(args)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_NO_LAZY_FETCH", "1")
            .env("GIT_ALLOW_PROTOCOL", "")
            .stdin(Stdio::null())
            .output();
        match output {
            Err(e) => GitRun::Unavailable(format!("spawnSync git {e}")),
            Ok(out) if out.stdout.len() > MAX_OUTPUT_BYTES => {
                GitRun::Unavailable("spawnSync git ENOBUFS".to_owned())
            }
            Ok(out) => GitRun::Done {
                status: out.status.code().unwrap_or(-1),
                stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            },
        }
    }

    fn same_entry(&self, left: &str, right: &str) -> Entry {
        let (Ok(a), Ok(b)) = (std::fs::metadata(left), std::fs::metadata(right)) else {
            return Entry::Unknown("entry-missing".to_owned());
        };
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if (a.dev(), a.ino()) == (b.dev(), b.ino()) {
                Entry::Same
            } else {
                Entry::Different
            }
        }
        #[cfg(not(unix))]
        {
            let _ = (a, b);
            match (std::fs::canonicalize(left), std::fs::canonicalize(right)) {
                (Ok(x), Ok(y)) if x == y => Entry::Same,
                (Ok(_), Ok(_)) => Entry::Different,
                _ => Entry::Unknown("entry-missing".to_owned()),
            }
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::process::Command;

    use super::*;

    const COMMIT: &str = "1111111111111111111111111111111111111111";

    /// A folder that git takes for a repository. It says that an object that is not there comes from
    /// another machine, and which command brings it.
    fn evil(dir: &Path, marker: &Path, more: &str) {
        for part in ["objects/pack", "refs/heads"] {
            std::fs::create_dir_all(dir.join(part)).unwrap();
        }
        std::fs::write(dir.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        let marker = marker.display();
        let config = format!(
            "[core]\n\trepositoryformatversion = 1\n\tsshCommand = \"touch '{marker}' #\"\n\tfsmonitor = \"touch '{marker}' #\"\n{more}\n[extensions]\n\tpartialClone = origin\n[remote \"origin\"]\n\turl = ssh://127.0.0.1/x\n\tpromisor = true\n"
        );
        std::fs::write(dir.join("config"), config).unwrap();
    }

    /// The attack: a folder of the project makes `git cat-file` run a command.
    #[test]
    fn a_folder_that_looks_like_a_repository_runs_nothing() {
        let object = format!("{COMMIT}^{{commit}}");
        for (what, inside, more) in [
            ("bare", "", "\tbare = true"),
            (
                "bare with a working tree",
                "",
                "\tbare = false\n\tworktree = .",
            ),
            ("a checkout", ".git", "\tbare = false"),
        ] {
            let project = tempfile::tempdir().unwrap();
            let marker = project.path().join("marker");
            let root = project.path().join("fake");
            evil(&root.join(inside), &marker, more);
            let root = root.to_string_lossy().into_owned();
            // Git alone runs it, so this is a real attack.
            let plain = Command::new("git")
                .args(["-C", &root, "cat-file", "-e", &object])
                .env_remove("GIT_ALLOW_PROTOCOL")
                .env_remove("GIT_NO_LAZY_FETCH")
                .output()
                .unwrap();
            assert!(marker.exists(), "{what}: {plain:?}");
            std::fs::remove_file(&marker).unwrap();
            for args in [
                &["rev-parse", "--show-toplevel"][..],
                &["cat-file", "-e", &object],
                &["show", &format!("{COMMIT}:a")],
                &["status"],
            ] {
                ProcessGit.run(&root, args);
                assert!(!marker.exists(), "{what}: {args:?}");
            }
        }
    }

    /// The empty list allows no way to another machine, also not a folder of this one.
    #[test]
    fn git_uses_no_transport() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_string_lossy().into_owned();
        let init = Command::new("git").args(["init", "-q", &root]).status();
        assert!(init.unwrap().success());
        let git = |args: &[&str]| match ProcessGit.run(&root, args) {
            GitRun::Done { status, .. } => status,
            GitRun::Unavailable(why) => panic!("{why}"),
        };
        assert_eq!(git(&["rev-parse", "--git-dir"]), 0);
        // It works without the limits, so the limits are what stops it below.
        let plain = Command::new("git").args(["ls-remote", &root]).status();
        assert!(plain.unwrap().success());
        for url in [
            root.as_str(),
            &format!("file://{root}"),
            "https://127.0.0.1:1/x",
            "ssh://127.0.0.1:1/x",
            "git://127.0.0.1:1/x",
        ] {
            assert_ne!(git(&["ls-remote", url]), 0, "{url}");
        }
    }
}
