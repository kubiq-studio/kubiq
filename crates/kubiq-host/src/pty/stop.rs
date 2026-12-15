//! Stopping everything a pane started: gracefully first, then by force.
//!
//! A pane's child leads a terminal session, but a signal to its process group does not reach what
//! it started: an interactive shell gives each job a group of its own, and agents start tools with
//! `setsid`. So the processes are found in the process table ([`members`]): the descendants by
//! parent pid, and the members of the sessions they lead.
//!
//! That misses a server whose tool shell ended before the stop: it has no parent and no session
//! leader left. So the child's environment carries a [`MARKER`] with a value of its own, which
//! everything the pane starts inherits, and an orphan that carries it belongs to the pane
//! ([`orphans`]). An orphan that leads its own session is a daemon the user started on purpose, such
//! as a `tmux` server, and is left alone. So is what runs in its session.
//!
//! - **An [`Id`] is a pid and a start time.** Every signal reads the process again first
//!   ([`signal`]), so a pid that the system gave to another process is never signalled.
//! - **What was found stays known** for the whole stop. A child whose parent ends gets a new
//!   parent, and no scan can find it by parent pid after that.
//! - **SIGTERM comes before SIGHUP.** A server that handles only SIGTERM would be killed by an
//!   immediate SIGHUP in the middle of its cleanup. So SIGHUP, which an interactive shell needs
//!   because it ignores SIGTERM, goes out when the pane's own shell is all that is left of what got
//!   SIGTERM, or at half the grace period. SIGCONT goes with both, so a stopped job can act on them.
//! - **What appears during the wait is not asked to stop**, because it can be a cleanup command.
//!   It is killed with the rest at the end of the grace period.
//!
//! The process table is read on macOS and Linux. Elsewhere a [`Tree`] has no root, and
//! [`super::Pty`] kills the child alone.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::thread;
use std::time::{Duration, Instant};

use os::{Signal, read, scan};

/// How long the processes of a closed pane have to end before they are killed.
pub(super) const CLOSE_GRACE: Duration = Duration::from_secs(5);
/// The same for all panes together when the application quits.
const QUIT_GRACE: Duration = Duration::from_millis(800);
/// How often the process table is read during the grace period.
const POLL: Duration = Duration::from_millis(100);
/// How long SIGKILL is repeated for what is left, and how often. A process can fork between a scan
/// and its signal.
const KILL_FOR: Duration = Duration::from_millis(200);
const KILL_POLL: Duration = Duration::from_millis(20);

/// The variable a pane's child starts with. Its value is new for every child.
pub(super) const MARKER: &str = "KUBIQ_PANE_RUN";

/// Every pane's processes, for [`kill_all`].
static LIVE: Mutex<Vec<Weak<Tree>>> = Mutex::new(Vec::new());

/// One process, for as long as it lives: its pid and its start time, in the platform's unit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Id {
    pid: i32,
    start: u64,
}

/// One row of the process table.
#[derive(Clone, Copy, Debug)]
struct Proc {
    id: Id,
    parent: i32,
    session: i32,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// What one pane started, from its child down.
pub(super) struct Tree {
    /// The child, or `None` if it had already ended or the process table cannot be read.
    root: Option<Id>,
    /// The value of [`MARKER`] in the child's environment.
    marker: String,
    /// The child is an interactive shell, which ignores SIGTERM.
    shell: bool,
    /// The child has been reaped.
    exited: AtomicBool,
    /// A stop was asked for, so an exit is the stop's work and not the child's own.
    stopping: AtomicBool,
    state: Mutex<State>,
    /// Held for a whole stop. A close during a `StopPane` waits here, then finds nothing left.
    turn: Mutex<()>,
}

#[derive(Default)]
struct State {
    /// The child and every process found, and whether each was asked to stop.
    seen: HashMap<Id, bool>,
    /// Processes whose environment does not carry the marker, so it is read once.
    strangers: HashSet<Id>,
    asked: bool,
    hung_up: bool,
    /// A stop ended with nothing left. There is nothing to look for again.
    finished: bool,
    /// A stop ended with survivors. The pids of the others can be anybody's by the next stop.
    stale: bool,
}

impl Tree {
    /// The tree of a child that nothing has waited on yet, so its pid is still its own.
    pub(super) fn new(pid: Option<u32>, shell: bool, marker: String) -> Arc<Self> {
        let root = pid
            .and_then(|pid| i32::try_from(pid).ok())
            .and_then(read)
            .map(|proc| proc.id);
        let tree = Arc::new(Self {
            root,
            marker,
            shell,
            exited: AtomicBool::new(false),
            stopping: AtomicBool::new(false),
            state: Mutex::new(State {
                seen: root.map(|root| (root, false)).into_iter().collect(),
                ..State::default()
            }),
            turn: Mutex::new(()),
        });
        let mut live = lock(&LIVE);
        live.retain(|tree| tree.strong_count() > 0);
        live.push(Arc::downgrade(&tree));
        tree
    }

    /// The reaper has collected the child.
    pub(super) fn note_exit(&self) {
        self.exited.store(true, Ordering::SeqCst);
    }

    pub(super) fn has_exited(&self) -> bool {
        self.exited.load(Ordering::SeqCst)
    }

    /// Whether the processes can be found at all.
    pub(super) fn is_known(&self) -> bool {
        self.root.is_some()
    }

    /// The child ended by itself. What it left in the background was left on purpose.
    pub(super) fn ended_by_itself(&self) -> bool {
        self.has_exited() && !self.stopping.load(Ordering::SeqCst)
    }

    /// A stop found nothing left.
    pub(super) fn is_finished(&self) -> bool {
        lock(&self.state).finished
    }

    /// Mark a stop as asked for. Answers whether one already was.
    pub(super) fn begin(&self) -> bool {
        self.stopping.swap(true, Ordering::SeqCst)
    }

    /// Stop everything, and return when it is gone. Blocks for `grace` and [`KILL_FOR`] at most.
    pub(super) fn stop(self: &Arc<Self>, grace: Duration) {
        let _turn = lock(&self.turn);
        stop(std::slice::from_ref(self), grace);
    }

    /// What is alive now. With no table, everything found before: [`signal`] checks each one.
    fn left(&self, state: &mut State, table: Option<&[Proc]>) -> Vec<Id> {
        let Some(root) = self.root.filter(|_| !state.finished) else {
            return Vec::new();
        };
        let Some(table) = table else {
            return state.seen.keys().copied().collect();
        };
        if std::mem::take(&mut state.stale) {
            let alive: HashSet<Id> = table.iter().map(|proc| proc.id).collect();
            state.seen.retain(|id, _| alive.contains(id));
            state.asked = false;
            state.hung_up = false;
        }
        let me = std::process::id() as i32;
        for (orphan, session) in orphans(table, &state.seen, root, me) {
            // The table does not show another user's process, so its leader can look dead: macOS
            // Terminal runs each shell under a `login` of root.
            if os::is_anothers(session) {
                continue;
            }
            // A marked descendant marks the orphan, whose own environment macOS may hide: the shell
            // of `(cd web && npm run dev) &` waits for its server.
            let marked = members(table, &HashMap::from([(orphan, false)]), me)
                .into_iter()
                .any(|id| self.is_marked(state, id));
            if marked {
                state.seen.insert(orphan, false);
            }
        }
        let left = members(table, &state.seen, me);
        for id in &left {
            state.seen.entry(*id).or_insert(false);
        }
        left
    }

    /// Whether a process started with this pane's marker.
    fn is_marked(&self, state: &mut State, id: Id) -> bool {
        if state.strangers.contains(&id) {
            return false;
        }
        let marked = os::has_env(id.pid, MARKER, &self.marker);
        if marked == Some(false) {
            state.strangers.insert(id);
        }
        marked == Some(true)
    }

    /// Ask what is alive to stop, once by SIGTERM and once by SIGHUP. Answers how many are left.
    fn ask(&self, table: Option<&[Proc]>, late: bool) -> usize {
        let mut state = lock(&self.state);
        let left = self.left(&mut state, table);
        if !state.asked {
            state.asked = true;
            for id in &left {
                state.seen.insert(*id, true);
                signal(*id, Signal::Term);
                signal(*id, Signal::Cont);
            }
        }
        let asked: Vec<Id> = left.iter().filter(|id| state.seen[*id]).copied().collect();
        let only_the_shell = self.shell && asked.iter().all(|id| Some(*id) == self.root);
        if !state.hung_up && (late || only_the_shell) {
            state.hung_up = true;
            for id in &asked {
                signal(*id, Signal::Hup);
                signal(*id, Signal::Cont);
            }
        }
        left.len()
    }

    /// Kill what is alive. Answers how many that was.
    fn kill(&self, table: Option<&[Proc]>) -> usize {
        let left = self.left(&mut lock(&self.state), table);
        for id in &left {
            signal(*id, Signal::Kill);
        }
        left.len()
    }
}

/// The processes that belong to a pane: what is already `known`, the descendants of those, and the
/// members of the sessions they lead or led.
///
/// A process started before its supposed parent or session leader is not its child: the pid is a
/// recycled one. The same is true of a known pid that the table gives to another start time.
/// `me`, pid 1 and pid 0 are never members.
fn members(table: &[Proc], known: &HashMap<Id, bool>, me: i32) -> Vec<Id> {
    let owner: HashMap<i32, Id> = table.iter().map(|proc| (proc.id.pid, proc.id)).collect();
    let usable = |id: &Id| id.pid > 1 && id.pid != me;

    let mut found = HashSet::new();
    let mut left = Vec::new();
    // A known process that has ended still names its session. One whose pid is another's now
    // names nothing.
    let mut next: Vec<Id> = known
        .keys()
        .filter(|id| usable(id) && owner.get(&id.pid).is_none_or(|now| now == *id))
        .copied()
        .collect();
    while let Some(id) = next.pop() {
        if !found.insert(id) {
            continue;
        }
        if owner.contains_key(&id.pid) {
            left.push(id);
        }
        next.extend(
            table
                .iter()
                .filter(|proc| proc.parent == id.pid || proc.session == id.pid)
                .map(|proc| proc.id)
                .filter(|child| usable(child) && child.start >= id.start),
        );
    }
    left
}

/// The processes that can be a pane's although nothing links them to it any more. Only the ones
/// that carry the pane's marker, or have a descendant that does, are.
///
/// An orphan is a child of pid 1, or of a process older than the pane's child: what a pane starts
/// has a younger parent until the system gives it another. One that leads its own session, or runs
/// in the session of a living process the pane does not know, is not a candidate. Each comes with
/// its session.
fn orphans(table: &[Proc], known: &HashMap<Id, bool>, root: Id, me: i32) -> Vec<(Id, i32)> {
    let owner: HashMap<i32, Id> = table.iter().map(|proc| (proc.id.pid, proc.id)).collect();
    table
        .iter()
        .filter(|proc| proc.id.pid > 1 && proc.id.pid != me && proc.id.start >= root.start)
        .filter(|proc| !known.contains_key(&proc.id) && proc.session != proc.id.pid)
        // macOS runs an app opened from the Dock in session 1, and does not show pid 1 in the
        // table. Such an app can hold a marked descendant: the terminal of an editor that `code .`
        // in this pane opened. Nothing a pane starts is ever in that session.
        .filter(|proc| proc.session > 1)
        .filter(|proc| {
            let parent = owner.get(&proc.parent);
            proc.parent == 1 || parent.is_some_and(|parent| parent.start < root.start)
        })
        .filter(|proc| {
            let leader = owner.get(&proc.session);
            leader.is_none_or(|leader| known.contains_key(leader))
        })
        .map(|proc| (proc.id, proc.session))
        .collect()
}

/// Signal one process, if its pid is still its own.
fn signal(id: Id, signal: Signal) {
    let me = std::process::id() as i32;
    if id.pid > 1 && id.pid != me && read(id.pid).is_some_and(|now| now.id == id) {
        os::send(id.pid, signal);
    }
}

/// Stop every process of `trees`: ask, wait up to `grace`, then kill what is left.
fn stop(trees: &[Arc<Tree>], grace: Duration) {
    let started = Instant::now();
    loop {
        let table = scan();
        let late = started.elapsed() >= grace / 2;
        let left: usize = trees.iter().map(|t| t.ask(table.as_deref(), late)).sum();
        if left == 0 {
            return trees.iter().for_each(|t| lock(&t.state).finished = true);
        }
        let Some(rest) = grace.checked_sub(started.elapsed()) else {
            break;
        };
        thread::sleep(rest.min(POLL));
    }
    let deadline = Instant::now() + KILL_FOR;
    loop {
        let table = scan();
        let left: usize = trees.iter().map(|t| t.kill(table.as_deref())).sum();
        if left == 0 {
            return trees.iter().for_each(|t| lock(&t.state).finished = true);
        }
        if Instant::now() >= deadline {
            // One the kernel holds or, on Linux, another user's, which Kubiq may not signal. macOS
            // does not show another user's process at all, so there it counts as gone.
            tracing::warn!("{left} processes of a closed pane are still running after SIGKILL");
            return trees.iter().for_each(|t| lock(&t.state).stale = true);
        }
        thread::sleep(KILL_POLL);
    }
}

/// Stop what every pane of this process started, the panes still open and the ones whose close is
/// still in its grace period, in about a second for all of them. For the quit and crash paths,
/// next to `db::utility::kill_all`: the threads a close waits on are not joined.
pub fn kill_all() {
    let trees = lock(&LIVE).iter().filter_map(Weak::upgrade).collect();
    stop_now(trees);
}

fn stop_now(mut trees: Vec<Arc<Tree>>) {
    trees.retain(|tree| tree.is_known() && !tree.ended_by_itself() && !tree.is_finished());
    if trees.is_empty() {
        return;
    }
    for tree in &trees {
        tree.begin();
    }
    stop(&trees, QUIT_GRACE);
}

/// Reading the process table and sending a signal.
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod os {
    use super::{Id, Proc};

    #[derive(Clone, Copy, Debug)]
    pub enum Signal {
        Term = libc::SIGTERM as isize,
        Hup = libc::SIGHUP as isize,
        Cont = libc::SIGCONT as isize,
        Kill = libc::SIGKILL as isize,
    }

    pub fn send(pid: i32, signal: Signal) {
        // SAFETY: `kill` reads its two integers. `pid` is above 1, so it names one process.
        unsafe { libc::kill(pid, signal as i32) };
    }

    /// Whether this pid is a living process that Kubiq may not signal. It sends nothing.
    pub fn is_anothers(pid: i32) -> bool {
        // SAFETY: signal 0 only checks.
        pid > 0
            && unsafe { libc::kill(pid, 0) } != 0
            && std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }

    /// The whole process table, or `None` when it cannot be read. This process is always in it.
    pub fn scan() -> Option<Vec<Proc>> {
        let table: Vec<Proc> = pids()?.into_iter().filter_map(read).collect();
        let me = std::process::id() as i32;
        table.iter().any(|proc| proc.id.pid == me).then_some(table)
    }

    #[cfg(target_os = "macos")]
    fn pids() -> Option<Vec<i32>> {
        // SAFETY: a null buffer asks for the count alone.
        let count = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
        // Room for what starts between the two calls.
        let mut pids = vec![0i32; usize::try_from(count).ok()? + 256];
        // SAFETY: the buffer is as long as the size passed.
        let filled = unsafe {
            libc::proc_listallpids(
                pids.as_mut_ptr().cast(),
                std::mem::size_of_val(pids.as_slice()) as i32,
            )
        };
        pids.truncate(usize::try_from(filled).ok().filter(|filled| *filled > 0)?);
        Some(pids)
    }

    /// One living process. A zombie is not one: the kernel does not answer for it.
    #[cfg(target_os = "macos")]
    pub fn read(pid: i32) -> Option<Proc> {
        let size = std::mem::size_of::<libc::proc_bsdinfo>() as i32;
        // SAFETY: a plain-old-data struct, for which zero is a valid value.
        let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
        // SAFETY: `info` is the struct the flavour names, and its size is passed with it.
        let read = unsafe {
            libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&raw mut info).cast(), size)
        };
        if read != size || info.pbi_status == libc::SZOMB {
            return None;
        }
        Some(Proc {
            id: Id {
                pid,
                start: info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec,
            },
            parent: info.pbi_ppid as i32,
            // SAFETY: reads its one integer. A process that has just gone answers -1.
            session: unsafe { libc::getsid(pid) },
        })
    }

    /// Whether the environment a process started with holds exactly `name=value`. `None` when it
    /// cannot be read. The environment holds secrets, so nothing else of it leaves this function.
    ///
    /// macOS gives no environment for a program it protects, such as the ones in `/bin` and
    /// `/usr/bin`: the answer for those is `Some(false)`.
    #[cfg(target_os = "macos")]
    pub fn has_env(pid: i32, name: &str, value: &str) -> Option<bool> {
        let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
        let mut read = |buffer: *mut libc::c_void, size: &mut usize| {
            // SAFETY: `mib` has the three entries announced, and `buffer` is null or `size` long.
            unsafe { libc::sysctl(mib.as_mut_ptr(), 3, buffer, size, std::ptr::null_mut(), 0) == 0 }
        };
        let mut size = 0;
        if !read(std::ptr::null_mut(), &mut size) {
            return None;
        }
        let mut block = vec![0u8; size];
        if !read(block.as_mut_ptr().cast(), &mut size) {
            return None;
        }
        block.truncate(size);
        let want = format!("{name}={value}");
        Some(procargs_env(&block)?.any(|entry| entry == want.as_bytes()))
    }

    /// The environment in a `KERN_PROCARGS2` block: the argument count, the program's path, padding,
    /// the arguments, then the environment. The arguments are counted off, so none is taken for a
    /// variable.
    #[cfg(any(target_os = "macos", test))]
    pub fn procargs_env(block: &[u8]) -> Option<impl Iterator<Item = &[u8]>> {
        let (count, rest) = block.split_first_chunk::<4>()?;
        let path = rest.iter().position(|byte| *byte == 0)?;
        let padding = rest[path..].iter().position(|byte| *byte != 0)?;
        let mut entries = rest[path + padding..].split(|byte| *byte == 0);
        for _ in 0..i32::from_ne_bytes(*count) {
            entries.next()?;
        }
        Some(entries)
    }

    /// See the macOS one. The kernel refuses another user's process.
    #[cfg(target_os = "linux")]
    pub fn has_env(pid: i32, name: &str, value: &str) -> Option<bool> {
        let block = std::fs::read(format!("/proc/{pid}/environ")).ok()?;
        let want = format!("{name}={value}");
        Some(
            block
                .split(|byte| *byte == 0)
                .any(|entry| entry == want.as_bytes()),
        )
    }

    #[cfg(target_os = "linux")]
    fn pids() -> Option<Vec<i32>> {
        Some(
            std::fs::read_dir("/proc")
                .ok()?
                .flatten()
                .filter_map(|entry| entry.file_name().to_str()?.parse().ok())
                .collect(),
        )
    }

    /// One living process. A zombie is not one.
    #[cfg(target_os = "linux")]
    pub fn read(pid: i32) -> Option<Proc> {
        // Bytes, because a program may name itself in any encoding.
        let stat = std::fs::read(format!("/proc/{pid}/stat")).ok()?;
        parse_stat(pid, &String::from_utf8_lossy(&stat))
    }

    /// `/proc/<pid>/stat`. The name in parentheses may hold spaces and parentheses of its own.
    #[cfg(any(target_os = "linux", test))]
    pub fn parse_stat(pid: i32, stat: &str) -> Option<Proc> {
        let (_, rest) = stat.rsplit_once(')')?;
        let fields: Vec<&str> = rest.split_whitespace().collect();
        if matches!(*fields.first()?, "Z" | "X") {
            return None;
        }
        Some(Proc {
            id: Id {
                pid,
                // Clock ticks since boot, so a change of the wall clock does not move it.
                start: fields.get(19)?.parse().ok()?,
            },
            parent: fields.get(1)?.parse().ok()?,
            session: fields.get(3)?.parse().ok()?,
        })
    }
}

/// No process table here, so no tree has a root and nothing below is ever reached with one.
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
mod os {
    use super::Proc;

    #[derive(Clone, Copy, Debug)]
    pub enum Signal {
        Term,
        Hup,
        Cont,
        Kill,
    }

    pub fn send(_: i32, _: Signal) {}

    pub fn is_anothers(_: i32) -> bool {
        false
    }

    pub fn scan() -> Option<Vec<Proc>> {
        None
    }

    pub fn read(_: i32) -> Option<Proc> {
        None
    }

    pub fn has_env(_: i32, _: &str, _: &str) -> Option<bool> {
        None
    }
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod tests;
