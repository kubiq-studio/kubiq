//! HTTP publish: a project folder served over HTTP by a static file server.
//!
//! **A small server of its own, on `std::net`.** `tiny_http` was the first choice and is unfit
//! here: it reads header lines without a bound, keeps a thread for each idle connection, and can
//! block its accept thread so a stop never frees the port. This server answers exactly what a
//! static site needs and nothing more:
//!
//! - One accept thread per publish, on a non-blocking listener that it polls every
//!   [`ACCEPT_POLL`]. A stop sets a flag; the thread sees it, returns, and drops the listener,
//!   so the port is free within one poll. The coordinator never joins anything.
//! - At most [`MAX_CONNECTIONS`] connections at a time, each on a thread of its own. A connection
//!   past the cap gets a short 503, written without blocking, and is closed at once.
//! - Every socket has a read timeout ([`READ_TIMEOUT`]) and a write timeout ([`WRITE_TIMEOUT`]),
//!   so a client that stops talking or stops reading frees its slot.
//! - The request line and the headers together are at most [`MAX_HEAD`] bytes and
//!   [`MAX_HEADERS`] lines; past that is a 431.
//! - One request per connection, answered with `Connection: close`. No keep-alive, so nothing
//!   lingers after a stop.
//! - An accept error is retried with a backoff (a full descriptor table, an aborted handshake).
//!   A listener that stays broken for [`DEAD_AFTER`] ends the publish, and the thread says
//!   `PublishStopped` to every window itself.
//!
//! **Runtime only.** Nothing here is written to disk. A host that restarts has no publishes.
//!
//! **A publish follows its folder** ([`Publishes::follow_edit`]). A rename or a move inside the
//! project, of the folder or of one above it, swaps the server's root in place and keeps the id,
//! the port and the URL. A delete stops it. A folder that vanishes any other way stops it on the
//! next request, or at the accept thread's check every [`LIVENESS_EVERY`].
//!
//! **The `Host` header is checked first** ([`host_allowed`]), because the port is predictable and
//! DNS rebinding would otherwise let a web page read the folder. A loopback bind accepts only
//! `127.0.0.1`, `localhost`, `[::1]` and the bind's own literal; any other bind accepts a literal
//! IP only. The port must match. Anything else is a 403 that tells the user to use an IP address.
//!
//! **What a request gets.** Only `GET` and `HEAD` are answered; anything else is a 405. The request
//! path is percent-decoded and resolved under the published folder by [`resolve_request`]:
//!
//! - A segment that [`refused`] names is a 403: `..`, a separator or a drive in disguise, a dot
//!   file (except `.well-known`), a Windows device name, or a likely secret (a key, a certificate
//!   store, a password database, a credentials or secrets file).
//! - The joined path is canonicalised and must still be inside the canonical folder, and every
//!   component below the folder passes the same rule, so a symlink that leads out, or to `.git`,
//!   is a 403 too. After the file is opened, the handle is checked to still be that file.
//! - A folder named without a trailing slash is a 301 to the same path with one, query kept. A
//!   folder serves its `index.html`, or a 404 when it has none. No listing is ever generated.
//! - In SPA mode, a path that is not found **and whose last segment has no extension** serves the
//!   fallback file. A missing `app.js` stays a 404, so a broken asset is not hidden behind the
//!   page.
//! - `/favicon.ico` that the folder does not have serves Kubiq's own icon.
//!
//! Every answer carries `Cache-Control: no-cache` (the folder is a working tree that changes
//! under the server), `X-Content-Type-Options: nosniff` and
//! `Cross-Origin-Resource-Policy: same-site`. A refusal carries a one-line plain text body.
//!
//! **Windows.** The path rules are Windows' on every platform. A wildcard bind does not set
//! `SO_EXCLUSIVEADDRUSE` (no `socket2` edge in this crate), so another program could bind the
//! same port on a specific address; [`port_is_free`] runs before every bind to narrow that.

use std::io::{ErrorKind, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use kubiq_proto::bus::{ClientId, Mailbox};
use kubiq_proto::files::PathOp;
use kubiq_proto::ids::{ProjectId, PublishId};
use kubiq_proto::messages::Message;
use kubiq_proto::publish::{PORT_BASE, PORT_SPAN, PublishInfo};

/// Kubiq's icon, served at `/favicon.ico` when the folder has none.
const FAVICON: &[u8] = include_bytes!("../../../assets/AppIcon.ico");

/// The most connections one publish holds at the same time.
pub const MAX_CONNECTIONS: usize = 32;
/// The most bytes the request line and the headers may take together.
pub const MAX_HEAD: usize = 16 * 1024;
/// The most header lines a request may have.
pub const MAX_HEADERS: usize = 64;
/// How long a connection may be silent before it is closed.
pub const READ_TIMEOUT: Duration = Duration::from_secs(10);
/// How long one write may wait for a client that stopped reading.
pub const WRITE_TIMEOUT: Duration = Duration::from_secs(30);
/// How often the accept thread looks for a connection and for a stop.
pub const ACCEPT_POLL: Duration = Duration::from_millis(25);
/// How long accept may fail without a success before the listener counts as dead.
pub const DEAD_AFTER: Duration = Duration::from_secs(30);
/// How long the port probe waits for a connect to a listener on this machine.
const PROBE_CONNECT: Duration = Duration::from_millis(100);
/// How often the accept thread checks that the published folder is still there.
pub const LIVENESS_EVERY: Duration = Duration::from_secs(2);
/// How long a publish waits for a path edit Kubiq was asked for to land on disk.
pub const FOLLOW_PATIENCE: Duration = Duration::from_secs(10);
/// How often a follow looks at the disk while it waits.
const FOLLOW_POLL: Duration = Duration::from_millis(20);

/// Every live publish on this host, in start order.
#[derive(Default)]
pub struct Publishes {
    live: Vec<Live>,
}

/// One running server and the window that started it.
struct Live {
    shared: Arc<Shared>,
    /// The window that started it, or the one that adopted its project since. When this window
    /// goes, the publish stops with it.
    owner: ClientId,
}

/// Stopping is a flag. The accept thread sees it within one poll and drops the listener; nobody
/// waits for that.
impl Drop for Live {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
    }
}

/// What the coordinator, the accept thread, every connection and a follow share about one
/// publish.
struct Shared {
    /// What the windows are told. A rename changes `rel_path` and nothing else.
    info: Mutex<PublishInfo>,
    /// The published folder, canonical. A rename swaps it in place, so the id, the port and the
    /// URL stay; every request reads it once.
    root: RwLock<PathBuf>,
    stop: AtomicBool,
    /// Set when the publish ended by itself (its listener or its folder went). It has already
    /// said `PublishStopped`, and the coordinator forgets it at its next look.
    dead: AtomicBool,
    /// How many path edits Kubiq is waiting to see land on this folder. While one is pending, a
    /// missing root is a move in flight, not a folder that vanished.
    following: AtomicUsize,
    /// Every window, for the two things a publish says by itself: it moved, or it stopped.
    everyone: Mailbox,
}

impl Shared {
    fn new(info: PublishInfo, root: PathBuf, everyone: Mailbox) -> Self {
        Self {
            info: Mutex::new(info),
            root: RwLock::new(root),
            stop: AtomicBool::new(false),
            dead: AtomicBool::new(false),
            following: AtomicUsize::new(0),
            everyone,
        }
    }

    fn info(&self) -> PublishInfo {
        self.info
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    fn root(&self) -> PathBuf {
        self.root
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    /// Whether the folder is gone with no edit of Kubiq's own on the way to explain it.
    fn vanished(&self) -> bool {
        self.following.load(Ordering::Acquire) == 0 && !self.root().is_dir()
    }

    /// End by itself: stop, and tell every window once. Nothing is said when the coordinator
    /// already stopped it, because the coordinator said so.
    fn end(&self, why: &str) {
        if self.stopped() || self.dead.swap(true, Ordering::AcqRel) {
            return;
        }
        self.stop.store(true, Ordering::Relaxed);
        let info = self.info();
        tracing::info!("publish {} at {} stopped: {why}", info.id, info.url);
        self.everyone.send(Message::PublishStopped {
            project_id: info.project_id,
            publish_id: info.id,
        });
    }
}

/// One pending follow, given back when its thread ends — or when the thread could not start.
struct Following(Arc<Shared>);

impl Drop for Following {
    fn drop(&mut self) {
        self.0.following.fetch_sub(1, Ordering::AcqRel);
    }
}

impl Publishes {
    /// Every live publish.
    pub fn list(&self) -> Vec<PublishInfo> {
        self.live
            .iter()
            .filter(|live| !live.shared.dead.load(Ordering::Relaxed))
            .map(|live| live.shared.info())
            .collect()
    }

    /// Forget the publishes that ended by themselves. They already said `PublishStopped`.
    fn prune(&mut self) {
        self.live
            .retain(|live| !live.shared.dead.load(Ordering::Relaxed));
    }

    /// The ports the live publishes hold.
    fn ports(&self) -> Vec<u16> {
        self.live
            .iter()
            .map(|live| live.shared.info().port)
            .collect()
    }

    /// Follow a path edit Kubiq is about to make in `project_id`, whose folder is `project_root`.
    ///
    /// Called before the edit is handed to the files worker, because the coordinator never hears
    /// whether it landed. Each publish at `from` or below it gets a short thread that waits up to
    /// [`FOLLOW_PATIENCE`] for the folder to leave its old path:
    ///
    /// - A move (a rename is one) inside the project re-keys `rel_path`, swaps the server's root to
    ///   the new canonical path without a restart, and says [`Message::PublishMoved`]. A
    ///   destination that is hidden or private stops it instead.
    /// - A trash or a delete stops it.
    /// - An edit that never lands (it was refused) changes nothing.
    ///
    /// A move to another project is an import there and a removal here, so it is not followed:
    /// the folder vanishes, and the liveness check stops the publish.
    pub fn follow_edit(
        &mut self,
        project_id: ProjectId,
        project_root: &Path,
        from: &str,
        to: Option<&str>,
        op: PathOp,
    ) {
        self.prune();
        let from = from.trim_matches('/');
        let target = match op {
            PathOp::Move => match to {
                Some(to) => Some(to.trim_matches('/')),
                None => return,
            },
            PathOp::Trash | PathOp::Delete => None,
            PathOp::Create { .. } | PathOp::Copy => return,
        };
        if from.is_empty() {
            return;
        }
        let Ok(project) = project_root.canonicalize() else {
            return;
        };
        for live in &self.live {
            let info = live.shared.info();
            if info.project_id != project_id {
                continue;
            }
            let Some(suffix) = below(&info.rel_path, from) else {
                continue;
            };
            let target = target.map(|to| join_rel(to, suffix));
            live.shared.following.fetch_add(1, Ordering::AcqRel);
            let following = Following(live.shared.clone());
            let project = project.clone();
            let spawned = std::thread::Builder::new()
                .name("kubiq-publish-follow".to_string())
                .spawn(move || follow(&following.0, &project, target));
            if let Err(error) = spawned {
                tracing::warn!("publish: no thread to follow an edit: {error}");
            }
        }
    }

    /// Answer a port suggestion for `project_id` to `asker`, from a thread of its own: the port
    /// derived from the project id, or the next free one after it in the range.
    pub fn suggest(&mut self, project_id: ProjectId, asker: Mailbox) {
        self.prune();
        let taken = self.ports();
        let spawned = std::thread::Builder::new()
            .name("kubiq-publish-suggest".to_string())
            .spawn(move || {
                let port = next_free(derive_port(project_id), |port| {
                    !taken.contains(&port) && port_is_free(port)
                });
                asker.send(Message::PublishPortSuggested { project_id, port });
            });
        if let Err(error) = spawned {
            tracing::warn!("publish: no thread for a port suggestion: {error}");
        }
    }

    /// Start serving `rel_path` of the project at `project_root` on `bind`:`port`. The error is a
    /// sentence for the user. `everyone` is where the server says it stopped, if its listener dies.
    #[allow(clippy::too_many_arguments)]
    pub fn start(
        &mut self,
        owner: ClientId,
        project_id: ProjectId,
        project_root: &Path,
        rel_path: &str,
        port: u16,
        bind: &str,
        spa_fallback: Option<String>,
        everyone: Mailbox,
    ) -> Result<PublishInfo, String> {
        self.prune();
        if self.live.iter().any(|live| {
            let info = live.shared.info();
            info.project_id == project_id && info.rel_path == rel_path
        }) {
            return Err("This folder is already published.".to_string());
        }
        if port == 0 {
            return Err("Choose a port.".to_string());
        }
        if segments(rel_path).any(refused) {
            return Err(
                "This folder cannot be published: its name is hidden or looks private.".to_string(),
            );
        }
        let folder = crate::files::path::resolve(project_root, rel_path)
            .map_err(|error| format!("This folder cannot be published: {error}."))?;
        // Canonical once, here, so every request compares against the same prefix and a folder
        // that cannot be read is refused now rather than inside the thread.
        let root = folder
            .canonicalize()
            .map_err(|error| format!("This folder cannot be published: {error}."))?;
        if !root.is_dir() {
            return Err("Only a folder can be published.".to_string());
        }
        // A folder that is a symlink to `.git` passes the textual check; its real path does not.
        if let Ok(project) = project_root.canonicalize()
            && root != project
            && !servable(&project, &root)
        {
            return Err(
                "This folder cannot be published: it leads to a hidden or private folder."
                    .to_string(),
            );
        }
        let spa_fallback = spa_fallback
            .map(|file| file.trim().trim_start_matches('/').to_string())
            .filter(|file| !file.is_empty());
        if let Some(fallback) = &spa_fallback
            && segments(fallback).any(refused)
        {
            return Err(
                "The SPA fallback must be a file inside the folder, not hidden or private."
                    .to_string(),
            );
        }
        let bind = bind.trim();
        let ip: IpAddr = if bind.eq_ignore_ascii_case("localhost") {
            Ipv4Addr::LOCALHOST.into()
        } else {
            bind.parse()
                .map_err(|_| format!("\"{bind}\" is not an IP address."))?
        };

        if !port_is_free(port) {
            return Err(self.in_use(project_id, port));
        }
        let listener = TcpListener::bind(SocketAddr::new(ip, port))
            .map_err(|error| self.bind_error(project_id, ip, port, &error))?;
        listener
            .set_nonblocking(true)
            .map_err(|error| format!("Cannot start the server: {error}."))?;

        let info = PublishInfo {
            id: PublishId::generate(),
            project_id,
            rel_path: rel_path.to_string(),
            bind: ip.to_string(),
            port,
            url: url_for(ip, port),
            spa_fallback: spa_fallback.clone(),
        };
        let shared = Arc::new(Shared::new(info.clone(), root, everyone));
        let site = Arc::new(Site {
            shared: shared.clone(),
            spa: spa_fallback,
            bind: ip,
            port,
            read_timeout: READ_TIMEOUT,
            write_timeout: WRITE_TIMEOUT,
        });
        std::thread::Builder::new()
            .name(format!("kubiq-publish-{port}"))
            .spawn(move || serve(listener, site))
            .map_err(|error| format!("Cannot start the server: {error}."))?;
        tracing::info!("publishing {rel_path:?} of {project_id} at {}", info.url);

        self.live.push(Live { shared, owner });
        Ok(info)
    }

    /// Stop the publishes `which` selects, and name each one that stopped. Returns at once: each
    /// server drops its listener on its own thread within one poll.
    pub fn stop_where(
        &mut self,
        which: impl Fn(&PublishInfo, ClientId) -> bool,
    ) -> Vec<(ProjectId, PublishId)> {
        self.prune();
        let mut stopped = Vec::new();
        self.live.retain(|live| {
            let info = live.shared.info();
            if which(&info, live.owner) {
                tracing::info!("publish {} at {} stopped", info.id, info.url);
                stopped.push((info.project_id, info.id));
                false
            } else {
                true
            }
        });
        stopped
    }

    /// Re-home the publishes `which` selects to `owner`, for a project that moved between windows.
    pub fn adopt(&mut self, owner: ClientId, which: impl Fn(&PublishInfo) -> bool) {
        for live in &mut self.live {
            if which(&live.shared.info()) {
                live.owner = owner;
            }
        }
    }

    /// "Port N is in use", with a free port to try instead when one is quick to find.
    fn in_use(&self, project_id: ProjectId, port: u16) -> String {
        let start = if (PORT_BASE..PORT_BASE + PORT_SPAN).contains(&port) {
            port.wrapping_add(1)
        } else {
            derive_port(project_id)
        };
        let taken = self.ports();
        let free = next_free(start, |candidate| {
            candidate != port && !taken.contains(&candidate) && port_is_free(candidate)
        });
        match free {
            Some(free) => format!("Port {port} is in use by another program. Port {free} is free."),
            None => format!("Port {port} is in use by another program."),
        }
    }

    /// A bind failure, said as a sentence rather than as the operating system's words.
    fn bind_error(
        &self,
        project_id: ProjectId,
        ip: IpAddr,
        port: u16,
        error: &std::io::Error,
    ) -> String {
        match error.kind() {
            ErrorKind::AddrInUse => self.in_use(project_id, port),
            ErrorKind::PermissionDenied if port < 1024 => {
                format!("Port {port} needs administrator rights. Choose a port above 1023.")
            }
            // Windows refuses a port in a range the system reserved (Hyper-V does this) the same
            // way, whatever the account.
            ErrorKind::PermissionDenied => {
                format!("Port {port} is reserved by the system. Choose another port.")
            }
            ErrorKind::AddrNotAvailable => format!("This computer has no address {ip}."),
            _ => format!("Cannot listen on {}: {error}.", SocketAddr::new(ip, port)),
        }
    }
}

/// What is left of `rel_path` below `from`: empty when they are the same folder, `None` when
/// `rel_path` is not at or below `from`.
fn below<'a>(rel_path: &'a str, from: &str) -> Option<&'a str> {
    if rel_path == from {
        return Some("");
    }
    rel_path.strip_prefix(from)?.strip_prefix('/')
}

/// `to` with `suffix` under it, forward-slashed.
fn join_rel(to: &str, suffix: &str) -> String {
    match (to.is_empty(), suffix.is_empty()) {
        (_, true) => to.to_string(),
        (true, false) => suffix.to_string(),
        (false, false) => format!("{to}/{suffix}"),
    }
}

/// Wait for one followed edit to land, then re-key and swap the root, or stop.
fn follow(shared: &Shared, project: &Path, target: Option<String>) {
    let before = shared.root();
    let deadline = Instant::now() + FOLLOW_PATIENCE;
    while Instant::now() < deadline && !shared.stopped() {
        // The edit has landed when the folder is no longer where it was. A case-only rename on a
        // case-insensitive disk still resolves, to a differently spelt path.
        let landed = before.canonicalize().map_or(true, |now| now != before);
        if !landed {
            std::thread::sleep(FOLLOW_POLL);
            continue;
        }
        let Some(rel_path) = target else {
            return shared.end("its folder was deleted");
        };
        match project.join(&rel_path).canonicalize() {
            Ok(real) if real.is_dir() && real != project && servable(project, &real) => {
                *shared
                    .root
                    .write()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = real;
                let info = {
                    let mut info = shared
                        .info
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    info.rel_path = rel_path;
                    info.clone()
                };
                tracing::info!(
                    "publish {} follows its folder to {:?}",
                    info.id,
                    info.rel_path
                );
                shared
                    .everyone
                    .send(Message::PublishMoved { publish: info });
            }
            _ => shared.end("its folder moved somewhere it cannot be served from"),
        }
        return;
    }
}

/// The non-empty segments of a forward-slashed relative path, `.` dropped.
fn segments(path: &str) -> impl Iterator<Item = &str> {
    path.split('/')
        .filter(|segment| !segment.is_empty() && *segment != ".")
}

/// The port a project's suggestion starts from: a stable hash of its id, into the range.
///
/// FNV-1a over the id's text, so the same project gets the same port on every run and every
/// machine.
pub fn derive_port(project_id: ProjectId) -> u16 {
    let mut hash: u32 = 0x811c_9dc5;
    for byte in project_id.to_string().bytes() {
        hash ^= u32::from(byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    PORT_BASE + (hash % u32::from(PORT_SPAN)) as u16
}

/// The first port from `start` that `is_free` accepts, walking up through the range and wrapping
/// to its start. Each port is tried once.
pub fn next_free(start: u16, is_free: impl Fn(u16) -> bool) -> Option<u16> {
    let offset = start.saturating_sub(PORT_BASE) % PORT_SPAN;
    (0..PORT_SPAN)
        .map(|step| PORT_BASE + (offset + step) % PORT_SPAN)
        .find(|port| is_free(*port))
}

/// Whether `port` is free on this machine.
///
/// **No wildcard listen**, because listening on every address raises the desktop's firewall
/// prompt. Two probes instead: a bind on the IPv4 loopback, and a connect to the IPv4 and the IPv6
/// loopback. The bind catches a socket holding the loopback, and a port the system reserved
/// ("access denied" on Windows). The connect catches a server on any address, the wildcard and a
/// dual-stack `[::]` included, which a loopback bind does not see where the system lets a
/// specific bind sit beside a wildcard one (macOS, and Windows without `SO_EXCLUSIVEADDRUSE`).
/// A connect that is refused or times out means nothing listens.
pub fn port_is_free(port: u16) -> bool {
    let loopback_free = match TcpListener::bind((Ipv4Addr::LOCALHOST, port)) {
        Ok(_) => true,
        Err(error) => !matches!(
            error.kind(),
            ErrorKind::AddrInUse | ErrorKind::PermissionDenied
        ),
    };
    let answers =
        |ip: IpAddr| TcpStream::connect_timeout(&SocketAddr::new(ip, port), PROBE_CONNECT).is_ok();
    loopback_free && !answers(Ipv4Addr::LOCALHOST.into()) && !answers(Ipv6Addr::LOCALHOST.into())
}

/// The address a browser opens. An unspecified bind is reached through the loopback address.
fn url_for(ip: IpAddr, port: u16) -> String {
    match ip {
        IpAddr::V4(v4) if v4.is_unspecified() => format!("http://127.0.0.1:{port}/"),
        IpAddr::V4(v4) => format!("http://{v4}:{port}/"),
        IpAddr::V6(v6) if v6.is_unspecified() => format!("http://[::1]:{port}/"),
        IpAddr::V6(v6) => format!("http://[{v6}]:{port}/"),
    }
}

// ── the server ──────────────────────────────────────────────────────

/// What every request of one publish is answered against.
struct Site {
    /// The root, the stop flag and the way to say it ended, shared with the coordinator.
    shared: Arc<Shared>,
    spa: Option<String>,
    bind: IpAddr,
    port: u16,
    read_timeout: Duration,
    write_timeout: Duration,
}

/// One connection slot, given back when the connection's thread ends — or when the thread could
/// not be started, because the closure that holds it is dropped.
struct Slot(Arc<AtomicUsize>);

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// The accept thread. Returning drops the listener, which frees the port.
///
/// Every [`LIVENESS_EVERY`] it also checks the folder is still there, so a folder deleted or moved
/// outside Kubiq ends the publish even when nobody asks for a page.
fn serve(listener: TcpListener, site: Arc<Site>) {
    let shared = site.shared.clone();
    let active = Arc::new(AtomicUsize::new(0));
    let mut failing_since: Option<Instant> = None;
    let mut backoff = ACCEPT_POLL;
    let mut looked = Instant::now();
    loop {
        if shared.stopped() {
            return;
        }
        if looked.elapsed() >= LIVENESS_EVERY {
            looked = Instant::now();
            if shared.vanished() {
                return shared.end("its folder is gone");
            }
        }
        match listener.accept() {
            Ok((stream, _)) => {
                failing_since = None;
                backoff = ACCEPT_POLL;
                if active.fetch_add(1, Ordering::AcqRel) >= MAX_CONNECTIONS {
                    active.fetch_sub(1, Ordering::AcqRel);
                    refuse_busy(stream);
                    continue;
                }
                let slot = Slot(active.clone());
                let site = site.clone();
                let _ = std::thread::Builder::new()
                    .name("kubiq-publish-connection".to_string())
                    .spawn(move || {
                        let _slot = slot;
                        connection(stream, &site);
                    });
            }
            Err(error) if error.kind() == ErrorKind::WouldBlock => std::thread::sleep(ACCEPT_POLL),
            // One client's handshake went wrong; the listener is fine.
            Err(error)
                if matches!(
                    error.kind(),
                    ErrorKind::Interrupted
                        | ErrorKind::ConnectionAborted
                        | ErrorKind::ConnectionReset
                ) => {}
            // Anything else may pass (a full descriptor table), so it is retried with a backoff
            // until it has failed for `DEAD_AFTER` without one success.
            Err(error) => {
                let since = *failing_since.get_or_insert_with(Instant::now);
                if error.kind() == ErrorKind::InvalidInput || since.elapsed() >= DEAD_AFTER {
                    tracing::warn!("publish: the listener died: {error}");
                    return shared.end("its listener died");
                }
                tracing::debug!("publish: accept failed, retrying: {error}");
                std::thread::sleep(backoff);
                backoff = (backoff * 2).min(Duration::from_secs(2));
            }
        }
    }
}

/// A connection past the cap: a 503 written without waiting, then closed.
fn refuse_busy(mut stream: TcpStream) {
    let _ = stream.set_nonblocking(true);
    let _ = stream.write_all(
        b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
    );
}

/// Why a request head was not read.
#[derive(Debug, PartialEq, Eq)]
enum HeadError {
    /// The client went, or said nothing in time. Nothing is answered.
    Gone,
    /// Over [`MAX_HEAD`] bytes or [`MAX_HEADERS`] lines.
    TooLarge,
    Malformed,
}

/// A parsed request: what this server needs from it and nothing more.
struct Request {
    method: String,
    target: String,
    host: Option<String>,
}

/// Read up to the blank line that ends the head, within [`MAX_HEAD`].
fn read_head(stream: &mut impl Read) -> Result<Vec<u8>, HeadError> {
    let mut head = Vec::with_capacity(1024);
    let mut chunk = [0u8; 2048];
    loop {
        let read = match stream.read(&mut chunk) {
            Ok(0) | Err(_) => return Err(HeadError::Gone),
            Ok(read) => read,
        };
        let from = head.len().saturating_sub(3);
        head.extend_from_slice(&chunk[..read]);
        if let Some(end) = head[from..].windows(4).position(|w| w == b"\r\n\r\n") {
            // The blank line may arrive in the chunk that also crosses the cap.
            if from + end > MAX_HEAD {
                return Err(HeadError::TooLarge);
            }
            head.truncate(from + end);
            return Ok(head);
        }
        if head.len() > MAX_HEAD {
            return Err(HeadError::TooLarge);
        }
    }
}

/// The request line and the one header this server reads.
fn parse_head(head: &[u8]) -> Result<Request, HeadError> {
    let text = std::str::from_utf8(head).map_err(|_| HeadError::Malformed)?;
    let mut lines = text.split("\r\n");
    let mut parts = lines.next().unwrap_or("").split(' ');
    let (Some(method), Some(target), Some(version), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(HeadError::Malformed);
    };
    if !version.starts_with("HTTP/1.") || method.is_empty() || target.is_empty() {
        return Err(HeadError::Malformed);
    }
    let mut host = None;
    let mut count = 0;
    for line in lines {
        count += 1;
        if count > MAX_HEADERS {
            return Err(HeadError::TooLarge);
        }
        // A folded line is obsolete and a classic smuggling vector.
        if line.starts_with([' ', '\t']) {
            return Err(HeadError::Malformed);
        }
        let (name, value) = line.split_once(':').ok_or(HeadError::Malformed)?;
        if name.eq_ignore_ascii_case("host") {
            if host.is_some() {
                return Err(HeadError::Malformed);
            }
            host = Some(value.trim().to_string());
        }
    }
    Ok(Request {
        method: method.to_string(),
        target: target.to_string(),
        host,
    })
}

/// What a connection is answered with.
enum Body {
    Empty,
    Text(&'static str),
    Bytes(&'static [u8]),
    File(std::fs::File, u64),
}

/// Write one answer and close the connection.
fn respond(
    stream: &mut TcpStream,
    status: u16,
    extra: &[(&str, &str)],
    body: Body,
    head_only: bool,
) {
    let reason = match status {
        200 => "OK",
        301 => "Moved Permanently",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        431 => "Request Header Fields Too Large",
        _ => "Error",
    };
    let length = match &body {
        Body::Empty => 0,
        Body::Text(text) => text.len() as u64,
        Body::Bytes(bytes) => bytes.len() as u64,
        Body::File(_, length) => *length,
    };
    let mut head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Length: {length}\r\nConnection: close\r\n\
         Cache-Control: no-cache\r\nX-Content-Type-Options: nosniff\r\n\
         Cross-Origin-Resource-Policy: same-site\r\n"
    );
    if matches!(body, Body::Text(_)) {
        head.push_str("Content-Type: text/plain; charset=utf-8\r\n");
    }
    for (name, value) in extra {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    let mut sent = stream.write_all(head.as_bytes());
    if sent.is_ok() && !head_only {
        sent = match body {
            Body::Empty => Ok(()),
            Body::Text(text) => stream.write_all(text.as_bytes()),
            Body::Bytes(bytes) => stream.write_all(bytes),
            Body::File(mut file, _) => std::io::copy(&mut file, stream).map(|_| ()),
        };
    }
    if let Err(error) = sent {
        tracing::debug!("publish: an answer was not sent: {error}");
        return;
    }
    finish(stream);
}

/// Close politely: end the write side, then read what the client still sends for a moment, so
/// unread request bytes do not turn the close into a reset that destroys the answer in flight.
fn finish(stream: &mut TcpStream) {
    let _ = stream.flush();
    let _ = stream.shutdown(Shutdown::Write);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
    let mut sink = [0u8; 4096];
    let mut drained = 0;
    while drained < 64 * 1024 {
        match stream.read(&mut sink) {
            Ok(0) | Err(_) => break,
            Ok(read) => drained += read,
        }
    }
}

/// One connection: one request, one answer.
fn connection(mut stream: TcpStream, site: &Site) {
    // An accepted socket inherits the listener's non-blocking mode on some systems.
    if stream.set_nonblocking(false).is_err()
        || stream.set_read_timeout(Some(site.read_timeout)).is_err()
        || stream.set_write_timeout(Some(site.write_timeout)).is_err()
    {
        return;
    }
    let request = match read_head(&mut stream).and_then(|head| parse_head(&head)) {
        Ok(request) => request,
        Err(HeadError::Gone) => return,
        Err(HeadError::TooLarge) => {
            let body = Body::Text("The request headers are too large.\n");
            return respond(&mut stream, 431, &[], body, false);
        }
        Err(HeadError::Malformed) => {
            let body = Body::Text("The request is not valid HTTP.\n");
            return respond(&mut stream, 400, &[], body, false);
        }
    };
    let host_ok = request
        .host
        .as_deref()
        .is_some_and(|host| host_allowed(host, site.bind, site.port));
    if !host_ok {
        let body = Body::Text("Use this computer's IP address, not its name.\n");
        return respond(&mut stream, 403, &[], body, false);
    }
    let head_only = match request.method.as_str() {
        "GET" => false,
        "HEAD" => true,
        _ => {
            let body = Body::Text("Only GET and HEAD are answered.\n");
            return respond(&mut stream, 405, &[("Allow", "GET, HEAD")], body, false);
        }
    };
    if !request.target.starts_with('/') {
        let body = Body::Text("The request is not valid HTTP.\n");
        return respond(&mut stream, 400, &[], body, head_only);
    }

    let forbidden = Body::Text("This path is not served.\n");
    let not_found = Body::Text("Not found.\n");
    // Read once: a rename may swap it, and this request answers against one folder.
    let root = site.shared.root();
    if !root.is_dir() {
        // Gone with no edit of Kubiq's own to explain it: the publish ends on this request.
        if site.shared.vanished() {
            site.shared.end("its folder is gone");
        }
        return respond(&mut stream, 404, &[], not_found, head_only);
    }
    match resolve_request(&root, &request.target, site.spa.as_deref()) {
        Target::File(path) => match open_checked(&path) {
            Some((file, length)) => {
                let kind = content_type(&path);
                respond(
                    &mut stream,
                    200,
                    &[("Content-Type", kind)],
                    Body::File(file, length),
                    head_only,
                );
            }
            None => respond(&mut stream, 404, &[], not_found, head_only),
        },
        Target::Favicon => respond(
            &mut stream,
            200,
            &[("Content-Type", "image/x-icon")],
            Body::Bytes(FAVICON),
            head_only,
        ),
        Target::Redirect(location) => respond(
            &mut stream,
            301,
            &[("Location", location.as_str())],
            Body::Empty,
            head_only,
        ),
        Target::Forbidden => respond(&mut stream, 403, &[], forbidden, head_only),
        Target::NotFound => respond(&mut stream, 404, &[], not_found, head_only),
    }
}

/// Open a resolved file, and check that the handle is still that file: the path was checked a
/// moment ago, and a symlink swapped in between must not be followed out of the folder.
///
/// On Linux the handle's own path is read back from `/proc/self/fd`. Elsewhere the path is
/// canonicalised again after the open and must not have moved, and on Unix the handle and that
/// path must also be the same file (device and inode). Only a regular file is served.
///
/// Windows has only the second look at the path, so a link that is swapped in and out again between
/// the two looks is not seen there.
pub(crate) fn open_checked(path: &Path) -> Option<(std::fs::File, u64)> {
    let file = std::fs::File::open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() {
        return None;
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        let real = std::fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd())).ok()?;
        if real != path {
            return None;
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        if path.canonicalize().ok()? != path {
            return None;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let named = std::fs::metadata(path).ok()?;
            if (named.dev(), named.ino()) != (meta.dev(), meta.ino()) {
                return None;
            }
        }
    }
    Some((file, meta.len()))
}

/// Whether a request's `Host` header names this server in a way DNS rebinding cannot forge.
///
/// The port must be the server's. A loopback bind accepts `127.0.0.1`, `localhost`, `[::1]` and
/// its own literal (`127.0.0.2`). Any other bind accepts a literal IP only — the bind's own, or any
/// other the machine is reached by — and never a name, because a name is what a rebinding page
/// controls.
pub fn host_allowed(host: &str, bind: IpAddr, port: u16) -> bool {
    let host = host.trim().to_ascii_lowercase();
    let (name, given_port) = match host.rsplit_once(':') {
        // `[::1]:9000` and `127.0.0.1:9000`. A bare `[::1]` has its colons inside the brackets.
        Some((name, given))
            if !name.is_empty() && (!host.starts_with('[') || name.ends_with(']')) =>
        {
            (name, given.parse::<u16>().ok())
        }
        _ => (host.as_str(), Some(80)),
    };
    if given_port != Some(port) {
        return false;
    }
    let literal = match name
        .strip_prefix('[')
        .and_then(|inner| inner.strip_suffix(']'))
    {
        Some(v6) => v6.parse::<Ipv6Addr>().ok().map(IpAddr::V6),
        None => name.parse::<Ipv4Addr>().ok().map(IpAddr::V4),
    };
    if bind.is_loopback() {
        return name == "localhost"
            || literal.is_some_and(|ip| {
                ip == bind
                    || ip == IpAddr::from(Ipv4Addr::LOCALHOST)
                    || ip == IpAddr::from(Ipv6Addr::LOCALHOST)
            });
    }
    literal.is_some()
}

/// What one request path resolves to.
#[derive(Debug, PartialEq, Eq)]
pub enum Target {
    /// A file inside the published folder.
    File(PathBuf),
    /// Kubiq's own icon, for a `/favicon.ico` the folder does not have.
    Favicon,
    /// A folder named without its trailing slash: the same path with one, query kept.
    Redirect(String),
    /// A path that names something outside the folder, a dot file or a likely secret.
    Forbidden,
    NotFound,
}

/// Resolve a request target under `root`, which must be canonical. See the module's documentation
/// for the rules.
pub fn resolve_request(root: &Path, target: &str, spa: Option<&str>) -> Target {
    let target = target.split('#').next().unwrap_or("");
    let (raw_path, query) = match target.split_once('?') {
        Some((path, query)) => (path, Some(query)),
        None => (target, None),
    };
    let Some(path) = percent_decode(raw_path) else {
        return Target::NotFound;
    };
    let named: Vec<&str> = segments(&path).collect();
    if named.iter().any(|segment| refused(segment)) {
        return Target::Forbidden;
    }

    match locate(root, &named) {
        Lookup::File(file) => return Target::File(file),
        Lookup::Outside => return Target::Forbidden,
        Lookup::Folder if !named.is_empty() && !path.ends_with('/') => {
            return Target::Redirect(folder_location(&named, query));
        }
        Lookup::Folder => {
            let mut index = named.clone();
            index.push("index.html");
            match locate(root, &index) {
                Lookup::File(file) => return Target::File(file),
                Lookup::Outside => return Target::Forbidden,
                Lookup::Folder | Lookup::Missing => {}
            }
        }
        Lookup::Missing => {}
    }
    if named == ["favicon.ico"] {
        return Target::Favicon;
    }
    let extensionless = named.last().is_none_or(|last| !last.contains('.'));
    if let Some(fallback) = spa
        && extensionless
    {
        let fallback: Vec<&str> = segments(fallback).collect();
        if fallback.iter().any(|segment| refused(segment)) {
            return Target::Forbidden;
        }
        if let Lookup::File(file) = locate(root, &fallback) {
            return Target::File(file);
        }
    }
    Target::NotFound
}

/// The redirect target for a folder: rebuilt from the checked segments, re-encoded, so a request
/// such as `//evil.example` can never become a `Location` that leaves this server.
fn folder_location(named: &[&str], query: Option<&str>) -> String {
    let mut location = String::new();
    for segment in named {
        location.push('/');
        location.push_str(&percent_encode(segment));
    }
    location.push('/');
    if let Some(query) =
        query.filter(|query| !query.is_empty() && !query.contains(char::is_control))
    {
        location.push('?');
        location.push_str(query);
    }
    location
}

/// A segment that is never served.
///
/// The rules hold on every platform, so a site behaves the same wherever it is published:
///
/// - `..` and a NUL are refused.
/// - `\` and `:` never reach a path, because Windows reads them as a separator, a drive or an
///   alternate data stream (`app.js::$DATA`).
/// - A trailing `.` or space is refused, because Windows strips it and `.git.` would open `.git`.
/// - The dot rule ignores case, so `.GIT` on a case-insensitive disk is a dot folder too, and
///   `.Well-Known` is the allowed one.
/// - A Windows device name (`CON`, `NUL`, `COM1`, …), with or without an extension, is refused,
///   because opening one opens the device and not a file.
/// - A likely secret ([`is_secret`]) is refused, wherever it sits in the path.
fn refused(segment: &str) -> bool {
    segment == ".."
        || segment.contains(['\\', '\0', ':'])
        || segment.ends_with(['.', ' '])
        || (segment.starts_with('.') && !segment.eq_ignore_ascii_case(".well-known"))
        || is_device_name(segment)
        || is_secret(segment)
}

/// Whether a name looks like key material or a credentials store, by a short deny list. Ignore
/// files are deliberately not read: a `dist/` they list is what a user publishes.
fn is_secret(segment: &str) -> bool {
    let name = segment.to_ascii_lowercase();
    [".pem", ".key", ".p12", ".pfx", ".kdbx"]
        .iter()
        .any(|suffix| name.ends_with(suffix))
        || [
            "id_rsa",
            "id_ed25519",
            "id_ecdsa",
            "credentials",
            "secrets.",
        ]
        .iter()
        .any(|prefix| name.starts_with(prefix))
}

/// Whether a name is one of Windows' reserved device names, whatever follows its first dot.
fn is_device_name(segment: &str) -> bool {
    let stem = segment.split('.').next().unwrap_or("").trim_end();
    let upper = stem.to_ascii_uppercase();
    match upper.as_str() {
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" => true,
        _ => upper
            .strip_prefix("COM")
            .or_else(|| upper.strip_prefix("LPT"))
            .is_some_and(|digit| {
                matches!(
                    digit,
                    "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            }),
    }
}

enum Lookup {
    File(PathBuf),
    Folder,
    Outside,
    Missing,
}

/// What `segments` names under `root`, after every symlink is followed.
fn locate(root: &Path, segments: &[&str]) -> Lookup {
    let mut path = root.to_path_buf();
    path.extend(segments);
    let Ok(real) = path.canonicalize() else {
        return Lookup::Missing;
    };
    if !servable(root, &real) {
        return Lookup::Outside;
    }
    if real.is_file() {
        Lookup::File(real)
    } else if real.is_dir() {
        Lookup::Folder
    } else {
        Lookup::Missing
    }
}

/// Whether a canonical path is inside `root` and passes [`refused`] in every component below it.
/// The request's own segments were checked already; this is what a symlink resolved to.
fn servable(root: &Path, real: &Path) -> bool {
    let Ok(below) = real.strip_prefix(root) else {
        return false;
    };
    below.components().all(|component| match component {
        Component::Normal(name) => name.to_str().is_some_and(|name| !refused(name)),
        _ => false,
    })
}

/// `%xx` decoded, or `None` when an escape is malformed or the result is not UTF-8.
fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// Every byte outside the unreserved set and the safe path punctuation, as `%XX`.
fn percent_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~!$&'()*+,;=@".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// The `Content-Type` for a file, by its extension.
fn content_type(path: &Path) -> &'static str {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    match extension.as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" | "cjs" => "text/javascript; charset=utf-8",
        "json" | "map" => "application/json",
        "webmanifest" => "application/manifest+json",
        "xml" => "application/xml",
        "txt" | "md" => "text/plain; charset=utf-8",
        "csv" => "text/csv; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        "wasm" => "application/wasm",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "pdf" => "application/pdf",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_project_derives_the_same_port_every_time_and_inside_the_range() {
        let project = ProjectId::generate();
        let port = derive_port(project);
        assert_eq!(port, derive_port(project));
        assert!((PORT_BASE..PORT_BASE + PORT_SPAN).contains(&port));
    }

    #[test]
    fn a_taken_port_moves_to_the_next_free_one_and_wraps() {
        assert_eq!(next_free(9010, |_| true), Some(9010));
        assert_eq!(next_free(9010, |port| port > 9012), Some(9013));
        let last = PORT_BASE + PORT_SPAN - 1;
        assert_eq!(next_free(last, |port| port != last), Some(PORT_BASE));
        assert_eq!(next_free(9010, |_| false), None);
    }

    fn site() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("site");
        std::fs::create_dir_all(root.join("docs")).unwrap();
        std::fs::create_dir_all(root.join("empty")).unwrap();
        std::fs::write(root.join("index.html"), "home").unwrap();
        std::fs::write(root.join("docs/index.html"), "docs").unwrap();
        std::fs::write(root.join("app.js"), "js").unwrap();
        std::fs::write(root.join(".env"), "secret").unwrap();
        std::fs::write(root.join("server.pem"), "secret").unwrap();
        std::fs::write(dir.path().join("outside.txt"), "outside").unwrap();
        let root = root.canonicalize().unwrap();
        (dir, root)
    }

    #[test]
    fn files_and_folders_resolve_inside_the_root() {
        let (_dir, root) = site();
        assert_eq!(
            resolve_request(&root, "/", None),
            Target::File(root.join("index.html"))
        );
        assert_eq!(
            resolve_request(&root, "/docs/?x=1", None),
            Target::File(root.join("docs/index.html"))
        );
        assert_eq!(
            resolve_request(&root, "/%61pp.js#top", None),
            Target::File(root.join("app.js"))
        );
        assert_eq!(resolve_request(&root, "/empty/", None), Target::NotFound);
        assert_eq!(resolve_request(&root, "/nope.css", None), Target::NotFound);
    }

    #[test]
    fn a_folder_without_its_slash_is_redirected_with_its_query() {
        let (_dir, root) = site();
        assert_eq!(
            resolve_request(&root, "/docs?x=1&y=2", None),
            Target::Redirect("/docs/?x=1&y=2".to_string())
        );
        assert_eq!(
            resolve_request(&root, "/docs", None),
            Target::Redirect("/docs/".to_string())
        );
        // Rebuilt from the segments, so it never leaves the server.
        std::fs::create_dir(root.join("evil.example")).unwrap();
        assert_eq!(
            resolve_request(&root, "//evil.example", None),
            Target::Redirect("/evil.example/".to_string())
        );
    }

    #[test]
    fn traversal_dot_files_and_secrets_are_forbidden() {
        let (_dir, root) = site();
        for url in [
            "/../outside.txt",
            "/docs/../../outside.txt",
            "/%2e%2e/outside.txt",
            "/..%2foutside.txt",
            "/..%5coutside.txt",
            "/.env",
            "/server.pem",
            "/SERVER.PEM",
        ] {
            assert_eq!(
                resolve_request(&root, url, None),
                Target::Forbidden,
                "{url}"
            );
        }
    }

    #[test]
    fn the_deny_list_names_likely_secrets_only() {
        for name in [
            "server.pem",
            "tls.KEY",
            "cert.p12",
            "cert.pfx",
            "id_rsa",
            "id_rsa.pub",
            "id_ed25519",
            "id_ecdsa.pub",
            "vault.kdbx",
            "credentials",
            "Credentials.json",
            "secrets.yaml",
        ] {
            assert!(refused(name), "{name}");
        }
        for name in [
            "dist",
            "keys.js",
            "secretsauce.txt",
            "keyboard.css",
            "pem.html",
        ] {
            assert!(!refused(name), "{name}");
        }
    }

    #[test]
    fn windows_names_are_refused_on_every_platform() {
        for segment in [
            "CON",
            "nul",
            "Aux.txt",
            "com1",
            "LPT9.log",
            "COM¹",
            "conin$",
            ".GIT",
            ".git.",
            "index.html.",
            "index.html ",
            "app.js::$DATA",
            "C:",
            "a\\b",
        ] {
            assert!(refused(segment), "{segment}");
        }
        for segment in [
            "index.HTML",
            "console",
            "com",
            "com10",
            ".Well-Known",
            "nul-free.txt",
        ] {
            assert!(!refused(segment), "{segment}");
        }
        let (_dir, root) = site();
        assert_eq!(resolve_request(&root, "/.ENV", None), Target::Forbidden);
        assert_eq!(resolve_request(&root, "/nul", None), Target::Forbidden);
        assert_eq!(
            resolve_request(&root, "/%5c..%5coutside.txt", None),
            Target::Forbidden
        );
    }

    #[test]
    fn the_host_header_must_name_this_server() {
        let loopback: IpAddr = Ipv4Addr::LOCALHOST.into();
        assert!(host_allowed("127.0.0.1:9001", loopback, 9001));
        assert!(host_allowed("LocalHost:9001", loopback, 9001));
        assert!(host_allowed("[::1]:9001", loopback, 9001));
        assert!(!host_allowed("127.0.0.1:9002", loopback, 9001));
        assert!(!host_allowed("127.0.0.1", loopback, 9001));
        assert!(!host_allowed("evil.example:9001", loopback, 9001));
        assert!(!host_allowed("192.168.1.5:9001", loopback, 9001));

        let second: IpAddr = "127.0.0.2".parse().unwrap();
        assert!(host_allowed("127.0.0.2:9001", second, 9001));
        assert!(host_allowed("localhost:9001", second, 9001));
        assert!(!host_allowed("127.0.0.3:9001", second, 9001));
        assert!(!host_allowed("evil.example:9001", second, 9001));

        let any: IpAddr = Ipv4Addr::UNSPECIFIED.into();
        assert!(host_allowed("192.168.1.5:9001", any, 9001));
        assert!(host_allowed("[fe80::1]:9001", any, 9001));
        assert!(!host_allowed("localhost:9001", any, 9001));
        assert!(!host_allowed("evil.example:9001", any, 9001));
        assert!(!host_allowed("192.168.1.5:80", any, 9001));
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_out_of_the_root_is_forbidden() {
        let (dir, root) = site();
        std::os::unix::fs::symlink(dir.path().join("outside.txt"), root.join("link.txt")).unwrap();
        assert_eq!(resolve_request(&root, "/link.txt", None), Target::Forbidden);
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_to_a_dot_folder_is_forbidden() {
        let (_dir, root) = site();
        std::fs::create_dir(root.join(".git")).unwrap();
        std::fs::write(root.join(".git/config"), "secret").unwrap();
        std::os::unix::fs::symlink(root.join(".git"), root.join("repo")).unwrap();
        assert_eq!(
            resolve_request(&root, "/repo/config", None),
            Target::Forbidden
        );
    }

    #[test]
    fn spa_mode_serves_the_fallback_only_for_extensionless_paths() {
        let (_dir, root) = site();
        let spa = Some("index.html");
        assert_eq!(
            resolve_request(&root, "/users/42", spa),
            Target::File(root.join("index.html"))
        );
        assert_eq!(resolve_request(&root, "/missing.js", spa), Target::NotFound);
        assert_eq!(resolve_request(&root, "/users/42", None), Target::NotFound);
        assert_eq!(
            resolve_request(&root, "/x", Some("../outside.txt")),
            Target::Forbidden
        );
    }

    #[test]
    fn a_missing_favicon_is_kubiqs_own() {
        let (_dir, root) = site();
        assert_eq!(
            resolve_request(&root, "/favicon.ico", None),
            Target::Favicon
        );
        std::fs::write(root.join("favicon.ico"), "mine").unwrap();
        assert_eq!(
            resolve_request(&root, "/favicon.ico", None),
            Target::File(root.join("favicon.ico"))
        );
    }

    #[test]
    fn a_request_head_is_bounded() {
        let mut big = b"GET / HTTP/1.1\r\nHost: x\r\nX-Pad: ".to_vec();
        big.extend(std::iter::repeat_n(b'a', MAX_HEAD + 10));
        big.extend_from_slice(b"\r\n\r\n");
        assert_eq!(read_head(&mut big.as_slice()), Err(HeadError::TooLarge));

        let mut many = String::from("GET / HTTP/1.1\r\n");
        for i in 0..=MAX_HEADERS {
            many.push_str(&format!("X-{i}: y\r\n"));
        }
        let head = read_head(&mut format!("{many}\r\n").as_bytes()).unwrap();
        assert!(matches!(parse_head(&head), Err(HeadError::TooLarge)));

        let two_hosts = b"GET / HTTP/1.1\r\nHost: a:1\r\nHost: b:1";
        assert!(matches!(parse_head(two_hosts), Err(HeadError::Malformed)));
    }

    /// A free loopback port, found by binding port 0.
    fn free_port() -> u16 {
        TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
    }

    /// One raw request and the whole answer, with a deadline.
    fn ask(port: u16, request: &[u8]) -> String {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let _ = stream.write_all(request);
        let mut answer = Vec::new();
        let _ = stream.read_to_end(&mut answer);
        String::from_utf8_lossy(&answer).into_owned()
    }

    #[test]
    fn a_publish_serves_refuses_and_stops() {
        let (_dir, root) = site();
        let mut publishes = Publishes::default();
        let project = ProjectId::generate();
        let client = kubiq_proto::bus::HOST_VOICE;
        let start = |publishes: &mut Publishes, rel: &str, port: u16, spa: Option<String>| {
            publishes.start(
                client,
                project,
                &root,
                rel,
                port,
                "localhost",
                spa,
                Mailbox::nowhere(),
            )
        };
        let port = free_port();
        assert!(
            start(&mut publishes, "", 0, None).is_err(),
            "port 0 is refused"
        );
        assert!(
            start(&mut publishes, "", port, Some("../x".into())).is_err(),
            "a fallback outside the folder is refused"
        );
        let info = start(&mut publishes, "", port, None).unwrap();
        assert_eq!(info.bind, "127.0.0.1", "localhost is the IPv4 loopback");
        assert_eq!(info.url, format!("http://127.0.0.1:{port}/"));
        assert!(
            start(&mut publishes, "", port + 1, None).is_err(),
            "a folder is published once"
        );
        let taken = start(&mut publishes, "docs", port, None).unwrap_err();
        assert!(
            taken.starts_with(&format!("Port {port} is in use")),
            "{taken}"
        );

        let host = format!("Host: 127.0.0.1:{port}\r\n");
        let ok = ask(port, format!("GET / HTTP/1.1\r\n{host}\r\n").as_bytes());
        assert!(ok.starts_with("HTTP/1.1 200 OK"), "{ok}");
        assert!(ok.contains("Connection: close"));
        assert!(ok.contains("X-Content-Type-Options: nosniff"));
        assert!(ok.contains("Cross-Origin-Resource-Policy: same-site"));
        assert!(ok.ends_with("home"));

        let moved = ask(
            port,
            format!("GET /docs?q=1 HTTP/1.1\r\n{host}\r\n").as_bytes(),
        );
        assert!(moved.starts_with("HTTP/1.1 301"), "{moved}");
        assert!(moved.contains("Location: /docs/?q=1"));

        let rebound = ask(
            port,
            format!("GET / HTTP/1.1\r\nHost: evil.example:{port}\r\n\r\n").as_bytes(),
        );
        assert!(rebound.starts_with("HTTP/1.1 403"), "{rebound}");
        assert!(rebound.ends_with("Use this computer's IP address, not its name.\n"));

        let secret = ask(
            port,
            format!("GET /server.pem HTTP/1.1\r\n{host}\r\n").as_bytes(),
        );
        assert!(secret.starts_with("HTTP/1.1 403"), "{secret}");

        let post = ask(
            port,
            format!("POST / HTTP/1.1\r\n{host}Content-Length: 0\r\n\r\n").as_bytes(),
        );
        assert!(post.starts_with("HTTP/1.1 405"), "{post}");

        let mut oversized = format!("GET / HTTP/1.1\r\n{host}X-Pad: ").into_bytes();
        oversized.extend(std::iter::repeat_n(b'a', MAX_HEAD + 100));
        oversized.extend_from_slice(b"\r\n\r\n");
        let refused = ask(port, &oversized);
        assert!(refused.starts_with("HTTP/1.1 431"), "{refused}");

        let stopped = publishes.stop_where(|publish, _| publish.project_id == project);
        assert_eq!(stopped, vec![(project, info.id)]);
        assert!(publishes.list().is_empty());
        // The accept thread drops the listener within one poll.
        let deadline = Instant::now() + Duration::from_secs(1);
        while TcpListener::bind(("127.0.0.1", port)).is_err() {
            assert!(Instant::now() < deadline, "the port was not freed");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn an_idle_connection_times_out() {
        let (_dir, root) = site();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut client = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let (stream, _) = listener.accept().unwrap();
        let info = PublishInfo {
            id: PublishId::generate(),
            project_id: ProjectId::generate(),
            rel_path: String::new(),
            bind: "127.0.0.1".to_string(),
            port,
            url: url_for(Ipv4Addr::LOCALHOST.into(), port),
            spa_fallback: None,
        };
        let site = Site {
            shared: Arc::new(Shared::new(info, root, Mailbox::nowhere())),
            spa: None,
            bind: Ipv4Addr::LOCALHOST.into(),
            port,
            read_timeout: Duration::from_millis(100),
            write_timeout: Duration::from_millis(100),
        };
        let server = std::thread::spawn(move || connection(stream, &site));
        client
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut answer = Vec::new();
        let started = Instant::now();
        let _ = client.read_to_end(&mut answer);
        assert!(
            answer.is_empty(),
            "a silent client is closed without an answer"
        );
        assert!(started.elapsed() < Duration::from_secs(2));
        server.join().unwrap();
    }

    // ── following a folder ──────────────────────────────────────────

    /// A project with `site/a/public/index.html`, and `public` published under `rel`.
    struct Followed {
        _dir: tempfile::TempDir,
        project: PathBuf,
        project_id: ProjectId,
        publishes: Publishes,
        info: PublishInfo,
    }

    fn followed(rel: &str) -> Followed {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("project")).unwrap();
        let project = dir.path().join("project").canonicalize().unwrap();
        std::fs::create_dir_all(project.join(rel)).unwrap();
        std::fs::write(project.join(rel).join("index.html"), "followed").unwrap();
        let project_id = ProjectId::generate();
        let mut publishes = Publishes::default();
        let info = publishes
            .start(
                kubiq_proto::bus::HOST_VOICE,
                project_id,
                &project,
                rel,
                free_port(),
                "127.0.0.1",
                None,
                Mailbox::nowhere(),
            )
            .unwrap();
        Followed {
            _dir: dir,
            project,
            project_id,
            publishes,
            info,
        }
    }

    impl Followed {
        /// Ask to follow an edit, make it on disk, and wait for the publish to settle.
        fn edit(&mut self, from: &str, to: Option<&str>, op: PathOp, apply: impl FnOnce(&Path)) {
            self.publishes
                .follow_edit(self.project_id, &self.project, from, to, op);
            apply(&self.project);
            let deadline = Instant::now() + Duration::from_secs(3);
            while self
                .publishes
                .live
                .iter()
                .any(|live| live.shared.following.load(Ordering::Acquire) > 0)
            {
                assert!(Instant::now() < deadline, "the follow never settled");
                std::thread::sleep(Duration::from_millis(5));
            }
        }

        fn rel_path(&self) -> Option<String> {
            self.publishes
                .list()
                .first()
                .map(|info| info.rel_path.clone())
        }

        fn page(&self) -> String {
            ask(
                self.info.port,
                format!(
                    "GET / HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n\r\n",
                    self.info.port
                )
                .as_bytes(),
            )
        }
    }

    #[test]
    fn a_renamed_folder_keeps_its_publish_and_url() {
        let mut f = followed("public");
        f.edit("public", Some("www"), PathOp::Move, |p| {
            std::fs::rename(p.join("public"), p.join("www")).unwrap();
        });
        assert_eq!(f.rel_path().as_deref(), Some("www"));
        let listed = f.publishes.list();
        assert_eq!((listed[0].id, listed[0].port), (f.info.id, f.info.port));
        assert!(
            f.page().ends_with("followed"),
            "the same URL serves the moved folder"
        );
    }

    #[test]
    fn a_renamed_ancestor_re_keys_the_publish() {
        let mut f = followed("a/public");
        f.edit("a", Some("b"), PathOp::Move, |p| {
            std::fs::rename(p.join("a"), p.join("b")).unwrap();
        });
        assert_eq!(f.rel_path().as_deref(), Some("b/public"));
        assert!(f.page().ends_with("followed"));
    }

    #[test]
    fn a_folder_moved_into_another_folder_is_followed() {
        let mut f = followed("public");
        std::fs::create_dir(f.project.join("nested")).unwrap();
        f.edit("public", Some("nested/public"), PathOp::Move, |p| {
            std::fs::rename(p.join("public"), p.join("nested/public")).unwrap();
        });
        assert_eq!(f.rel_path().as_deref(), Some("nested/public"));
        assert!(f.page().ends_with("followed"));
    }

    #[test]
    fn a_move_somewhere_private_stops_the_publish() {
        let mut f = followed("public");
        f.edit("public", Some(".hidden"), PathOp::Move, |p| {
            std::fs::rename(p.join("public"), p.join(".hidden")).unwrap();
        });
        assert!(f.publishes.list().is_empty());
    }

    #[test]
    fn a_deleted_ancestor_stops_the_publish() {
        let mut f = followed("a/public");
        f.edit("a", None, PathOp::Delete, |p| {
            std::fs::remove_dir_all(p.join("a")).unwrap();
        });
        assert!(f.publishes.list().is_empty());
    }

    #[test]
    fn an_edit_that_never_lands_changes_nothing() {
        let mut f = followed("public");
        // Following is asked for, but the worker refused the move: nothing happens on disk.
        f.publishes.follow_edit(
            f.project_id,
            &f.project,
            "public",
            Some("www"),
            PathOp::Move,
        );
        assert_eq!(f.rel_path().as_deref(), Some("public"));
        assert!(
            f.page().ends_with("followed"),
            "a pending follow does not stop serving"
        );
    }

    #[test]
    fn a_folder_removed_outside_kubiq_stops_on_the_next_request() {
        let f = followed("public");
        std::fs::remove_dir_all(f.project.join("public")).unwrap();
        assert!(f.page().starts_with("HTTP/1.1 404"));
        assert!(f.publishes.list().is_empty());
    }
}
