//! The project providers of a project: the host's half of
//! [`Message::Providers`](kubiq_proto::messages::Message::Providers).
//!
//! The settings are read and changed on the [`Line`](super::line::Line) of the project, in the
//! order of the user, because a pass can hold the file while a provider answers. Everything that
//! can reach a network runs on a thread of its own, and a list has one thread for each container,
//! so a slow provider holds nobody else.
//!
//! | Module | Holds |
//! |---|---|
//! | [`memory`] | what can be asked again: the last lists, who the user is, what was refused |
//! | [`local`] | the branches, the workspaces and the links: what an activity is derived from |
//! | [`steps`] | the steps of a mission as child items |
//! | [`view`] | an item as the interface draws it, and a write to it |
//! | [`verbs`] | **Work on this** and the other verbs |
//! | [`copies`] | copies of an item, and the mark of a changed one |
//! | [`pulls`], [`drafts`] | pull requests, and the review that is only in Kubiq |
//! | [`asks`] | what a verb asks of the coordinator |
//! | [`agents`] | the `kubiq-items` tools |
//!
//! Nothing here asks which provider it talks to. A difference is a fact of its
//! [`Traits`](kubiq_proto::providers::Traits), or it is inside the provider's own module.

pub mod agents;
pub mod asks;
pub mod copies;
pub mod drafts;
pub mod local;
pub mod memory;
pub mod pulls;
pub mod steps;
pub mod verbs;
pub mod view;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use anyhow::Result;
use chrono::Utc;
use kubiq_proto::bus::{ClientId, Mailbox, Voice};
use kubiq_proto::ids::{BindingId, ConnectionId, ProjectId, TaskId, TaskSrcQueryId};
use kubiq_proto::messages::Message;
use kubiq_proto::providers::{
    Action, Description, ItemQuery, ItemRef, Note, Person, ProviderRow, ProvidersEvent,
    ProvidersRequest, PullRef, Reach, Refusal, TestReport, Whose,
};
use kubiq_proto::tasksrc::Binding;

use super::line::{Lines, Own, Turn};
use super::service::hold;
use super::store::{self, TasksrcFile};
use super::{Identity, ItemPage, Registry, TaskProvider, refusal, rights};
use crate::connectors::store::Store;
use crate::mcp::WorkspaceAsk;
use crate::settings::Settings;
use crate::store::project_dir::ProjectDirs;
use crate::work::Work;

use memory::{DESCRIBED_FOR, Listed, Memory};

/// What every thread of the family shares.
pub struct Shared {
    pub registry: Arc<Registry>,
    pub settings: Arc<Settings>,
    pub connections: Arc<Store>,
    pub dirs: ProjectDirs,
    pub work: crate::work::Handle,
    /// The gate and the line of each project, with the sync worker and the older family.
    lines: Lines,
    /// Held across every read-modify-write of the review drafts.
    reviews: Mutex<()>,
    memory: Memory,
    asks: flume::Sender<asks::Ask>,
    workspaces: flume::Sender<WorkspaceAsk>,
    wake: Voice,
}

/// The family, as the coordinator holds it.
#[derive(Clone)]
pub struct Projects(Arc<Shared>);

/// Where the answers of one question go.
#[derive(Clone)]
pub struct Sinks {
    pub client: ClientId,
    pub asker: Mailbox,
    pub everyone: Mailbox,
}

impl Projects {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        registry: Arc<Registry>,
        settings: Arc<Settings>,
        connections: Arc<Store>,
        dirs: ProjectDirs,
        work: crate::work::Handle,
        lines: Lines,
        asks: flume::Sender<asks::Ask>,
        workspaces: flume::Sender<WorkspaceAsk>,
        wake: Voice,
    ) -> Self {
        Self(Arc::new(Shared {
            registry,
            settings,
            connections,
            dirs,
            work,
            lines,
            reviews: Mutex::default(),
            memory: Memory::default(),
            asks,
            workspaces,
            wake,
        }))
    }

    pub fn call(&self, project: ProjectId, sinks: Sinks) -> Call {
        let data = self.0.dirs.data(project);
        let path = data.tasksrc();
        let own = self.0.lines.of(&path);
        Call {
            path,
            reviews: data.local().join(drafts::REVIEWS_FILE),
            turn: own.line.turn(),
            own,
            shared: self.0.clone(),
            project,
            sinks,
            main: OnceLock::new(),
        }
    }

    /// Answer one question. `project` is the owner, never a linked workspace.
    pub fn handle(&self, project: ProjectId, request: ProvidersRequest, sinks: Sinks) {
        use ProvidersRequest as Ask;
        let call = self.call(project, sinks);
        let line = call.own.line.clone();
        match request {
            // On the line too, so it never answers with what a change before it replaces.
            Ask::Get => line.push(move || {
                call.tell(call.config());
                call.tell_unreadable();
                for row in &call.file().links {
                    call.sinks.asker.send(call.link_message(row.clone()));
                }
            }),
            Ask::Save { provider } => line.push(move || call.save(*provider)),
            Ask::Remove { provider } => line.push(move || call.remove(provider)),
            Ask::SetWork { work } => line.push(move || {
                if call.edit(|file| file.work = work).is_some() {
                    call.tell_all(call.config());
                }
            }),
            Ask::Containers {
                ask,
                provider,
                connection,
            } => call.asked(ask, None, move |call| {
                let binding = Binding::new(
                    provider,
                    connection,
                    kubiq_proto::tasksrc::RemoteContainerId::new(""),
                );
                let side = call.side(&binding)?;
                let rows = side.run(None, |at| at.provider.containers(&at.who))?;
                call.tell(ProvidersEvent::Containers { ask, rows });
                Ok(())
            }),
            Ask::Describe { ask, provider } => call.asked(ask, Some(provider.id), move |call| {
                let side = call.side(&provider)?;
                let description = Box::new(side.describe_again()?);
                call.tell(ProvidersEvent::Described { ask, description });
                Ok(())
            }),
            Ask::Test { ask, provider } => call.asked(ask, Some(provider.id), move |call| {
                let report = call.test(&provider)?;
                call.tell(ProvidersEvent::Tested { ask, report });
                Ok(())
            }),
            Ask::Explore { ask, provider } => call.asked(ask, Some(provider.id), move |call| {
                call.explore(ask, &provider)
            }),
            Ask::Items {
                ask,
                providers,
                query,
                after,
            } => spawn("providers-items", move || {
                call.items(ask, &providers, *query, after)
            }),
            Ask::Find { ask, text } => call.asked(ask, None, move |call| call.find(ask, &text)),
            Ask::Item { ask, item } => call.asked(ask, Some(item.provider), move |call| {
                let side = call.side_of(item.provider)?;
                let remote = side.open(&item.item)?;
                let local = call.local(&[item.provider]);
                let view = side.full_view(&local, &remote);
                call.tell(ProvidersEvent::Item {
                    ask,
                    item: Box::new(view),
                });
                Ok(())
            }),
            Ask::People {
                ask,
                provider,
                text,
            } => call.asked(ask, Some(provider), move |call| {
                let side = call.side_of(provider)?;
                let rows = side.run(None, |at| at.provider.people(&at.who, &at.binding, &text))?;
                call.tell(ProvidersEvent::People { ask, rows });
                Ok(())
            }),
            Ask::Write {
                ask,
                item,
                write,
                confirmed,
                owners,
                revision,
            } => call.asked(ask, Some(item.provider), move |call| {
                let side = call.side_of(item.provider)?;
                let seen = side.as_shown(&item.item, &write, revision.as_ref())?;
                let local = call.local(&[]);
                let after = side
                    .write(&local, &seen, &write, owners.filter(|_| confirmed).as_ref())
                    .inspect_err(|why| {
                        // The windows get the item that the change did not fit.
                        if matches!(why, Refusal::Conflict(_)) {
                            let _ = side.open(&item.item);
                        }
                    })?;
                call.changed(ask, &side, &local, &after);
                Ok(())
            }),
            Ask::Create {
                ask,
                provider,
                new,
                confirmed,
                owners,
            } => call.asked(ask, Some(provider), move |call| {
                let side = call.side_of(provider)?;
                let local = call.local(&[]);
                let below = new.parent.is_some();
                let made = side.make(&local, *new, owners.filter(|_| confirmed).as_ref())?;
                call.changed(ask, &side, &local, &made);
                if below && made.parent.is_none() {
                    let note = "It is made, and it was not added to its parent.";
                    call.done(ask, vec![Note::failed(note)], None, None, None);
                }
                Ok(())
            }),
            Ask::WorkOn { ask, item, plan } => {
                call.verb(ask, item, move |call, item| call.work_on(ask, &item, plan))
            }
            Ask::BreakDown { ask, item } => {
                call.verb(ask, item, move |call, item| call.break_down(ask, &item))
            }
            Ask::Update { ask, item } => {
                call.verb(ask, item, move |call, item| call.update(ask, &item))
            }
            Ask::Finish { ask, item, plan } => {
                call.verb(ask, item, move |call, item| call.finish(ask, &item, plan))
            }
            Ask::LinkBranch { ask, item, branch } => call.verb(ask, item, move |call, item| {
                call.link_branch(ask, &item, branch)
            }),
            Ask::OpenPull {
                ask,
                item,
                new,
                state,
                owners,
                revision,
            } => call.verb(ask, item, move |call, item| {
                call.open_pull(ask, &item, *new, state, (owners, revision))
                    .map(drop)
            }),
            Ask::CopyDiff { ask, task } => {
                call.asked(ask, None, move |call| call.copy_diff(ask, task))
            }
            Ask::CopyMove {
                ask,
                task,
                push,
                pull,
                owners,
                revision,
            } => call.asked(ask, None, move |call| {
                call.copy_move(ask, task, push, pull, owners, revision)
            }),
            Ask::KeepPlan { ask, task } => {
                call.asked(ask, None, move |call| call.keep_plan(ask, task))
            }
            Ask::PublishTask {
                ask,
                task,
                provider,
            } => call.asked(ask, Some(provider), move |call| {
                call.publish_task(ask, task, provider)
            }),
            Ask::Pulls { ask, providers } => {
                spawn("providers-pulls", move || call.pulls(ask, &providers))
            }
            Ask::Pull { ask, pull } => {
                call.asked(ask, Some(pull.provider), move |call| call.pull(ask, &pull))
            }
            Ask::PullWrite {
                ask,
                pull,
                write,
                head,
                confirmed,
            } => call.asked(ask, Some(pull.provider), move |call| {
                call.pull_write(ask, &pull, &write, &head, confirmed)
            }),
            Ask::CheckOut { ask, pull } => call.asked(ask, Some(pull.provider), move |call| {
                call.check_out(ask, &pull)
            }),
            Ask::Draft { pull } => {
                let draft = call.draft(&pull).map(Box::new);
                call.tell(ProvidersEvent::Draft { pull, draft });
            }
            Ask::EditDraft { pull, edit } => call.edit_draft(&pull, edit),
            Ask::PublishDraft { ask, pull, head } => {
                call.asked(ask, Some(pull.provider), move |call| {
                    call.publish_draft(ask, &pull, &head)
                })
            }
        }
    }

    /// A connection has a new credential. What its old one was refused says nothing now, in any
    /// project.
    pub fn renewed(&self, connection: ConnectionId, everyone: &Mailbox) {
        let projects = self.0.memory.lock().renewed(connection);
        for project in projects {
            let call = self.call(
                project,
                Sinks {
                    client: kubiq_proto::bus::HOST_VOICE,
                    asker: everyone.clone(),
                    everyone: everyone.clone(),
                },
            );
            let line = call.own.line.clone();
            line.push(move || call.tell_all(call.config()));
        }
    }

    /// Try what a connection can reach, through the provider that signs in with its kind. `None`
    /// when this build has no such provider.
    pub fn reach(&self, connection: ConnectionId, asker: Mailbox) -> bool {
        let host = self.0.settings.host();
        let Some(kind) = host
            .connections
            .iter()
            .find(|held| held.id == connection)
            .map(|held| held.provider)
        else {
            return false;
        };
        if self.0.registry.for_connector(kind).is_none() {
            return false;
        }
        let shared = self.0.clone();
        spawn("providers-reach", move || {
            let reach = shared
                .registry
                .for_connector(kind)
                .ok_or(Refusal::Absent)
                .and_then(|provider| {
                    let who =
                        super::sync::identity(&shared.settings, &shared.connections, connection)
                            .map_err(|error| refusal(&error))?;
                    provider.reach(&who, None).map_err(|error| refusal(&error))
                })
                .unwrap_or_else(|why| {
                    vec![Reach {
                        label: "Sign-in".into(),
                        ok: false,
                        note: why.to_string(),
                        link: None,
                    }]
                });
            asker.send(Message::ConnectionReach { connection, reach });
        });
        true
    }
}

fn spawn(name: &str, run: impl FnOnce() + Send + 'static) {
    if let Err(error) = std::thread::Builder::new()
        .name(name.to_string())
        .spawn(run)
    {
        tracing::error!("a question to a project provider did not start: {error}");
    }
}

/// One question of one window about one project. Owned, so a thread can take it.
#[derive(Clone)]
pub struct Call {
    shared: Arc<Shared>,
    pub project: ProjectId,
    path: PathBuf,
    reviews: PathBuf,
    sinks: Sinks,
    own: Own,
    /// The changes of the settings that came before this question.
    turn: Turn,
    /// The project's own folder, asked of the coordinator once.
    main: OnceLock<PathBuf>,
}

/// One project provider, ready to be asked.
pub struct Side<'a> {
    call: &'a Call,
    pub binding: Binding,
    pub provider: &'a dyn TaskProvider,
    pub who: Identity,
    /// Tells one credential from the next. What was learned with the last one does not hold.
    print: u64,
    /// `None` inside is a provider that did not answer.
    description: OnceLock<Option<Description>>,
    /// Whether the last write or new item can have reached the provider.
    sent: AtomicBool,
}

impl Call {
    // ── saying things ────────────────────────────────────────────────

    fn event(&self, event: ProvidersEvent) -> Message {
        Message::ProvidersEvent {
            project_id: self.project,
            event: Box::new(event),
        }
    }

    pub fn tell(&self, event: ProvidersEvent) {
        self.sinks.asker.send(self.event(event));
    }

    pub fn tell_all(&self, event: ProvidersEvent) {
        self.sinks.everyone.send(self.event(event));
    }

    fn link_message(&self, row: kubiq_proto::tasksrc::TaskLink) -> Message {
        Message::TaskLinkChanged {
            project_id: self.project,
            task_id: row.task,
            link: Some(Box::new(row)),
        }
    }

    fn refuse(&self, ask: TaskSrcQueryId, provider: Option<BindingId>, why: Refusal) {
        self.tell(ProvidersEvent::Refused { ask, provider, why });
    }

    /// Run one question on a thread, after the changes that came before it. A refusal answers it.
    fn asked(
        self,
        ask: TaskSrcQueryId,
        provider: Option<BindingId>,
        run: impl FnOnce(&Call) -> Result<(), Refusal> + Send + 'static,
    ) {
        spawn("providers-ask", move || {
            self.turn.wait();
            if let Err(why) = run(&self) {
                self.refuse(ask, provider, why);
            }
        });
    }

    /// Run a verb. One item has one verb at a time, so a second click makes no second mission.
    fn verb(
        self,
        ask: TaskSrcQueryId,
        item: ItemRef,
        run: impl FnOnce(&Call, ItemRef) -> Result<(), Refusal> + Send + 'static,
    ) {
        self.asked(ask, Some(item.provider), move |call| {
            let _busy = call.busy(item_name(&item));
            run(call, item)
        });
    }

    fn busy(&self, what: String) -> memory::Busy<'_> {
        self.shared.memory.busy(what)
    }

    // ── the file ─────────────────────────────────────────────────────

    pub fn file(&self) -> TasksrcFile {
        store::load(&self.path)
    }

    /// Change the file under the gate. `None` is a file that could not be written, which every
    /// window is told.
    fn edit<T>(&self, change: impl FnOnce(&mut TasksrcFile) -> T) -> Option<T> {
        let _held = hold(&self.own.gate);
        let mut file = store::load(&self.path);
        let before = file.clone();
        let out = change(&mut file);
        if file == before {
            return Some(out);
        }
        match store::save(&self.path, &file) {
            Ok(()) => Some(out),
            Err(error) => {
                tracing::warn!("the project providers could not be written: {error}");
                self.sinks.everyone.send(super::service::failed(
                    self.project,
                    &before,
                    error.to_string(),
                ));
                self.tell_unreadable();
                None
            }
        }
    }

    /// Say why the file cannot be read, when it cannot.
    fn tell_unreadable(&self) {
        if let Err(why) = store::read(&self.path) {
            self.tell(ProvidersEvent::Unreadable { why });
        }
    }

    fn config(&self) -> ProvidersEvent {
        let file = self.file();
        let memory = self.shared.memory.lock();
        ProvidersEvent::Config {
            rows: file
                .bindings
                .into_iter()
                .map(|binding| ProviderRow {
                    refused: memory.refused.get(&binding.id).cloned(),
                    binding,
                })
                .collect(),
            work: file.work,
            infos: self.shared.registry.infos(),
        }
    }

    fn save(self, binding: Binding) {
        let saved = self.edit(|file| {
            // Rows about another container say nothing about this one.
            let moved = file.binding(binding.id).is_some_and(|held| {
                (&held.provider, held.connection, &held.container)
                    != (&binding.provider, binding.connection, &binding.container)
            });
            if moved {
                let at = file.bindings.iter().position(|held| held.id == binding.id);
                let gone = file.drop_binding(binding.id);
                file.bindings
                    .insert(at.unwrap_or(file.bindings.len()), binding.clone());
                gone
            } else {
                file.put_binding(binding.clone());
                Vec::new()
            }
        });
        let Some(gone) = saved else { return };
        self.shared.memory.lock().forget(binding.id);
        self.reconfigured(gone);
        if binding.tracks() {
            // The copies of an item need a board column for each of its states.
            spawn("providers-lanes", move || {
                let filled = self.side(&binding).and_then(|side| {
                    let description = side.describe()?;
                    Ok(self.edit(|file| {
                        if let Some(held) =
                            file.bindings.iter_mut().find(|held| held.id == binding.id)
                        {
                            copies::fill_lanes(held, &description.states);
                        }
                    }))
                });
                if let Err(why) = filled {
                    tracing::warn!("the states of a project provider were not read: {why}");
                }
            });
        }
    }

    fn remove(&self, id: BindingId) {
        if let Some(gone) = self.edit(|file| file.drop_binding(id)) {
            self.shared.memory.lock().forget(id);
            self.reconfigured(gone);
        }
    }

    /// Tell every window about the new settings, and about the tasks that lost their link.
    fn reconfigured(&self, unlinked: Vec<TaskId>) {
        self.tell_all(self.config());
        self.sinks
            .everyone
            .send(super::service::source_message(self.project, &self.file()));
        for task_id in unlinked {
            self.sinks.everyone.send(Message::TaskLinkChanged {
                project_id: self.project,
                task_id,
                link: None,
            });
        }
    }

    /// Change the tasks, and tell every window what the change made.
    fn work(&self, change: impl FnOnce(&mut Work) -> Vec<crate::reply::Reply>) -> Vec<Message> {
        let replies = change(&mut self.shared.work.lock());
        let mut said = Vec::new();
        for reply in replies {
            let message = reply.into_message();
            match &message {
                Message::WorkError { error, .. } => {
                    tracing::warn!("a project provider changed a task: {error}");
                }
                Message::TaskCreated { .. }
                | Message::TaskChanged { .. }
                | Message::TaskDeleted { .. } => {
                    self.sinks.everyone.send(message.clone());
                    said.push(message);
                }
                _ => {}
            }
        }
        said
    }

    /// Answer a verb.
    fn done(
        &self,
        ask: TaskSrcQueryId,
        notes: Vec<Note>,
        workspace: Option<ProjectId>,
        task: Option<TaskId>,
        pull: Option<PullRef>,
    ) {
        self.tell(ProvidersEvent::Done {
            ask,
            notes,
            workspace,
            task,
            pull,
        });
    }

    fn task(&self, id: TaskId) -> Option<kubiq_proto::work::TaskRecord> {
        let (_, tasks) = self.shared.work.lock().tasks(self.project);
        tasks.into_iter().find(|task| task.id == id)
    }

    // ── one provider ─────────────────────────────────────────────────

    /// A provider of the project's own list.
    pub fn side_of(&self, id: BindingId) -> Result<Side<'_>, Refusal> {
        let file = self.file();
        let binding = file.binding(id).ok_or_else(|| {
            Refusal::Missing("This project provider is no longer in the project.".into())
        })?;
        self.side(binding)
    }

    pub fn side(&self, binding: &Binding) -> Result<Side<'_>, Refusal> {
        let provider = self.shared.registry.get(&binding.provider).ok_or_else(|| {
            Refusal::Other(format!(
                "This build has no project provider called {}.",
                binding.provider
            ))
        })?;
        let who = super::sync::identity(
            &self.shared.settings,
            &self.shared.connections,
            binding.connection,
        )
        .map_err(|_| Refusal::Auth("The connection of this project provider is gone.".into()))?;
        let mut hasher = DefaultHasher::new();
        (&who.instance, &who.account, &who.token).hash(&mut hasher);
        Ok(Side {
            call: self,
            binding: binding.clone(),
            provider,
            who,
            print: hasher.finish(),
            description: OnceLock::new(),
            sent: AtomicBool::new(false),
        })
    }

    // ── the pages of the settings ────────────────────────────────────

    fn test(&self, binding: &Binding) -> Result<TestReport, Refusal> {
        let side = self.side(binding)?;
        // A test starts from nothing: what was refused before can work now.
        self.shared.memory.lock().forget(binding.id);
        let me = side.me()?;
        let mut lines = side.run(None, |at| at.provider.reach(&at.who, Some(&at.binding)))?;
        let count = |whose: Vec<Whose>| -> Result<Option<u32>, Refusal> {
            let query = ItemQuery {
                whose,
                cycle: binding.setup.cycle,
                ..ItemQuery::default()
            };
            let page = side.page(&query, None)?;
            Ok(page
                .total
                .or_else(|| page.after.is_none().then_some(page.items.len() as u32)))
        };
        let (mut matches, mut mine) = (None, None);
        if binding.setup.tracker {
            let counted = count(Vec::new()).and_then(|all| Ok((all, count(vec![Whose::Me])?)));
            match counted {
                Ok(counts) => (matches, mine) = counts,
                // The refused lines have the page where the right is given. The refusal of the
                // count has not. With no line that passed, the report is one of a failed test.
                Err(_) if lines.iter().any(|line| !line.ok && line.link.is_some()) => {
                    lines.retain(|line| !line.ok);
                }
                Err(why) => return Err(why),
            }
        }
        Ok(TestReport {
            who: me.name,
            lines,
            matches,
            mine,
        })
    }

    /// A sample of each half that is on. One half that is refused does not hide the other.
    fn explore(&self, ask: TaskSrcQueryId, binding: &Binding) -> Result<(), Refusal> {
        let side = self.side(binding)?;
        let description = Box::new(side.describe_again()?);
        let query = ItemQuery {
            cycle: kubiq_proto::providers::CycleFilter::Any,
            ..ItemQuery::default()
        };
        let items = binding
            .setup
            .tracker
            .then(|| side.page(&query, None).map(|page| page.items));
        let pulls = binding
            .setup
            .forge
            .then(|| side.forge(None, |at, forge| forge.pulls(&at.who, &at.binding)));
        match (&items, &pulls) {
            (Some(Err(why)), None | Some(Err(_))) | (None, Some(Err(why))) => {
                return Err(why.clone());
            }
            _ => {}
        }
        for why in [
            items.as_ref().and_then(|half| half.as_ref().err()),
            pulls.as_ref().and_then(|half| half.as_ref().err()),
        ]
        .into_iter()
        .flatten()
        {
            tracing::warn!("one half of a project provider could not be explored: {why}");
        }
        let local = self.local(&[]);
        self.tell(ProvidersEvent::Explored {
            ask,
            items: items
                .and_then(Result::ok)
                .unwrap_or_default()
                .iter()
                .map(|item| side.view(&local, item))
                .collect(),
            pulls: pulls.and_then(Result::ok).unwrap_or_default(),
            description,
        });
        Ok(())
    }

    // ── lists ────────────────────────────────────────────────────────

    /// One thread for each container. Two providers of one container share a thread, so the first
    /// of them always shows an item that both have.
    fn items(
        &self,
        ask: TaskSrcQueryId,
        wanted: &[BindingId],
        query: ItemQuery,
        after: BTreeMap<BindingId, String>,
    ) {
        self.turn.wait();
        let bindings = self.file().bindings;
        for id in wanted {
            if !bindings.iter().any(|held| held.id == *id && held.tracks()) {
                self.refuse(ask, Some(*id), Refusal::Absent);
            }
        }
        let shown: Vec<BindingId> = bindings
            .iter()
            .filter(|held| held.tracks() && (wanted.is_empty() || wanted.contains(&held.id)))
            .map(|held| held.id)
            .collect();
        let key = serde_json::to_string(&(&query, &shown)).unwrap_or_default();
        if after.is_empty() {
            self.shared
                .memory
                .lock()
                .claims
                .remove(&(self.project, key.clone()));
        }
        for group in groups(bindings.iter().filter(|held| shown.contains(&held.id))) {
            let (call, query, key, after) =
                (self.clone(), query.clone(), key.clone(), after.clone());
            spawn("providers-items", move || {
                let mut views = Vec::new();
                for binding in &group {
                    // **Load more** goes on where a page ended. A provider without a mark is at
                    // its end.
                    let from = after.get(&binding.id).map(String::as_str);
                    if !after.is_empty() && from.is_none() {
                        call.tell(ProvidersEvent::Items {
                            ask,
                            provider: binding.id,
                            rows: Vec::new(),
                            after: None,
                            total: None,
                            read_at: Utc::now(),
                            stale: None,
                        });
                        continue;
                    }
                    match call.list(ask, binding, &query, &key, from) {
                        Ok(rows) => views.extend(rows),
                        Err(why) => call.refuse(ask, Some(binding.id), why),
                    }
                }
                call.join_pulls(&views);
            });
        }
    }

    fn list(
        &self,
        ask: TaskSrcQueryId,
        binding: &Binding,
        query: &ItemQuery,
        claims: &str,
        after: Option<&str>,
    ) -> Result<Vec<kubiq_proto::providers::ItemView>, Refusal> {
        let key = (binding.id, serde_json::to_string(query).unwrap_or_default());
        let side = self.side(binding);
        let read = match &side {
            Ok(side) => side.page(query, after),
            Err(why) => Err(why.clone()),
        };
        let (list, stale) = match read {
            Ok(page) => {
                let list = Listed {
                    items: page.items,
                    after: page.after,
                    total: page.total,
                    read_at: Utc::now(),
                };
                if after.is_none() {
                    self.shared.memory.lock().keep_list(key, list.clone());
                }
                (list, None)
            }
            // The last good answer is better than an empty screen, and it says how old it is.
            Err(why) => match self.shared.memory.lock().lists.get(&key) {
                Some(list) if after.is_none() => (list.clone(), Some(why)),
                _ => return Err(why),
            },
        };
        // Without its connection a provider can still show what it answered last.
        let side = side?;
        let local = self.local(&[binding.id]);
        let items: Vec<_> = {
            let mut memory = self.shared.memory.lock();
            let claims = memory.claims_of(self.project, claims);
            list.items
                .iter()
                .filter(|item| {
                    let claim = (
                        binding.connection,
                        binding.container.to_string(),
                        item.id.to_string(),
                    );
                    *claims.entry(claim).or_insert(binding.id) == binding.id
                })
                .cloned()
                .collect()
        };
        if stale.is_none() {
            for item in items.iter().filter(|item| side.saw(item)) {
                self.tell_all(ProvidersEvent::ItemChanged {
                    item: Box::new(side.view(&local, item)),
                });
            }
        }
        let read = items.len();
        let rows: Vec<_> = items
            .iter()
            .map(|item| side.view(&local, item))
            .filter(|view| {
                query.categories.is_empty() || query.categories.contains(&view.state.category)
            })
            .collect();
        self.tell(ProvidersEvent::Items {
            ask,
            provider: binding.id,
            after: list.after,
            // The provider counted what it was asked. When rows were left out here, that number
            // is not the number of rows.
            total: list
                .total
                .filter(|_| rows.len() == read && read == list.items.len()),
            rows: rows.clone(),
            read_at: list.read_at,
            stale,
        });
        Ok(rows)
    }

    /// An id, a key or an address that was typed.
    fn find(&self, ask: TaskSrcQueryId, text: &str) -> Result<(), Refusal> {
        let mut refused = None;
        for binding in self.file().bindings.iter().filter(|held| held.tracks()) {
            let found = self.side(binding).and_then(|side| {
                let Some(id) = side.provider.find(&side.who, &side.binding, text.trim()) else {
                    return Ok(None);
                };
                let item = side.open(&id)?;
                let local = self.local(&[binding.id]);
                Ok(Some(side.full_view(&local, &item)))
            });
            match found {
                Ok(Some(view)) => {
                    self.tell(ProvidersEvent::Item {
                        ask,
                        item: Box::new(view),
                    });
                    return Ok(());
                }
                Ok(None) | Err(Refusal::Missing(_)) => {}
                Err(why) => refused = refused.or(Some(why)),
            }
        }
        match refused {
            Some(why) => Err(why),
            None => {
                self.tell(ProvidersEvent::NotFound { ask });
                Ok(())
            }
        }
    }
}

/// The bindings by container, in their order.
fn groups<'a>(bindings: impl Iterator<Item = &'a Binding>) -> Vec<Vec<Binding>> {
    let mut at: HashMap<(ConnectionId, String), usize> = HashMap::new();
    let mut out: Vec<Vec<Binding>> = Vec::new();
    for binding in bindings {
        let key = (binding.connection, binding.container.to_string());
        let index = *at.entry(key).or_insert(out.len());
        if index == out.len() {
            out.push(Vec::new());
        }
        out[index].push(binding.clone());
    }
    out
}

/// Whether two refusals say the same to a person. The seconds to wait go down with each answer.
fn same_refusal(one: &Refusal, other: &Refusal) -> bool {
    match (one, other) {
        (Refusal::Slow { note, .. }, Refusal::Slow { note: also, .. }) => note == also,
        _ => one == other,
    }
}

impl Side<'_> {
    /// Ask the provider something, and learn from the answer.
    ///
    /// A refusal of the connection or of the network is a refusal of the whole provider, until
    /// something works again. With an `action`, a [`Refusal::Denied`] corrects the right of this
    /// account until the credential changes.
    pub fn run<T>(
        &self,
        action: Option<Action>,
        ask: impl FnOnce(&Self) -> Result<T>,
    ) -> Result<T, Refusal> {
        let answer = ask(self).map_err(|error| refusal(&error));
        let id = self.binding.id;
        let changed = {
            let mut memory = self.call.shared.memory.lock();
            let used = (self.call.project, self.binding.connection);
            memory.asked.insert(id, used);
            match &answer {
                Ok(_) => memory.refused.remove(&id).is_some(),
                Err(why @ (Refusal::Auth(_) | Refusal::Unreachable(_) | Refusal::Slow { .. })) => {
                    if matches!(why, Refusal::Auth(_)) {
                        memory.me.remove(&self.binding.connection);
                    }
                    let before = memory.refused.insert(id, why.clone());
                    !before.is_some_and(|before| same_refusal(&before, why))
                }
                Err(Refusal::Denied(note)) => {
                    if let Some(action) = action {
                        memory
                            .denied
                            .insert((id, action), (self.print, note.clone()));
                    }
                    false
                }
                Err(_) => false,
            }
        };
        if changed && self.call.file().binding(id).is_some() {
            self.call.tell_all(self.call.config());
        }
        answer
    }

    /// Who the connection signs in as.
    pub fn me(&self) -> Result<Person, Refusal> {
        let connection = self.binding.connection;
        if let Some((print, me)) = self.call.shared.memory.lock().me.get(&connection)
            && *print == self.print
        {
            return Ok(me.clone());
        }
        let me = Person {
            me: true,
            ..self.run(None, |at| at.provider.whoami(&at.who))?
        };
        self.call
            .shared
            .memory
            .lock()
            .me
            .insert(connection, (self.print, me.clone()));
        Ok(me)
    }

    /// What the container is made of, as it was read in the last minutes.
    pub fn describe(&self) -> Result<Description, Refusal> {
        if let Some((at, held)) = self
            .call
            .shared
            .memory
            .lock()
            .described
            .get(&self.binding.id)
            && at.elapsed() < DESCRIBED_FOR
        {
            return Ok(held.clone());
        }
        self.describe_again()
    }

    pub fn describe_again(&self) -> Result<Description, Refusal> {
        let held = self.run(None, |at| at.provider.describe(&at.who, &at.binding))?;
        self.call
            .shared
            .memory
            .lock()
            .described
            .insert(self.binding.id, (Instant::now(), held.clone()));
        Ok(held)
    }

    /// What this account was refused, with the credential it has now.
    fn denied(&self) -> BTreeMap<Action, String> {
        self.call
            .shared
            .memory
            .lock()
            .denied
            .iter()
            .filter(|((id, _), (print, _))| *id == self.binding.id && *print == self.print)
            .map(|((_, action), (_, why))| (*action, why.clone()))
            .collect()
    }

    /// One page of items, each one with who is *me* on it.
    fn page(&self, query: &ItemQuery, after: Option<&str>) -> Result<ItemPage, Refusal> {
        let me = self.me()?;
        let labelled = !self.binding.setup.state_labels.is_empty();
        let asked = view::widened(&self.provider.traits(), labelled, query);
        let mut page = self.run(None, |at| {
            at.provider.page(&at.who, &at.binding, &asked, after)
        })?;
        for item in &mut page.items {
            rights::mark_me(item, &me);
        }
        Ok(page)
    }

    /// Ask the forge half.
    pub fn forge<T>(
        &self,
        action: Option<Action>,
        ask: impl FnOnce(&Self, &dyn super::forge::Forge) -> Result<T>,
    ) -> Result<T, Refusal> {
        let forge = self.provider.forge().ok_or(Refusal::Absent)?;
        self.run(action, |at| ask(at, forge))
    }
}

/// What a verb on an item holds.
fn item_name(item: &ItemRef) -> String {
    format!("item {} {}", item.provider, item.item)
}

/// The tasks of a project, by id.
fn ids(work: &crate::work::Handle, project: ProjectId) -> HashSet<TaskId> {
    let (_, tasks) = work.lock().tasks(project);
    tasks.into_iter().map(|task| task.id).collect()
}
