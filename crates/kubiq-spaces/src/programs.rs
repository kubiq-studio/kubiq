//! The programs of `proc.spawn`: they run beside the script until they end or the runtime does.
//!
//! Each program has a thread that starts it, waits for it and is the only one that ends it, and two
//! threads that read its output. The output waits in a buffer with a limit. The script takes it from
//! there in batches, and at most one notice of a batch waits in the inbox of the instance.

use std::collections::{HashMap, VecDeque};
use std::io::Read;
use std::process::{Child, Command};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::powers::{self, CallError, Env};

/// Programs of one runtime that run at the same time.
pub const PROGRAMS_CAP: usize = 8;
/// The longest line. The rest of a longer one is not kept.
pub const LINE_CAP: usize = 16 << 10;
/// The output of one program that waits for the script.
pub const BUFFER_CAP: usize = 1 << 20;
/// What the script gets in one step.
pub const BATCH_BYTES: usize = 256 << 10;
pub const BATCH_LINES: usize = 2_000;
/// Output is joined for this long, so a fast program does not make a step for each line.
const JOIN: Duration = Duration::from_millis(16);
/// A program with a full buffer waits this long for the script. Then its oldest lines are dropped.
const ROOM_WAIT: Duration = Duration::from_millis(500);
/// Between the polite signal of `kill()` and the one that nothing survives.
const KILL_GRACE: Duration = Duration::from_secs(2);
/// A child in a session of its own can hold the output open after the program ended.
const LAST_OUTPUT: Duration = Duration::from_millis(500);
/// How often a thread looks if its program has ended.
const LOOK: Duration = Duration::from_millis(50);
/// Beside the text of a line, for the byte rate and the buffer: its place in the message.
const LINE_COST: usize = 32;

struct Line {
    text: String,
    err: bool,
}

#[derive(Default)]
struct Buffer {
    lines: VecDeque<Line>,
    bytes: usize,
    /// Lines that were dropped since the last batch.
    dropped: u64,
    /// A notice is on its way to the script, or in its inbox.
    told: bool,
    /// Pipes that are still open.
    open: u8,
    /// The script asked for the end.
    kill: bool,
    /// Nobody wants the output any more. The program ends at once.
    gone: bool,
}

#[derive(Default)]
struct Running {
    buffer: Mutex<Buffer>,
    /// Something in the buffer changed: output, room, or an end that is wanted.
    changed: Condvar,
    /// The program of the row and the id of its process, once it runs. For the numbers of the host.
    who: Mutex<Option<(String, u32)>>,
}

impl Running {
    /// Take one line of the program. This waits for room for a short time only, so a slow script
    /// slows the program down and never stops it.
    fn push(&self, line: Line) -> bool {
        let cost = line.text.len() + LINE_COST;
        let buffer = self.buffer.lock().unwrap();
        let (mut buffer, _) = self
            .changed
            .wait_timeout_while(buffer, ROOM_WAIT, |b| {
                b.bytes + cost > BUFFER_CAP && !b.gone && !b.kill
            })
            .unwrap();
        if buffer.gone {
            return false;
        }
        while buffer.bytes + cost > BUFFER_CAP
            && let Some(old) = buffer.lines.pop_front()
        {
            buffer.bytes -= old.text.len() + LINE_COST;
            buffer.dropped += 1;
        }
        buffer.bytes += cost;
        buffer.lines.push_back(line);
        self.changed.notify_all();
        true
    }

    /// Read one pipe to its end.
    fn read(&self, mut pipe: impl Read, err: bool) {
        let mut lines = Lines::default();
        let mut buf = [0u8; 8192];
        loop {
            let n = match pipe.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            };
            if !lines.feed(&buf[..n], |text| self.push(Line { text, err })) {
                return self.closed();
            }
        }
        if let Some(text) = lines.end() {
            self.push(Line { text, err });
        }
        self.closed();
    }

    fn closed(&self) {
        self.buffer.lock().unwrap().open -= 1;
        self.changed.notify_all();
    }
}

/// Bytes to lines. A line has a limit, and a line without an end is one at the end of the output.
#[derive(Default)]
struct Lines {
    line: Vec<u8>,
    cut: bool,
}

impl Lines {
    fn feed(&mut self, mut bytes: &[u8], mut line: impl FnMut(String) -> bool) -> bool {
        while let Some(at) = bytes.iter().position(|b| *b == b'\n') {
            self.keep(&bytes[..at]);
            bytes = &bytes[at + 1..];
            let text = self.take();
            if !line(text) {
                return false;
            }
        }
        self.keep(bytes);
        true
    }

    fn keep(&mut self, bytes: &[u8]) {
        let room = LINE_CAP - self.line.len();
        self.line.extend_from_slice(&bytes[..bytes.len().min(room)]);
        self.cut |= bytes.len() > room;
    }

    fn take(&mut self) -> String {
        let mut line = std::mem::take(&mut self.line);
        if line.last() == Some(&b'\r') {
            line.pop();
        }
        let mut text = String::from_utf8_lossy(&line).into_owned();
        if std::mem::take(&mut self.cut) {
            text.push_str(" … [cut]");
        }
        text
    }

    fn end(&mut self) -> Option<String> {
        (!self.line.is_empty()).then(|| self.take())
    }
}

/// Every program that one runtime started. When it goes, they end.
#[derive(Default)]
pub struct Programs(Arc<Mutex<HashMap<u64, Arc<Running>>>>);

/// Says to the loop of the instance that the program `id` has output.
pub type Notice = Arc<dyn Fn(u64) + Send + Sync>;
/// Checks a call and gives the program that it may start.
pub(crate) type Prepare = fn(&Env, &Value) -> Result<Ready, CallError>;
/// Takes the end of the program, once.
pub type End = Box<dyn FnOnce(Result<Value, CallError>) + Send>;

/// A program that passed every check, with its environment.
pub(crate) struct Ready {
    /// The name of its row in the manifest.
    pub name: String,
    pub program: String,
    pub command: Command,
}

impl Programs {
    pub(crate) fn spawn(
        &self,
        id: u64,
        env: Arc<Env>,
        args: Value,
        prepare: Prepare,
        notice: Notice,
        end: End,
    ) {
        let running = Arc::new(Running::default());
        {
            let mut all = self.0.lock().unwrap();
            if all.len() >= PROGRAMS_CAP {
                drop(all);
                return end(Err(CallError::fail(format!(
                    "proc: {PROGRAMS_CAP} programs run. Stop one before you start another."
                ))));
            }
            all.insert(id, running.clone());
        }
        let table = self.0.clone();
        // The thread takes `end`. The slot keeps it when the system has no thread to give.
        let slot = Arc::new(Mutex::new(Some(end)));
        let ours = slot.clone();
        let spawned = std::thread::Builder::new()
            .name("space-program".into())
            .spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    prepare(&env, &args).and_then(|ready| supervise(&running, id, ready, &notice))
                }))
                .unwrap_or_else(|_| Err(CallError::fail("The call failed inside the host.")));
                running.buffer.lock().unwrap().gone = true;
                running.changed.notify_all();
                table.lock().unwrap().remove(&id);
                if let Some(end) = ours.lock().unwrap().take() {
                    end(result);
                }
            });
        if spawned.is_err() {
            self.0.lock().unwrap().remove(&id);
            if let Some(end) = slot.lock().unwrap().take() {
                end(Err(CallError::fail(
                    "The host cannot start a worker thread.",
                )));
            }
        }
    }

    /// The next batch for the script, and its bytes. `None` when there is nothing.
    pub fn take(&self, id: u64) -> Option<(Value, usize)> {
        let running = self.0.lock().unwrap().get(&id).cloned()?;
        let mut buffer = running.buffer.lock().unwrap();
        buffer.told = false;
        let mut lines = Vec::new();
        let mut bytes = 0;
        while lines.len() < BATCH_LINES
            && let Some(line) = buffer.lines.front()
        {
            let cost = line.text.len() + LINE_COST;
            if bytes > 0 && bytes + cost > BATCH_BYTES {
                break;
            }
            bytes += cost;
            buffer.bytes -= cost;
            if let Some(Line { text, err }) = buffer.lines.pop_front() {
                lines.push(json!({"text": text, "stream": if err { "stderr" } else { "stdout" }}));
            }
        }
        let dropped = std::mem::take(&mut buffer.dropped);
        drop(buffer);
        running.changed.notify_all();
        (!lines.is_empty()).then(|| (json!({"id": id, "lines": lines, "dropped": dropped}), bytes))
    }

    /// The programs that run, with the processor time and the memory that the system gives.
    pub fn list(&self) -> Vec<crate::proto::ProgramStats> {
        let all = self.0.lock().unwrap();
        let mut list: Vec<_> = all
            .values()
            .filter_map(|running| running.who.lock().unwrap().clone())
            .map(|(name, pid)| crate::proto::ProgramStats {
                name,
                pid: Some(pid),
                cpu_ms: crate::process::cpu_of(pid).map(|d| d.as_millis() as u64),
                rss: crate::process::rss_of(pid),
            })
            .collect();
        list.sort_by_key(|p| p.pid);
        list
    }

    pub fn kill(&self, id: u64) {
        if let Some(running) = self.0.lock().unwrap().get(&id) {
            running.buffer.lock().unwrap().kill = true;
            running.changed.notify_all();
        }
    }

    /// End every program now. Nobody takes their output any more.
    pub fn stop(&self) {
        for running in self.0.lock().unwrap().values() {
            running.buffer.lock().unwrap().gone = true;
            running.changed.notify_all();
        }
    }
}

impl Drop for Programs {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The status of a program that has ended, or `None` while it runs. A child of the program may
/// still run, so its group gets the hard signal here, before the system forgets the program:
/// until then the id of the group is its own, and after that it can name a stranger.
pub(crate) fn reap(child: &mut Child) -> std::io::Result<Option<std::process::ExitStatus>> {
    #[cfg(unix)]
    {
        // SAFETY: zero is a valid value of this plain structure.
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        let how = libc::WEXITED | libc::WNOHANG | libc::WNOWAIT;
        // SAFETY: `info` is a valid place for the answer. `WNOWAIT` leaves the child as it is.
        let seen = unsafe { libc::waitid(libc::P_PID, child.id() as libc::id_t, &mut info, how) };
        // SAFETY: `waitid` filled `info`, or left the zeros.
        if seen == 0 && unsafe { info.si_pid() } == 0 {
            return Ok(None);
        }
        if seen == 0 {
            // SAFETY: the call takes two numbers. Nobody has waited for the child yet.
            unsafe { libc::killpg(child.id() as libc::pid_t, libc::SIGKILL) };
            return child.wait().map(Some);
        }
    }
    child.try_wait()
}

/// Signal the program and every child in its group.
fn signal(child: &mut Child, hard: bool) {
    #[cfg(unix)]
    // SAFETY: the call takes two numbers. Every caller has a child that nobody has waited for.
    unsafe {
        let how = if hard { libc::SIGKILL } else { libc::SIGTERM };
        libc::killpg(child.id() as libc::pid_t, how);
    }
    if hard || cfg!(not(unix)) {
        let _ = child.kill();
    }
}

/// Start the program and stay with it to its end.
fn supervise(
    running: &Arc<Running>,
    id: u64,
    ready: Ready,
    notice: &Notice,
) -> Result<Value, CallError> {
    let Ready {
        name,
        program,
        mut command,
    } = ready;
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt;
        let parent = std::process::id();
        // SAFETY: only calls that are safe between `fork` and `exec`.
        unsafe {
            // The signal comes when this thread ends, and it lives as long as the program. So a
            // host that is killed takes the program with it.
            command.pre_exec(move || {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
                if libc::getppid() as u32 != parent {
                    libc::_exit(1);
                }
                Ok(())
            });
        }
    }
    if running.buffer.lock().unwrap().gone {
        return Err(CallError::fail("The space closed."));
    }
    let mut child = command
        .spawn()
        .map_err(|e| powers::proc_start_error(&program, e))?;
    running.buffer.lock().unwrap().open = 2;
    *running.who.lock().unwrap() = Some((program, child.id()));
    let mut readers = true;
    for (err, pipe) in [
        (
            false,
            child
                .stdout
                .take()
                .map(|p| Box::new(p) as Box<dyn Read + Send>),
        ),
        (
            true,
            child
                .stderr
                .take()
                .map(|p| Box::new(p) as Box<dyn Read + Send>),
        ),
    ] {
        let ours = running.clone();
        let spawned = std::thread::Builder::new()
            .name("space-output".into())
            .spawn(move || match pipe {
                Some(pipe) => ours.read(pipe, err),
                None => ours.closed(),
            });
        readers &= spawned.is_ok();
    }
    if !readers {
        signal(&mut child, true);
        let _ = child.wait();
        return Err(CallError::fail("The host cannot start a worker thread."));
    }

    // Until the program ends: tell the script about output, and end the program when that is asked.
    let mut asked: Option<Instant> = None;
    let mut hard = false;
    let status = loop {
        match reap(&mut child) {
            Ok(Some(status)) => break status,
            Ok(None) => {}
            Err(e) => {
                signal(&mut child, true);
                return Err(CallError::fail(format!("proc: `{name}`: {e}")));
            }
        }
        let (gone, kill) = {
            let buffer = running.buffer.lock().unwrap();
            (buffer.gone, buffer.kill)
        };
        if (gone || asked.is_some_and(|t| t.elapsed() >= KILL_GRACE)) && !hard {
            hard = true;
            signal(&mut child, true);
        } else if kill && asked.is_none() {
            asked = Some(Instant::now());
            signal(&mut child, false);
        }
        let (asked, hard) = (asked.is_some(), hard);
        tell(running, id, notice, |b| b.kill && !asked || b.gone && !hard);
    };
    // The rest of the output, in the order it came, before the end.
    let last = Instant::now() + LAST_OUTPUT;
    loop {
        let buffer = running.buffer.lock().unwrap();
        let read = buffer.open == 0 || Instant::now() >= last;
        if buffer.gone || read && buffer.lines.is_empty() {
            break;
        }
        drop(buffer);
        tell(running, id, notice, |b| {
            b.gone || b.open == 0 && b.lines.is_empty()
        });
    }
    Ok(json!({"code": status.code().unwrap_or(-1), "killed": asked.is_some()}))
}

/// Wait for a short time until there is output and no notice is on its way, and send one then.
/// `stop` ends the wait before that.
fn tell(running: &Running, id: u64, notice: &Notice, stop: impl Fn(&Buffer) -> bool) {
    let buffer = running.buffer.lock().unwrap();
    let (buffer, _) = running
        .changed
        .wait_timeout_while(buffer, LOOK, |b| (b.lines.is_empty() || b.told) && !stop(b))
        .unwrap();
    if buffer.lines.is_empty() || buffer.told || buffer.gone {
        return;
    }
    drop(buffer);
    std::thread::sleep(JOIN);
    running.buffer.lock().unwrap().told = true;
    notice(id);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_become_lines_with_a_limit() {
        let mut lines = Lines::default();
        let mut out = Vec::new();
        let mut feed = |bytes: &[u8]| {
            assert!(lines.feed(bytes, |l| {
                out.push(l);
                true
            }));
        };
        feed(b"one\r\ntw");
        feed(b"o\n\n");
        feed(&vec![b'x'; LINE_CAP + 5]);
        feed(b"more\nend");
        assert_eq!(out[..3], ["one", "two", ""]);
        assert_eq!(out[3].len(), LINE_CAP + " … [cut]".len());
        assert_eq!(lines.end().as_deref(), Some("end"));
        assert_eq!(lines.end(), None);
    }

    #[test]
    fn a_full_buffer_drops_its_oldest_lines_and_says_so() {
        let running = Arc::new(Running::default());
        let text = |c: char| String::from(c).repeat(LINE_CAP);
        let fits = BUFFER_CAP / (LINE_CAP + LINE_COST);
        for _ in 0..fits {
            running.push(Line {
                text: text('a'),
                err: false,
            });
        }
        let began = Instant::now();
        running.push(Line {
            text: text('b'),
            err: true,
        });
        assert!(began.elapsed() >= ROOM_WAIT);
        let buffer = running.buffer.lock().unwrap();
        assert_eq!((buffer.lines.len(), buffer.dropped), (fits, 1));
        assert!(buffer.bytes <= BUFFER_CAP);
    }
}
