//! Where the processor time of this process goes, in the log.
//!
//! One thread reads the processor time of every thread each [`SAMPLE_EVERY`] and adds it up by
//! component. A component is the name of a thread without its id, so `kubiq-watch-01J…` and
//! `kubiq-watch-01K…` are both `kubiq-watch`. Two records come out of it:
//!
//! - a `debug` record each [`REPORT_EVERY`], so a run of many hours can be read back
//! - a `warn` record when the process used [`HIGH_CORES`] or more for [`HIGH_FOR`], and again each
//!   [`REMIND_EVERY`] while it does, with the busiest processes that Kubiq started
//!
//! Both carry what the counters of [`kubiq_proto::vitals`] grew by.
//!
//! **What no thread shows is `ended`**: the time of threads that started or ended between two
//! samples. The process total is read apart from the threads, so nothing is lost in silence. A
//! thread with no name is `unnamed`. Linux gives a thread with no name the name of the thread that
//! started it. Windows gives the process total only.

use std::collections::{BTreeMap, HashMap};
use std::sync::Once;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use kubiq_proto::vitals;

/// How often the threads are read. Threads that live for a shorter time are `ended`.
const SAMPLE_EVERY: Duration = Duration::from_secs(2);
/// How often a record says what the process did.
const REPORT_EVERY: Duration = Duration::from_secs(60);
/// The processors that count as high use. One thread that spins is one.
const HIGH_CORES: f64 = 0.9;
/// How long the use has to stay high before a warning. A build of an index is shorter than this on
/// most projects.
const HIGH_FOR: Duration = Duration::from_secs(30);
/// How long until the next warning while the use stays high.
const REMIND_EVERY: Duration = Duration::from_secs(300);
/// Components that a record names.
const TOP: usize = 6;
/// Child processes that a warning names.
const CHILDREN: usize = 4;

/// One reading: processor time since the start.
#[derive(Clone, Debug, Default)]
struct Reading {
    process: Duration,
    /// By the id that the system gives the thread.
    threads: HashMap<u64, (String, Duration)>,
}

/// Start the sampler. One for each process, however many hosts start in it.
pub fn start() {
    static STARTED: Once = Once::new();
    STARTED.call_once(|| {
        let spawned = std::thread::Builder::new()
            .name("kubiq-vitals".to_string())
            .spawn(run);
        if let Err(error) = spawned {
            tracing::warn!(%error, "the processor time of Kubiq is not measured");
        }
    });
}

fn run() {
    let mut report = Window::open(Instant::now());
    let mut alarm = Alarm::default();
    let Some(mut before) = read() else {
        tracing::debug!("the system does not give the processor time of this process");
        return;
    };
    let mut at = Instant::now();
    loop {
        std::thread::sleep(SAMPLE_EVERY);
        let Some(after) = read() else { continue };
        let now = Instant::now();
        let took = now - at;
        let used = used(&before, &after);
        let cores = used.values().sum::<Duration>().as_secs_f64() / took.as_secs_f64().max(0.001);
        report.add(&used);
        alarm.window.add(&used);
        (before, at) = (after, now);

        match alarm.step(cores, now) {
            Step::Warn(window) => tracing::warn!(
                children = %children(),
                "high processor use: {}",
                window.line(now)
            ),
            Step::Over => tracing::info!("the processor use is normal again"),
            Step::Quiet => {}
        }
        if now - report.since >= REPORT_EVERY {
            tracing::debug!("processor use: {}", report.line(now));
            report = Window::open(now);
        }
    }
}

/// Processor time by component between two readings. The sum is that of the process.
fn used(before: &Reading, after: &Reading) -> BTreeMap<String, Duration> {
    let mut used: BTreeMap<String, Duration> = BTreeMap::new();
    for (id, (name, total)) in &after.threads {
        // A total below the one before is a new thread with the id of one that ended.
        let was = before
            .threads
            .get(id)
            .map(|(_, was)| *was)
            .filter(|was| was <= total)
            .unwrap_or_default();
        let grew = *total - was;
        if !grew.is_zero() {
            *used.entry(component(name)).or_default() += grew;
        }
    }
    let named: Duration = used.values().sum();
    let process = after.process.saturating_sub(before.process);
    let ended = process.saturating_sub(named);
    if !ended.is_zero() {
        *used.entry("ended".to_string()).or_default() += ended;
    }
    used
}

/// The name of a thread without the id at its end: it stops before the first part that starts with
/// a digit, as an id, a number and a ULID do.
fn component(name: &str) -> String {
    let mut end = name.len();
    for (at, _) in name.match_indices(['-', '_']) {
        if name[at + 1..].starts_with(|c: char| c.is_ascii_digit()) {
            end = at;
            break;
        }
    }
    match &name[..end] {
        "" => "unnamed".to_string(),
        name => name.to_string(),
    }
}

/// What was used since a moment.
#[derive(Clone)]
struct Window {
    since: Instant,
    used: BTreeMap<String, Duration>,
    counters: [u64; vitals::ALL.len()],
}

impl Window {
    fn open(since: Instant) -> Self {
        Self {
            since,
            used: BTreeMap::new(),
            counters: vitals::ALL.map(|(_, counter)| counter.get()),
        }
    }

    fn add(&mut self, used: &BTreeMap<String, Duration>) {
        for (name, time) in used {
            *self.used.entry(name.clone()).or_default() += *time;
        }
    }

    /// `3.42 cores in 30 s, kubiq-index=3.31 main=0.08, index_builds=+4 …, index_queue=2`.
    fn line(&self, now: Instant) -> String {
        let secs = (now - self.since).as_secs_f64().max(0.001);
        let cores = |time: Duration| time.as_secs_f64() / secs;
        let mut parts: Vec<(&String, f64)> = self
            .used
            .iter()
            .map(|(name, time)| (name, cores(*time)))
            .collect();
        parts.sort_by(|a, b| b.1.total_cmp(&a.1));
        let mut line = format!(
            "{:.2} cores in {secs:.0} s",
            parts.iter().map(|(_, cores)| cores).sum::<f64>()
        );
        for (at, (name, cores)) in parts.iter().take(TOP).enumerate() {
            line += if at == 0 { ", " } else { " " };
            line += &format!("{name}={cores:.2}");
        }
        for (at, ((name, counter), was)) in vitals::ALL.iter().zip(self.counters).enumerate() {
            line += if at == 0 { ", " } else { " " };
            line += &format!("{name}=+{}", counter.get().saturating_sub(was));
        }
        line + &format!(
            " index_queue={}",
            vitals::INDEX_QUEUE.load(Ordering::Relaxed)
        )
    }
}

enum Step {
    Quiet,
    Warn(Window),
    Over,
}

/// Decides when high use is worth a warning.
struct Alarm {
    /// What was used since the use became high, or since the last warning.
    window: Window,
    warned: bool,
}

impl Default for Alarm {
    fn default() -> Self {
        Self {
            window: Window::open(Instant::now()),
            warned: false,
        }
    }
}

impl Alarm {
    /// Take one sample of `cores` at `now`. `window` holds it already.
    fn step(&mut self, cores: f64, now: Instant) -> Step {
        if cores < HIGH_CORES {
            self.window = Window::open(now);
            return match std::mem::take(&mut self.warned) {
                true => Step::Over,
                false => Step::Quiet,
            };
        }
        let wait = if self.warned { REMIND_EVERY } else { HIGH_FOR };
        if now - self.window.since < wait {
            return Step::Quiet;
        }
        self.warned = true;
        Step::Warn(std::mem::replace(&mut self.window, Window::open(now)))
    }
}

/// The busiest processes below this one, as `name(pid)=cores`. Names only: an argument list can hold
/// a secret. A space runs in a process of its own with the name of Kubiq.
///
/// It reads the whole process table and waits for a second reading, so only a warning asks.
fn children() -> String {
    use sysinfo::{
        MINIMUM_CPU_UPDATE_INTERVAL, Pid, ProcessRefreshKind, ProcessesToUpdate, System,
    };
    let kind = ProcessRefreshKind::nothing().with_cpu().without_tasks();
    let mut system = System::new();
    system.refresh_processes_specifics(ProcessesToUpdate::All, true, kind);
    std::thread::sleep(MINIMUM_CPU_UPDATE_INTERVAL);
    system.refresh_processes_specifics(ProcessesToUpdate::All, true, kind);

    let own = Pid::from_u32(std::process::id());
    let below = |mut pid: Pid| {
        // A table read while processes end can hold a loop, so the climb has a limit.
        for _ in 0..64 {
            match system.process(pid).and_then(|process| process.parent()) {
                Some(parent) if parent == own => return true,
                Some(parent) => pid = parent,
                None => return false,
            }
        }
        false
    };
    let mut found: Vec<_> = system
        .processes()
        .iter()
        .filter(|(pid, process)| process.cpu_usage() >= 1.0 && below(**pid))
        .collect();
    found.sort_by(|a, b| b.1.cpu_usage().total_cmp(&a.1.cpu_usage()));
    if found.is_empty() {
        return "none".to_string();
    }
    found
        .iter()
        .take(CHILDREN)
        .map(|(pid, process)| {
            let name = process.name().to_string_lossy();
            format!("{name}({pid})={:.2}", process.cpu_usage() / 100.0)
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(unix)]
fn process_time() -> Option<Duration> {
    let mut usage = std::mem::MaybeUninit::<libc::rusage>::uninit();
    // SAFETY: the call fills the struct when it answers 0, and it is read only then.
    let usage = unsafe {
        if libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) != 0 {
            return None;
        }
        usage.assume_init()
    };
    let time = |at: libc::timeval| {
        Duration::from_secs(at.tv_sec as u64) + Duration::from_micros(at.tv_usec as u64)
    };
    Some(time(usage.ru_utime) + time(usage.ru_stime))
}

#[cfg(target_os = "linux")]
fn read() -> Option<Reading> {
    // SAFETY: a query with no argument that is a pointer.
    let tick = u64::try_from(unsafe { libc::sysconf(libc::_SC_CLK_TCK) })
        .ok()?
        .max(1);
    let own = u64::from(std::process::id());
    let mut threads = HashMap::new();
    for entry in std::fs::read_dir("/proc/self/task").ok()?.flatten() {
        // A thread that ended since the folder was read.
        let Ok(stat) = std::fs::read_to_string(entry.path().join("stat")) else {
            continue;
        };
        let Some(id) = entry.file_name().to_str().and_then(|id| id.parse().ok()) else {
            continue;
        };
        let Some((name, ticks)) = parse_stat(&stat) else {
            continue;
        };
        let name = if id == own { "main" } else { name };
        let time = Duration::from_millis(ticks * 1_000 / tick);
        threads.insert(id, (name.to_string(), time));
    }
    Some(Reading {
        process: process_time()?,
        threads,
    })
}

/// The name of a thread and its processor time in ticks, out of its `stat` line. The name stands in
/// parentheses and can hold spaces and parentheses itself.
#[cfg(target_os = "linux")]
fn parse_stat(stat: &str) -> Option<(&str, u64)> {
    let name = stat.get(stat.find('(')? + 1..stat.rfind(')')?)?;
    let mut fields = stat[stat.rfind(')')? + 1..].split_whitespace().skip(11);
    let user: u64 = fields.next()?.parse().ok()?;
    let system: u64 = fields.next()?.parse().ok()?;
    Some((name, user + system))
}

#[cfg(target_os = "macos")]
fn read() -> Option<Reading> {
    let mut threads = HashMap::new();
    // SAFETY: `task_threads` gives an array of `count` ports that this process owns. Each port is
    // used and released once, and the array is released after the last of them.
    unsafe {
        #[allow(deprecated)]
        let task = libc::mach_task_self();
        let mut list: libc::thread_act_array_t = std::ptr::null_mut();
        let mut count: libc::mach_msg_type_number_t = 0;
        if libc::task_threads(task, &mut list, &mut count) != libc::KERN_SUCCESS {
            return None;
        }
        for at in 0..count as usize {
            let port = *list.add(at);
            let mut basic = std::mem::zeroed::<libc::thread_basic_info>();
            let mut size = libc::THREAD_BASIC_INFO_COUNT;
            let timed = libc::thread_info(
                port,
                libc::THREAD_BASIC_INFO as libc::thread_flavor_t,
                (&raw mut basic).cast(),
                &mut size,
            );
            // The name only. Its times are not used, because the kernel can compute them in 32 bits.
            let mut extended = std::mem::zeroed::<libc::thread_extended_info>();
            let mut size = libc::THREAD_EXTENDED_INFO_COUNT;
            let named = libc::thread_info(
                port,
                libc::THREAD_EXTENDED_INFO as libc::thread_flavor_t,
                (&raw mut extended).cast(),
                &mut size,
            );
            if timed == libc::KERN_SUCCESS {
                // The first thread of a process is the one that draws.
                let name = if at == 0 {
                    "main".to_string()
                } else if named == libc::KERN_SUCCESS {
                    let bytes = extended.pth_name.iter().take_while(|c| **c != 0);
                    String::from_utf8_lossy(&bytes.map(|c| *c as u8).collect::<Vec<_>>())
                        .into_owned()
                } else {
                    String::new()
                };
                let time = |at: libc::time_value_t| {
                    Duration::from_secs(at.seconds.max(0) as u64)
                        + Duration::from_micros(at.microseconds.max(0) as u64)
                };
                // The name of a port stays the same while the thread lives.
                threads.insert(
                    u64::from(port),
                    (name, time(basic.user_time) + time(basic.system_time)),
                );
            }
            mach_port_deallocate(task, port);
        }
        libc::vm_deallocate(
            task,
            list as libc::vm_address_t,
            count as usize * size_of::<libc::thread_act_t>(),
        );
    }
    Some(Reading {
        process: process_time()?,
        threads,
    })
}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    /// `libc` does not name it.
    fn mach_port_deallocate(
        task: libc::mach_port_t,
        name: libc::mach_port_t,
    ) -> libc::kern_return_t;
}

/// Every other Unix: the total, with no threads.
#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
fn read() -> Option<Reading> {
    Some(Reading {
        process: process_time()?,
        threads: HashMap::new(),
    })
}

/// The total of the process, with no threads: it all counts as `ended`.
#[cfg(windows)]
fn read() -> Option<Reading> {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
    let own = Pid::from_u32(std::process::id());
    let mut system = System::new();
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[own]),
        true,
        ProcessRefreshKind::nothing().with_cpu(),
    );
    Some(Reading {
        process: Duration::from_millis(system.process(own)?.accumulated_cpu_time()),
        threads: HashMap::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn reading(process: u64, threads: &[(u64, &str, u64)]) -> Reading {
        Reading {
            process: ms(process),
            threads: threads
                .iter()
                .map(|(id, name, time)| (*id, (name.to_string(), ms(*time))))
                .collect(),
        }
    }

    #[test]
    fn a_component_is_a_thread_name_without_its_id() {
        assert_eq!(component("kubiq-watch-01JABCDEF"), "kubiq-watch");
        // Linux keeps the first 15 bytes.
        assert_eq!(component("kubiq-watch-01J"), "kubiq-watch");
        assert_eq!(component("Worker-3"), "Worker");
        assert_eq!(component("merge_thread_0"), "merge_thread");
        assert_eq!(component("kubiq-index"), "kubiq-index");
        assert_eq!(component(""), "unnamed");
    }

    #[test]
    fn time_is_joined_by_component_and_ended_threads_are_counted() {
        let before = reading(
            1_000,
            &[(1, "main", 500), (2, "kubiq-watch-01A", 100), (4, "x", 90)],
        );
        let after = reading(
            2_000,
            &[
                (1, "main", 600),
                (2, "kubiq-watch-01A", 200),
                (3, "kubiq-watch-01B", 50),
                // The id of a thread that ended, used again.
                (4, "agent-01C", 10),
            ],
        );
        let used = used(&before, &after);
        assert_eq!(used["main"], ms(100));
        assert_eq!(used["kubiq-watch"], ms(150));
        assert_eq!(used["agent"], ms(10));
        assert_eq!(used["ended"], ms(740));
        assert_eq!(used.values().sum::<Duration>(), ms(1_000));
    }

    #[test]
    fn high_use_warns_once_then_reminds_then_says_that_it_is_over() {
        let start = Instant::now();
        let mut alarm = Alarm {
            window: Window::open(start),
            warned: false,
        };
        let mut said = Vec::new();
        for secs in 1..=400 {
            let cores = if secs < 380 { 3.0 } else { 0.1 };
            match alarm.step(cores, start + Duration::from_secs(secs)) {
                Step::Warn(_) => said.push((secs, "warn")),
                Step::Over => said.push((secs, "over")),
                Step::Quiet => {}
            }
        }
        assert_eq!(said, [(30, "warn"), (330, "warn"), (380, "over")]);
    }

    #[test]
    fn a_short_peak_says_nothing() {
        let start = Instant::now();
        let mut alarm = Alarm {
            window: Window::open(start),
            warned: false,
        };
        for secs in 1..=100 {
            let cores = if secs % 20 == 0 { 0.1 } else { 4.0 };
            let step = alarm.step(cores, start + Duration::from_secs(secs));
            assert!(matches!(step, Step::Quiet));
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_stat_line_gives_the_name_and_the_time() {
        let stat = "7 (a (b) c) S 1 1 1 0 -1 4194304 0 0 0 0 12 30 0 0 20 0 1 0 5 0 0";
        assert_eq!(parse_stat(stat), Some(("a (b) c", 42)));
    }

    /// A thread that works shows up under its own name, on a real reading.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_busy_thread_is_found_by_its_name() {
        let before = read().unwrap();
        let (done, wait) = std::sync::mpsc::channel::<()>();
        let (ready, go) = std::sync::mpsc::channel();
        let busy = std::thread::Builder::new()
            .name("busy-7".to_string())
            .spawn(move || {
                let started = Instant::now();
                while started.elapsed() < ms(300) {
                    std::hint::spin_loop();
                }
                ready.send(()).unwrap();
                // It lives until it was read.
                let _ = wait.recv();
            })
            .unwrap();
        go.recv().unwrap();
        let used = used(&before, &read().unwrap());
        drop(done);
        busy.join().unwrap();
        assert!(
            used.get("busy").is_some_and(|time| *time >= ms(50)),
            "{used:?}"
        );
    }
}
