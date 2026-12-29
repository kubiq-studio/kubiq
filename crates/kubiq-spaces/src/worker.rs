//! The worker: the loop that holds one QuickJS runtime, in a process of its own.
//!
//! It has the interpreter, the SDK and the TypeScript compiler. It has no file, no socket, no
//! grant and no state that the host does not also keep. Everything else is a frame to the host,
//! which decides again. Before any code of a space runs, the worker gives up what the system lets
//! it give up ([`lock`]).

use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::process::FLAG;
use crate::runtime::loader::{Compiled, Sdk};
use crate::runtime::transpile::Map;
use crate::runtime::{Boot, Entry, Port, Vm};
use crate::wire::{self, ToHost, ToWorker};

/// The host is trusted, so its frames have a wide limit: the answer of a call can be a file.
const FROM_HOST_CAP: usize = 64 << 20;
/// Requests that the loop takes before it looks at its timers again.
const TURN: usize = 64;

/// Become a worker when the first argument says so. Call this first in `main`, before anything
/// else of the program runs. It does not return in a worker.
pub fn main_if_worker() {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some(std::ffi::OsStr::new(FLAG)) {
        return;
    }
    let gone = Arc::new(AtomicBool::new(false));
    serve(
        Box::new(std::io::stdin()),
        Box::new(std::io::stdout()),
        gone,
        true,
    );
    std::process::exit(0);
}

fn fatal(writer: &Mutex<Box<dyn Write + Send>>, reason: &str) {
    let frame = ToHost::Fatal {
        reason: reason.into(),
    };
    let mut writer = writer.lock().unwrap_or_else(|e| e.into_inner());
    let _ = wire::write(&mut *writer, &frame.encode());
}

/// Run one runtime on the two ends of a pipe until the host closes it or sets `gone`.
/// `process` says that this process holds nothing but the worker.
pub fn serve(
    mut reader: Box<dyn Read + Send>,
    writer: Box<dyn Write + Send>,
    gone: Arc<AtomicBool>,
    process: bool,
) {
    // The first frame comes from the host, before any byte of a space.
    let Ok(body) = wire::read(&mut reader, wire::INIT_CAP) else {
        return;
    };
    let writer = Arc::new(Mutex::new(writer));
    let other = wire::OTHER_BUILD;
    let Ok(ToWorker::Init {
        boot,
        modules,
        files,
    }) = ToWorker::decode(&body)
    else {
        return fatal(&writer, other);
    };
    drop(body);
    let boot = match serde_json::from_str::<Boot>(&boot) {
        Ok(boot) if boot.wire == wire::VERSION => boot,
        _ => return fatal(&writer, other),
    };
    let lock = process && boot.lock;
    // A thread inherits these two, so they come before the first thread.
    let mut held = match lock {
        true => lock::early(),
        false => Vec::new(),
    };

    let (inbox_tx, inbox) = flume::unbounded::<ToWorker>();
    let (replies_tx, replies) = flume::unbounded::<(bool, String)>();
    let flag = gone.clone();
    let read = std::thread::Builder::new()
        .name("space-pipe".into())
        .spawn(move || {
            loop {
                let frame = wire::read(&mut reader, FROM_HOST_CAP)
                    .ok()
                    .and_then(|body| ToWorker::decode(&body).ok());
                match frame {
                    Some(ToWorker::Reply { ok, text }) => {
                        let _ = replies_tx.send((ok, text));
                    }
                    // The host held this process back. That time is not the time of a step.
                    Some(ToWorker::Paused { us }) => crate::runtime::paused(us),
                    Some(frame) => {
                        let _ = inbox_tx.send(frame);
                    }
                    None => break,
                }
            }
            // The host is gone, or it sent what is no frame. Nothing is left to do.
            flag.store(true, Ordering::Relaxed);
            if process {
                std::process::exit(0);
            }
        });
    if read.is_err() {
        return fatal(&writer, "The worker cannot start a thread.");
    }

    let sdk = Sdk {
        modules,
        files: files
            .into_iter()
            .map(|(name, code, map)| {
                let map = Map::from_words(&map);
                (name, Compiled { code, map })
            })
            .collect(),
    };
    let life = {
        let (writer, gone) = (writer.clone(), gone.clone());
        move || {
            if lock {
                held.extend(lock::late(boot.memory_mb));
            }
            let port = Port::new(writer.clone(), replies, gone.clone());
            let held = held.join(", ");
            // Without a needed part of the lock, no line of a space runs here.
            let open = match lock {
                true => lock::missing(&held),
                false => None,
            };
            port.post(&ToHost::Hello {
                version: wire::VERSION,
                lock: held,
            });
            port.flush();
            if let Some(reason) = open {
                fatal(&writer, &reason);
                while process && !gone.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(50));
                }
                return;
            }
            let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                if boot.compile {
                    return crate::runtime::compile::serve(&port, &inbox);
                }
                run(boot, sdk, port, inbox, &gone)
            }));
            match ran {
                Ok(Ok(())) => {}
                Ok(Err(reason)) => fatal(&writer, &reason),
                Err(_) => fatal(&writer, "The runtime failed inside its process."),
            }
            // A runtime that cannot go on waits for the host to end it, so its last frames arrive.
            while process && !gone.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    };
    if process {
        // QuickJS and the compiler need a deep stack. The first thread of a process has a small one.
        let spawned = std::thread::Builder::new()
            .name("space".into())
            .stack_size(crate::runtime::THREAD_STACK_BYTES)
            .spawn(life);
        if let Ok(thread) = spawned {
            let _ = thread.join();
        }
    } else {
        life();
    }
}

/// The loop. It waits for a request or a timer, runs one step, and tells the host what the step
/// made.
fn run(
    boot: Boot,
    sdk: Sdk,
    port: Port,
    inbox: flume::Receiver<ToWorker>,
    gone: &AtomicBool,
) -> Result<(), String> {
    // The port goes into the runtime. This end keeps a second way to the same pipe.
    let writer = port.writer();
    let mut vm = Vm::new(boot, sdk, port)?;
    vm.start();
    let mut loading = true;
    loop {
        // What needs no request: refused calls, jobs that a stopped step left, timers, the load.
        while vm.run_refused() {}
        if vm.jobs_wait() {
            vm.run_jobs();
        }
        // The load is looked at before the timers, so what a timer of a loaded space says comes
        // after the word that it has loaded.
        if loading {
            match vm.entry() {
                Entry::Loading => {}
                Entry::Ready => {
                    loading = false;
                    post(
                        &writer,
                        &ToHost::Entry {
                            ok: true,
                            reason: String::new(),
                        },
                    );
                }
                Entry::Failed(reason) => {
                    post(&writer, &ToHost::Entry { ok: false, reason });
                    return Ok(());
                }
            }
        }
        vm.run_timers();
        if let Some(reason) = vm.fatal() {
            return Err(reason.to_string());
        }
        if gone.load(Ordering::Relaxed) {
            return Ok(());
        }
        let until = if vm.jobs_wait() {
            Instant::now()
        } else {
            // A short wait at most, so a thread that was told to stop does stop.
            let far = Instant::now() + Duration::from_millis(500);
            vm.next_timer().map_or(far, |t| t.min(far))
        };
        let first = match inbox.recv_deadline(until) {
            Ok(frame) => frame,
            Err(flume::RecvTimeoutError::Timeout) => continue,
            Err(flume::RecvTimeoutError::Disconnected) => return Ok(()),
        };
        for frame in std::iter::once(first).chain(inbox.try_iter().take(TURN)) {
            match frame {
                ToWorker::Deliver {
                    seq,
                    user,
                    label,
                    kind,
                    text,
                } => {
                    vm.answers(seq, label);
                    vm.deliver(&kind, text, user);
                }
                ToWorker::Answer { seq, id, ok, text } => {
                    vm.answers(seq, "answer".into());
                    vm.answer(id, ok, &text);
                }
                ToWorker::Eval { seq, ask, source } => {
                    vm.answers(seq, "console".into());
                    vm.eval(&source, ask);
                }
                ToWorker::Inspect { seq } => {
                    vm.answers(seq, String::new());
                    let text = vm.inspect();
                    post(&writer, &ToHost::Inspected { seq, text });
                }
                ToWorker::Close { seq } => {
                    vm.answers(seq, String::new());
                    vm.close();
                }
                ToWorker::State(op) => vm.state(op),
                ToWorker::Report { heap } => {
                    let stats = vm.report(inbox.len() as u32, heap);
                    let text = serde_json::to_string(&stats).unwrap_or_default();
                    post(&writer, &ToHost::Report { text });
                }
                ToWorker::Init { .. }
                | ToWorker::Reply { .. }
                | ToWorker::Paused { .. }
                | ToWorker::Compile { .. } => {}
            }
            if vm.fatal().is_some() {
                break;
            }
        }
    }
}

fn post(writer: &Mutex<Box<dyn Write + Send>>, frame: &ToHost) {
    let mut writer = writer.lock().unwrap_or_else(|e| e.into_inner());
    let _ = wire::write(&mut *writer, &frame.encode());
}

/// What the worker gives up before a space runs.
pub mod lock {
    /// The parts that a worker process must hold on this system before it runs a space. Without
    /// one of them the worker does not start. Other systems have none that this build can set.
    #[cfg(target_os = "linux")]
    pub const NEEDED: &[(&str, &str)] = &[
        ("no new privileges", "Linux 3.5 or later has it."),
        (
            "resource limits",
            "The system refused to lower the limits of the process.",
        ),
        (
            "system call filter",
            "A kernel with seccomp filters has it, on x86-64 and aarch64. A container without seccomp does not have it.",
        ),
    ];
    #[cfg(not(target_os = "linux"))]
    pub const NEEDED: &[(&str, &str)] = &[];

    /// The first needed part that `held` does not name, as a sentence for the user.
    pub fn missing(held: &str) -> Option<String> {
        let held: Vec<&str> = held.split(", ").collect();
        let (part, gives) = NEEDED.iter().find(|(part, _)| !held.contains(part))?;
        Some(format!(
            "The process of the space is not locked: `{part}` is missing. {gives} No space runs without it."
        ))
    }

    /// What a thread hands on to the threads that it starts: no new privileges, and Landlock with
    /// no rule. The answer names what holds.
    pub fn early() -> Vec<String> {
        #[cfg(target_os = "linux")]
        {
            linux::early()
        }
        #[cfg(not(target_os = "linux"))]
        {
            Vec::new()
        }
    }

    /// What counts for the whole process, after the last thread has started: the limits of
    /// resources and, on Linux, the filter of system calls.
    pub fn late(memory_mb: u64) -> Vec<String> {
        #[allow(unused_mut)]
        let mut held = Vec::new();
        #[cfg(unix)]
        held.extend(limits(memory_mb));
        #[cfg(target_os = "linux")]
        held.extend(linux::filter());
        let _ = memory_mb;
        held
    }

    /// The memory of the process beside the heap of the script: the stacks, the compiler, the
    /// frames that wait.
    pub const MEMORY_BESIDE: u64 = 384 << 20;

    #[cfg(unix)]
    fn limits(memory_mb: u64) -> Option<String> {
        let set = |what, value: u64| {
            let limit = libc::rlimit {
                rlim_cur: value as libc::rlim_t,
                rlim_max: value as libc::rlim_t,
            };
            // SAFETY: `limit` is a valid value for the length of the call.
            unsafe { libc::setrlimit(what, &limit) == 0 }
        };
        let mut all = true;
        // No core file, no file that grows, no new process or thread.
        all &= set(libc::RLIMIT_CORE, 0);
        all &= set(libc::RLIMIT_FSIZE, 0);
        all &= set(libc::RLIMIT_NPROC, 0);
        #[cfg(any(target_os = "linux", target_os = "android"))]
        {
            all &= set(libc::RLIMIT_DATA, (memory_mb << 20) + MEMORY_BESIDE);
        }
        let _ = memory_mb;
        // No new descriptor: no file, no socket, no pipe. The two pipes stay open.
        all &= set(libc::RLIMIT_NOFILE, 0);
        all.then(|| "resource limits".to_string())
    }

    #[cfg(target_os = "linux")]
    mod linux {
        use landlock::{
            ABI, Access, AccessFs, AccessNet, Ruleset, RulesetAttr, RulesetStatus, Scope,
        };

        pub fn early() -> Vec<String> {
            let mut held = Vec::new();
            // SAFETY: the call takes numbers only.
            if unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) } == 0 {
                held.push("no new privileges".to_string());
            }
            // A set of rules that handles every right and grants none: no file opens, none is
            // made, moved or removed, no program starts, no TCP socket binds or connects, and no
            // signal or abstract socket reaches a process outside. The kernel enforces as much
            // of it as it knows. The filter of system calls refuses the same calls, so a kernel
            // without Landlock is no hole. This is the second wall.
            let abi = ABI::V6;
            let status = Ruleset::default()
                .handle_access(AccessFs::from_all(abi))
                .and_then(|r| r.handle_access(AccessNet::from_all(abi)))
                .and_then(|r| r.scope(Scope::from_all(abi)))
                .and_then(|r| r.create())
                .and_then(|r| r.restrict_self());
            match status.map(|s| s.ruleset) {
                Ok(RulesetStatus::FullyEnforced) => held.push("landlock".into()),
                Ok(RulesetStatus::PartiallyEnforced) => held.push("landlock in part".into()),
                _ => {}
            }
            held
        }

        /// Every system call that a locked worker makes. The filter refuses all others, so the
        /// worker opens no file, makes no socket, sends no signal, starts no process and no
        /// thread, and changes no setting of its own process.
        ///
        /// What is here: the two pipes, memory, clocks, sleep, locks between the threads that
        /// exist, the handling of its own faults, and the end. A call that is missing shows at
        /// once, because every test of a space runs under this list. A list of allowed calls
        /// stays closed when the kernel gets a new call, and a list of refused calls does not.
        const ALLOWED: &[libc::c_long] = &[
            // The pipes. A locked worker has no other descriptor and can get none.
            libc::SYS_read,
            libc::SYS_write,
            libc::SYS_readv,
            libc::SYS_writev,
            libc::SYS_close,
            libc::SYS_ppoll,
            // Memory. `mmap` has a check of its own below.
            libc::SYS_munmap,
            libc::SYS_mremap,
            libc::SYS_brk,
            libc::SYS_madvise,
            libc::SYS_mprotect,
            // Clocks and sleep.
            libc::SYS_clock_gettime,
            libc::SYS_clock_getres,
            libc::SYS_gettimeofday,
            libc::SYS_clock_nanosleep,
            libc::SYS_nanosleep,
            libc::SYS_getrusage,
            // The threads that exist.
            libc::SYS_futex,
            libc::SYS_sched_yield,
            libc::SYS_getpid,
            libc::SYS_gettid,
            libc::SYS_set_robust_list,
            libc::SYS_rseq,
            libc::SYS_membarrier,
            // Its own faults, and the end.
            libc::SYS_rt_sigaction,
            libc::SYS_rt_sigprocmask,
            libc::SYS_rt_sigreturn,
            libc::SYS_sigaltstack,
            libc::SYS_restart_syscall,
            libc::SYS_exit,
            libc::SYS_exit_group,
            // Random numbers for hash tables.
            libc::SYS_getrandom,
        ];

        /// The calls of the same kind that only x86-64 has.
        #[cfg(target_arch = "x86_64")]
        const ALLOWED_HERE: &[libc::c_long] = &[libc::SYS_poll, libc::SYS_time];
        #[cfg(target_arch = "aarch64")]
        const ALLOWED_HERE: &[libc::c_long] = &[];

        #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
        pub fn filter() -> Option<String> {
            None
        }

        /// Install the filter for every thread of the process.
        #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
        pub fn filter() -> Option<String> {
            #[cfg(target_arch = "x86_64")]
            const ARCH: u32 = 0xc000_003e;
            #[cfg(target_arch = "aarch64")]
            const ARCH: u32 = 0xc000_00b7;
            // The fields of `struct seccomp_data`. An argument is 8 bytes, and the low half
            // comes first on both machine types.
            const NR: u32 = 0;
            const ARCH_AT: u32 = 4;
            const ARG0: u32 = 16;
            const ARG3: u32 = 16 + 3 * 8;
            const LOAD: u16 = (libc::BPF_LD | libc::BPF_W | libc::BPF_ABS) as u16;
            const EQUAL: u16 = (libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K) as u16;
            const AT_LEAST: u16 = (libc::BPF_JMP | libc::BPF_JGE | libc::BPF_K) as u16;
            const ANY_BIT: u16 = (libc::BPF_JMP | libc::BPF_JSET | libc::BPF_K) as u16;
            const RETURN: u16 = (libc::BPF_RET | libc::BPF_K) as u16;
            let op = |code, jt, jf, k| libc::sock_filter { code, jt, jf, k };
            // "No such call" and not "not permitted": the C library then tries the older call
            // that does the same, and that one is on the list. An answer and not the end of the
            // process, because the C library makes two calls that are not on the list and that
            // it can do without: the allocator reads a setting of the system from a file, and a
            // thread that starts late gives itself a name.
            let refuse = libc::SECCOMP_RET_ERRNO | libc::ENOSYS as u32;
            let allow = libc::SECCOMP_RET_ALLOW;
            let mut program = vec![
                // Calls of another machine type have other numbers. A worker makes none.
                op(LOAD, 0, 0, ARCH_AT),
                op(EQUAL, 1, 0, ARCH),
                op(RETURN, 0, 0, libc::SECCOMP_RET_KILL_PROCESS),
                op(LOAD, 0, 0, NR),
            ];
            // The x32 calls of x86-64 share the machine type and have this bit.
            if cfg!(target_arch = "x86_64") {
                program.push(op(AT_LEAST, 0, 1, 0x4000_0000));
                program.push(op(RETURN, 0, 0, refuse));
            }
            // SAFETY: the call takes nothing and cannot fail.
            let me = unsafe { libc::getpid() } as u32;
            program.extend([
                // Memory of its own only. Shared memory does not count for the limit of the
                // process, and a worker has nobody to share with.
                op(EQUAL, 0, 4, libc::SYS_mmap as u32),
                op(LOAD, 0, 0, ARG3),
                op(ANY_BIT, 0, 1, libc::MAP_SHARED as u32),
                op(RETURN, 0, 0, refuse),
                op(RETURN, 0, 0, allow),
                // A signal to a thread of this process only: `abort` needs it.
                op(EQUAL, 0, 4, libc::SYS_tgkill as u32),
                op(LOAD, 0, 0, ARG0),
                op(EQUAL, 0, 1, me),
                op(RETURN, 0, 0, allow),
                op(RETURN, 0, 0, refuse),
            ]);
            for nr in ALLOWED.iter().chain(ALLOWED_HERE) {
                program.push(op(EQUAL, 0, 1, *nr as u32));
                program.push(op(RETURN, 0, 0, allow));
            }
            program.push(op(RETURN, 0, 0, refuse));
            let filter = libc::sock_fprog {
                len: program.len() as u16,
                filter: program.as_mut_ptr(),
            };
            // SAFETY: `filter` points to `program`, which lives past the call. The kernel copies
            // it. `TSYNC` gives the filter to every thread, or the call fails and changes nothing.
            let set = unsafe {
                libc::syscall(
                    libc::SYS_seccomp,
                    libc::SECCOMP_SET_MODE_FILTER,
                    libc::SECCOMP_FILTER_FLAG_TSYNC,
                    &filter as *const libc::sock_fprog,
                )
            };
            (set == 0).then(|| "system call filter".to_string())
        }
    }
}
