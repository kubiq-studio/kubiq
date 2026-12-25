//! How the host starts, measures, holds back and ends the worker of one runtime.
//!
//! A worker is a process of its own: the same executable, started with [`FLAG`] as its first
//! argument, with a pipe on its input and a pipe on its output and nothing else. The in-process
//! mode runs the same loop on a thread, for a debugger.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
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
/// so nothing signals or measures it any more.
struct Process(Option<std::process::Child>, bool);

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
                {
                    use std::os::unix::process::ExitStatusExt;
                    if let Some(signal) = status.signal() {
                        return Some(format!("signal {signal}"));
                    }
                }
                return Some(match status.code() {
                    Some(code) => format!("exit code {code}"),
                    None => "no exit code".into(),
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
    use std::process::{Command, Stdio};
    let program = match program {
        Some(p) => p,
        // The file of this process, also when an update has replaced it on the disk.
        None if cfg!(target_os = "linux") => PathBuf::from("/proc/self/exe"),
        None => std::env::current_exe()?,
    };
    let mut command = Command::new(program);
    command
        .arg(FLAG)
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        // Never the error output of the host itself: that can be a terminal, and a terminal
        // takes commands. With the variable, a thread of the host copies the text.
        .stderr(match std::env::var_os("KUBIQ_SPACES_WORKER_STDERR") {
            Some(_) => Stdio::piped(),
            None => Stdio::null(),
        });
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
                // any part of the application has open.
                #[cfg(target_os = "linux")]
                let closed = libc::syscall(libc::SYS_close_range, 3u32, u32::MAX, 0u32) == 0;
                #[cfg(not(target_os = "linux"))]
                let closed = false;
                if !closed {
                    let mut limit = libc::rlimit {
                        rlim_cur: 0,
                        rlim_max: 0,
                    };
                    let top = match libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) {
                        0 => limit.rlim_cur.min(65_536) as libc::c_int,
                        _ => 1024,
                    };
                    for fd in 3..top {
                        libc::close(fd);
                    }
                }
                Ok(())
            });
        }
    }
    let mut child = command.spawn()?;
    if let Some(mut errors) = child.stderr.take() {
        let _ = std::thread::Builder::new()
            .name("space-errors".into())
            .spawn(move || {
                let _ = std::io::copy(&mut errors, &mut std::io::stderr());
            });
    }
    let (writer, reader) = (child.stdin.take(), child.stdout.take());
    let (Some(writer), Some(reader)) = (writer, reader) else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(std::io::Error::other("the worker has no pipes"));
    };
    Ok(Link {
        reader: Box::new(reader),
        writer: Box::new(writer),
        life: Box::new(Process(Some(child), false)),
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
