//! One headless Chromium, driven over its debugging pipe.
//!
//! `--remote-debugging-pipe` reads commands on descriptor 3 and writes answers on 4, JSON with a
//! NUL after each message. A debugging port would let every program of the machine drive the
//! browser. A pipe also ends with this process, and the browser quits when it ends.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

/// A path in here is used and nothing else is tried.
pub const BROWSER_ENV: &str = "KUBIQ_CHROMIUM";
const NAMES: [&str; 6] = [
    "chromium",
    "chromium-browser",
    "google-chrome-stable",
    "google-chrome",
    "chrome",
    "microsoft-edge",
];
const PLACES: [&str; 3] = [
    "/opt/pw-browsers/chromium",
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
    "/Applications/Chromium.app/Contents/MacOS/Chromium",
];
const PROFILE: &str = "spaces-chromium-";
const START_TIMEOUT: Duration = Duration::from_secs(30);
const CALL_TIMEOUT: Duration = Duration::from_secs(15);

/// What a session hears.
pub enum Signal<'a> {
    Event {
        method: String,
        params: Value,
    },
    /// A message of a domain in `COUNTED`, as it came.
    Counted(&'a [u8]),
    /// The browser is gone.
    Gone,
}

type Hear = Arc<dyn Fn(&Browser, Signal<'_>) + Send + Sync>;
/// Runs on the thread that reads the pipe, so it must not wait. It is dropped when no answer comes.
type Answer = Box<dyn FnOnce(Result<Value, String>) + Send>;

/// How a message starts that somebody only counts. A page can cause thousands of them, so they are
/// not taken apart here.
const COUNTED: [&[u8]; 2] = [b"{\"method\":\"Network.", b"{\"method\":\"Audits."];

/// The session of a message, which stands at its end. Text of a page cannot look like it, because
/// a quote inside a string has a backslash.
fn session_of(message: &[u8]) -> Option<&str> {
    let rest = message.strip_suffix(b"\"}")?;
    let at = rest.iter().rposition(|b| *b == b'"')?;
    rest[..at]
        .ends_with(b",\"sessionId\":")
        .then(|| std::str::from_utf8(&rest[at + 1..]).ok())?
}

pub struct Browser {
    out: Mutex<File>,
    next: AtomicU64,
    pending: Mutex<HashMap<u64, Answer>>,
    sessions: Mutex<HashMap<String, Hear>>,
    /// The process, until it is reaped. The number means nothing after that.
    child: Mutex<Option<Child>>,
    dead: AtomicBool,
    watcher: Mutex<Option<JoinHandle<()>>>,
}

/// The browser to start, or why there is none.
pub fn find() -> Result<PathBuf, String> {
    if let Some(path) = std::env::var_os(BROWSER_ENV).filter(|p| !p.is_empty()) {
        let path = PathBuf::from(path);
        return if path.is_file() {
            Ok(path)
        } else {
            Err(format!(
                "{BROWSER_ENV} names {}, and that is not a file.",
                path.display()
            ))
        };
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .flat_map(|dir| NAMES.map(|name| dir.join(name)))
        .chain(PLACES.map(PathBuf::from))
        .find(|p| p.is_file())
        .ok_or_else(|| {
            format!("No Chromium was found. Install one, or set {BROWSER_ENV} to its path.")
        })
}

fn pipe() -> std::io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [0; 2];
    // SAFETY: `pipe` fills two descriptors that nothing else owns.
    unsafe {
        if libc::pipe(fds.as_mut_ptr()) != 0 {
            return Err(std::io::Error::last_os_error());
        }
        for fd in &mut fds {
            // Away from 3 and 4, so the copies in the child cannot land on each other.
            let high = libc::fcntl(*fd, libc::F_DUPFD_CLOEXEC, 10);
            if high < 0 {
                return Err(std::io::Error::last_os_error());
            }
            libc::close(*fd);
            *fd = high;
        }
        Ok((OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])))
    }
}

/// Remove the profiles of hosts that were killed before they could.
fn sweep(temp: &Path) {
    for entry in std::fs::read_dir(temp).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let owner = name
            .to_str()
            .and_then(|n| n.strip_prefix(PROFILE)?.split('-').next()?.parse().ok());
        // SAFETY: signal 0 only asks if the process exists.
        if owner.is_some_and(|pid: i32| {
            pid > 0
                && unsafe { libc::kill(pid, 0) } != 0
                && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
        }) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

fn profile() -> std::io::Result<PathBuf> {
    use std::os::unix::fs::DirBuilderExt;
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let temp = std::env::temp_dir();
    sweep(&temp);
    let dir = temp.join(format!(
        "{PROFILE}{}-{}-{}",
        std::process::id(),
        COUNT.fetch_add(1, Ordering::Relaxed),
        &super::origin::secret()[..8]
    ));
    // `create` fails when the name exists, so nobody can put a link there first.
    std::fs::DirBuilder::new().mode(0o700).create(&dir)?;
    Ok(dir)
}

/// What a browser with `webgl` starts with: the graphics card, or the processor when there is none.
/// Chromium calls its renderer for the processor unsafe, because it compiles what a page writes. So the
/// user allows it together with the card.
const WEBGL: &[&str] = &[
    "--enable-unsafe-swiftshader",
    // Without these, a headless Chromium on Linux does not look for a card.
    #[cfg(target_os = "linux")]
    "--use-angle=vulkan",
    #[cfg(target_os = "linux")]
    "--enable-features=Vulkan",
    #[cfg(target_os = "linux")]
    "--disable-vulkan-surface",
];

fn command(
    binary: &Path,
    profile: &Path,
    webgl: bool,
    read: &OwnedFd,
    write: &OwnedFd,
) -> Command {
    let mut command = Command::new(binary);
    command
        .args([
            "--headless",
            "--remote-debugging-pipe",
            "--no-startup-window",
            "--no-first-run",
            "--no-default-browser-check",
            // No request of the browser's own.
            "--disable-background-networking",
            "--disable-component-update",
            "--disable-default-apps",
            "--disable-domain-reliability",
            "--disable-extensions",
            "--disable-sync",
            "--metrics-recording-only",
            "--no-pings",
            // A context of a page has its own setting. This one is for the browser itself, which
            // has no reason to speak to anybody.
            "--proxy-server=http://127.0.0.1:1",
            "--proxy-bypass-list=<-loopback>",
            "--dns-prefetch-disable",
            // WebRTC does not follow `connect-src`. Without UDP it has no way out.
            "--webrtc-ip-handling-policy=disable_non_proxied_udp",
            "--force-webrtc-ip-handling-policy=disable_non_proxied_udp",
            // Every page is drawn, also when another one was drawn last.
            "--disable-backgrounding-occluded-windows",
            "--disable-renderer-backgrounding",
            "--disable-background-timer-throttling",
            "--force-color-profile=srgb",
            "--mute-audio",
            "--password-store=basic",
            "--use-mock-keychain",
        ])
        .args(if webgl { WEBGL } else { &["--disable-gpu"] })
        .arg(format!("--user-data-dir={}", profile.display()))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        // Its own group, so one signal ends every process it started.
        .process_group(0);
    // The browser puts a socket in a folder of its own there, and a killed browser leaves it. The
    // path of a socket is short on macOS, where the temporary folder has a long one already.
    #[cfg(target_os = "linux")]
    command.env("TMPDIR", profile);
    // SAFETY: `geteuid` has no conditions.
    if unsafe { libc::geteuid() } == 0 {
        // Chromium does not start its sandbox for root. For every other user it stays on.
        command.arg("--no-sandbox");
    }
    let (read, write) = (read.as_raw_fd(), write.as_raw_fd());
    let parent = std::process::id();
    // SAFETY: only calls that are safe between `fork` and `exec`.
    unsafe {
        command.pre_exec(move || {
            #[cfg(target_os = "linux")]
            {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
                if libc::getppid() as u32 != parent {
                    libc::_exit(1);
                }
            }
            let _ = parent;
            if libc::dup2(read, 3) < 0 || libc::dup2(write, 4) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    command
}

impl Browser {
    pub fn launch(binary: &Path, webgl: bool) -> Result<Arc<Browser>, String> {
        let fail =
            |e: std::io::Error| format!("The browser {} did not start: {e}", binary.display());
        if !binary.is_file() {
            return Err(format!("There is no browser at {}.", binary.display()));
        }
        let profile = profile().map_err(fail)?;
        let started = Browser::start(binary, &profile, webgl);
        let browser = started.map_err(|e| {
            let _ = std::fs::remove_dir_all(&profile);
            fail(e)
        })?;
        match browser.call_within(None, "Browser.getVersion", json!({}), START_TIMEOUT) {
            Ok(_) => {
                // A window that a page opens in spite of its policy is closed at once.
                browser.post(None, "Target.setDiscoverTargets", json!({"discover": true}));
                Ok(browser)
            }
            Err(e) => {
                browser.stop();
                Err(format!(
                    "The browser {} did not start: {e}",
                    binary.display()
                ))
            }
        }
    }

    fn start(binary: &Path, profile: &Path, webgl: bool) -> std::io::Result<Arc<Browser>> {
        let (their_in, our_out) = pipe()?;
        let (our_in, their_out) = pipe()?;
        let mut command = command(binary, profile, webgl, &their_in, &their_out);
        let (tell, told) = flume::bounded(1);
        let (give, given) = flume::bounded::<Arc<Browser>>(1);
        let profile = profile.to_path_buf();
        // The kernel's parent-death signal follows the thread that forks. This one lives as long
        // as the browser: it starts it, reads it, and reaps it.
        let watcher = std::thread::Builder::new()
            .name("spaces-chromium".into())
            .spawn(move || {
                let child = command.spawn();
                drop((command, their_in, their_out));
                if tell.send(child).is_err() {
                    return;
                }
                if let Ok(browser) = given.recv() {
                    browser.read(File::from(our_in));
                    browser.end(&profile);
                }
            })?;
        let child = told
            .recv()
            .map_err(|_| std::io::Error::other("its thread ended"))??;
        let browser = Arc::new(Browser {
            out: Mutex::new(File::from(our_out)),
            next: AtomicU64::new(1),
            pending: Mutex::default(),
            sessions: Mutex::default(),
            child: Mutex::new(Some(child)),
            dead: AtomicBool::new(false),
            watcher: Mutex::new(Some(watcher)),
        });
        let _ = give.send(browser.clone());
        Ok(browser)
    }

    fn read(&self, pipe: File) {
        let mut pipe = BufReader::with_capacity(1 << 20, pipe);
        let mut bytes = Vec::new();
        loop {
            bytes.clear();
            match pipe.read_until(0, &mut bytes) {
                Ok(0) | Err(_) => return,
                Ok(_) => {}
            }
            if bytes.last() == Some(&0) {
                bytes.pop();
            }
            if COUNTED.iter().any(|start| bytes.starts_with(start)) {
                let session = session_of(&bytes);
                let hear = session.and_then(|s| self.sessions.lock().unwrap().get(s).cloned());
                if let Some(hear) = hear {
                    hear(self, Signal::Counted(&bytes));
                }
                continue;
            }
            let Ok(mut message) = serde_json::from_slice::<Value>(&bytes) else {
                continue;
            };
            if let Some(id) = message["id"].as_u64() {
                let answer = self.pending.lock().unwrap().remove(&id);
                if let Some(answer) = answer {
                    answer(match message.get("error") {
                        Some(e) => Err(e["message"].as_str().unwrap_or("an error").to_string()),
                        None => Ok(message["result"].take()),
                    });
                }
                continue;
            }
            let method = message["method"].as_str().unwrap_or_default().to_string();
            let params = message["params"].take();
            if let Some(session) = message["sessionId"].as_str() {
                let hear = self.sessions.lock().unwrap().get(session).cloned();
                if let Some(hear) = hear {
                    hear(self, Signal::Event { method, params });
                }
            } else if method == "Target.targetCreated" {
                let info = &params["targetInfo"];
                if info["type"] == "page" && info["openerId"].is_string() {
                    let target = json!({"targetId": info["targetId"]});
                    self.post(None, "Target.closeTarget", target);
                }
            }
        }
    }

    /// The pipe has ended. End what is left, and tell everyone who waits.
    fn end(&self, profile: &Path) {
        self.dead.store(true, Ordering::Relaxed);
        self.kill();
        if let Some(mut child) = self.child.lock().unwrap().take() {
            let _ = child.wait();
        }
        self.pending.lock().unwrap().clear();
        let sessions: Vec<Hear> = self
            .sessions
            .lock()
            .unwrap()
            .drain()
            .map(|(_, h)| h)
            .collect();
        for hear in sessions {
            hear(self, Signal::Gone);
        }
        // The helpers of the browser may still write for a moment.
        for _ in 0..40 {
            if std::fs::remove_dir_all(profile).is_ok() || !profile.exists() {
                return;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    fn kill(&self) {
        if let Some(child) = self.child.lock().unwrap().as_ref() {
            // SAFETY: the child is not reaped, so its number is still its own. It leads its group.
            unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) };
        }
    }

    pub fn alive(&self) -> bool {
        !self.dead.load(Ordering::Relaxed)
    }

    pub fn pid(&self) -> Option<u32> {
        self.child.lock().unwrap().as_ref().map(Child::id)
    }

    /// Kill the browser and wait until it is gone and its profile is removed.
    pub fn stop(&self) {
        self.dead.store(true, Ordering::Relaxed);
        self.kill();
        let watcher = self.watcher.lock().unwrap().take();
        if let Some(watcher) = watcher
            && watcher.thread().id() != std::thread::current().id()
        {
            let _ = watcher.join();
        }
    }

    pub fn hear(&self, session: &str, hear: Hear) {
        self.sessions.lock().unwrap().insert(session.into(), hear);
    }

    pub fn forget(&self, session: &str) {
        self.sessions.lock().unwrap().remove(session);
    }

    fn write(&self, id: u64, session: Option<&str>, method: &str, params: Value) -> bool {
        let mut message = json!({"id": id, "method": method, "params": params});
        if let Some(session) = session {
            message["sessionId"] = json!(session);
        }
        let mut bytes = message.to_string().into_bytes();
        bytes.push(0);
        self.alive() && self.out.lock().unwrap().write_all(&bytes).is_ok()
    }

    /// Send a command and do not wait for its answer.
    pub fn post(&self, session: Option<&str>, method: &str, params: Value) {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        self.write(id, session, method, params);
    }

    /// Send a command and go on. `answer` runs when the browser has answered.
    pub fn ask(
        &self,
        session: Option<&str>,
        method: &str,
        params: Value,
        answer: impl FnOnce(Result<Value, String>) + Send + 'static,
    ) {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        self.pending.lock().unwrap().insert(id, Box::new(answer));
        // `end` clears the waiting answers after it sets `dead`. This check closes the gap.
        if !self.write(id, session, method, params) || !self.alive() {
            self.pending.lock().unwrap().remove(&id);
        }
    }

    pub fn call(
        &self,
        session: Option<&str>,
        method: &str,
        params: Value,
    ) -> Result<Value, String> {
        self.call_within(session, method, params, CALL_TIMEOUT)
    }

    pub fn call_within(
        &self,
        session: Option<&str>,
        method: &str,
        params: Value,
        limit: Duration,
    ) -> Result<Value, String> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = flume::bounded(1);
        let answer = Box::new(move |result| {
            let _ = tx.send(result);
        });
        self.pending.lock().unwrap().insert(id, answer);
        let until = Instant::now() + limit;
        let sent = self.write(id, session, method, params);
        // `end` clears the waiting calls after it sets `dead`. This check closes the gap.
        let result = if !sent || !self.alive() {
            Err("the browser ended".to_string())
        } else {
            match rx.recv_deadline(until) {
                Ok(result) => result,
                Err(flume::RecvTimeoutError::Timeout) => {
                    Err(format!("no answer in {} s", limit.as_secs()))
                }
                Err(flume::RecvTimeoutError::Disconnected) => Err("the browser ended".into()),
            }
        };
        self.pending.lock().unwrap().remove(&id);
        result.map_err(|e| format!("{method}: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_session_stands_at_the_end() {
        let of = |text: &str| session_of(text.as_bytes()).map(String::from);
        let start = r#"{"method":"Network.x","params":{"url":"a"#;
        assert_eq!(
            of(&format!(r#"{start}"}},"sessionId":"AB12"}}"#)),
            Some("AB12".into())
        );
        assert_eq!(of(&format!(r#"{start}"}}}}"#)), None);
        // What a page writes into an address stays inside its string.
        assert_eq!(of(&format!(r#"{start},\"sessionId\":\"AB12\""}}}}"#)), None);
    }
}
