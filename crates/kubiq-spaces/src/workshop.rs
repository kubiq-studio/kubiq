//! The files of the spaces that a person writes: the list of them, the editor's reads and writes,
//! the check, the copy and the package.
//!
//! The interface asks with [`WorkOp`] and does no I/O. A request names a space by its path, and
//! each one but [`WorkOp::Add`] is refused for a path that is neither on the list nor open. A file
//! is named by its path in the space, and it never leaves it.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use semver::Version;
use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::api;
use crate::bundle::{self, Bundle};
use crate::grants::{self, sha256_hex};
use crate::manifest::{self, Manifest};
use crate::manifest_edit::{self, key_place};
use crate::package::{self, EXTENSION, MAX_ENTRIES, MAX_FILE, MAX_TOTAL};
use crate::paths;
use crate::permissions::Risk;
use crate::proto::{Event, Source};
use crate::runtime::loader;
use crate::signing::SecretKey;
use crate::template;
use crate::testing::Setup;
use crate::work::CONFLICT;
pub use crate::work::*;

/// The largest file that the editor opens.
pub const MAX_TEXT: u64 = 2 << 20;
/// The packages of the user, in the library.
const PACKAGES: &str = "packages";
/// The paths that the user added, in the library.
const ADDED: &str = "added.json";
/// The folder that published each id last, in the library.
const PUBLISHERS: &str = "publishers.json";

/// Where the workshop finds and puts spaces.
#[derive(Clone)]
pub struct Config {
    /// The folder of the user's own spaces. It is made on the first write.
    pub library: PathBuf,
    /// The built-in showcases, one folder or package each.
    pub examples: PathBuf,
    /// The private key that signs what the user publishes. The first publish makes it.
    pub key: PathBuf,
}

/// The worker of one host. The operations run in the order in which they were asked.
pub(crate) struct Workshop {
    queue: flume::Sender<Job>,
    events: flume::Sender<Event>,
    /// The word that stops each publish that has no answer yet, by its ticket.
    publishing: Publishing,
}

type Publishing = Arc<Mutex<HashMap<u64, Arc<AtomicBool>>>>;

/// What a publish says while it runs, and the word that stops it.
#[derive(Default)]
struct Watch {
    cancel: Arc<AtomicBool>,
    /// The ticket and who hears it. `None` for a caller that hears nothing.
    events: Option<(u64, flume::Sender<Event>)>,
}

impl Watch {
    fn tell(&self, step: Step, done: u32, total: u32) {
        if let Some((ticket, events)) = &self.events {
            let progress = Progress { step, done, total };
            let ticket = *ticket;
            let _ = events.send(Event::WorkProgress { ticket, progress });
        }
    }

    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

struct Job {
    ticket: u64,
    slow: bool,
    op: WorkOp,
    /// The project that the request names, and how a test runs.
    setup: Setup,
    /// The paths of the open instances.
    open: Vec<PathBuf>,
    watch: Watch,
}

impl Workshop {
    pub fn start(config: Config, events: flume::Sender<Event>) -> Workshop {
        let (queue, jobs) = flume::unbounded::<Job>();
        let publishing = Publishing::default();
        let (to, held) = (events.clone(), publishing.clone());
        let _ = std::thread::Builder::new()
            .name("spaces-workshop".into())
            .spawn(move || {
                for job in jobs.iter() {
                    let ticket = job.ticket;
                    let (config, events, held) = (config.clone(), events.clone(), held.clone());
                    let answer = move || {
                        let work = std::panic::AssertUnwindSafe(|| {
                            run_watched(&config, &job.setup, &job.open, job.op, &job.watch)
                        });
                        let result = std::panic::catch_unwind(work)
                            .unwrap_or_else(|_| Err("The host failed inside this request.".into()));
                        held.lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .remove(&ticket);
                        let _ = events.send(Event::Work { ticket, result });
                    };
                    // A test runs for seconds, and a save must not wait for it.
                    if job.slow {
                        let name = "spaces-test".to_string();
                        let _ = std::thread::Builder::new().name(name).spawn(answer);
                    } else {
                        answer();
                    }
                }
            });
        Workshop {
            queue,
            events: to,
            publishing,
        }
    }

    pub fn ask(&self, ticket: u64, setup: Setup, op: WorkOp, open: Vec<PathBuf>) {
        let mut watch = Watch::default();
        if matches!(op, WorkOp::Publish { .. }) {
            // Before the queue, so that a cancel right after finds it.
            watch.events = Some((ticket, self.events.clone()));
            self.held().insert(ticket, watch.cancel.clone());
        }
        let _ = self.queue.send(Job {
            ticket,
            slow: matches!(op, WorkOp::Test { .. } | WorkOp::Publish { .. }),
            op,
            setup,
            open,
            watch,
        });
    }

    /// Stop the publish of this ticket, if one runs.
    pub fn cancel(&self, ticket: u64) {
        if let Some(cancel) = self.held().get(&ticket) {
            cancel.store(true, Ordering::Relaxed);
        }
    }

    /// The window is gone, so nobody waits for its publishes.
    pub fn cancel_all(&self) {
        for cancel in self.held().values() {
            cancel.store(true, Ordering::Relaxed);
        }
    }

    fn held(&self) -> MutexGuard<'_, HashMap<u64, Arc<AtomicBool>>> {
        self.publishing.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Do one operation. `setup` names the project whose spaces are on the list, and `open` are the
/// paths of the open instances.
pub fn run(
    config: &Config,
    setup: &Setup,
    open: &[PathBuf],
    op: WorkOp,
) -> Result<WorkReply, String> {
    run_watched(config, setup, open, op, &Watch::default())
}

fn run_watched(
    config: &Config,
    setup: &Setup,
    open: &[PathBuf],
    op: WorkOp,
    watch: &Watch,
) -> Result<WorkReply, String> {
    let shop = Shop {
        config,
        setup,
        project: setup.project.as_deref(),
        open,
        watch,
    };
    shop.run(op).map_err(|e| format!("{e:#}"))
}

type Result2<T> = anyhow::Result<T>;

macro_rules! refuse {
    ($($text:tt)*) => { return Err(anyhow::anyhow!($($text)*)) };
}

struct Shop<'a> {
    config: &'a Config,
    setup: &'a Setup,
    project: Option<&'a Path>,
    open: &'a [PathBuf],
    watch: &'a Watch,
}

/// A space that a request may name.
struct Known {
    root: PathBuf,
    kind: Kind,
    forgettable: bool,
}

/// Two windows have two hosts and one library.
fn library_lock() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// Held while a package goes into the registry, so that two do not take one version. A holder may
/// take the lock of the library, and nobody takes them the other way round.
fn registry_lock() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// An id for a new space. The end is random, because a package of the user has its data and its
/// permissions by the id, and two spaces can have one name.
pub fn new_id(slug: &str) -> Result2<String> {
    let mut tail = [0u8; 4];
    getrandom::fill(&mut tail)
        .map_err(|e| anyhow::anyhow!("The system gives no randomness: {e}"))?;
    Ok(format!("local.{slug}-{:08x}", u32::from_be_bytes(tail)))
}

/// Refuse to write over a published version. A package without a signature can go, because nobody
/// published it. One that does not open stays, because it can be a published one that is damaged.
fn free(package: &Path, version: &str) -> Result2<()> {
    if !package.try_exists().unwrap_or(true) {
        return Ok(());
    }
    match Bundle::open(package) {
        Ok(bundle) if bundle.signer().is_none() => Ok(()),
        Ok(_) => refuse!(
            "Version {version} is published, and a version never changes. Pick a higher one."
        ),
        Err(why) => refuse!(
            "The registry has a package of version {version} that does not open, and that file is never replaced. Pick a higher version. {}: {why:#}",
            package.display()
        ),
    }
}

/// The version to publish next: the one of the manifest while it is newer than each of `published`,
/// and else the one after the newest. After a prerelease comes its release.
fn next_version(current: &str, published: &[Version]) -> String {
    let newest = published.iter().max();
    let now = Version::parse(current).ok();
    match (newest, now) {
        (None, Some(_)) => current.into(),
        (Some(newest), Some(now)) if now.cmp_precedence(newest).is_gt() => current.into(),
        (Some(newest), _) => {
            let patch = match newest.pre.is_empty() {
                true => newest.patch.saturating_add(1),
                false => newest.patch,
            };
            format!("{}.{}.{patch}", newest.major, newest.minor)
        }
        (None, None) => "0.1.0".into(),
    }
}

/// A file of the library that Kubiq writes. One that is not there is empty.
fn stored<T: DeserializeOwned + Default>(file: &Path) -> Result2<T> {
    let text = match std::fs::read_to_string(file) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(T::default()),
        Err(e) => refuse!("Cannot read {}: {e}", file.display()),
    };
    serde_json::from_str(&text).map_err(|e| anyhow::anyhow!("{} is damaged: {e}", file.display()))
}

fn real(path: &Path) -> Option<PathBuf> {
    path.canonicalize().ok()
}

fn text_of(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn leaf(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn is_package(path: &Path) -> bool {
    path.extension().is_some_and(|e| e == EXTENSION)
}

impl Shop<'_> {
    fn run(&self, op: WorkOp) -> Result2<WorkReply> {
        Ok(match op {
            WorkOp::List => WorkReply::List {
                spaces: self.known().iter().map(listed).collect(),
            },
            WorkOp::Add { path } => self.add(&path)?,
            WorkOp::Forget { path } => self.forget(&path)?,
            WorkOp::Clone { path, name, place } => self.clone(&path, &name, place)?,
            WorkOp::New {
                name,
                template,
                place,
            } => self.new_space(&name, &template, place)?,
            WorkOp::Files { path } => files(&self.find(&path)?)?,
            WorkOp::Read { path, file } => {
                let bundle = Bundle::open(&self.find(&path)?.root)?;
                WorkReply::Text(read(&bundle, &file)?)
            }
            WorkOp::Write {
                path,
                file,
                text,
                hash,
            } => WorkReply::Written {
                hash: write(&self.find(&path)?, &file, &text, hash.as_deref())?,
            },
            WorkOp::Rename { path, file, to } => rename(&self.find(&path)?, &file, &to)?,
            WorkOp::Delete { path, file } => delete(&self.find(&path)?, &file)?,
            WorkOp::PinLibs { path } => WorkReply::Written {
                hash: pin(&self.find(&path)?)?,
            },
            WorkOp::Test { path, file } => {
                let root = self.find(&path)?.root;
                WorkReply::Tested(
                    crate::testing::run(&root, file.as_deref(), self.setup)
                        .map_err(anyhow::Error::msg)?,
                )
            }
            WorkOp::Check { path } => WorkReply::Checked(check(&self.find(&path)?.root)),
            WorkOp::Pack { path } => self.pack(&path)?,
            WorkOp::Next { path } => self.next(&path)?,
            WorkOp::Publish {
                path,
                version,
                agreed,
            } => self.publish(&path, &version, agreed.as_deref())?,
        })
    }

    /// The spaces of a folder, by name. A name that `ignored` has is a copy in the making. A link
    /// that leads out of `home` is no space of it, because a space from elsewhere can have powers
    /// that the user gave to it there.
    fn inside(&self, folder: &Path, home: &Path, kind: Kind, out: &mut Vec<Known>) {
        let Some(home) = real(home) else { return };
        let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
        let mut found: Vec<PathBuf> = entries
            .map(|e| e.path())
            .filter(|p| !leaf(p).starts_with('.'))
            .filter(|p| match p.is_dir() {
                true => p.join(manifest::FILE).is_file(),
                // The packages of the library are on the list by their path.
                false => kind == Kind::Example && is_package(p),
            })
            .filter_map(|p| real(&p))
            .filter(|p| p.starts_with(&home))
            .collect();
        found.sort();
        out.extend(found.into_iter().map(|root| Known {
            kind: match root.is_dir() {
                true => kind,
                false => Kind::Package,
            },
            root,
            forgettable: false,
        }));
    }

    /// Everything on the list, in its order.
    fn known(&self) -> Vec<Known> {
        let mut out = Vec::new();
        let (examples, library) = (&self.config.examples, &self.config.library);
        self.inside(examples, examples, Kind::Example, &mut out);
        self.inside(library, library, Kind::Mine, &mut out);
        if let Some(project) = self.project {
            // A repository can be one space.
            if let Some(root) = real(project).filter(|p| p.join(manifest::FILE).is_file()) {
                // One of the library that is open as a project is on the list once.
                out.retain(|k| k.kind != Kind::Mine || k.root != root);
                out.push(Known {
                    root,
                    kind: Kind::Project,
                    forgettable: false,
                });
            }
            self.inside(&project.join(IN_PROJECT), project, Kind::Project, &mut out);
        }
        // A damaged list hides what was added, and nothing else.
        for path in self.added().unwrap_or_default() {
            // One that is not there any more stays on the list, and says so.
            let root = real(&path).unwrap_or(path);
            if !out.iter().any(|k| k.root == root) {
                out.push(Known {
                    kind: match is_package(&root) {
                        true => Kind::Package,
                        false => Kind::Added,
                    },
                    root,
                    forgettable: true,
                });
            }
        }
        out
    }

    /// The space of a request.
    fn find(&self, path: &str) -> Result2<Known> {
        let Some(root) = real(Path::new(path)) else {
            refuse!("`{path}` is not there any more.");
        };
        if let Some(known) = self.known().into_iter().find(|k| k.root == root) {
            return Ok(known);
        }
        if self.open.iter().any(|o| real(o).as_ref() == Some(&root)) {
            return Ok(Known {
                kind: match root.is_dir() {
                    true => Kind::Added,
                    false => Kind::Package,
                },
                root,
                forgettable: false,
            });
        }
        refuse!("`{path}` is not on the list of spaces. Add it first.")
    }

    fn list_file(&self) -> PathBuf {
        self.config.library.join(ADDED)
    }

    fn added(&self) -> Result2<Vec<PathBuf>> {
        stored(&self.list_file())
    }

    fn change_added(&self, change: impl FnOnce(&mut Vec<PathBuf>)) -> Result2<()> {
        let _lock = library_lock();
        let mut added = self.added()?;
        change(&mut added);
        std::fs::create_dir_all(&self.config.library)?;
        let text = serde_json::to_string_pretty(&added)?;
        crate::powers::write_atomic(&self.list_file(), text.as_bytes())?;
        Ok(())
    }

    fn put_on_list(&self, root: &Path) -> Result2<Listed> {
        if !self.known().iter().any(|k| k.root == root) {
            self.change_added(|added| added.push(root.to_path_buf()))?;
        }
        let known = self.known().into_iter().find(|k| k.root == root);
        match known {
            Some(known) => Ok(listed(&known)),
            None => refuse!("`{}` is not a space.", root.display()),
        }
    }

    fn add(&self, path: &str) -> Result2<WorkReply> {
        let Some(root) = real(Path::new(path)) else {
            refuse!("`{path}` does not exist.");
        };
        if root.is_dir() {
            if !root.join(manifest::FILE).is_file() {
                refuse!("`{path}` has no {}, so it is not a space.", manifest::FILE);
            }
        } else if is_package(&root) {
            package::open(&root)?;
        } else {
            refuse!("`{path}` is not a folder and not a .{EXTENSION} package.");
        }
        Ok(WorkReply::Space {
            space: self.put_on_list(&root)?,
            left_out: Vec::new(),
        })
    }

    fn forget(&self, path: &str) -> Result2<WorkReply> {
        let given = PathBuf::from(path);
        let root = real(&given).unwrap_or_else(|| given.clone());
        let on_list = |p: &PathBuf| *p == given || real(p).unwrap_or_else(|| p.clone()) == root;
        if !self.added()?.iter().any(on_list) {
            refuse!("`{path}` is not one that you added, so it stays on the list.");
        }
        self.change_added(|added| added.retain(|p| !on_list(p)))?;
        Ok(WorkReply::Forgotten)
    }

    /// Fill a new folder of the library and give it its name at the end, so nobody sees a half of
    /// it. `fill` gets the folder, the name of the space and its id.
    fn make(
        &self,
        name: &str,
        place: Place,
        fill: impl FnOnce(&Path, &str, &str) -> Result2<Vec<String>>,
    ) -> Result2<WorkReply> {
        let name = name.trim();
        if name.is_empty() {
            refuse!("Give the space a name.");
        }
        let lock = library_lock();
        let (home, kind) = match &place {
            Place::Library => (self.config.library.clone(), Kind::Mine),
            Place::Folder(folder) => {
                let folder = PathBuf::from(folder);
                if !folder.is_absolute() || !folder.is_dir() {
                    refuse!("`{}` is not a folder of this machine.", folder.display());
                }
                // Before the work, because a damaged list cannot take the space.
                self.added()?;
                (folder, Kind::Added)
            }
            Place::Project => match self.project {
                Some(project) => (project.join(IN_PROJECT), Kind::Project),
                None => refuse!("Open a project first, or choose a folder."),
            },
        };
        if !matches!(place, Place::Folder(_)) {
            std::fs::create_dir_all(&home)?;
        }
        let library = home.canonicalize()?;
        // A link in a repository must not lead the new files out of the project.
        if let Some(project) = self.project.filter(|_| place == Place::Project)
            && !library.starts_with(project.canonicalize()?)
        {
            refuse!("`{IN_PROJECT}` of this project is a link that leads out of it.");
        }
        let slug: String = template::slug(name).chars().take(60).collect();
        let slug = slug.trim_end_matches('-');
        let taken = |s: &str| s == PACKAGES || library.join(s).symlink_metadata().is_ok();
        let (folder, name) = match taken(slug) {
            false => (slug.to_string(), name.to_string()),
            true => (2..)
                .map(|n| (format!("{slug}-{n}"), format!("{name} {n}")))
                .find(|(s, _)| !taken(s))
                .unwrap_or_default(),
        };
        let id = new_id(&folder)?;
        let work = library.join(format!(".{folder}.{}.new", std::process::id()));
        std::fs::create_dir(&work)?;
        let done = fill(&work, &name, &id);
        let root = library.join(&folder);
        let done = done.and_then(|left_out| {
            std::fs::rename(&work, &root)?;
            Ok(left_out)
        });
        if done.is_err() {
            // Only what this call wrote is in it.
            let _ = std::fs::remove_dir_all(&work);
        }
        let left_out = done?;
        drop(lock);
        let space = match kind {
            Kind::Added => self.put_on_list(&root)?,
            _ => listed(&Known {
                root,
                kind,
                forgettable: false,
            }),
        };
        Ok(WorkReply::Space { left_out, space })
    }

    fn new_space(&self, name: &str, template: &str, place: Place) -> Result2<WorkReply> {
        self.make(name, place, |folder, name, id| {
            let files = template::files(template, id, name).map_err(anyhow::Error::msg)?;
            for (rel, text) in files {
                if rel == manifest::FILE {
                    Manifest::parse(&text).map_err(anyhow::Error::msg)?;
                }
                put(folder, rel, text.as_bytes())?;
            }
            Ok(Vec::new())
        })
    }

    fn clone(&self, path: &str, name: &str, place: Place) -> Result2<WorkReply> {
        let from = self.find(path)?;
        let bundle = Bundle::open(&from.root)?;
        self.make(name, place, |folder, name, id| {
            let (files, left_out) = contents(&bundle)?;
            for (rel, data) in &files {
                if rel == manifest::FILE {
                    let text = std::str::from_utf8(data)?;
                    let renamed = respelled(text, &[("id", id), ("name", name)])?;
                    if Manifest::parse(text).is_ok() {
                        Manifest::parse(&renamed).map_err(anyhow::Error::msg)?;
                    }
                    put(folder, rel, renamed.as_bytes())?;
                } else {
                    put(folder, rel, data)?;
                }
            }
            Ok(left_out)
        })
    }

    fn pack(&self, path: &str) -> Result2<WorkReply> {
        let from = self.find(path)?;
        if from.kind == Kind::Package {
            refuse!("This is a package already.");
        }
        // Before the work, because a damaged list cannot take the package.
        self.added()?;
        let manifest = Bundle::folder(&from.root)?.manifest()?;
        let out = self.package_of(&manifest.space.id, &manifest.space.version)?;
        let _lock = registry_lock();
        free(&out, &manifest.space.version)?;
        let packed = package::pack(&from.root, Some(&out))?;
        self.packed(&out, packed)
    }

    /// Where the registry has this version.
    fn package_of(&self, id: &str, version: &str) -> Result2<PathBuf> {
        // A version is any text, and this is a file name.
        let plain = |c: char| match c.is_ascii_alphanumeric() || ".-_+".contains(c) {
            true => c,
            false => '-',
        };
        let version: String = version.chars().map(plain).collect();
        let packages = self.config.library.join(PACKAGES);
        std::fs::create_dir_all(&packages)?;
        Ok(packages
            .canonicalize()?
            .join(format!("{id}-{version}.{EXTENSION}")))
    }

    /// Put a package of the registry on the list.
    fn packed(&self, out: &Path, packed: package::Packed) -> Result2<WorkReply> {
        // From the disk and as a reader does it, so that what is given away is known to open.
        let manifest = package::open(out)?.manifest()?;
        self.put_on_list(out)?;
        Ok(WorkReply::Packed(Packed {
            path: text_of(out),
            name: manifest.space.name,
            version: manifest.space.version,
            bytes: packed.size,
            files: packed.files,
            sha256: packed.sha256,
            signer: packed.signer.map(|s| s.fingerprint()),
        }))
    }

    /// The published versions of an id. The files count and not the list, because a package that
    /// the user took off the list keeps its version. One that does not open counts by its name.
    fn versions(&self, id: &str) -> Vec<Version> {
        let start = format!("{id}-");
        let files = std::fs::read_dir(self.config.library.join(PACKAGES));
        files
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| is_package(p))
            .filter_map(|p| {
                let named = leaf(&p);
                let named = named.strip_prefix(&start)?;
                let read = Bundle::open(&p).and_then(|b| Ok((b.signer().is_some(), b.manifest()?)));
                let version = match &read {
                    Ok((signed, m)) if *signed && m.space.id == id => &m.space.version,
                    Ok(_) => return None,
                    Err(_) => named.strip_suffix(EXTENSION)?.strip_suffix('.')?,
                };
                Version::parse(version).ok()
            })
            .collect()
    }

    fn next(&self, path: &str) -> Result2<WorkReply> {
        let root = self.find(path)?.root;
        let space = Bundle::open(&root)?.manifest()?.space;
        Ok(WorkReply::Next {
            version: next_version(&space.version, &self.versions(&space.id)),
            taken: self.taken(&space.id, &root)?,
        })
    }

    fn publishers(&self) -> Result2<BTreeMap<String, PathBuf>> {
        stored(&self.config.library.join(PUBLISHERS))
    }

    /// Did another folder than this one publish the id?
    fn taken(&self, id: &str, root: &Path) -> Result2<Option<Taken>> {
        let folder = self.publishers()?.remove(id);
        let other = match &folder {
            Some(folder) => folder != root,
            None => !self.versions(id).is_empty(),
        };
        Ok(other.then(|| Taken {
            id: id.into(),
            folder: folder.map(|f| text_of(&f)),
        }))
    }

    /// Remember which folder published the id. The caller holds the lock of the registry.
    fn note_publisher(&self, id: &str, root: &Path) -> Result2<()> {
        let mut all = self.publishers()?;
        if all.insert(id.into(), root.into()).as_deref() != Some(root) {
            let text = serde_json::to_string_pretty(&all)?;
            crate::powers::write_atomic(&self.config.library.join(PUBLISHERS), text.as_bytes())?;
        }
        Ok(())
    }

    /// The gate of the registry: a version that nobody has, no problem, no failed test, and only
    /// then the signature. The package has the files that were tested, or there is none.
    fn publish(&self, path: &str, version: &str, agreed: Option<&str>) -> Result2<WorkReply> {
        let from = self.find(path)?;
        if !from.kind.editable() {
            refuse!("A package and an example are read-only. Clone it to publish it.");
        }
        let version = version.trim();
        package::ordered(version)?;
        self.added()?;
        let (text, manifest) = {
            let bundle = Bundle::folder(&from.root)?;
            (read(&bundle, manifest::FILE)?, bundle.manifest()?)
        };
        let out = self.package_of(&manifest.space.id, version)?;
        let id = &manifest.space.id;
        let allowed = || {
            free(&out, version)?;
            // An agent can write any id into a manifest, so the user decides about this one.
            if agreed != Some(id.as_str()) && self.taken(id, &from.root)?.is_some() {
                refuse!(
                    "Another folder published the id `{id}`. Close this dialog and publish again to see which one."
                );
            }
            Ok(())
        };
        allowed()?;
        let (mut tested_files, _) = package::collect(&from.root)?;
        // The names now, so that the number of parts is known before the first of them.
        let (bundle, names) =
            crate::testing::cases(&from.root, None).map_err(anyhow::Error::msg)?;
        // The check, each test, the package and the signature.
        let tests = names.len().max(1) as u32;
        let total = tests + 3;
        let watch = self.watch;
        watch.tell(Step::Check, 0, total);
        if watch.cancelled() {
            return Ok(WorkReply::Cancelled);
        }
        let problems = check(&from.root).errors();
        if problems > 0 {
            refuse!("The check found {problems} errors.");
        }
        if watch.cancelled() {
            return Ok(WorkReply::Cancelled);
        }
        let tested =
            crate::testing::run_cases(&from.root, &bundle, names, self.setup, &watch.cancel, |i| {
                watch.tell(Step::Test, 1 + i as u32, total)
            });
        // Before the failures, because a test that was cut short can fail.
        if watch.cancelled() {
            return Ok(WorkReply::Cancelled);
        }
        if let Some(case) = tested.cases.iter().find(|c| !c.failures.is_empty()) {
            refuse!(
                "{} of {} tests failed. {}: {}",
                tested.failed(),
                tested.cases.len(),
                case.name,
                case.failures[0]
            );
        }
        // Before the key, so that two first publishes make one.
        let _lock = registry_lock();
        allowed()?;
        if watch.cancelled() {
            return Ok(WorkReply::Cancelled);
        }
        watch.tell(Step::Pack, total - 2, total);
        let key = match self.config.key.exists() {
            true => SecretKey::load(&self.config.key)?,
            false => SecretKey::create(&self.config.key)?,
        };
        let mut toml = text.text.clone();
        let mut written = None;
        if manifest.space.version != version {
            toml = respelled(&text.text, &[("version", version)])?;
            written = Some(write(&from, manifest::FILE, &toml, Some(&text.hash))?);
        }
        tested_files.insert(manifest::FILE.into(), toml.into_bytes());
        let done = self.sign(&from.root, &out, &key, &tested_files, total);
        let published = matches!(done, Ok(WorkReply::Packed(_)));
        if let (false, Some(hash)) = (published, written) {
            // The version was not published, so the manifest does not say so.
            let _ = write(&from, manifest::FILE, &text.text, Some(&hash));
        }
        if published {
            watch.tell(Step::Sign, total, total);
            // The package is good without the note. Then the next publish asks the user.
            let _ = self.note_publisher(id, &from.root);
        }
        done
    }

    /// Sign a folder that still has these files, and put the package into the registry. When it
    /// fails or is cancelled, the registry has nothing new.
    fn sign(
        &self,
        root: &Path,
        out: &Path,
        key: &SecretKey,
        files: &package::Files,
        total: u32,
    ) -> Result2<WorkReply> {
        let made = out.with_file_name(format!(".{}.{}.new", leaf(out), std::process::id()));
        let done = package::pack_with(root, Some(&made), Some(key)).and_then(|packed| {
            self.watch.tell(Step::Sign, total - 1, total);
            let Bundle::Package { files: signed, .. } = package::open(&made)? else {
                refuse!("The package did not open.");
            };
            let same = signed.len() == files.len()
                && signed.iter().zip(files).all(|(a, b)| a.0 == b.0 && **a.1 == *b.1);
            if !same {
                refuse!("The files changed while the tests ran. Nothing was published. Publish it again.");
            }
            // The last moment for a cancel. From here on the publish completes.
            if self.watch.cancelled() {
                return Ok(WorkReply::Cancelled);
            }
            std::fs::rename(&made, out)?;
            self.packed(out, packed)
                .inspect_err(|_| drop(std::fs::remove_file(out)))
        });
        // It is there only when something failed before the rename.
        let _ = std::fs::remove_file(&made);
        done
    }
}

fn listed(known: &Known) -> Listed {
    let mut out = Listed {
        path: text_of(&known.root),
        id: String::new(),
        manifest: None,
        asks: Vec::new(),
        scopes: Vec::new(),
        signer: None,
        name: leaf(&known.root),
        description: String::new(),
        icon: None,
        version: String::new(),
        error: None,
        kind: known.kind,
        editable: known.kind.editable(),
        forgettable: known.forgettable,
    };
    if !known.root.exists() {
        out.error = Some("It is not there any more.".into());
        return out;
    }
    let read = Bundle::open(&known.root).and_then(|b| {
        let signer = b.signer().map(|s| s.fingerprint());
        Ok((b.manifest()?, signer))
    });
    match read {
        Ok((m, signer)) => {
            out.id.clone_from(&m.space.id);
            out.name.clone_from(&m.space.name);
            out.description.clone_from(&m.space.description);
            out.icon.clone_from(&m.space.icon);
            out.version.clone_from(&m.space.version);
            out.asks = grants::asks(&m, &grants::Asker::default());
            out.scopes = crate::scopes::wanted(&m).into_iter().collect();
            out.signer = signer;
            out.manifest = Some(Box::new(m));
        }
        Err(why) => out.error = Some(format!("{why:#}")),
    }
    out
}

/// Write one file of a folder that this process has just made.
fn put(folder: &Path, rel: &str, data: &[u8]) -> Result2<()> {
    let target = folder.join(rel);
    std::fs::create_dir_all(target.parent().unwrap_or(folder))?;
    Ok(std::fs::write(target, data)?)
}

type Contents = (BTreeMap<String, Vec<u8>>, Vec<String>);

/// The files that a copy takes, and the names of those that it does not. What a package leaves out
/// is not named. A link that leads out of the space, or to a folder, is.
fn contents(bundle: &Bundle) -> Result2<Contents> {
    let root = match bundle {
        Bundle::Package { files, .. } => {
            let files = files.iter().map(|(n, d)| (n.clone(), d.as_ref().clone()));
            return Ok((files.collect(), Vec::new()));
        }
        Bundle::Folder { root } => root,
    };
    let (mut files, mut left_out, mut total) = (BTreeMap::new(), Vec::new(), 0u64);
    let mut todo = vec![String::new()];
    while let Some(folder) = todo.pop() {
        for entry in std::fs::read_dir(root.join(&folder))? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if bundle::ignored(&name) {
                continue;
            }
            let rel = match folder.as_str() {
                "" => name,
                folder => format!("{folder}/{name}"),
            };
            let kind = entry.file_type()?;
            if kind.is_dir() {
                todo.push(rel);
                continue;
            }
            // `confine` follows a link, and refuses one that leaves the root.
            let Some(path) = bundle::confine(root, &rel).ok().filter(|p| p.is_file()) else {
                left_out.push(rel);
                continue;
            };
            let size = path.metadata()?.len();
            total += size;
            if size > MAX_FILE || total > MAX_TOTAL || files.len() >= MAX_ENTRIES {
                refuse!(
                    "The space is too large to copy. The limits are {} MiB for `{rel}`, {} MiB for all files and {MAX_ENTRIES} files.",
                    MAX_FILE >> 20,
                    MAX_TOTAL >> 20
                );
            }
            files.insert(rel, std::fs::read(path)?);
        }
    }
    left_out.sort();
    Ok((files, left_out))
}

/// The manifest with other values for these keys of `[space]`. Everything else stays as it is
/// written.
fn respelled(text: &str, values: &[(&str, &str)]) -> Result2<String> {
    #[derive(Deserialize)]
    struct Head {
        space: BTreeMap<String, toml::Spanned<toml::Value>>,
    }
    let head: Head =
        toml::from_str(text).map_err(|e| anyhow::anyhow!("{}: {}", manifest::FILE, e.message()))?;
    let mut edits = Vec::new();
    for (key, value) in values {
        let Some(old) = head.space.get(*key) else {
            refuse!("{} has no `space.{key}`.", manifest::FILE);
        };
        edits.push((old.span(), template::quoted(value)));
    }
    // From the end, so the places before it stay right.
    edits.sort_by_key(|(span, _)| std::cmp::Reverse(span.start));
    let mut out = text.to_string();
    for (span, value) in edits {
        out.replace_range(span, &value);
    }
    Ok(out)
}

/// Is the start of a file text?
fn looks_like_text(start: &[u8]) -> bool {
    !start.contains(&0)
        && match std::str::from_utf8(start) {
            Ok(_) => true,
            // The cut can go through a letter.
            Err(e) => e.error_len().is_none(),
        }
}

fn start_of(path: &Path) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut start = Vec::new();
    let file = std::fs::File::open(path).ok()?;
    file.take(1024).read_to_end(&mut start).ok()?;
    Some(start)
}

fn files(known: &Known) -> Result2<WorkReply> {
    let bundle = Bundle::open(&known.root)?;
    let mut out = Files {
        kind: known.kind,
        editable: known.kind.editable(),
        entry: None,
        files: Vec::new(),
        more: false,
    };
    if let Ok(manifest) = bundle.manifest() {
        out.entry = paths::normalize(&manifest.space.entry).filter(|e| bundle.is_file(e));
    }
    walk(&bundle, "", &mut out)?;
    Ok(WorkReply::Files(out))
}

fn walk(bundle: &Bundle, folder: &str, out: &mut Files) -> Result2<()> {
    let mut entries = bundle.list(folder)?;
    entries.sort_by_key(|e| (!e.dir, e.name.to_lowercase()));
    for entry in entries {
        if bundle::ignored(&entry.name) {
            continue;
        }
        if out.files.len() >= MAX_ENTRIES {
            out.more = true;
            return Ok(());
        }
        let path = match folder {
            "" => entry.name.clone(),
            folder => format!("{folder}/{}", entry.name),
        };
        let start = match bundle {
            Bundle::Folder { root } => {
                let Ok(real) = bundle::confine(root, &path) else {
                    continue;
                };
                // A link to a folder can lead back to where the walk is.
                if real.is_dir() && real != root.join(&path) {
                    continue;
                }
                match entry.dir {
                    true => None,
                    // A pipe would never answer.
                    false => Some(&real)
                        .filter(|p| p.is_file())
                        .and_then(|p| start_of(p)),
                }
            }
            Bundle::Package { files, .. } => files
                .get(&path)
                .map(|data| data[..data.len().min(1024)].to_vec()),
        };
        out.files.push(FileInfo {
            dir: entry.dir,
            size: entry.size,
            text: entry.size <= MAX_TEXT && start.is_some_and(|s| looks_like_text(&s)),
            path: path.clone(),
        });
        if entry.dir {
            walk(bundle, &path, out)?;
        }
    }
    Ok(())
}

/// The plain path of a file of a space. A name that is in no package is none of its files.
fn plain(file: &str) -> Result2<String> {
    match paths::normalize(file) {
        Some(p) if p.is_empty() => refuse!("Give the file a name."),
        Some(p) if p.split('/').any(bundle::ignored) => {
            refuse!(
                "`{file}` is not a file of a space. Names that start with a dot, `node_modules` and `target` are left out."
            )
        }
        Some(p) => Ok(p),
        None => refuse!("`{file}` leaves the space."),
    }
}

fn read(bundle: &Bundle, file: &str) -> Result2<Text> {
    let rel = plain(file)?;
    let size = match bundle {
        Bundle::Folder { root } => bundle::confine(root, &rel)
            .and_then(|p| p.metadata())
            .map(|m| m.len()),
        Bundle::Package { .. } => Ok(0),
    };
    let size = size.map_err(|e| anyhow::anyhow!("Cannot read `{rel}`: {e}"))?;
    let too_large = || {
        anyhow::anyhow!(
            "`{rel}` is larger than {} MiB, which is too large for the editor.",
            MAX_TEXT >> 20
        )
    };
    if size > MAX_TEXT {
        return Err(too_large());
    }
    let bytes = bundle
        .read(&rel)
        .map_err(|e| anyhow::anyhow!("Cannot read `{rel}`: {e}"))?;
    if bytes.len() as u64 > MAX_TEXT {
        return Err(too_large());
    }
    let hash = sha256_hex(&bytes);
    match String::from_utf8(bytes) {
        Ok(text) => Ok(Text { text, hash }),
        Err(_) => refuse!("`{rel}` is not text."),
    }
}

fn write(known: &Known, file: &str, text: &str, hash: Option<&str>) -> Result2<String> {
    if !known.kind.editable() {
        refuse!("A package and an example are read-only. Clone it to edit it.");
    }
    if text.len() as u64 > MAX_FILE {
        refuse!("The text is larger than {} MiB.", MAX_FILE >> 20);
    }
    let rel = plain(file)?;
    if hash.is_none() {
        // Folder by folder, so that no step goes through a link that leads out.
        for (at, _) in rel.match_indices('/') {
            let folder = bundle::confine_new(&known.root, &rel[..at])
                .map_err(|e| anyhow::anyhow!("Cannot make `{}`: {e}", &rel[..at]))?;
            if !folder.is_dir() {
                std::fs::create_dir(&folder)
                    .map_err(|e| anyhow::anyhow!("Cannot make `{}`: {e}", &rel[..at]))?;
            }
        }
    }
    let target = bundle::confine_new(&known.root, &rel)
        .map_err(|e| anyhow::anyhow!("Cannot write `{rel}`: {e}"))?;
    let mode = target.metadata().ok().map(|m| m.permissions());
    match (hash, std::fs::read(&target)) {
        (None, Err(e)) if e.kind() == std::io::ErrorKind::NotFound => {}
        (None, _) => refuse!("`{rel}` exists already."),
        (Some(hash), Ok(now)) if sha256_hex(&now) == hash => {}
        (Some(_), Ok(_)) => refuse!("{CONFLICT}: `{rel}` is not the one that you opened."),
        (Some(_), Err(e)) => refuse!("{CONFLICT}: `{rel}` cannot be read any more. {e}"),
    }
    crate::powers::write_atomic(&target, text.as_bytes())
        .map_err(|e| anyhow::anyhow!("Cannot write `{rel}`: {e}"))?;
    if let Some(mode) = mode {
        let _ = std::fs::set_permissions(&target, mode);
    }
    Ok(sha256_hex(text.as_bytes()))
}

/// The real path of a file that is there and may change.
fn own_file(known: &Known, rel: &str) -> Result2<PathBuf> {
    if !known.kind.editable() {
        refuse!("A package and an example are read-only. Clone it to edit it.");
    }
    if rel == manifest::FILE {
        refuse!("A space needs its {}, so the file stays.", manifest::FILE);
    }
    let path = bundle::confine(&known.root, rel)
        .map_err(|e| anyhow::anyhow!("Cannot find `{rel}`: {e}"))?;
    if !path.is_file() {
        refuse!("`{rel}` is not a file.");
    }
    // The name goes, and never what a link points at.
    bundle::confine_new(&known.root, rel).map_err(|e| anyhow::anyhow!("Cannot use `{rel}`: {e}"))
}

fn rename(known: &Known, file: &str, to: &str) -> Result2<WorkReply> {
    let (file, to) = (plain(file)?, plain(to)?);
    let from = own_file(known, &file)?;
    if to == manifest::FILE {
        refuse!("`{to}` exists already.");
    }
    if let Some((folder, _)) = to.rsplit_once('/') {
        for (at, _) in format!("{folder}/").match_indices('/') {
            let folder = bundle::confine_new(&known.root, &to[..at])
                .map_err(|e| anyhow::anyhow!("Cannot make `{}`: {e}", &to[..at]))?;
            if !folder.is_dir() {
                std::fs::create_dir(&folder)?;
            }
        }
    }
    let target = bundle::confine_new(&known.root, &to)
        .map_err(|e| anyhow::anyhow!("Cannot write `{to}`: {e}"))?;
    if target.symlink_metadata().is_ok() {
        refuse!("`{to}` exists already.");
    }
    std::fs::rename(from, target)
        .map_err(|e| anyhow::anyhow!("Cannot rename `{file}` to `{to}`: {e}"))?;
    Ok(WorkReply::Done)
}

fn delete(known: &Known, file: &str) -> Result2<WorkReply> {
    let file = plain(file)?;
    std::fs::remove_file(own_file(known, &file)?)
        .map_err(|e| anyhow::anyhow!("Cannot delete `{file}`: {e}"))?;
    Ok(WorkReply::Done)
}

/// Write the hash of each library into the manifest, and answer with the hash of the new text.
fn pin(known: &Known) -> Result2<String> {
    let bundle = Bundle::open(&known.root)?;
    let Text { mut text, hash } = read(&bundle, manifest::FILE)?;
    let manifest = Manifest::parse(&text).map_err(anyhow::Error::msg)?;
    for (name, lib) in &manifest.libs {
        let data = bundle
            .read(&lib.path)
            .map_err(|e| anyhow::anyhow!("Cannot read `{}`: {e}", lib.path))?;
        let sha = serde_json::Value::String(sha256_hex(&data));
        text = manifest_edit::set(&text, &["libs", name, "sha256"], &sha)
            .map_err(anyhow::Error::msg)?;
    }
    write(known, manifest::FILE, &text, Some(&hash))
}

/// What `package::check` does, but it goes on after an error, and it gives places.
fn check(root: &Path) -> Report {
    let mut report = Report::default();
    let bundle = match Bundle::open(root) {
        Ok(bundle) => bundle,
        Err(e) => {
            let text = format!("{e:#}");
            report.problems = vec![manifest_edit::problem(&text, None, Severity::Error)];
            return report;
        }
    };
    let text = match bundle.read_text(manifest::FILE) {
        Ok(text) => text,
        Err(e) => {
            let text = format!("Cannot read {}: {e}", manifest::FILE);
            report.problems = vec![manifest_edit::problem(&text, None, Severity::Error)];
            return report;
        }
    };
    let manifest = match Manifest::parse(&text) {
        Ok(manifest) => manifest,
        Err(why) => {
            report.problems = manifest_edit::problems(&text, &why);
            return report;
        }
    };
    let mut say = |level, key: &str, words: &str| {
        let problem = manifest_edit::problem(words, key_place(&text, key), level);
        report.problems.push(problem);
    };
    let line = match api::pick(api::lines(), manifest.space.api.as_deref()) {
        Ok(line) => line,
        Err(why) => {
            say(Severity::Error, "space.api", &why);
            return report;
        }
    };
    if manifest.space.api.is_none() {
        say(Severity::Warning, "space", &api::missing(line));
    }
    let (graph, faults) = loader::survey(&bundle, &manifest, line);
    for (name, lib) in &manifest.libs {
        let key = format!("libs.{name}");
        let path = paths::normalize(&lib.path).unwrap_or_default();
        // A library that a module imports was read above.
        if faults.iter().any(|f| f.file == path) {
            continue;
        }
        if let Err(e) = loader::load(&bundle, &manifest, line, &path) {
            say(Severity::Error, &key, &format!("{key}: {e}"));
        } else if lib.sha256.is_none() && bundle.source() == Source::Folder {
            let words = manifest_edit::unpinned(&key);
            say(Severity::Warning, &key, &words);
        }
    }
    report.problems.extend(faults.into_iter().map(|f| {
        // The entry is a key of the manifest.
        let entry = f.file == manifest::FILE && f.line == 0;
        let at = entry.then(|| key_place(&text, "space.entry")).flatten();
        let (line, col) = at.unwrap_or((f.line, f.col));
        Problem {
            level: Severity::Error,
            file: f.file,
            line,
            col,
            text: f.text,
        }
    }));
    let places = graph.deprecated_at.iter();
    let deprecated = places.zip(&graph.deprecated);
    report
        .problems
        .extend(deprecated.map(|((file, line, col), text)| Problem {
            level: Severity::Warning,
            file: file.clone(),
            line: *line,
            col: *col,
            text: text.clone(),
        }));
    report.problems.sort_by(|a, b| {
        let key = |p: &Problem| (p.level == Severity::Warning, p.file.clone(), p.line);
        key(a).cmp(&key(b))
    });
    report.api = Some(line.version.to_string());
    report.modules = graph.modules.len();
    let asks = grants::asks(&manifest, &grants::Asker::default());
    report.permissions = asks
        .into_iter()
        .map(|row| match row.risk {
            Risk::High => format!("{} (high risk)", row.text),
            _ => row.text,
        })
        .collect();
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_next_version_is_one_that_nobody_has() {
        let next = |now: &str, had: &[&str]| {
            let had: Vec<_> = had.iter().map(|v| Version::parse(v).unwrap()).collect();
            next_version(now, &had)
        };
        assert_eq!(next("0.1.0", &[]), "0.1.0");
        assert_eq!(next("0.1.0", &["0.1.0"]), "0.1.1");
        assert_eq!(next("0.1.0", &["0.1.9", "0.1.10"]), "0.1.11");
        assert_eq!(next("1.0.0", &["0.1.10"]), "1.0.0");
        assert_eq!(next("soon", &[]), "0.1.0");
        assert_eq!(next("soon", &["2.0.0"]), "2.0.1");
        // A prerelease is lower than its release.
        assert_eq!(next("1.0.0", &["1.0.0-rc.1"]), "1.0.0");
        assert_eq!(next("1.0.0-rc.1", &["1.0.0-rc.1"]), "1.0.0");
        assert_eq!(next("1.0.0-rc.10", &["1.0.0-rc.9"]), "1.0.0-rc.10");
        assert_eq!(next("1.0.0-rc.2", &["1.0.0-rc.1", "1.0.0"]), "1.0.1");
    }
}
