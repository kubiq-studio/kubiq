//! The process half: a test command through the user's login shell, its output read line by line
//! on threads of its own, its process group killed on cancel.
//!
//! Until the execution model lands a run goes through `$SHELL -l -c '<command>'` (`/bin/sh` when
//! `$SHELL` is unset), so a desktop launch gets the `PATH` and the variables a terminal has. On
//! Windows it is `powershell -NoProfile -Command`. Pipes, not a pseudo-terminal: a terminal would
//! merge the two streams and add colour a parser must undo.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use kubiq_cells::process::Group;

/// The shell command that runs `line`.
pub fn shell_command(line: &str) -> Command {
    #[cfg(windows)]
    {
        let mut command = Command::new("powershell");
        command.args(["-NoProfile", "-Command", line]);
        command
    }
    #[cfg(not(windows))]
    {
        let shell = std::env::var("SHELL")
            .ok()
            .filter(|shell| !shell.is_empty())
            .unwrap_or_else(|| "/bin/sh".to_string());
        let mut command = Command::new(shell);
        command.args(["-l", "-c", line]);
        command
    }
}

/// Start `line` in `cwd` under the tests channel's execution model, with the suite's `vars` as the
/// item's variables, both streams piped, as the leader of a process group of its own. A model
/// that cannot be applied refuses the run.
pub fn spawn(cwd: &Path, line: &str, vars: &BTreeMap<String, String>) -> std::io::Result<(Child, Group)> {
    let shell = shell_command(line);
    let spec = crate::exec::LaunchSpec {
        program: shell.get_program().to_string_lossy().into_owned(),
        args: shell
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect(),
        env: BTreeMap::new(),
        cwd: cwd.to_path_buf(),
        pty: false,
    };
    let plan = crate::exec::plan_for(kubiq_proto::exec::Channel::Tests, None, vars, spec)
        .map_err(std::io::Error::other)?;
    let mut command = Command::new(&plan.spec.program);
    command
        .args(&plan.spec.args)
        .current_dir(&plan.spec.cwd)
        .env_clear()
        .envs(&plan.spec.env)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    kubiq_cells::process::spawn_hidden(&mut command)
}

/// Which stream a line came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stream {
    Out,
    Err,
}

/// Read `child`'s two streams line by line into `lines`, each on a thread of its own. The channel
/// disconnects when both have ended.
pub fn pump(child: &mut Child, lines: flume::Sender<(Stream, String)>) {
    fn read(stream: impl Read + Send + 'static, kind: Stream, lines: flume::Sender<(Stream, String)>) {
        let _ = std::thread::Builder::new()
            .name("kubiq-tests-pipe".into())
            .spawn(move || {
                let mut reader = BufReader::new(stream);
                let mut buf = Vec::new();
                loop {
                    buf.clear();
                    match reader.read_until(b'\n', &mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {
                            let line = String::from_utf8_lossy(&buf)
                                .trim_end_matches(['\n', '\r'])
                                .to_string();
                            if lines.send((kind, line)).is_err() {
                                break;
                            }
                        }
                    }
                }
            });
    }
    if let Some(out) = child.stdout.take() {
        read(out, Stream::Out, lines.clone());
    }
    if let Some(err) = child.stderr.take() {
        read(err, Stream::Err, lines);
    }
}

/// What a captured command printed.
pub struct Captured {
    pub stdout: String,
    pub stderr: String,
    pub code: Option<i32>,
}

/// Run `line` to its end and capture both streams: the listing command. Killed past `timeout`.
pub fn capture(
    cwd: &Path,
    line: &str,
    vars: &BTreeMap<String, String>,
    timeout: Duration,
) -> Result<Captured, String> {
    let (mut child, group) =
        spawn(cwd, line, vars).map_err(|error| format!("`{line}` did not start: {error}"))?;
    let (send, lines) = flume::unbounded();
    pump(&mut child, send);
    let until = Instant::now() + timeout;
    let mut captured = Captured {
        stdout: String::new(),
        stderr: String::new(),
        code: None,
    };
    loop {
        let left = until.saturating_duration_since(Instant::now());
        match lines.recv_timeout(left) {
            Ok((stream, line)) => {
                let into = match stream {
                    Stream::Out => &mut captured.stdout,
                    Stream::Err => &mut captured.stderr,
                };
                into.push_str(&line);
                into.push('\n');
            }
            Err(flume::RecvTimeoutError::Disconnected) => break,
            Err(flume::RecvTimeoutError::Timeout) => {
                let _ = group.kill_tree();
                let _ = child.wait();
                return Err(format!("`{line}` did not end within {}s", timeout.as_secs()));
            }
        }
    }
    captured.code = child.wait().ok().and_then(|status| status.code());
    Ok(captured)
}

/// The last `max` lines of `text`, for an error a person reads.
pub fn tail(text: &str, max: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(max)..].join("\n")
}
