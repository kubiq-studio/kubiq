//! The system `ssh`/`scp` argv an [`SshProfile`] stands for — shared by every caller that shells to
//! the system client: the interface's drone dial and deployer (`crates/kubiq/src/app/ssh_connect.rs`)
//! and the host's database tunnel (`crates/kubiq-host/src/db/tunnel.rs`) and SFTP data connection.
//!
//! It lives in the contract crate only because that is the one crate both halves depend on, and
//! the profile it reads is defined here too ([`crate::settings`]). It builds a [`Command`] and
//! starts nothing: no process handle, pipe or wait ever comes out of this module.

use std::process::Command;

use crate::settings::{SshAuth, SshProfile};

/// How long `ssh` may spend on its own connection before giving up. A wrong address must not
/// hang a caller for whatever the platform's own ceiling is.
pub const CONNECT_TIMEOUT_SECS: u64 = 6;

/// The environment variable that puts the binary into askpass mode, and names which profile's
/// secret is wanted. Read by `kubiq_app::askpass`; a reference, never material.
pub const ASKPASS_PROFILE_VAR: &str = "KUBIQ_ASKPASS_PROFILE";

/// Which config root the helper opens its secret store under. Absent, the helper resolves its own
/// the way any other launch does.
pub const ASKPASS_ROOT_VAR: &str = "KUBIQ_ASKPASS_ROOT";

/// What `ssh` is pointed at: the alias for a `ConfigAlias` profile, the host otherwise. The user
/// rides as `-l` rather than as `user@host`, so a name with an `@` in it is not ambiguous.
pub fn target(profile: &SshProfile) -> String {
    profile.host.trim().to_string()
}

/// [`target`], or `None` when it cannot be put in an argv: empty, read by `ssh` as an option of
/// its own (a leading `-`), or carrying a control character.
pub fn typable_target(profile: &SshProfile) -> Option<String> {
    let target = target(profile);
    let refused =
        target.is_empty() || target.starts_with('-') || target.chars().any(|c| c.is_control());
    (!refused).then_some(target)
}

/// The argv (after `ssh`) for an **interactive terminal** to a profile, run in a pane rather than
/// spawned headless: no batch mode, so a password or passphrase is asked for in the terminal.
///
/// An [`SshProfile::initial_command`] forces a tty (`-t`) and rides as the remote command followed
/// by `exec $SHELL -l`, so the session stays interactive once it finishes. A persistent profile
/// wraps that in a named `tmux`/`screen` session ([`persistent_command`]). `None` when the target
/// cannot be put in an argv.
pub fn terminal_args(profile: &SshProfile) -> Option<Vec<String>> {
    let target = typable_target(profile)?;
    let mut args = Vec::new();
    if !matches!(profile.auth, SshAuth::ConfigAlias) {
        if profile.port != 22 {
            args.extend(["-p".to_string(), profile.port.to_string()]);
        }
        if let SshAuth::KeyFile { path, .. } = &profile.auth
            && !path.trim().is_empty()
        {
            args.extend(["-i".to_string(), path.trim().to_string()]);
        }
        if !profile.user.trim().is_empty() {
            args.extend(["-l".to_string(), profile.user.trim().to_string()]);
        }
    }
    let initial = profile
        .initial_command
        .as_deref()
        .map(str::trim)
        .filter(|command| !command.is_empty());
    let persistent = profile.features.persistent;
    if initial.is_some() || persistent {
        args.push("-t".to_string());
    }
    args.push(target);
    let inner = initial.map(|command| format!("{command}; exec $SHELL -l"));
    if persistent {
        args.push(persistent_command(profile, inner.as_deref()));
    } else if let Some(command) = inner {
        args.push(command);
    }
    Some(args)
}

/// The remote command of a [`persistent`](crate::settings::SshFeatures::persistent) terminal:
/// attach the `tmux` session named after the profile (creating it, running `inner` once, if it is
/// not there), else the `screen` one, else a plain login shell. The session outlives the link.
fn persistent_command(profile: &SshProfile, inner: Option<&str>) -> String {
    let id = profile.id.to_string();
    let name = format!("kubiq-{}", &id[id.len().saturating_sub(8)..]).to_lowercase();
    // `inner` always runs under `sh -c`, whatever the remote login shell or multiplexer default is.
    let run = inner
        .map(|command| format!(" sh -c {}", sh_quote(command)))
        .unwrap_or_default();
    let plain = match inner {
        Some(command) => format!("exec sh -c {}", sh_quote(command)),
        None => "exec \"$SHELL\" -l".to_string(),
    };
    // The whole `if` is POSIX, so it rides as one `sh -c` argument: the login shell (fish, csh,
    // nushell…) only has to run `sh`.
    let script = format!(
        "if command -v tmux >/dev/null 2>&1; then exec tmux new-session -A -s {name}{run}; \
         elif command -v screen >/dev/null 2>&1; then exec screen -D -RR -S {name}{run}; \
         else {plain}; fi"
    );
    format!("sh -c {}", sh_quote(&script))
}

/// `text` as one POSIX single-quoted word.
pub fn sh_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// Which program [`apply_connection_options`] is building argv for. `ssh` and `scp` read
/// identical `-o` options but spell the port and the user differently — `-p`/`-l` against
/// `-P`/`-o User=`, `scp` having no `-l` of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectionKind {
    Ssh,
    Scp,
}

/// The profile fields `ssh` and `scp` read the same way: port, user, identity file, connect
/// timeout and batch mode — everything [`SshAuth::ConfigAlias`] defers to `~/.ssh/config` instead.
/// One reading of the profile for every caller, so a dial, an upload and a tunnel never drift.
pub fn apply_connection_options(command: &mut Command, profile: &SshProfile, kind: ConnectionKind) {
    if matches!(profile.auth, SshAuth::ConfigAlias) {
        return;
    }
    match kind {
        ConnectionKind::Ssh => {
            command.arg("-p").arg(profile.port.to_string());
            if !profile.user.trim().is_empty() {
                command.arg("-l").arg(profile.user.trim());
            }
        }
        ConnectionKind::Scp => {
            command.arg("-P").arg(profile.port.to_string());
            if !profile.user.trim().is_empty() {
                command
                    .arg("-o")
                    .arg(format!("User={}", profile.user.trim()));
            }
        }
    }
    if let SshAuth::KeyFile { path, .. } = &profile.auth
        && !path.trim().is_empty()
    {
        command.arg("-i").arg(path.trim());
    }
    command
        .arg("-o")
        .arg(format!("ConnectTimeout={CONNECT_TIMEOUT_SECS}"));
    // Batch mode where there is nothing to answer a prompt with: an agent key or an unencrypted
    // key file either works or does not, and failing at once beats blocking on a prompt no
    // terminal will ever see. Where a secret *is* filed, batch mode would refuse the askpass
    // helper that supplies it, so it is left off.
    if !profile.auth.has_secret() {
        command.arg("-o").arg("BatchMode=yes");
    }
    // Trust on first use through the user's own `~/.ssh/known_hosts`: a new host is recorded
    // without a prompt (nothing could answer one), a changed key is refused. A dead link is
    // noticed in ~45 s rather than hanging a session on a silent drop.
    command.arg("-o").arg("StrictHostKeyChecking=accept-new");
    command.arg("-o").arg("ServerAliveInterval=15");
    command.arg("-o").arg("ServerAliveCountMax=3");
}

/// Whether an askpass prompt asks for a secret Kubiq holds: OpenSSH's `user@host's password:`,
/// `Enter passphrase for key '…':` and the like. Anything else — the host-key
/// `Are you sure you want to continue connecting (yes/no)?` above all — is not answered with a
/// password.
pub fn is_secret_prompt(prompt: &str) -> bool {
    let prompt = prompt.to_ascii_lowercase();
    prompt.contains("password") || prompt.contains("passphrase")
}

/// Whether `ssh`'s stderr says the far host's key changed or was refused — the one failure a retry
/// can never fix, and one the user must read as such rather than as "unreachable".
pub fn is_host_key_failure(stderr: &str) -> bool {
    stderr.contains("REMOTE HOST IDENTIFICATION HAS CHANGED")
        || stderr.contains("Host key verification failed")
}

/// Point `ssh` at Kubiq's own binary for the password prompt, when the profile has a secret filed.
///
/// **The material is never in `argv`, never in a file, and never on the bus.** What crosses here
/// is the profile *id* in the child's environment. The helper — this same executable in the mode
/// `kubiq_app::askpass` answers — opens the host's secret store under the config root and writes the
/// material on its own standard output, which is where OpenSSH reads an askpass answer from (`D124`).
pub fn apply_askpass(command: &mut Command, profile: &SshProfile, config_root: Option<&str>) {
    if !profile.auth.has_secret() {
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        // Without a path to this binary there is no helper to point at. `ssh` then prompts, finds
        // no terminal, and fails with its own sentence — which is the right failure to show.
        tracing::warn!("no path to this executable: ssh will have no askpass helper");
        return;
    };
    command.env("SSH_ASKPASS", exe);
    // OpenSSH 8.4 and later: use the helper whatever the terminal and `DISPLAY` say. Older
    // clients consult `DISPLAY` instead, which is why one is set below when there is none.
    command.env("SSH_ASKPASS_REQUIRE", "force");
    if std::env::var_os("DISPLAY").is_none() {
        command.env("DISPLAY", ":0");
    }
    command.env(ASKPASS_PROFILE_VAR, profile.id.to_string());
    if let Some(root) = config_root {
        command.env(ASKPASS_ROOT_VAR, root);
    }
}

/// A session of its own, so an interrupt aimed at the terminal Kubiq was launched from does not
/// take the child with it. `SSH_ASKPASS_REQUIRE=force` is what actually keeps the password off a
/// terminal; this only keeps the child out of the window's job control.
pub fn put_in_own_session(command: &mut Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    #[cfg(not(unix))]
    {
        let _ = command;
    }
}

/// `ssh`/`scp`/`taskkill` here all talk over pipes or exit codes, never a screen. Windows would
/// still pop a console window for a console-subsystem child like these: the app has already freed
/// its own console (`kubiq_app::detach_console`), and a child with none to inherit gets a new one.
#[cfg(windows)]
pub fn no_window(command: &mut Command) {
    use std::os::windows::process::CommandExt as _;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NO_WINDOW);
}
#[cfg(not(windows))]
pub fn no_window(_command: &mut Command) {}

/// The argv of a local port forward: `ssh … -N -T -L 127.0.0.1:<local_port>:<remote_host>:<remote_port>
/// <target>`, over the same [`apply_connection_options`] and [`apply_askpass`] a dial reads.
///
/// `-N` runs no remote command; `ExitOnForwardFailure` makes a port that will not bind an exit
/// rather than a silently dead tunnel. A [`SshAuth::ConfigAlias`] profile gets `BatchMode=yes`
/// here as well — it can have no secret filed, so a prompt is one nothing will ever answer.
/// `remote_host` is named as the far machine resolves it, so `localhost` is *its* loopback. Streams
/// are left for the caller to pipe. `None` when the target or the remote host cannot be put in an
/// argv.
pub fn tunnel_command(
    profile: &SshProfile,
    config_root: Option<&str>,
    local_port: u16,
    remote_host: &str,
    remote_port: u16,
) -> Option<Command> {
    let target = typable_target(profile)?;
    let remote_host = remote_host.trim();
    if remote_host.is_empty() || remote_host.chars().any(|c| c.is_control() || c == '/') {
        return None;
    }
    // An IPv6 literal is bracketed, or its colons read as the forward's own separators.
    let remote_host = match remote_host.contains(':') && !remote_host.starts_with('[') {
        true => format!("[{remote_host}]"),
        false => remote_host.to_string(),
    };
    let mut command = Command::new("ssh");
    apply_connection_options(&mut command, profile, ConnectionKind::Ssh);
    if matches!(profile.auth, SshAuth::ConfigAlias) {
        command.arg("-o").arg("BatchMode=yes");
    }
    command
        .arg("-N")
        .arg("-T")
        .arg("-o")
        .arg("ExitOnForwardFailure=yes")
        .arg("-L")
        .arg(format!(
            "127.0.0.1:{local_port}:{remote_host}:{remote_port}"
        ))
        .arg(target);
    apply_askpass(&mut command, profile, config_root);
    put_in_own_session(&mut command);
    no_window(&mut command);
    Some(command)
}

/// The argv of an SFTP session: `ssh … -T -s <target> sftp`, over the same
/// [`apply_connection_options`] and [`apply_askpass`] a dial reads.
///
/// `-s` asks the far `sshd` for its `sftp` subsystem, so the child's stdin and stdout carry the
/// SFTP protocol itself and the caller speaks it over those pipes. `-T` asks for no tty, which
/// would mangle the binary stream. A [`SshAuth::ConfigAlias`] profile gets `BatchMode=yes`, as in
/// [`tunnel_command`]. Streams are left for the caller to pipe. `None` when the target cannot be
/// put in an argv.
pub fn sftp_command(profile: &SshProfile, config_root: Option<&str>) -> Option<Command> {
    let target = typable_target(profile)?;
    let mut command = Command::new("ssh");
    apply_connection_options(&mut command, profile, ConnectionKind::Ssh);
    if matches!(profile.auth, SshAuth::ConfigAlias) {
        command.arg("-o").arg("BatchMode=yes");
    }
    command.arg("-T").arg("-s").arg(target).arg("sftp");
    apply_askpass(&mut command, profile, config_root);
    put_in_own_session(&mut command);
    no_window(&mut command);
    Some(command)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::SshProfileId;

    fn profile(auth: SshAuth) -> SshProfile {
        SshProfile {
            id: SshProfileId::generate(),
            name: "bastion".into(),
            host: "bastion.example".into(),
            port: 2222,
            user: "ops".into(),
            auth,
            initial_command: None,
            terminal_enabled: false,
            features: Default::default(),
        }
    }

    #[test]
    fn a_persistent_terminal_attaches_a_named_tmux_session() {
        let mut p = profile(SshAuth::Agent);
        p.features.persistent = true;
        p.initial_command = Some("it's".into());
        let args = terminal_args(&p).unwrap();
        assert!(args.contains(&"-t".to_string()));
        let remote = args.last().unwrap();
        // One `sh -c` word, so the remote login shell's own syntax never matters.
        assert!(remote.starts_with("sh -c '") && remote.ends_with('\''));
        let inner = sh_quote("it's; exec $SHELL -l");
        let full = p.id.to_string();
        let id = full[full.len() - 8..].to_lowercase();
        let script = format!(
            "if command -v tmux >/dev/null 2>&1; then exec tmux new-session -A -s kubiq-{id} sh -c {inner}; \
             elif command -v screen >/dev/null 2>&1; then exec screen -D -RR -S kubiq-{id} sh -c {inner}; \
             else exec sh -c {inner}; fi"
        );
        assert_eq!(remote, &format!("sh -c {}", sh_quote(&script)));
    }

    #[test]
    fn terminal_args_cover_port_key_user_and_initial_command() {
        let mut p = profile(SshAuth::KeyFile {
            path: " ~/.ssh/k ".into(),
            has_passphrase: false,
        });
        assert_eq!(
            terminal_args(&p).unwrap(),
            ["-p", "2222", "-i", "~/.ssh/k", "-l", "ops", "bastion.example"]
        );
        p.port = 22;
        p.user.clear();
        p.auth = SshAuth::Agent;
        p.initial_command = Some("  cd /srv  ".into());
        assert_eq!(
            terminal_args(&p).unwrap(),
            ["-t", "bastion.example", "cd /srv; exec $SHELL -l"]
        );
        p.auth = SshAuth::ConfigAlias;
        p.port = 2222;
        p.initial_command = Some("   ".into());
        assert_eq!(terminal_args(&p).unwrap(), ["bastion.example"]);
        p.host = "-oProxyCommand=x".into();
        assert!(terminal_args(&p).is_none());
    }

    fn args(command: &Command) -> Vec<String> {
        command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn a_tunnel_forwards_a_loopback_port_through_the_profile() {
        let command = tunnel_command(&profile(SshAuth::Agent), None, 40123, "db.internal", 5432)
            .expect("a typable profile builds a tunnel");
        let args = args(&command);
        assert_eq!(command.get_program(), "ssh");
        for expected in [
            "-p",
            "2222",
            "-l",
            "ops",
            "BatchMode=yes",
            "-N",
            "ExitOnForwardFailure=yes",
            "127.0.0.1:40123:db.internal:5432",
        ] {
            assert!(
                args.contains(&expected.to_string()),
                "{expected} in {args:?}"
            );
        }
        assert_eq!(args.last().map(String::as_str), Some("bastion.example"));
    }

    #[test]
    fn every_connection_trusts_on_first_use_and_probes_liveness() {
        for kind in [ConnectionKind::Ssh, ConnectionKind::Scp] {
            let mut command = Command::new("ssh");
            apply_connection_options(&mut command, &profile(SshAuth::Agent), kind);
            let args = args(&command);
            for expected in [
                "StrictHostKeyChecking=accept-new",
                "ServerAliveInterval=15",
                "ServerAliveCountMax=3",
            ] {
                assert!(args.contains(&expected.to_string()), "{expected} in {args:?}");
            }
        }
        let tunnel = tunnel_command(&profile(SshAuth::Agent), None, 1, "db", 5432).unwrap();
        assert!(args(&tunnel).contains(&"StrictHostKeyChecking=accept-new".to_string()));
    }

    #[test]
    fn only_secret_prompts_and_host_key_failures_are_classified() {
        assert!(is_secret_prompt("ops@bastion.example's password: "));
        assert!(is_secret_prompt("Enter passphrase for key '/home/o/.ssh/id_ed25519': "));
        assert!(is_secret_prompt("Password:"));
        assert!(!is_secret_prompt(
            "Are you sure you want to continue connecting (yes/no/[fingerprint])? "
        ));
        assert!(!is_secret_prompt(""));
        assert!(is_host_key_failure(
            "@@@ WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED! @@@\nHost key verification failed."
        ));
        assert!(is_host_key_failure("Host key verification failed."));
        assert!(!is_host_key_failure("Connection refused"));
    }

    #[test]
    fn an_sftp_session_asks_for_the_subsystem_through_the_profile() {
        let command = sftp_command(&profile(SshAuth::Agent), None).expect("a typable profile");
        let argv = args(&command);
        assert_eq!(command.get_program(), "ssh");
        for expected in ["-p", "2222", "-l", "ops", "BatchMode=yes", "-T"] {
            assert!(argv.contains(&expected.to_string()), "{expected} in {argv:?}");
        }
        assert_eq!(
            argv[argv.len() - 3..],
            ["-s", "bastion.example", "sftp"].map(String::from)
        );
        let alias = sftp_command(&profile(SshAuth::ConfigAlias), None).unwrap();
        let alias = args(&alias);
        assert!(alias.contains(&"BatchMode=yes".to_string()));
        assert!(!alias.contains(&"-p".to_string()));
        let secret =
            sftp_command(&profile(SshAuth::Password { has_password: true }), Some("/r")).unwrap();
        assert!(!args(&secret).contains(&"BatchMode=yes".to_string()));
        let mut dashed = profile(SshAuth::Agent);
        dashed.host = "-oProxyCommand=x".into();
        assert!(sftp_command(&dashed, None).is_none());
    }

    #[test]
    fn a_tunnel_brackets_ipv6_and_refuses_what_is_not_a_host() {
        let ipv6 = tunnel_command(&profile(SshAuth::Agent), None, 1, "::1", 3306).unwrap();
        assert!(args(&ipv6).contains(&"127.0.0.1:1:[::1]:3306".to_string()));
        // A Postgres socket directory is not a TCP host.
        assert!(tunnel_command(&profile(SshAuth::Agent), None, 1, "/var/run/pg", 5432).is_none());
        let mut dashed = profile(SshAuth::Agent);
        dashed.host = "-oProxyCommand=x".into();
        assert!(tunnel_command(&dashed, None, 1, "db", 5432).is_none());
    }

    #[test]
    fn a_config_alias_tunnel_is_still_batch_and_a_filed_secret_is_not() {
        let alias = tunnel_command(&profile(SshAuth::ConfigAlias), None, 1, "db", 5432).unwrap();
        let alias = args(&alias);
        assert!(alias.contains(&"BatchMode=yes".to_string()));
        assert!(
            !alias.contains(&"-p".to_string()),
            "the alias governs the port"
        );
        let secret = tunnel_command(
            &profile(SshAuth::Password { has_password: true }),
            Some("/config/root"),
            1,
            "db",
            5432,
        )
        .unwrap();
        assert!(!args(&secret).contains(&"BatchMode=yes".to_string()));
        assert!(
            secret
                .get_envs()
                .any(|(key, _)| key == std::ffi::OsStr::new(ASKPASS_PROFILE_VAR))
        );
    }
}
