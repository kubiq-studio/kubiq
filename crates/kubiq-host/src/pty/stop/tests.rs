//! The selection over made-up tables, then the stop over real processes. Every process signalled
//! here was started by the test that signals it, and [`Pane`] kills what a failed test leaves.

use std::path::PathBuf;
use std::sync::OnceLock;
use std::thread::JoinHandle;

use kubiq_proto::bus::Mailbox;
use kubiq_proto::ids::PaneId;

use super::super::{Program, Pty, reap_noting, spawn};
use super::*;

/// How long a test waits for something that has to happen.
const PATIENCE: Duration = Duration::from_secs(10);

// ── the selection ───────────────────────────────────────────────────

fn id(pid: i32, start: u64) -> Id {
    Id { pid, start }
}

fn row(pid: i32, start: u64, parent: i32, session: i32) -> Proc {
    Proc {
        id: id(pid, start),
        parent,
        session,
    }
}

fn pick(table: &[Proc], known: &[Id]) -> Vec<i32> {
    let known = known.iter().map(|id| (*id, true)).collect();
    let mut pids: Vec<i32> = members(table, &known, 99).iter().map(|p| p.pid).collect();
    pids.sort();
    pids
}

#[test]
fn descendants_and_the_session_belong_to_the_pane() {
    let table = [
        row(1, 0, 0, 1),
        row(99, 1, 1, 99),
        row(10, 5, 99, 10),
        // A job, then a tool with a session of its own, and its child.
        row(11, 6, 10, 10),
        row(12, 7, 11, 12),
        row(13, 8, 12, 12),
        // Its parent ended, and the session still names the pane.
        row(14, 8, 1, 10),
        // The same, for the session the tool leads.
        row(15, 9, 1, 12),
        // Another child of Kubiq, and another program.
        row(20, 6, 99, 20),
        row(21, 7, 1, 21),
    ];
    assert_eq!(pick(&table, &[id(10, 5)]), [10, 11, 12, 13, 14, 15]);
}

#[test]
fn a_known_process_is_kept_after_its_parent_ended() {
    let table = [row(1, 0, 0, 1), row(12, 7, 1, 12), row(13, 8, 1, 12)];
    assert_eq!(pick(&table, &[id(10, 5), id(12, 7)]), [12, 13]);
    // The leader of a session ended too, and the session goes on.
    assert_eq!(pick(&table[2..], &[id(10, 5), id(12, 7)]), [13]);
}

#[test]
fn a_recycled_pid_is_not_the_pane() {
    // Pid 10 is another program now, with a child and a session of its own.
    let table = [row(10, 50, 1, 10), row(11, 51, 10, 10)];
    assert_eq!(pick(&table, &[id(10, 5)]), [0; 0]);
    // A process older than the parent its pid names is not that parent's child.
    let table = [row(10, 50, 1, 10), row(11, 4, 10, 11)];
    assert_eq!(pick(&table, &[id(10, 50)]), [10]);
}

#[test]
fn kubiq_and_init_never_belong_to_a_pane() {
    let table = [
        row(0, 0, 0, 0),
        row(1, 0, 10, 10),
        row(99, 8, 10, 10),
        row(10, 5, 99, 10),
        row(20, 9, 99, 20),
    ];
    assert_eq!(pick(&table, &[id(10, 5)]), [10]);
    assert_eq!(pick(&table, &[id(99, 8), id(1, 0), id(0, 0)]), [0; 0]);
}

fn lost(table: &[Proc], known: &[Id]) -> Vec<i32> {
    let known = known.iter().map(|id| (*id, true)).collect();
    let found = orphans(table, &known, id(10, 5), 99);
    found.iter().map(|(p, _)| p.pid).collect()
}

#[test]
fn an_orphan_is_a_candidate_and_a_daemon_is_not() {
    let table = [
        row(1, 0, 0, 1),
        row(2, 1, 1, 2),
        row(99, 1, 1, 99),
        row(10, 5, 99, 10),
        // Left by a tool shell that led session 12 and ended. The second went to a subreaper.
        row(13, 8, 1, 12),
        row(14, 8, 2, 12),
        // Its child is found through it, not here.
        row(15, 9, 13, 12),
        // A daemon, its child, and an orphan in its session.
        row(20, 8, 1, 20),
        row(21, 9, 20, 20),
        row(22, 9, 1, 20),
        // Older than the pane.
        row(30, 4, 1, 12),
    ];
    assert_eq!(lost(&table, &[id(10, 5)]), [13, 14]);
    assert_eq!(lost(&table, &[id(10, 5), id(13, 8)]), [14]);
    assert_eq!(pick(&table, &[id(10, 5), id(13, 8)]), [10, 13, 15]);
    // A leader that was found alive is not a deliberate daemon.
    assert_eq!(lost(&table, &[id(10, 5), id(20, 8)]), [13, 14, 22]);
}

#[test]
fn an_app_opened_from_the_dock_is_not_a_candidate() {
    // An editor in session 1, with a terminal that `code .` gave the pane's environment. macOS does
    // not show pid 1, so the table has no leader for the editor.
    let table = [
        row(99, 1, 1, 99),
        row(10, 5, 99, 10),
        row(40, 8, 1, 1),
        row(41, 9, 40, 41),
    ];
    assert_eq!(lost(&table, &[id(10, 5)]), [0; 0]);
    // Root's, unless the tests run as root.
    // SAFETY: reads nothing.
    if unsafe { libc::geteuid() } != 0 {
        assert!(os::is_anothers(1));
    }
    assert!(!os::is_anothers(std::process::id() as i32));
}

#[test]
fn an_argument_is_not_taken_for_a_variable() {
    let env = |argc: i32, rest: &[u8]| -> Vec<String> {
        let block = [&argc.to_ne_bytes()[..], rest].concat();
        os::procargs_env(&block)
            .map(|env| {
                env.map(|e| String::from_utf8_lossy(e).into_owned())
                    .collect()
            })
            .unwrap_or_default()
    };
    let block = b"/bin/x\0\0\0\0x\0\0K=argument\0K=real\0B=K=no\0";
    assert_eq!(env(3, block), ["K=real", "B=K=no", ""]);
    // A protected program: the arguments and nothing after them.
    assert_eq!(env(2, b"/bin/x\0\0x\0abc\0"), [""]);
    assert!(env(9, block).is_empty());
    assert!(env(1, b"/bin/x").is_empty());
}

#[test]
fn a_finished_stop_does_not_look_again() {
    let tree = Tree::new(None, false, String::new());
    let tree = Tree {
        root: Some(id(10, 5)),
        ..Arc::into_inner(tree).unwrap()
    };
    // Nothing here is signalled: `left` only selects. Pid 12 led a session and has ended. Both
    // sessions are another pane's by now.
    let now = [row(11, 6, 1, 10), row(14, 60, 1, 10), row(15, 60, 1, 12)];
    let state = |finished, stale| State {
        seen: [id(10, 5), id(11, 6), id(12, 7)]
            .map(|id| (id, true))
            .into(),
        finished,
        stale,
        ..State::default()
    };
    assert!(tree.left(&mut state(true, false), Some(&now)).is_empty());
    assert!(tree.left(&mut state(true, false), None).is_empty());
    assert_eq!(
        tree.left(&mut state(false, true), Some(&now)),
        [id(11, 6)],
        "a survivor is stopped again, and the ended ones name nothing"
    );
}

#[test]
fn a_linux_stat_line_is_read_past_the_name() {
    let line = "42 (a) b (c) S 7 42 41 34816 42 4194304 1 0 0 0 1 2 3 4 20 0 1 0 987654 9 9";
    let proc = os::parse_stat(42, line).unwrap();
    assert_eq!(
        (proc.id, proc.parent, proc.session),
        (id(42, 987654), 7, 41)
    );
    assert!(os::parse_stat(42, &line.replace(" S ", " Z ")).is_none());
}

// ── real processes ──────────────────────────────────────────────────

/// What [`waits`] does when a pane runs this test binary.
const WAIT: &str = "KUBIQ_TEST_WAIT";
/// The shell words that run it. It is not a program macOS protects, so its environment is readable.
const HELPER: &str = r#""$HELPER" --exact pty::stop::tests::waits"#;

/// Not a test: the process the tests about orphans start. It ends by itself after a minute.
#[test]
fn waits() {
    let Ok(how) = std::env::var(WAIT) else {
        return;
    };
    std::fs::write("helper", std::process::id().to_string()).unwrap();
    if how == "with a child" {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "pty::stop::tests::waits"])
            .env(WAIT, "alone")
            .spawn()
            .unwrap();
        std::fs::write("child", child.id().to_string()).unwrap();
        let _ = child.wait();
        return;
    }
    thread::sleep(Duration::from_secs(60));
}

/// A pane with its threads, and a folder where its processes write what they are.
struct Pane {
    pty: Option<Pty>,
    tree: Arc<Tree>,
    reader: JoinHandle<()>,
    exit: Arc<OnceLock<i32>>,
    dir: tempfile::TempDir,
    found: Vec<Id>,
}

impl Pane {
    fn start(program: &str, args: &[&str]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().to_string_lossy().into_owned();
        let helper = std::env::current_exe().unwrap();
        // So zsh does not open its first-run questions.
        std::fs::write(dir.path().join(".zshrc"), "").unwrap();
        let program = Program {
            program: program.into(),
            args: args.iter().map(|a| a.to_string()).collect(),
            env: vec![
                ("HOME".into(), home.clone()),
                ("ZDOTDIR".into(), home),
                ("HELPER".into(), helper.to_string_lossy().into_owned()),
                (WAIT.into(), "alone".into()),
            ],
            ..Default::default()
        };
        let (pty, child) = spawn(&program, Some(dir.path()), 80, 24).unwrap();
        let pane_id = PaneId::generate();
        let reader = pty
            .forward_output(pane_id, Mailbox::nowhere(), false)
            .unwrap();
        let exit = Arc::new(OnceLock::new());
        reap_noting(&pty, pane_id, child, Mailbox::nowhere(), Some(exit.clone()));
        Self {
            tree: pty.tree.clone(),
            pty: Some(pty),
            reader,
            exit,
            dir,
            found: Vec::new(),
        }
    }

    fn file(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    /// The process that wrote its pid into `name`.
    fn process(&mut self, name: &str) -> Id {
        let file = self.file(name);
        let pid = until(|| std::fs::read_to_string(&file).ok()?.trim().parse().ok());
        let id = read(pid).expect("the process is alive").id;
        self.found.push(id);
        id
    }

    /// What `close` does, with a grace period of the test's own. Answers how long it took.
    fn close(&mut self, grace: Duration) -> Duration {
        self.tree.begin();
        let started = Instant::now();
        self.tree.stop(grace);
        let took = started.elapsed();
        self.pty.take();
        took
    }

    /// The reader ended, so its descriptor is closed.
    fn reader_ends(&self) {
        until(|| self.reader.is_finished().then_some(()));
    }
}

impl Drop for Pane {
    fn drop(&mut self) {
        for id in self.found.iter().chain(&self.tree.root) {
            signal(*id, Signal::Kill);
        }
    }
}

fn until<T>(mut ready: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + PATIENCE;
    loop {
        if let Some(value) = ready() {
            return value;
        }
        assert!(Instant::now() < deadline, "it never happened");
        thread::sleep(Duration::from_millis(10));
    }
}

fn alive(id: Id) -> bool {
    read(id.pid).is_some_and(|now| now.id == id)
}

#[test]
fn a_shells_background_jobs_stop_with_it() {
    for shell in ["/bin/bash", "/bin/zsh"] {
        if !std::path::Path::new(shell).exists() {
            continue;
        }
        let mut pane = Pane::start(shell, &[]);
        pane.pty
            .as_mut()
            .unwrap()
            .write(
                b"sleep 300 & echo $! > job\n\
                  nohup sleep 300 & echo $! > nohup\n\
                  sleep 300 & sleep 0.5; kill -STOP $! ; echo $! > stopped\n",
            )
            .unwrap();
        let jobs = [
            pane.process("job"),
            pane.process("nohup"),
            pane.process("stopped"),
        ];
        // Typed and not sent. A close must not run it.
        let half = pane.file("half");
        let typed = format!("echo > {}", half.display());
        pane.pty.as_mut().unwrap().write(typed.as_bytes()).unwrap();

        let grace = Duration::from_secs(8);
        let took = pane.close(grace);
        assert!(
            took < grace / 2,
            "{shell} waited for a late SIGHUP: {took:?}"
        );
        assert!(!jobs.iter().any(|job| alive(*job)), "{shell} left a job");
        assert!(!alive(pane.tree.root.unwrap()));
        pane.reader_ends();
        assert!(!half.exists(), "{shell} ran a half-typed command");
    }
}

#[test]
fn a_loop_typed_into_a_shell_stops_early() {
    // The shell starts a new command every time one ends, so it is never alone.
    if !std::path::Path::new("/bin/bash").exists() {
        return;
    }
    let mut pane = Pane::start("/bin/bash", &[]);
    let pty = pane.pty.as_mut().unwrap();
    pty.write(b"while true; do touch alive; sleep 0.05; done\n")
        .unwrap();
    let file = pane.file("alive");
    until(|| file.exists().then_some(()));
    let grace = Duration::from_secs(8);
    assert!(pane.close(grace) < grace / 2);
    assert!(!alive(pane.tree.root.unwrap()));
    pane.reader_ends();
}

#[test]
fn what_ignores_every_request_is_killed_after_the_grace() {
    let mut pane = Pane::start(
        "/bin/sh",
        &[
            "-c",
            "trap '' TERM HUP; echo $$ > pid; while :; do sleep 0.1; done",
        ],
    );
    let stubborn = pane.process("pid");
    let grace = Duration::from_millis(500);
    assert!(pane.close(grace) >= grace);
    assert!(!alive(stubborn));
    pane.reader_ends();
}

#[test]
fn what_handles_sigterm_has_the_grace_to_finish() {
    // It handles SIGTERM alone, so an early SIGHUP would end it in the middle of its cleanup.
    let mut pane = Pane::start(
        "/bin/sh",
        &[
            "-c",
            "trap 'sleep 0.5; echo saved > saved; exit 7' TERM; echo $$ > pid; \
             while :; do sleep 0.05; done",
        ],
    );
    let tidy = pane.process("pid");
    let grace = Duration::from_secs(6);
    assert!(pane.close(grace) < grace / 2);
    assert!(!alive(tidy));
    assert!(pane.file("saved").exists());
    assert_eq!(until(|| pane.exit.get().copied()), 7);
    pane.reader_ends();
}

#[test]
fn a_tool_with_a_session_of_its_own_stops_too() {
    // It holds the terminal and ignores the hang-up, which is what kept a reader and its
    // descriptor alive.
    let mut pane = Pane::start(
        "/bin/sh",
        &[
            "-c",
            "perl -e 'use POSIX; $SIG{HUP}=\"IGNORE\"; POSIX::setsid(); \
             open(F,\">tool\"); print F $$; close F; sleep 300' & wait",
        ],
    );
    let tool = pane.process("tool");
    assert_eq!(read(tool.pid).unwrap().session, tool.pid);
    pane.close(Duration::from_secs(2));
    assert!(!alive(tool));
    pane.reader_ends();
}

/// Run `command` in a shell that leads a session of its own, the way an agent runs a tool.
fn in_a_session(command: &str) -> String {
    format!(
        "perl -e 'use POSIX; POSIX::setsid(); exec @ARGV' /bin/sh -c '{command}'; \
         while :; do sleep 0.1; done"
    )
}

#[test]
fn the_orphan_of_a_dead_tool_shell_is_stopped() {
    let tool = in_a_session(&format!("{HELPER} >/dev/null 2>&1 & echo $! > server"));
    let mut pane = Pane::start("/bin/sh", &["-c", &tool]);
    let mut other = Pane::start("/bin/sh", &["-c", &tool]);
    let orphan = |pane: &mut Pane| {
        let server = pane.process("server");
        // `exec` gives the helper its environment a moment after the fork.
        until(|| os::has_env(server.pid, MARKER, &pane.tree.marker)?.then_some(()));
        let now = until(|| read(server.pid).filter(|now| now.parent == 1));
        assert!(now.session != server.pid && read(now.session).is_none());
        server
    };
    let (server, others) = (orphan(&mut pane), orphan(&mut other));

    pane.close(Duration::from_secs(4));
    assert!(!alive(server));
    assert!(alive(others), "another pane's server was stopped");
    other.close(Duration::from_secs(4));
    assert!(!alive(others));
}

#[test]
fn an_orphaned_shell_is_stopped_with_the_server_it_waits_for() {
    // macOS hides the environment of the shell, and the server is not an orphan.
    let tool = in_a_session(&format!(
        "({HELPER}; true) >/dev/null 2>&1 & echo $! > shell"
    ));
    let mut pane = Pane::start("/bin/sh", &["-c", &tool]);
    let shell = pane.process("shell");
    let server = pane.process("helper");
    until(|| read(shell.pid).filter(|now| now.parent == 1));
    assert_eq!(read(server.pid).unwrap().parent, shell.pid);
    pane.close(Duration::from_secs(4));
    assert!(!alive(shell) && !alive(server));
}

#[test]
fn a_daemon_that_leads_its_own_session_survives() {
    let daemon = format!(
        "(perl -e 'use POSIX; POSIX::setsid(); exec @ARGV' /usr/bin/env {WAIT}='with a child' \
         {HELPER} >/dev/null 2>&1 & echo $! > daemon); while :; do sleep 0.1; done"
    );
    let mut pane = Pane::start("/bin/sh", &["-c", &daemon]);
    let family = [pane.process("daemon"), pane.process("child")];
    for id in family {
        until(|| os::has_env(id.pid, MARKER, &pane.tree.marker)?.then_some(()));
    }
    let leader = read(family[0].pid).unwrap();
    assert_eq!((leader.parent, leader.session), (1, family[0].pid));

    pane.close(Duration::from_secs(4));
    assert!(family.iter().all(|id| alive(*id)));
}

#[test]
fn a_close_after_the_shell_exited_leaves_its_background_process() {
    let mut pane = Pane::start(
        "/bin/sh",
        &["-c", "trap '' HUP; sleep 300 & echo $! > server"],
    );
    let server = pane.process("server");
    until(|| pane.exit.get());
    let closed = Arc::new(AtomicBool::new(false));
    let after = closed.clone();
    let pty = pane.pty.take().unwrap();
    pty.close(move || after.store(true, Ordering::SeqCst));
    assert!(
        closed.load(Ordering::SeqCst),
        "there was nothing to wait for"
    );
    stop_now(vec![pane.tree.clone()]);
    thread::sleep(Duration::from_millis(300));
    assert!(alive(server));
    // macOS takes the terminal from what is left when its session leader ends. Linux does not.
    #[cfg(target_os = "macos")]
    pane.reader_ends();
}

#[test]
fn another_process_is_not_touched() {
    let mut other = std::process::Command::new("/bin/sleep")
        .arg("300")
        .spawn()
        .unwrap();
    let now = read(other.id() as i32).unwrap().id;
    let mut pane = Pane::start("/bin/sh", &["-c", "echo $$ > pid; sleep 300"]);
    pane.process("pid");
    pane.close(Duration::from_secs(2));
    // The pid with another start time is a recycled one.
    signal(id(now.pid, now.start + 1), Signal::Kill);
    thread::sleep(Duration::from_millis(100));
    let untouched = matches!(other.try_wait(), Ok(None));
    let _ = other.kill();
    let _ = other.wait();
    assert!(untouched);
}

#[test]
fn a_quit_covers_open_panes_and_unfinished_closes() {
    const STUBBORN: &str = "trap '' TERM HUP; echo $$ > pid; while :; do sleep 0.1; done";
    let mut open = Pane::start("/bin/sh", &["-c", STUBBORN]);
    let mut closing = Pane::start("/bin/sh", &["-c", STUBBORN]);
    let ids = [open.process("pid"), closing.process("pid")];
    let done = Arc::new(AtomicBool::new(false));
    let after = done.clone();
    let pty = closing.pty.take().unwrap();
    pty.close(move || after.store(true, Ordering::SeqCst));

    let started = Instant::now();
    stop_now(vec![open.tree.clone(), closing.tree.clone()]);
    assert!(started.elapsed() < Duration::from_millis(1500));
    assert!(!ids.iter().any(|id| alive(*id)));
    // The close that was under way finds nothing left and finishes.
    until(|| done.load(Ordering::SeqCst).then_some(()));
}

#[test]
fn a_stop_keeps_the_pseudo_terminal() {
    let mut pane = Pane::start("/bin/sh", &["-c", "echo $$ > pid; sleep 300"]);
    let child = pane.process("pid");
    pane.pty.as_mut().unwrap().stop();
    until(|| pane.exit.get());
    assert!(!alive(child));
    assert!(pane.pty.as_ref().unwrap().resize(100, 30).is_ok());
}
