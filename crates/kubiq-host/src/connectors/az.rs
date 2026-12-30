//! The Azure CLI as the user's own terminal finds and runs it.
//!
//! A window started from a desktop launcher inherits neither the `PATH` nor the variables the
//! user's shell files set: a proxy, a certificate bundle, `AZURE_*` options. So the login,
//! interactive shell is asked for its whole environment, `az` is looked for on that `PATH`, and it
//! runs with those variables. `AZURE_CONFIG_DIR` is always the connection's own folder, whatever
//! the shell says.
//!
//! Everything here can block for as long as the user's shell takes to start. A caller is a worker
//! thread, never the coordinator's.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::refresh::AZURE_CONFIG_DIR;
use crate::pty::Program;

/// What a request that needs the CLI answers when there is none.
pub const MISSING: &str = "the Azure CLI (az) was not found, neither on Kubiq's PATH nor on the \
                           PATH of your login shell";

/// How long the user's shell may take to start.
const BUDGET: Duration = Duration::from_secs(10);

/// Variables of the probe itself. The terminal and the child set their own.
const DROPPED: &[&str] = &["TERM", "COLORTERM", "COLUMNS", "LINES", AZURE_CONFIG_DIR];

/// The CLI, and the environment to run it in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Az {
    pub program: PathBuf,
    /// The user's shell environment, over Kubiq's own. Empty when the shell could not be asked.
    pub env: Arc<BTreeMap<String, String>>,
}

impl Az {
    /// The CLI on the configuration folder `home`, with no arguments yet.
    pub fn command(&self, home: &Path) -> Command {
        let mut command = kubiq_process::command(&self.program);
        command.envs(self.env.iter()).env(AZURE_CONFIG_DIR, home);
        command
    }

    /// `program` in a terminal, in the same environment as [`Self::command`].
    pub fn terminal(&self, program: impl Into<String>, args: Vec<String>, home: &Path) -> Program {
        let mut program = Program::plain(program, args);
        program.env = self
            .env
            .iter()
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect();
        program.env.push((
            AZURE_CONFIG_DIR.to_string(),
            home.to_string_lossy().into_owned(),
        ));
        program
    }
}

/// Find the CLI. The shell's environment is asked for once and kept while `az` is found with it.
/// When it is not, the shell is asked again, because the CLI may have been installed since.
///
/// Blocking: a worker thread's call.
pub fn discover() -> Option<Az> {
    static HELD: Mutex<Option<Arc<BTreeMap<String, String>>>> = Mutex::new(None);
    // Held through the probe, so two threads never start two shells.
    let mut held = HELD.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(env) = held.as_ref()
        && let Some(az) = find(env.clone())
    {
        return Some(az);
    }
    let asked = crate::shells::ask_user_env(BUDGET).map(|out| Arc::new(environment(&out)));
    if asked.is_none() && cfg!(unix) {
        tracing::warn!("the login shell did not give its environment, so Kubiq's own is used");
    }
    // A probe that failed is not kept: the next request asks again.
    *held = asked.clone();
    find(asked.unwrap_or_default())
}

fn environment(probe: &str) -> BTreeMap<String, String> {
    let mut env = crate::exec::env::parse(probe);
    env.retain(|name, _| !DROPPED.contains(&name.as_str()));
    env
}

/// `az` on the shell's own `PATH`, then where any program is looked for ([`crate::shells`]).
fn find(env: Arc<BTreeMap<String, String>>) -> Option<Az> {
    let program = env
        .get("PATH")
        .and_then(|path| crate::shells::locate_on("az", OsStr::new(path)))
        .or_else(|| crate::shells::locate("az"))?;
    Some(Az { program, env })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn the_cli_is_found_on_the_shell_path_and_runs_in_the_shell_environment() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("az");
        std::fs::write(
            &file,
            "#!/bin/sh\nprintf '%s %s' \"$HTTPS_PROXY\" \"$AZURE_CONFIG_DIR\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();

        let probe = format!(
            "PATH={}:/usr/bin:/bin\0HTTPS_PROXY=http://proxy\0AZURE_CONFIG_DIR=/mine\0TERM=dumb\0",
            dir.path().display()
        );
        let az = find(Arc::new(environment(&probe))).unwrap();
        assert_eq!(az.program, file);
        let out = az.command(Path::new("/own")).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), "http://proxy /own");

        let login = az.terminal("az", vec!["login".into()], Path::new("/own"));
        let set = |name: &str| -> Vec<&str> {
            login
                .env
                .iter()
                .filter(|(held, _)| held == name)
                .map(|(_, value)| value.as_str())
                .collect()
        };
        assert_eq!(set(AZURE_CONFIG_DIR), ["/own"]);
        assert_eq!(set("HTTPS_PROXY"), ["http://proxy"]);
        assert!(set("TERM").is_empty());
    }

    #[test]
    fn the_shell_answers_with_its_whole_environment() {
        let env = environment(&crate::shells::ask_user_env(BUDGET).unwrap());
        assert!(env.contains_key("PATH"), "{env:?}");
        assert!(!env.contains_key("TERM"));
    }
}
