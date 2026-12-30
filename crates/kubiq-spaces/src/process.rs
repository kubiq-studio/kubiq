//! How the host starts, measures, holds back and ends the worker of one runtime.
//!
//! A worker is a process of its own: the same executable, started with [`FLAG`] as its first
//! argument, with a pipe on its input and a pipe on its output and nothing else. The in-process
//! mode runs the same loop on a thread, for a debugger.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The first argument of a worker. `worker::main_if_worker` looks for it.
pub const FLAG: &str = "--kubiq-space-worker";

/// The life of one worker, as the host sees it.
pub trait Life: Send {
    /// End it now. It is safe to call this again.
    fn kill(&mut self);
    /// Stop it or let it go on. False where the system has no such thing.
    fn pause(&mut self, _on: bool) -> bool {
        false
    }
    fn pid(&self) -> Option<u32> {
        None
    }
    /// The processor time that it has used, measured from outside.
    fn cpu(&self) -> Option<Duration> {
        None
    }
    /// Its resident memory in bytes, measured from outside.
    fn rss(&self) -> Option<u64> {
        None
    }
    /// How it ended, when it has. For the reason on the crash card.
    fn ended(&mut self) -> Option<String> {
        None
    }
}

/// Both ends of the pipe, and the life of what is behind it.
pub struct Link {
    pub reader: Box<dyn Read + Send>,
    pub writer: Box<dyn Write + Send>,
    pub life: Box<dyn Life>,
}

/// Something that starts a worker. A test gives one that plays a worker itself.
pub trait Connect: Send + Sync {
    fn connect(&self) -> std::io::Result<Link>;
    /// True when the host has to ask of this worker what it asks of a process: every needed
    /// part of the lock.
    fn locks(&self) -> bool {
        false
    }
}

/// Where a runtime lives.
#[derive(Clone, Default)]
pub enum WorkerMode {
    /// A process for each runtime, from the executable that runs now. This is the default.
    #[default]
    Process,
    /// The same, from this executable. A test names one that calls `worker::main_if_worker`.
    Program(PathBuf),
    /// A thread of this process. Nothing protects the host from a fault of the runtime, the host
    /// cannot end a step that hangs, and a runtime has no share of processor time. For a debugger.
    Thread,
    Custom(Arc<dyn Connect>),
}

impl WorkerMode {
    pub fn connect(&self) -> std::io::Result<Link> {
        match self {
            WorkerMode::Process => process(None),
            WorkerMode::Program(path) => process(Some(path.clone())),
            WorkerMode::Thread => thread(),
            WorkerMode::Custom(connect) => connect.connect(),
        }
    }

    /// True when the worker can lock itself down: it is a process of its own.
    pub fn locks(&self) -> bool {
        match self {
            WorkerMode::Process | WorkerMode::Program(_) => true,
            WorkerMode::Thread => false,
            WorkerMode::Custom(connect) => connect.locks(),
        }
    }
}

/// The child, and true when the system has forgotten it: its id may name another process then,
/// so nothing signals or measures it any more. The last part is its error output.
struct Process(Option<std::process::Child>, bool, Errors);

/// The first bytes of the error output of a worker that the host keeps. A fault that ends the process,
/// such as a stack that is full, has its reason there and nowhere else.
const ERRORS_CAP: usize = 1024;

#[derive(Default)]
struct Errors {
    text: Arc<Mutex<Vec<u8>>>,
    reads: Option<std::thread::JoinHandle<()>>,
}

impl Errors {
    /// Read the output to its end, so a worker that writes much does not wait.
    fn read(mut from: impl Read + Send + 'static) -> Errors {
        let text = Arc::new(Mutex::new(Vec::new()));
        let kept = text.clone();
        let copy = std::env::var_os("KUBIQ_SPACES_WORKER_STDERR").is_some();
        let reads = std::thread::Builder::new()
            .name("space-errors".into())
            .spawn(move || {
                let mut part = [0u8; 1024];
                while let Ok(n @ 1..) = from.read(&mut part) {
                    let mut kept = kept.lock().unwrap_or_else(|e| e.into_inner());
                    let room = ERRORS_CAP - kept.len();
                    kept.extend_from_slice(&part[..n.min(room)]);
                    if copy {
                        let _ = std::io::stderr().write_all(&part[..n]);
                    }
                }
            });
        Errors {
            text,
            reads: reads.ok(),
        }
    }

    /// What the worker wrote, on one line and with no character that a person cannot see.
    fn line(&self) -> Option<String> {
        // The process has ended, so the end of its output is near.
        for _ in 0..50 {
            if self.reads.as_ref().is_none_or(|t| t.is_finished()) {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        let kept = self.text.lock().unwrap_or_else(|e| e.into_inner());
        let text = String::from_utf8_lossy(&kept).replace(crate::manifest::hidden, " ");
        let words: Vec<&str> = text.split_whitespace().collect();
        (!words.is_empty()).then(|| words.join(" "))
    }
}

impl Life for Process {
    fn kill(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn pause(&mut self, on: bool) -> bool {
        #[cfg(unix)]
        if let Some(child) = self.0.as_ref().filter(|_| !self.1) {
            let signal = if on { libc::SIGSTOP } else { libc::SIGCONT };
            // SAFETY: the call takes two numbers. Nobody has waited for the child, so the id
            // still names it, also when it has ended.
            return unsafe { libc::kill(child.id() as libc::pid_t, signal) } == 0;
        }
        let _ = on;
        false
    }

    fn pid(&self) -> Option<u32> {
        self.0.as_ref().filter(|_| !self.1).map(|c| c.id())
    }

    fn cpu(&self) -> Option<Duration> {
        cpu_of(self.pid()?)
    }

    fn rss(&self) -> Option<u64> {
        rss_of(self.pid()?)
    }

    fn ended(&mut self) -> Option<String> {
        let child = self.0.as_mut()?;
        // The pipe closed a moment ago. The status follows it at once.
        for _ in 0..50 {
            if let Ok(Some(status)) = child.try_wait() {
                self.1 = true;
                #[cfg(unix)]
                let signal = std::os::unix::process::ExitStatusExt::signal(&status);
                #[cfg(not(unix))]
                let signal: Option<i32> = None;
                let how = match (signal, status.code()) {
                    (Some(signal), _) => format!("signal {signal}"),
                    (None, Some(code)) => format!("exit code {code}"),
                    (None, None) => "no exit code".into(),
                };
                return Some(match self.2.line() {
                    Some(line) => format!("{how}. Error output: {line}"),
                    None => how,
                });
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        None
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        self.kill();
    }
}

/// The processor time of another process. Linux only: the other systems have no call for it that
/// this crate can make without a new dependency.
pub fn cpu_of(pid: u32) -> Option<Duration> {
    #[cfg(target_os = "linux")]
    {
        // The clock of the processor time of a process: `man 3 clock_getcpuclockid`.
        let clock = ((!(pid as libc::clockid_t)) << 3) | 2;
        let mut at = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: `at` is a valid place for the answer, and the call keeps no pointer to it.
        if unsafe { libc::clock_gettime(clock, &mut at) } == 0 {
            return Some(Duration::new(at.tv_sec as u64, at.tv_nsec as u32));
        }
    }
    let _ = pid;
    None
}

/// The resident memory of another process, in bytes. Linux only.
pub fn rss_of(pid: u32) -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        let text = std::fs::read_to_string(format!("/proc/{pid}/statm")).ok()?;
        let pages: u64 = text.split(' ').nth(1)?.parse().ok()?;
        // SAFETY: the call takes a number and gives a number.
        let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        Some(pages * page.max(0) as u64)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = pid;
        None
    }
}

fn process(program: Option<PathBuf>) -> std::io::Result<Link> {
    use std::process::Stdio;
    let program = match program {
        Some(p) => p,
        // The file of this process, also when an update has replaced it on the disk.
        None if cfg!(target_os = "linux") => PathBuf::from("/proc/self/exe"),
        None => std::env::current_exe()?,
    };
    // Without this, Windows opens a console window that stays for the life of the worker.
    let mut command = kubiq_process::command(&program);
    command
        .arg(FLAG)
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        // Never the error output of the host itself: that can be a terminal, and a terminal
        // takes commands. With the variable, a thread of the host copies the text.
        .stderr(Stdio::piped());
    // The loader of the system needs this to find the libraries of the executable. It is no secret.
    if let Some(path) = std::env::var_os("LD_LIBRARY_PATH") {
        command.env("LD_LIBRARY_PATH", path);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.current_dir("/");
        // SAFETY: the closure runs between `fork` and `exec`. It makes plain system calls only: no
        // allocation, no lock.
        unsafe {
            command.pre_exec(|| {
                // The system ends the worker when the thread that started it ends, so a host that
                // is killed leaves none behind.
                #[cfg(target_os = "linux")]
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
                // The worker inherits the two pipes and the error output, and nothing else that
                // any part of the application has open. The rest closes at `exec` and not here:
                // one of them is the pipe on which the standard library reports that `exec`
                // failed. Without it the child aborts, and all that remains is "signal 6".
                #[cfg(target_os = "linux")]
                let marked = libc::syscall(
                    libc::SYS_close_range,
                    3u32,
                    u32::MAX,
                    libc::CLOSE_RANGE_CLOEXEC,
                ) == 0;
                #[cfg(not(target_os = "linux"))]
                let marked = false;
                if !marked {
                    let mut limit = libc::rlimit {
                        rlim_cur: 0,
                        rlim_max: 0,
                    };
                    let top = match libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) {
                        0 => limit.rlim_cur.min(65_536) as libc::c_int,
                        _ => 1024,
                    };
                    for fd in 3..top {
                        libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
                    }
                }
                Ok(())
            });
        }
    }
    let mut child = command.spawn().map_err(|e| match e.kind() {
        // An update or a new build can move the program while it runs.
        std::io::ErrorKind::NotFound => std::io::Error::other(format!(
            "The program file `{}` does not exist. Restart Kubiq.",
            program.display()
        )),
        _ => e,
    })?;
    let errors = child.stderr.take().map(Errors::read).unwrap_or_default();
    let (writer, reader) = (child.stdin.take(), child.stdout.take());
    let (Some(writer), Some(reader)) = (writer, reader) else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(std::io::Error::other("the worker has no pipes"));
    };
    Ok(Link {
        reader: Box::new(reader),
        writer: Box::new(writer),
        life: Box::new(Process(Some(child), false, errors)),
    })
}

struct Thread(Arc<AtomicBool>);

impl Life for Thread {
    fn kill(&mut self) {
        // The loop of the worker and the interrupt handler of QuickJS read this. A native call
        // that hangs does not.
        self.0.store(true, Ordering::Relaxed);
    }
}

impl Drop for Thread {
    fn drop(&mut self) {
        self.kill();
    }
}

fn thread() -> std::io::Result<Link> {
    let (worker_reads, host_writes) = std::io::pipe()?;
    let (host_reads, worker_writes) = std::io::pipe()?;
    let gone = Arc::new(AtomicBool::new(false));
    let flag = gone.clone();
    std::thread::Builder::new()
        .name("space-worker".into())
        .stack_size(crate::runtime::THREAD_STACK_BYTES)
        .spawn(move || {
            crate::worker::serve(Box::new(worker_reads), Box::new(worker_writes), flag, false)
        })?;
    Ok(Link {
        reader: Box::new(host_reads),
        writer: Box::new(host_writes),
        life: Box::new(Thread(gone)),
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_program_that_is_not_there_is_named() {
        let mode = WorkerMode::Program("/no/such/kubiq".into());
        let why = mode.connect().err().expect("no worker").to_string();
        assert!(why.contains("`/no/such/kubiq` does not exist"), "{why}");
    }

    /// `exec` fails for another reason than a missing file. The child must not abort without a word.
    #[test]
    fn a_program_that_does_not_start_gives_the_error_of_the_system() {
        let mode = WorkerMode::Program("/".into());
        let error = mode.connect().err().expect("no worker");
        assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);
    }

    #[test]
    fn a_worker_that_aborts_leaves_its_reason() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("worker");
        let long = "x".repeat(5000);
        let text =
            format!("#!/bin/sh\necho 'stack \033 is' >&2\necho 'full {long}' >&2\nkill -ABRT $$\n");
        std::fs::write(&file, text).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut link = WorkerMode::Program(file).connect().unwrap();
        let _ = link.reader.read_to_end(&mut Vec::new());
        let how = link.life.ended().unwrap();
        assert!(how.starts_with("signal 6. Error output: stack"), "{how}");
        assert!(how.contains("is full x") && how.len() < 1200, "{how}");
        assert!(!how.contains(crate::manifest::hidden), "{how}");
    }
}
