//! A project's API requests, host side: the collections, the values and secrets of this machine,
//! and each send. The contract is [`kubiq_proto::api`], and the engine is `kubiq-http`.
//!
//! - `store` — `apis.toml`, the source list
//! - `collection` — a collection's folder: its tree, and each change to a file
//! - `values` — `local/api-values.toml`: this machine's values, marks and allowed origins
//! - `secrets` — `local/api-secrets.toml`, sealed under the database family's per-install key
//! - `scope` — what a request is resolved against, and the mask
//! - `send` — one send, the variables of a request, and its curl command
//! - `history` — the masked sends of each request
//!
//! **Files belong to the folder a window shows, everything else to the project.** A linked
//! workspace has its own copy of a collection that is in the project's folder. The source list,
//! the values, the secrets and the history are its owner's.
//!
//! [`Api`] never blocks the coordinator. One ordered admin thread does the file work. A send gets
//! a thread of its own from there, so it sees a save that came before it.

mod collection;
mod history;
mod scope;
mod secrets;
mod send;
mod store;
mod values;

#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use kubiq_http::client::{Transport, UreqTransport};
use kubiq_proto::api::{
    ApiEnvironment, ApiEvent, ApiFile, ApiRequest, ApiSource, ApiTree, CollectionPlace, NewItem,
    SaveRefusal, SendFailure, SendSpec,
};
use kubiq_proto::bus::Mailbox;
use kubiq_proto::ids::{ApiSendId, ApiSourceId, ProjectId};
use kubiq_proto::messages::Message;

use crate::db::secrets::KeySource;
use crate::store::project_dir::{ProjectData, ProjectDirs, owner_of, relative_in, resolve_in};
use history::History;
use secrets::{ApiSecrets, Held, Key};
use values::Values;

/// Where to answer, and the folder the window shows.
#[derive(Clone)]
pub struct Ctx {
    /// The window that asked.
    pub asker: Mailbox,
    /// Every window.
    pub everyone: Mailbox,
    /// The project, or the linked workspace the window shows. Each answer names it.
    pub project_id: ProjectId,
    pub project_path: PathBuf,
    /// The workspace's name, the project's own for the main one: `{{kubiq.workspace}}`.
    pub workspace: String,
    /// The project and each of its linked workspaces. A change to what they share is said for each
    /// one, because a window knows only the id it shows.
    pub roots: Vec<ProjectId>,
}

impl Ctx {
    pub fn owner(&self) -> ProjectId {
        owner_of(self.project_id)
    }

    fn event(&self, event: ApiEvent) -> Message {
        Message::ApiEvent {
            project_id: self.project_id,
            event: Box::new(event),
        }
    }

    fn answer(&self, event: ApiEvent) {
        self.asker.send(self.event(event));
    }

    /// Say it to every window: about each root when `shared`, else about this one.
    fn tell(&self, shared: bool, event: ApiEvent) {
        if !shared {
            self.everyone.send(self.event(event));
            return;
        }
        let others = self.roots.iter().filter(|root| **root != self.project_id);
        for root in std::iter::once(&self.project_id).chain(others) {
            self.everyone.send(Message::ApiEvent {
                project_id: *root,
                event: Box::new(event.clone()),
            });
        }
    }
}

/// `path` of a project's setting as a real path: relative to the project's folder, from the home
/// folder, or absolute.
pub(crate) fn absolute(project: &Path, path: &str) -> PathBuf {
    if let Some(rest) = path.strip_prefix('~')
        && (rest.is_empty() || rest.starts_with('/'))
        && let Some(dirs) = directories::BaseDirs::new()
    {
        return dirs.home_dir().join(rest.trim_start_matches('/'));
    }
    PathBuf::from(resolve_in(project, path))
}

/// Where a source's collection is.
pub(crate) struct Place {
    pub root: PathBuf,
    /// The same files for each root of the project.
    pub shared: bool,
    pub internal: bool,
}

/// A send that has no `Done` yet.
struct Pending {
    ctx: Ctx,
    cancel: Arc<AtomicBool>,
}

pub(crate) struct Shared {
    root: PathBuf,
    dirs: ProjectDirs,
    pub secrets: ApiSecrets,
    pub transport: Arc<dyn Transport>,
    sends: Mutex<HashMap<ApiSendId, Pending>>,
    /// Whether a removed file goes to the platform's trash.
    trash: bool,
}

impl Shared {
    fn local(&self, ctx: &Ctx) -> ProjectData {
        ProjectData::under_config(&self.root, ctx.owner())
    }

    pub fn values_file(&self, ctx: &Ctx) -> PathBuf {
        self.local(ctx).api_values()
    }

    pub fn history(&self, ctx: &Ctx) -> History {
        History::new(self.local(ctx).api_history())
    }

    fn sources(&self, ctx: &Ctx) -> Result<Vec<ApiSource>, String> {
        store::load(&self.dirs.data(ctx.owner()).api_sources()).map_err(|error| error.to_string())
    }

    /// A source and its folder. The folder can be absent.
    pub fn place(&self, ctx: &Ctx, id: ApiSourceId) -> Result<(ApiSource, Place), String> {
        let source = self
            .sources(ctx)?
            .into_iter()
            .find(|source| source.id == id)
            .ok_or("The project has no such API source.")?;
        let place = self.place_of(ctx, &source)?;
        Ok((source, place))
    }

    fn place_of(&self, ctx: &Ctx, source: &ApiSource) -> Result<Place, String> {
        match &source.collection {
            CollectionPlace::Internal => Ok(Place {
                root: self.dirs.data(ctx.owner()).api_collection(source.id),
                shared: true,
                internal: true,
            }),
            CollectionPlace::Folder { path } => {
                let root = absolute(&ctx.project_path, path);
                if path.is_empty() || !root.is_absolute() {
                    return Err("The API source has no folder.".into());
                }
                Ok(Place {
                    root,
                    shared: Path::new(path).is_absolute() || path.starts_with('~'),
                    internal: false,
                })
            }
        }
    }

    /// End a send. Only the first caller says anything, so there is one `Done`.
    fn done(&self, id: ApiSendId, result: Result<Box<kubiq_proto::api::Exchange>, SendFailure>) {
        if let Some(pending) = lock(&self.sends).remove(&id) {
            pending.ctx.answer(ApiEvent::Done { id, result });
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// Ends its send when it is dropped, so a thread that never started or that panicked still
/// releases the tab.
struct Finish {
    shared: Arc<Shared>,
    id: ApiSendId,
}

impl Drop for Finish {
    fn drop(&mut self) {
        let why = "The send stopped because of an error in Kubiq.".to_string();
        self.shared.done(self.id, Err(SendFailure::Failed(why)));
    }
}

type Admin = Box<dyn FnOnce(&Arc<Shared>) + Send>;

/// The API family, as the coordinator holds it.
#[derive(Clone)]
pub struct Api {
    shared: Arc<Shared>,
    admin: flume::Sender<Admin>,
}

impl Api {
    /// The service under `root`, with its key in the OS keychain. Constructing does no I/O.
    pub fn new(root: PathBuf) -> Self {
        let keys: Arc<dyn KeySource> = Arc::new(crate::connectors::store::Store::open(&root));
        Self::with_parts(root, keys, Arc::new(UreqTransport), true)
    }

    /// The same, with the key and the network somewhere else: a test's.
    pub(crate) fn with_parts(
        root: PathBuf,
        keys: Arc<dyn KeySource>,
        transport: Arc<dyn Transport>,
        trash: bool,
    ) -> Self {
        let shared = Arc::new(Shared {
            dirs: ProjectDirs::new(root.clone()),
            secrets: ApiSecrets::new(root.clone(), keys),
            root,
            transport,
            sends: Mutex::default(),
            trash,
        });
        let (admin, queue) = flume::unbounded::<Admin>();
        let worker = shared.clone();
        let started = std::thread::Builder::new()
            .name("kubiq-api-admin".into())
            .spawn(move || {
                for job in queue {
                    job(&worker);
                }
            });
        if let Err(error) = started {
            tracing::warn!("the API requests have no thread: {error}");
        }
        Self { shared, admin }
    }

    fn on_admin(&self, job: impl FnOnce(&Arc<Shared>) + Send + 'static) {
        if self.admin.send(Box::new(job)).is_err() {
            tracing::warn!("the API thread is gone");
        }
    }

    /// Answer one request. Never blocks.
    pub fn handle(&self, ctx: Ctx, request: ApiRequest) {
        match request {
            // Not queued: a cancel must not wait behind a slow folder.
            ApiRequest::Cancel(id) => {
                if let Some(pending) = lock(&self.shared.sends).get(&id) {
                    pending.cancel.store(true, Ordering::Relaxed);
                }
                self.shared.done(id, Err(SendFailure::Cancelled));
            }
            ApiRequest::Send {
                id,
                spec,
                confirmed,
            } => self.send(ctx, id, spec, confirmed),
            ApiRequest::Find => self.on_admin(move |shared| {
                let shared = shared.clone();
                on_thread("kubiq-api-find", move || found(&shared, &ctx));
            }),
            request => self.on_admin(move |shared| {
                if let Err(reason) = answer(shared, &ctx, request) {
                    ctx.answer(ApiEvent::Refused { reason });
                }
            }),
        }
    }

    fn send(&self, ctx: Ctx, id: ApiSendId, spec: SendSpec, confirmed: bool) {
        let cancel = Arc::new(AtomicBool::new(false));
        {
            let mut sends = lock(&self.shared.sends);
            if sends.contains_key(&id) {
                tracing::warn!("an API send has the id of one that is not done");
                return;
            }
            sends.insert(
                id,
                Pending {
                    ctx: ctx.clone(),
                    cancel: cancel.clone(),
                },
            );
        }
        ctx.answer(ApiEvent::Started(id));
        let finish = Finish {
            shared: self.shared.clone(),
            id,
        };
        self.on_admin(move |_| {
            on_thread("kubiq-api-send", move || {
                let result = send::send(&finish.shared, &ctx, &spec, confirmed, &cancel);
                finish.shared.done(id, result);
            });
        });
    }
}

fn on_thread(name: &str, job: impl FnOnce() + Send + 'static) {
    if let Err(error) = std::thread::Builder::new().name(name.into()).spawn(job) {
        tracing::warn!("{name} has no thread: {error}");
    }
}

/// Answer one request on the admin thread. An `Err` is a [`ApiEvent::Refused`].
fn answer(shared: &Shared, ctx: &Ctx, request: ApiRequest) -> Result<(), String> {
    match request {
        ApiRequest::Sources => ctx.answer(ApiEvent::Sources(shared.sources(ctx)?)),
        ApiRequest::SetSources(sources) => set_sources(shared, ctx, sources)?,
        ApiRequest::Tree(id) => {
            let (source, place) = shared.place(ctx, id)?;
            ctx.answer(ApiEvent::Tree(tree(shared, ctx, &source, &place)?));
        }
        ApiRequest::Open(file) => {
            let result = shared
                .place(ctx, file.source)
                .and_then(|(_, place)| collection::open(&place.root, &file.path));
            ctx.answer(ApiEvent::Opened { file, result });
        }
        ApiRequest::Save { file, text, base } => save(shared, ctx, file, &text, &base)?,
        ApiRequest::Create {
            source: id,
            folder,
            item,
            name,
            text,
        } => {
            let made = shared.place(ctx, id).and_then(|(source, place)| {
                let path = create(&source, &place, &folder, item, &name, text.as_deref())?;
                Ok((source, place, path))
            });
            let result = match &made {
                Ok((_, _, path)) => Ok(ApiFile {
                    source: id,
                    path: path.clone(),
                }),
                Err(why) => Err(why.clone()),
            };
            ctx.answer(ApiEvent::Created {
                source: id,
                item,
                result,
            });
            if let Ok((source, place, path)) = made {
                // What is held for this path belongs to a file that went away outside Kubiq.
                if !elsewhere(ctx, &place) {
                    shared.history(ctx).remove(id, &path);
                }
                tell_tree(shared, ctx, &source, &place);
            }
        }
        ApiRequest::Rename { file, name } => {
            let (source, place) = shared.place(ctx, file.source)?;
            let old = collection::environment_at(&place.root, &file.path);
            let renamed = collection::rename(&place.root, &file.path, &name);
            // A refusal can come after the name in the file changed, so the tree is said anyway.
            if let Ok((from, to)) = &renamed {
                if let Some(old) = old {
                    environment_renamed(shared, ctx, &source, &place, &old, name.trim());
                }
                // The history is the project's. The file of another workspace has its old path.
                if !elsewhere(ctx, &place) {
                    shared.history(ctx).moved(source.id, from, to);
                }
                let at = |path: &String| ApiFile {
                    source: source.id,
                    path: path.clone(),
                };
                ctx.tell(
                    place.shared,
                    ApiEvent::Moved {
                        from: at(from),
                        to: at(to),
                    },
                );
            }
            tell_tree(shared, ctx, &source, &place);
            renamed?;
        }
        ApiRequest::Delete(file) => {
            let (source, place) = shared.place(ctx, file.source)?;
            let old = collection::environment_at(&place.root, &file.path);
            // The person's own folder keeps the file family's promise. An internal collection is
            // Kubiq's data, and its files are removed outright, as a wiki page is.
            let trash = shared.trash && !place.internal;
            let path = collection::delete(&place.root, &file.path, trash)?;
            if !elsewhere(ctx, &place) {
                shared.history(ctx).remove(source.id, &path);
            }
            if let Some(old) = old
                && !elsewhere(ctx, &place)
                && !collection::environments(&place.root)
                    .iter()
                    .any(|env| env.name == old)
            {
                forget_environment(shared, ctx, source.id, &old)?;
            }
            ctx.tell(
                place.shared,
                ApiEvent::Removed(ApiFile {
                    source: source.id,
                    path,
                }),
            );
            tell_tree(shared, ctx, &source, &place);
        }
        ApiRequest::Variables(spec) => {
            let result = send::variables(shared, ctx, &spec);
            ctx.answer(ApiEvent::Variables {
                spec: Box::new(spec),
                result,
            });
        }
        ApiRequest::Curl(spec) => {
            ctx.answer(ApiEvent::Curl(send::curl(shared, ctx, &spec)));
        }
        ApiRequest::SetValue {
            source,
            environment,
            name,
            value,
        } => {
            let (held, place) = shared.place(ctx, source)?;
            if value.is_some()
                && environment_of(shared, ctx, &held, &place, &environment)?.is_secret(&name)
            {
                return Err(format!("{name} is a secret. File its value as a secret."));
            }
            change(shared, ctx, &held, &place, |values| {
                let entry = values.entry(source, &environment);
                // A file can call this name a secret. Its new value asks for its origin again.
                entry.origins.remove(&name);
                match value {
                    Some(value) => entry.values.insert(name, value),
                    None => entry.values.remove(&name),
                };
            })?;
        }
        ApiRequest::SetSecret {
            source,
            environment,
            name,
            value,
        } => {
            let (held, place) = shared.place(ctx, source)?;
            // The origins go first: a new value never has the old one's, whatever fails after.
            Values::edit(&shared.values_file(ctx), |values| {
                let entry = values.entry(source, &environment);
                entry.origins.remove(&name);
                // From when the name was a plain variable. It would win over the secret.
                entry.values.remove(&name);
            })
            .map_err(|error| error.to_string())?;
            match value {
                Some(value) if !value.expose().is_empty() => shared.secrets.set(
                    ctx.owner(),
                    Held {
                        key: Key {
                            source,
                            environment,
                            name,
                        },
                        value: value.expose().to_string(),
                    },
                ),
                _ => shared.secrets.forget(ctx.owner(), source, |key| {
                    key.environment == environment && key.name == name
                }),
            }
            .map_err(|error| format!("The secret was not saved: {error}"))?;
            tell_values(shared, ctx, &held, &place);
        }
        ApiRequest::AllowOrigin {
            source,
            environment,
            origin,
            secrets,
        } => {
            let (held, place) = shared.place(ctx, source)?;
            let env = environment_of(shared, ctx, &held, &place, &environment)?;
            change(shared, ctx, &held, &place, |values| {
                for name in secrets {
                    let holder = env
                        .secrets
                        .get(&name)
                        .map_or(environment.as_str(), |secret| &secret.holder);
                    values
                        .entry(source, holder)
                        .origins
                        .entry(name)
                        .or_default()
                        .insert(origin.clone());
                }
            })?;
        }
        ApiRequest::SetProtected {
            source,
            environment,
            protected,
        } => {
            let (held, place) = shared.place(ctx, source)?;
            change(shared, ctx, &held, &place, |values| {
                let entry = values.entry(source, &environment);
                entry.protected = protected;
                entry.verify_off &= !protected;
            })?;
        }
        ApiRequest::SetTls {
            source,
            environment,
            verify_off,
            ca_file,
        } => {
            let (held, place) = shared.place(ctx, source)?;
            let values =
                Values::load(&shared.values_file(ctx)).map_err(|error| error.to_string())?;
            if verify_off && values.of(source, &environment).protected {
                return Err(format!(
                    "{environment} is protected, so Kubiq always checks its certificates."
                ));
            }
            change(shared, ctx, &held, &place, |values| {
                let entry = values.entry(source, &environment);
                entry.verify_off = verify_off;
                entry.ca_file = ca_file.filter(|file| !file.trim().is_empty());
            })?;
        }
        ApiRequest::History(file) => {
            let rows = shared.history(ctx).list(file.source, &file.path);
            ctx.answer(ApiEvent::History { file, rows });
        }
        ApiRequest::ReadHistory { file, id } => {
            let result = shared
                .history(ctx)
                .read(file.source, &file.path, id)
                .map(Box::new);
            ctx.answer(ApiEvent::HistoryEntry { file, id, result });
        }
        ApiRequest::ClearHistory(file) => {
            shared.history(ctx).remove(file.source, &file.path);
            ctx.answer(ApiEvent::History {
                file,
                rows: Vec::new(),
            });
        }
        ApiRequest::Find | ApiRequest::Send { .. } | ApiRequest::Cancel(_) => {
            tracing::warn!("an API request reached a thread that does not answer it");
        }
    }
    Ok(())
}

fn set_sources(shared: &Shared, ctx: &Ctx, mut sources: Vec<ApiSource>) -> Result<(), String> {
    let mut seen = HashSet::new();
    for source in &mut sources {
        if !seen.insert(source.id) {
            return Err("Two API sources have the same id.".into());
        }
        if let CollectionPlace::Folder { path } = &mut source.collection {
            if path.trim().is_empty() {
                return Err(format!("{} has no folder.", source.name));
            }
            // Relative inside the project, so the list is right in a clone and in a workspace.
            *path = relative_in(&ctx.project_path, path);
        }
    }
    let before = shared.sources(ctx)?;
    for source in &sources {
        let known = before
            .iter()
            .any(|held| held.id == source.id && held.collection == CollectionPlace::Internal);
        if source.collection == CollectionPlace::Internal && !known {
            let place = shared.place_of(ctx, source)?;
            ensure(source, &place)?;
        }
    }
    let file = shared.dirs.data(ctx.owner()).api_sources();
    store::save(&file, &sources).map_err(|error| error.to_string())?;
    ctx.tell(true, ApiEvent::Sources(sources));
    Ok(())
}

/// Make sure that the collection has its file. Kubiq makes the folder of an internal one only.
fn ensure(source: &ApiSource, place: &Place) -> Result<(), String> {
    if place.internal {
        std::fs::create_dir_all(&place.root).map_err(|error| error.to_string())?;
    }
    collection::ensure(&place.root, &source.name)
}

fn create(
    source: &ApiSource,
    place: &Place,
    folder: &str,
    item: NewItem,
    name: &str,
    text: Option<&str>,
) -> Result<String, String> {
    ensure(source, place)?;
    collection::create(&place.root, folder, item, name, text)
}

fn save(shared: &Shared, ctx: &Ctx, file: ApiFile, text: &str, base: &str) -> Result<(), String> {
    let (source, place) = match shared.place(ctx, file.source) {
        Ok(found) => found,
        Err(why) => {
            ctx.answer(ApiEvent::Saved {
                file,
                result: Err(SaveRefusal::Failed(why)),
            });
            return Ok(());
        }
    };
    let path = collection::clean(&file.path).unwrap_or_default();
    let old = collection::environment_named(&place.root, &path);
    let result = collection::save(&place.root, &file.path, text, base);
    let saved = result.is_ok();
    ctx.answer(ApiEvent::Saved { file, result });
    if saved {
        // The editor can change the name in an environment's file. A file that does not parse has no
        // name to compare, so what is filed under the old name stays there.
        let new = collection::environment_named(&place.root, &path);
        if let (Some(old), Some(new)) = (old, new) {
            environment_renamed(shared, ctx, &source, &place, &old, &new);
        }
        tell_tree(shared, ctx, &source, &place);
    }
    Ok(())
}

fn found(shared: &Shared, ctx: &Ctx) {
    let named: HashSet<PathBuf> = shared
        .sources(ctx)
        .unwrap_or_default()
        .iter()
        .filter_map(|source| shared.place_of(ctx, source).ok())
        .filter_map(|place| place.root.canonicalize().ok())
        .collect();
    match collection::find(&ctx.project_path) {
        Ok(mut list) => {
            list.retain(|found| {
                ctx.project_path
                    .join(&found.path)
                    .canonicalize()
                    .is_ok_and(|path| !named.contains(&path))
            });
            ctx.answer(ApiEvent::Found(list));
        }
        Err(reason) => ctx.answer(ApiEvent::Refused { reason }),
    }
}

// ── the tree and the marks ──────────────────────────────────────────

fn tree(shared: &Shared, ctx: &Ctx, source: &ApiSource, place: &Place) -> Result<ApiTree, String> {
    let (items, problem) = collection::items(&place.root);
    let values = Values::load(&shared.values_file(ctx)).map_err(|error| error.to_string())?;
    let files = collection::environments(&place.root);
    let held = shared.secrets.held(ctx.owner(), source.id);
    let environments = files
        .iter()
        .map(|file| {
            let marks = values.of(source.id, &file.name);
            let env = scope::Env::load(&files, source.id, &values, &held, &file.name);
            let (secrets, problem) = match env {
                Ok(env) => (
                    env.declared_secrets()
                        .into_iter()
                        .map(|name| {
                            let set = env.secrets.contains_key(&name);
                            (name, set)
                        })
                        .collect(),
                    None,
                ),
                Err(why) => (Vec::new(), Some(why)),
            };
            ApiEnvironment {
                name: file.name.clone(),
                path: file.path.clone(),
                protected: marks.protected,
                verify_off: marks.verify_off,
                ca_file: marks.ca_file,
                secrets,
                problem,
            }
        })
        .collect();
    Ok(ApiTree {
        source: source.id,
        items,
        environments,
        problem,
    })
}

fn tell_tree(shared: &Shared, ctx: &Ctx, source: &ApiSource, place: &Place) {
    match tree(shared, ctx, source, place) {
        Ok(tree) => ctx.tell(place.shared, ApiEvent::Tree(tree)),
        Err(reason) => ctx.answer(ApiEvent::Refused { reason }),
    }
}

/// A value, a secret, a mark or an origin changed, for each root. The other roots have their own
/// tree, so a window on one of them asks for it.
fn tell_values(shared: &Shared, ctx: &Ctx, source: &ApiSource, place: &Place) {
    ctx.tell(true, ApiEvent::ValuesChanged { source: source.id });
    tell_tree(shared, ctx, source, place);
}

fn change(
    shared: &Shared,
    ctx: &Ctx,
    source: &ApiSource,
    place: &Place,
    change: impl FnOnce(&mut Values),
) -> Result<(), String> {
    Values::edit(&shared.values_file(ctx), change).map_err(|error| error.to_string())?;
    tell_values(shared, ctx, source, place);
    Ok(())
}

fn environment_of(
    shared: &Shared,
    ctx: &Ctx,
    source: &ApiSource,
    place: &Place,
    name: &str,
) -> Result<scope::Env, String> {
    let values = Values::load(&shared.values_file(ctx)).map_err(|error| error.to_string())?;
    scope::Env::load(
        &collection::environments(&place.root),
        source.id,
        &values,
        &shared.secrets.held(ctx.owner(), source.id),
        name,
    )
}

/// Whether another workspace of the project has its own copy of this collection. Its environment
/// can have the old name still, so what is filed under that name stays.
fn elsewhere(ctx: &Ctx, place: &Place) -> bool {
    !place.shared && ctx.roots.len() > 1
}

/// Carry the values, the marks and the secrets of an environment to its new name. A protected
/// environment must not lose its mark because its name changed.
fn environment_renamed(
    shared: &Shared,
    ctx: &Ctx,
    source: &ApiSource,
    place: &Place,
    old: &str,
    new: &str,
) {
    let named = |name: &str| {
        collection::environments(&place.root)
            .iter()
            .filter(|env| env.name == name)
            .count()
    };
    // A name that another file has already keeps what is filed under it.
    if old == new || named(new) > 1 {
        return;
    }
    let keep = elsewhere(ctx, place) || named(old) > 0;
    let moved = Values::edit(&shared.values_file(ctx), |values| {
        let mut entry = values.of(source.id, old);
        entry.name = new.to_string();
        entry.protected |= values.of(source.id, new).protected;
        entry.verify_off &= !entry.protected;
        *values.entry(source.id, new) = entry;
    })
    .map_err(|error| error.to_string())
    .and_then(|()| {
        for held in shared.secrets.held(ctx.owner(), source.id) {
            if held.key.environment != old {
                continue;
            }
            let key = Key {
                environment: new.to_string(),
                ..held.key
            };
            let value = held.value;
            shared
                .secrets
                .set(ctx.owner(), Held { key, value })
                .map_err(|error| error.to_string())?;
        }
        if keep {
            return Ok(());
        }
        forget_environment(shared, ctx, source.id, old)
    });
    if let Err(error) = moved {
        tracing::warn!("the values of a renamed API environment were not moved: {error}");
    }
    ctx.tell(true, ApiEvent::ValuesChanged { source: source.id });
}

fn forget_environment(
    shared: &Shared,
    ctx: &Ctx,
    source: ApiSourceId,
    name: &str,
) -> Result<(), String> {
    Values::edit(&shared.values_file(ctx), |values| {
        values.remove(source, name);
    })
    .map_err(|error| error.to_string())?;
    shared
        .secrets
        .forget(ctx.owner(), source, |key| key.environment == name)
        .map_err(|error| error.to_string())
}
