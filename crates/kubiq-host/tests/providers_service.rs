//! The project providers through a real coordinator: messages only, a real repository, and a
//! tracker with pull requests that remembers what was written to it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use chrono::Utc;
use git2::{Repository, Signature};
use kubiq_host::config::{ConfigRoot, RootSource};
use kubiq_host::coordinator;
use kubiq_host::projects::Projects;
use kubiq_host::settings::Settings;
use kubiq_host::store::memory::{
    MemoryPreferenceStore, MemoryProjectStore, MemorySettingsStore, MemoryTaskStore,
};
use kubiq_host::tasksrc::forge::Forge;
use kubiq_host::tasksrc::{Identity, ItemPage, Registry, TaskProvider, matches};
use kubiq_host::work::Work;
use kubiq_proto::bus::{self, Client, Hub};
use kubiq_proto::connectors::{AuthKind, Connection, ProviderId};
use kubiq_proto::ids::{BindingId, ConnectionId, DraftEntryId, ProjectId, TaskSrcQueryId};
use kubiq_proto::messages::Message;
use kubiq_proto::projects::StorageMode;
use kubiq_proto::providers::*;
use kubiq_proto::tasksrc::*;

const PATIENCE: Duration = Duration::from_secs(30);

// ── the tracker that remembers ───────────────────────────────────────

#[derive(Default)]
struct World {
    items: Mutex<Vec<RemoteItem>>,
    pulls: Mutex<Vec<PullDetail>>,
    writes: AtomicUsize,
    /// Every read is refused while it is set.
    down: AtomicBool,
    /// Container `slow` answers only after this is set.
    go: AtomicBool,
    /// What a comment is refused with.
    mute: AtomicBool,
    /// The thread that takes no reply.
    deaf: Mutex<String>,
}

struct Fake(Arc<World>);

fn me() -> Person {
    Person {
        id: "ada".into(),
        name: "Ada".into(),
        me: false,
    }
}

fn chen() -> Person {
    Person {
        id: "chen".into(),
        name: "Chen Li".into(),
        me: false,
    }
}

fn item(id: &str, title: &str, people: Vec<Person>) -> RemoteItem {
    RemoteItem {
        id: RemoteItemId::new(id),
        key: Some(format!("#{id}")),
        url: format!("https://tracker.example/{id}"),
        lane: RemoteLaneId::new("open"),
        title: title.into(),
        body: format!("The body of {title}"),
        labels: Vec::new(),
        assignees: Vec::new(),
        kind_hint: None,
        priority_hint: None,
        parent: None,
        checklist: Vec::new(),
        comments: Vec::new(),
        revision: Revision::new("1"),
        facts: Facts {
            state: "Open".into(),
            people,
            ..Facts::default()
        },
        updated_at: Utc::now(),
    }
}

impl World {
    fn read<T>(&self, run: impl FnOnce() -> Result<T>) -> Result<T> {
        if self.down.load(Ordering::SeqCst) {
            return Err(Refusal::Unreachable("no route".into()).into());
        }
        run()
    }

    fn item(&self, id: &str) -> RemoteItem {
        self.items
            .lock()
            .unwrap()
            .iter()
            .find(|one| one.id.as_str() == id)
            .cloned()
            .unwrap()
    }

    fn change(&self, id: &str, run: impl FnOnce(&mut RemoteItem)) -> RemoteItem {
        let mut items = self.items.lock().unwrap();
        let held = items.iter_mut().find(|one| one.id.as_str() == id).unwrap();
        run(held);
        let next = held.revision.as_str().parse::<u32>().unwrap() + 1;
        held.revision = Revision::new(next.to_string());
        held.clone()
    }
}

impl TaskProvider for Fake {
    fn id(&self) -> &'static str {
        "fake"
    }
    fn label(&self) -> &'static str {
        "Fake"
    }
    fn caps(&self) -> ProviderCaps {
        ProviderCaps {
            write_lane: true,
            write_title: true,
            write_body: true,
            write_labels: true,
            ..ProviderCaps::default()
        }
    }
    fn connector(&self) -> Option<ProviderId> {
        Some(ProviderId::Github)
    }
    fn config_schema(&self) -> &'static [ConfigField] {
        &[]
    }
    fn containers(&self, _: &Identity) -> Result<Vec<RemoteContainer>> {
        Ok(Vec::new())
    }
    fn lanes(&self, _: &Identity, _: &Binding) -> Result<Vec<RemoteLane>> {
        Ok(Vec::new())
    }
    fn facets(&self, _: &Identity, _: &Binding) -> Result<Facets> {
        Ok(Facets::default())
    }
    fn query(&self, _: &Identity, _: &Binding) -> Result<Vec<RemoteItem>> {
        Ok(self.0.items.lock().unwrap().clone())
    }
    fn fetch(&self, _: &Identity, _: &Binding, ids: &[RemoteItemId]) -> Result<Vec<RemoteItem>> {
        let mut items = self.0.items.lock().unwrap().clone();
        items.retain(|one| ids.contains(&one.id));
        Ok(items)
    }
    fn create(&self, _: &Identity, _: &Binding, _: &RemoteDraft) -> Result<RemoteItem> {
        Err(Refusal::Absent.into())
    }
    fn update(
        &self,
        _: &Identity,
        _: &Binding,
        _: &RemoteItemId,
        _: &RemotePatch,
        _: &Revision,
    ) -> Result<RemoteItem> {
        panic!("the sync worker wrote to an item");
    }
    fn comment(
        &self,
        _: &Identity,
        _: &Binding,
        _: &RemoteItemId,
        _: &str,
    ) -> Result<RemoteComment> {
        Err(Refusal::Absent.into())
    }
    fn set_check(
        &self,
        _: &Identity,
        _: &Binding,
        _: &RemoteItemId,
        _: &RemoteCheckId,
        _: bool,
    ) -> Result<()> {
        Err(Refusal::Absent.into())
    }

    fn traits(&self) -> Traits {
        Traits {
            tracker: true,
            forge: true,
            states: States::OpenClosed,
            actions: [
                Action::State,
                Action::Assign,
                Action::Title,
                Action::Body,
                Action::Comment,
                Action::Create,
                Action::OpenPull,
                Action::Thread,
                Action::Resolve,
                Action::Vote,
                Action::Merge,
            ]
            .into(),
            verdicts: vec![Verdict::Approve, Verdict::Comment],
            ..Traits::default()
        }
    }
    fn whoami(&self, _: &Identity) -> Result<Person> {
        self.0.read(|| Ok(me()))
    }
    fn describe(&self, _: &Identity, _: &Binding) -> Result<Description> {
        self.0.read(|| {
            Ok(Description {
                states: vec![
                    StateInfo {
                        id: "open".into(),
                        name: "Open".into(),
                        category: Category::Proposed,
                    },
                    StateInfo {
                        id: "closed".into(),
                        name: "Closed".into(),
                        category: Category::Done,
                    },
                ],
                ..Description::default()
            })
        })
    }
    fn page(
        &self,
        _: &Identity,
        binding: &Binding,
        query: &ItemQuery,
        _: Option<&str>,
    ) -> Result<ItemPage> {
        self.0.read(|| {
            if binding.container.as_str() == "slow" {
                while !self.0.go.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
            let mut items = self.0.items.lock().unwrap().clone();
            items.retain(|one| matches(one, binding, query));
            Ok(ItemPage {
                total: Some(items.len() as u32),
                items,
                after: None,
            })
        })
    }
    fn open(&self, _: &Identity, _: &Binding, id: &RemoteItemId) -> Result<RemoteItem> {
        self.0.read(|| {
            let mut item = self.0.item(id.as_str());
            item.facts.depth = Depth::Full;
            Ok(item)
        })
    }
    fn write(
        &self,
        _: &Identity,
        _: &Binding,
        id: &RemoteItemId,
        write: &ItemWrite,
        expect: &Revision,
    ) -> Result<RemoteItem> {
        self.0.writes.fetch_add(1, Ordering::SeqCst);
        if self.0.mute.load(Ordering::SeqCst) && write.action() == Action::Comment {
            return Err(Refusal::Denied("You cannot comment here.".into()).into());
        }
        if self.0.item(id.as_str()).revision != *expect {
            return Err(Refusal::Conflict("Somebody changed it.".into()).into());
        }
        let mut item = self.0.change(id.as_str(), |held| match write {
            ItemWrite::State(state) => {
                held.lane = RemoteLaneId::new(state.clone());
                held.facts.category = Category::Done;
            }
            ItemWrite::AssignMe => held.facts.people = vec![me()],
            ItemWrite::Title(title) => held.title = title.clone(),
            ItemWrite::Comment(_) => {}
            other => panic!("not expected: {other:?}"),
        });
        item.facts.depth = Depth::Full;
        Ok(item)
    }
    fn make(&self, _: &Identity, _: &Binding, new: &NewItem) -> Result<RemoteItem> {
        let made = item("90", &new.title, vec![me()]);
        self.0.items.lock().unwrap().push(made.clone());
        Ok(made)
    }
    fn forge(&self) -> Option<&dyn Forge> {
        Some(self)
    }
}

impl Forge for Fake {
    fn pulls(&self, _: &Identity, _: &Binding) -> Result<Vec<PullRow>> {
        self.0.read(|| {
            Ok(self
                .0
                .pulls
                .lock()
                .unwrap()
                .iter()
                .map(|one| one.row.clone())
                .filter(|row| row.state == PullState::Open)
                .collect())
        })
    }
    fn pulls_of(&self, _: &Identity, _: &Binding, _: &str, branch: &str) -> Result<Vec<PullRow>> {
        let pulls = self.0.pulls.lock().unwrap();
        Ok(pulls
            .iter()
            .map(|one| one.row.clone())
            .filter(|row| row.source == branch)
            .collect())
    }
    fn pull(&self, _: &Identity, _: &Binding, at: &PullRef) -> Result<PullDetail> {
        self.0
            .pulls
            .lock()
            .unwrap()
            .iter()
            .find(|one| one.row.number == at.number)
            .cloned()
            .ok_or_else(|| Refusal::Missing("no pull".into()).into())
    }
    fn open(&self, _: &Identity, _: &Binding, new: &NewPull) -> Result<PullRow> {
        let row = PullRow {
            repo: new.repo.clone(),
            number: 50,
            key: "!50".into(),
            title: new.title.clone(),
            source: new.source.clone(),
            target: new.target.clone(),
            draft: new.draft,
            ..PullRow::default()
        };
        self.0.pulls.lock().unwrap().push(PullDetail {
            row: row.clone(),
            ..PullDetail::default()
        });
        Ok(row)
    }
    fn write(&self, _: &Identity, _: &Binding, _: &PullRef, _: &PullWrite) -> Result<()> {
        self.0.writes.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    fn publish(
        &self,
        _: &Identity,
        _: &Binding,
        _: &PullRef,
        _: &str,
        entries: &[DraftEntry],
        _: Option<Verdict>,
    ) -> Result<Vec<std::result::Result<(), Refusal>>> {
        let deaf = self.0.deaf.lock().unwrap().clone();
        Ok(entries
            .iter()
            .map(|entry| match &entry.at {
                DraftAt::Thread(id) if *id == deaf => Err(Refusal::Other("not now".into())),
                _ => Ok(()),
            })
            .collect())
    }
    fn head_ref(&self, at: &PullRef) -> String {
        format!("refs/pull/{}/head", at.number)
    }
    fn repo_of(&self, _: &Identity, _: &Binding, remote: &str) -> Option<String> {
        remote.ends_with("web.git").then(|| "web".to_string())
    }
}

// ── the desk ─────────────────────────────────────────────────────────

struct Desk {
    _hub: Hub,
    ui: Client,
    world: Arc<World>,
    root: PathBuf,
    project: ProjectId,
    main: PathBuf,
    remote: PathBuf,
    connection: ConnectionId,
}

fn commit_file(repo: &Repository, name: &str, text: &str) -> git2::Oid {
    std::fs::write(repo.workdir().unwrap().join(name), text).unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new(name)).unwrap();
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let sig = Signature::now("t", "t@example.com").unwrap();
    let parent = repo.head().ok().and_then(|h| h.peel_to_commit().ok());
    let parents: Vec<&git2::Commit> = parent.iter().collect();
    repo.commit(Some("HEAD"), &sig, &sig, name, &tree, &parents)
        .unwrap()
}

/// A project with one commit, a bare remote `web.git`, and one provider for both halves.
fn desk(items: Vec<RemoteItem>) -> (Desk, Binding) {
    let world = Arc::new(World::default());
    *world.items.lock().unwrap() = items;

    let dir = tempfile::TempDir::new().unwrap().keep();
    let (main, remote) = (dir.join("proj"), dir.join("web.git"));
    std::fs::create_dir(&main).unwrap();
    Repository::init_bare(&remote).unwrap();
    let repo = Repository::init(&main).unwrap();
    repo.set_head("refs/heads/main").unwrap();
    let mut config = repo.config().unwrap();
    config.set_str("user.name", "t").unwrap();
    config.set_str("user.email", "t@example.com").unwrap();
    commit_file(&repo, "a.txt", "a");
    let mut origin = repo.remote("origin", remote.to_str().unwrap()).unwrap();
    origin
        .push(&["refs/heads/main:refs/heads/main"], None)
        .unwrap();
    let main = main.canonicalize().unwrap();

    let connection = ConnectionId::generate();
    let settings = Settings::open(Box::new(MemorySettingsStore::new()));
    settings
        .update_host(|host| {
            host.connections.push(Connection {
                id: connection,
                provider: ProviderId::Github,
                label: "ada".into(),
                instance: None,
                auth: AuthKind::Token,
                scopes: Vec::new(),
                account: "ada".into(),
                client_id: None,
                oauth_app: None,
                via: None,
            });
        })
        .unwrap();
    let mut registry = Registry::new();
    registry.register(Box::new(Fake(world.clone())));

    let (hub, host) = bus::hub();
    let root = tempfile::TempDir::new().unwrap().keep();
    let config = ConfigRoot {
        path: root.clone(),
        source: RootSource::Flag,
    };
    let (projects, pending) = Projects::open(
        config.path.clone(),
        Box::new(MemoryProjectStore::new()),
        Box::new(MemoryPreferenceStore::new()),
    );
    coordinator::start(
        host,
        config,
        projects,
        Work::open(Box::new(MemoryTaskStore::new())),
        settings,
        registry,
        kubiq_host::runners::Registry::with_defaults(),
        pending,
        kubiq_host::drone_modes::DroneModes::new(None, Default::default()),
    );
    let ui = hub.connect();
    ui.send(Message::AddProject {
        path: main.to_string_lossy().into_owned(),
        name: Some("proj".into()),
        colour: None,
        custom_colour: None,
        temporary: false,
        storage: StorageMode::KubiqManaged,
        runs_on: None,
    });
    let project = wait_for(&ui, |m| match m {
        Message::ProjectAdded { project } => Some(project.id()),
        _ => None,
    });
    let desk = Desk {
        _hub: hub,
        ui,
        world,
        root,
        project,
        main,
        remote,
        connection,
    };
    let binding = desk.provider("board");
    desk.save(&binding);
    (desk, binding)
}

fn wait_for<T>(ui: &Client, mut pick: impl FnMut(Message) -> Option<T>) -> T {
    let deadline = Instant::now() + PATIENCE;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match ui.from_host().recv_timeout(left) {
            Ok(message) => {
                if let Some(found) = pick(message) {
                    return found;
                }
            }
            Err(error) => panic!("nothing arrived in time: {error}"),
        }
    }
}

impl Desk {
    fn provider(&self, container: &str) -> Binding {
        let mut binding = Binding::new("fake", self.connection, RemoteContainerId::new(container));
        binding.setup.forge = true;
        binding.setup.keep_in_step = false;
        binding.setup.name = container.into();
        binding
    }

    fn send(&self, request: ProvidersRequest) {
        self.ui.send(Message::Providers {
            project_id: self.project,
            request: Box::new(request),
        });
    }

    fn event<T>(&self, mut pick: impl FnMut(ProvidersEvent) -> Option<T>) -> T {
        wait_for(&self.ui, |m| match m {
            Message::ProvidersEvent { event, .. } => pick(*event),
            _ => None,
        })
    }

    /// Ask one thing, and wait for its answer or its refusal.
    fn ask<T>(
        &self,
        request: impl FnOnce(TaskSrcQueryId) -> ProvidersRequest,
        mut pick: impl FnMut(ProvidersEvent) -> Option<T>,
    ) -> Result<T, Refusal> {
        let mine = TaskSrcQueryId::generate();
        self.send(request(mine));
        self.event(|event| match event {
            ProvidersEvent::Refused { ask, why, .. } if ask == mine => Some(Err(why)),
            other => pick(other).map(Ok),
        })
    }

    fn save(&self, binding: &Binding) {
        self.send(ProvidersRequest::Save {
            provider: Box::new(binding.clone()),
        });
        self.event(|event| match event {
            ProvidersEvent::Config { rows, .. } => rows
                .iter()
                .any(|row| row.binding.id == binding.id)
                .then_some(()),
            _ => None,
        });
    }

    fn list(&self, query: ItemQuery) -> Result<(Vec<ItemView>, Option<Refusal>), Refusal> {
        self.ask(
            |ask| ProvidersRequest::Items {
                ask,
                providers: Vec::new(),
                query: Box::new(query),
                after: BTreeMap::new(),
            },
            |event| match event {
                ProvidersEvent::Items { rows, stale, .. } => Some((rows, stale)),
                _ => None,
            },
        )
    }

    fn item(&self, item: &ItemRef) -> ItemView {
        self.ask(
            |ask| ProvidersRequest::Item {
                ask,
                item: item.clone(),
            },
            item_of,
        )
        .unwrap()
    }

    fn write(
        &self,
        item: &ItemRef,
        write: ItemWrite,
        confirmed: bool,
    ) -> Result<ItemView, Refusal> {
        self.ask(
            |ask| ProvidersRequest::Write {
                ask,
                item: item.clone(),
                write,
                confirmed,
            },
            item_of,
        )
    }

    fn verb(
        &self,
        request: impl FnOnce(TaskSrcQueryId) -> ProvidersRequest,
    ) -> Result<Did, Refusal> {
        self.ask(request, |event| match event {
            ProvidersEvent::Done {
                notes,
                workspace,
                task,
                pull,
                ..
            } => Some(Did {
                notes,
                workspace,
                task,
                pull,
            }),
            _ => None,
        })
    }

    fn work_on(&self, item: &ItemRef, plan: WorkPlan) -> Did {
        self.verb(|ask| ProvidersRequest::WorkOn {
            ask,
            item: item.clone(),
            plan,
        })
        .unwrap()
    }

    fn repo(&self) -> Repository {
        Repository::open(&self.main).unwrap()
    }

    fn has_branch(&self, name: &str) -> bool {
        self.repo()
            .find_branch(name, git2::BranchType::Local)
            .is_ok()
    }

    fn task(&self, id: kubiq_proto::ids::TaskId) -> kubiq_proto::work::TaskRecord {
        self.ui.send(Message::ListWork {
            project_id: self.project,
        });
        wait_for(&self.ui, |m| match m {
            Message::WorkList { tasks, .. } => tasks.into_iter().find(|one| one.id == id),
            _ => None,
        })
    }

    fn workspaces(&self) -> Vec<kubiq_proto::workspace::WorkspaceRecord> {
        self.ui.send(Message::ListProjects);
        wait_for(&self.ui, |m| match m {
            Message::ProjectList { projects } => projects
                .into_iter()
                .find(|one| one.id() == self.project)
                .map(|one| one.record.workspaces),
            _ => None,
        })
    }
}

#[derive(Debug)]
struct Did {
    notes: Vec<Note>,
    workspace: Option<ProjectId>,
    task: Option<kubiq_proto::ids::TaskId>,
    pull: Option<PullRef>,
}

impl Did {
    fn all_ok(&self) -> bool {
        self.notes.iter().all(|note| note.ok)
    }
}

fn item_of(event: ProvidersEvent) -> Option<ItemView> {
    match event {
        ProvidersEvent::Item { item, .. } => Some(*item),
        _ => None,
    }
}

fn at(binding: &Binding, id: &str) -> ItemRef {
    ItemRef {
        provider: binding.id,
        item: RemoteItemId::new(id),
    }
}

fn local_steps(state: Option<&str>) -> WorkPlan {
    WorkPlan {
        way: Way::LocalSteps,
        assign: true,
        state: state.map(str::to_string),
        skip_plan: true,
    }
}

// ── lists ────────────────────────────────────────────────────────────

#[test]
fn a_slow_provider_holds_nobody_and_an_item_shows_once() {
    let (desk, first) = desk(vec![item("1", "One", vec![me()])]);
    // The same container again, and one that does not answer yet.
    let second = desk.provider("board");
    let slow = desk.provider("slow");
    desk.save(&second);
    desk.save(&slow);

    desk.send(ProvidersRequest::Items {
        ask: TaskSrcQueryId::generate(),
        providers: Vec::new(),
        query: Box::default(),
        after: BTreeMap::new(),
    });
    let next = || {
        desk.event(|event| match event {
            ProvidersEvent::Items { provider, rows, .. } => Some((provider, rows)),
            _ => None,
        })
    };
    let mut seen: BTreeMap<BindingId, usize> = BTreeMap::new();
    for _ in 0..2 {
        let (provider, rows) = next();
        assert!(rows.iter().all(ItemView::mine));
        seen.insert(provider, rows.len());
    }
    assert_eq!(seen.get(&first.id), Some(&1));
    assert_eq!(seen.get(&second.id), Some(&0));
    desk.world.go.store(true, Ordering::SeqCst);
    assert_eq!(next().0, slow.id);
}

#[test]
fn a_failed_read_shows_the_last_good_answer_and_marks_the_provider() {
    let (desk, _) = desk(vec![item("1", "One", vec![])]);
    let (rows, stale) = desk.list(ItemQuery::default()).unwrap();
    assert_eq!((rows.len(), stale), (1, None));

    desk.world.down.store(true, Ordering::SeqCst);
    let (rows, stale) = desk.list(ItemQuery::default()).unwrap();
    assert_eq!(rows.len(), 1);
    assert!(matches!(stale, Some(Refusal::Unreachable(_))));
    // Nothing was ever answered for these words.
    let other = desk.list(ItemQuery {
        text: "else".into(),
        ..ItemQuery::default()
    });
    assert!(matches!(other, Err(Refusal::Unreachable(_))));
    let refused = || {
        desk.send(ProvidersRequest::Get);
        desk.event(|event| match event {
            ProvidersEvent::Config { rows, .. } => Some(rows[0].refused.clone()),
            _ => None,
        })
    };
    assert!(refused().is_some());
    desk.world.down.store(false, Ordering::SeqCst);
    desk.list(ItemQuery::default()).unwrap();
    assert!(refused().is_none());
}

#[test]
fn the_older_one_board_message_keeps_the_other_providers() {
    let (desk, first) = desk(Vec::new());
    let second = desk.provider("other");
    desk.save(&second);
    desk.ui.send(Message::SetTaskSource {
        project_id: desk.project,
        binding: None,
    });
    desk.send(ProvidersRequest::Get);
    let left: Vec<BindingId> = desk.event(|event| match event {
        ProvidersEvent::Config { rows, .. } => {
            Some(rows.iter().map(|row| row.binding.id).collect())
        }
        _ => None,
    });
    assert_eq!(left, [second.id]);
    assert_ne!(first.id, second.id);
}

// ── rights ───────────────────────────────────────────────────────────

#[test]
fn a_write_without_its_right_never_reaches_the_provider() {
    let (desk, binding) = desk(vec![
        item("1", "Mine", vec![me()]),
        item("2", "Theirs", vec![chen()]),
    ]);
    let theirs = at(&binding, "2");
    let title = || ItemWrite::Title("New".into());

    let view = desk.item(&theirs);
    assert_eq!(
        view.rights.of(Action::Title),
        &Right::Ask("Chen's item".into())
    );
    assert_eq!(view.rights.of(Action::Labels), &Right::Absent);
    assert!(matches!(
        desk.write(&theirs, title(), false),
        Err(Refusal::Denied(_))
    ));
    assert_eq!(
        desk.write(&theirs, ItemWrite::Labels(Vec::new()), true),
        Err(Refusal::Absent)
    );
    assert_eq!(desk.world.writes.load(Ordering::SeqCst), 0);
    let after = desk.write(&theirs, title(), true).unwrap();
    assert_eq!(after.item.title, "New");

    // What the provider refuses once is not asked a second time, and the item says why.
    desk.world.mute.store(true, Ordering::SeqCst);
    let mine = at(&binding, "1");
    let comment = || ItemWrite::Comment("hello".into());
    assert!(desk.write(&mine, comment(), false).is_err());
    let sent = desk.world.writes.load(Ordering::SeqCst);
    assert!(desk.write(&mine, comment(), false).is_err());
    assert_eq!(desk.world.writes.load(Ordering::SeqCst), sent);
    assert_eq!(
        desk.item(&mine).rights.of(Action::Comment),
        &Right::Denied("You cannot comment here.".into())
    );

    // The user can also say that nobody writes to the items of others.
    let mut strict = binding.clone();
    strict.setup.others = Others::Never;
    desk.save(&strict);
    assert!(matches!(
        desk.write(&theirs, title(), true),
        Err(Refusal::Denied(_))
    ));
}

#[test]
fn a_write_expects_the_item_that_the_user_saw() {
    let (desk, binding) = desk(vec![item("1", "One", vec![me()])]);
    let one = at(&binding, "1");
    desk.item(&one);
    desk.world.change("1", |held| held.title = "Changed".into());
    let refused = desk.write(&one, ItemWrite::Title("Mine".into()), false);
    assert!(matches!(refused, Err(Refusal::Conflict(_))));
    assert_eq!(desk.world.item("1").title, "Changed");
}

// ── the verbs ────────────────────────────────────────────────────────

#[test]
fn work_on_makes_each_part_once_and_repairs_what_is_gone() {
    let mut one = item("1", "Retry payments", vec![]);
    one.facts.steps = vec![ItemShort {
        title: "Write the test".into(),
        ..ItemShort::default()
    }];
    let (desk, binding) = desk(vec![one]);
    let one = at(&binding, "1");
    let branch = "feature/1-retry-payments";

    let first = desk.work_on(&one, local_steps(None));
    assert!(first.all_ok(), "{first:?}");
    let (workspace, mission) = (first.workspace.unwrap(), first.task.unwrap());
    let task = desk.task(mission);
    assert_eq!(task.title, "Retry payments");
    assert_eq!(task.key.as_deref(), Some("#1"));
    assert!(task.level.is_some());
    let records = desk.workspaces();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].branch.as_deref(), Some(branch));
    assert_eq!(records[0].item.as_ref(), Some(&one));
    assert_eq!(
        records[0].binding,
        Some(kubiq_proto::workspace::WorkspaceBinding::Mission(mission))
    );

    // Nothing at an open-or-closed tracker says *active*, so the workspace does.
    let view = desk.item(&one);
    assert!(view.mine());
    assert_eq!(view.state.category, Category::Active);
    assert!(view.state.derived.is_some());
    assert_eq!(view.activity.evidence, Some(Evidence::Bound));
    assert_eq!(view.activity.task, Some(mission));
    let active = ItemQuery {
        categories: vec![Category::Active],
        ..ItemQuery::default()
    };
    assert_eq!(desk.list(active).unwrap().0.len(), 1);

    let second = desk.work_on(&one, local_steps(None));
    assert_eq!(second.workspace, Some(workspace));
    assert_eq!(second.task, Some(mission));
    assert_eq!(desk.workspaces().len(), 1);

    // Somebody deletes the folder. The branch and the mission are there, so only a workspace is
    // made.
    std::fs::remove_dir_all(&records[0].path).unwrap();
    desk.repo()
        .find_worktree(&records[0].name)
        .or_else(|_| {
            let repo = desk.repo();
            let name = repo.worktrees().unwrap();
            let name = name.iter().next().unwrap().unwrap().unwrap().to_string();
            repo.find_worktree(&name)
        })
        .unwrap()
        .prune(None)
        .unwrap();
    let third = desk.work_on(&one, local_steps(None));
    assert!(third.all_ok(), "{third:?}");
    assert_ne!(third.workspace, Some(workspace));
    assert_eq!(third.task, Some(mission));
}

#[test]
fn finish_does_every_part_and_keeps_work_that_is_not_merged() {
    let (desk, binding) = desk(vec![item("1", "One", vec![me()])]);
    let one = at(&binding, "1");
    let did = desk.work_on(&one, local_steps(None));
    let folder = desk.workspaces()[0].path.clone();
    commit_file(&Repository::open(&folder).unwrap(), "b.txt", "b");

    let plan = FinishPlan {
        state: Some("closed".into()),
        comment: Some("Done.".into()),
        remove_workspace: true,
        delete_branch: true,
        archive: true,
    };
    let finish = |plan: FinishPlan| {
        desk.verb(|ask| ProvidersRequest::Finish {
            ask,
            item: one.clone(),
            plan,
        })
        .unwrap()
    };
    let done = finish(plan.clone());
    let failed: Vec<&Note> = done.notes.iter().filter(|note| !note.ok).collect();
    assert_eq!(failed.len(), 1, "{done:?}");
    assert!(desk.has_branch("feature/1-one"));
    assert!(!Path::new(&folder).exists());
    assert_eq!(desk.world.item("1").lane.as_str(), "closed");
    assert_eq!(
        desk.task(did.task.unwrap()).status,
        kubiq_proto::work::Status::Done
    );

    // The provider merged these commits, with a squash that git cannot see.
    let tip = desk
        .repo()
        .revparse_single("feature/1-one")
        .unwrap()
        .id()
        .to_string();
    desk.world.pulls.lock().unwrap().push(PullDetail {
        row: PullRow {
            repo: "web".into(),
            number: 9,
            source: "feature/1-one".into(),
            state: PullState::Merged,
            ..PullRow::default()
        },
        head: tip,
        ..PullDetail::default()
    });
    let again = finish(plan);
    assert!(again.all_ok(), "{again:?}");
    assert!(!desk.has_branch("feature/1-one"));
}

#[test]
fn a_pull_request_is_pushed_opened_once_and_reviewed() {
    let (desk, binding) = desk(vec![item("1", "One", vec![me()])]);
    let one = at(&binding, "1");
    desk.work_on(
        &one,
        WorkPlan {
            way: Way::Live,
            ..WorkPlan::default()
        },
    );
    let open = || {
        desk.verb(|ask| ProvidersRequest::OpenPull {
            ask,
            item: one.clone(),
            new: Box::new(NewPull {
                target: "main".into(),
                title: "One".into(),
                draft: true,
                ..NewPull::default()
            }),
            state: None,
        })
        .unwrap()
    };
    let first = open();
    assert!(first.all_ok(), "{first:?}");
    let remote = Repository::open(&desk.remote).unwrap();
    assert!(remote.revparse_single("refs/heads/feature/1-one").is_ok());
    assert_eq!(open().pull, first.pull);
    assert_eq!(desk.world.pulls.lock().unwrap().len(), 1);

    let view = desk.item(&one);
    assert_eq!(view.state.category, Category::Review);
    assert_eq!(view.activity.pull.map(|pull| pull.number), Some(50));
}

#[test]
fn the_head_of_a_pull_request_opens_in_one_workspace() {
    let (desk, binding) = desk(Vec::new());
    // A commit that only the remote has, on the ref that a provider makes for a fork.
    let other = desk.main.parent().unwrap().join("other");
    let clone = Repository::clone(desk.remote.to_str().unwrap(), &other).unwrap();
    clone
        .set_head("refs/heads/main")
        .and_then(|()| clone.checkout_head(Some(git2::build::CheckoutBuilder::new().force())))
        .unwrap_or_default();
    let base = clone.find_reference("refs/remotes/origin/main").unwrap();
    clone
        .reference("refs/heads/main", base.target().unwrap(), true, "t")
        .unwrap();
    let head = commit_file(&clone, "c.txt", "c");
    clone
        .find_remote("origin")
        .unwrap()
        .push(&["refs/heads/main:refs/pull/7/head"], None)
        .unwrap();
    desk.world.pulls.lock().unwrap().push(PullDetail {
        row: PullRow {
            repo: "web".into(),
            number: 7,
            // The name of a branch that the user has, with other commits.
            source: "main".into(),
            ..PullRow::default()
        },
        ..PullDetail::default()
    });
    let check_out = || {
        desk.verb(|ask| ProvidersRequest::CheckOut {
            ask,
            pull: PullRef {
                provider: binding.id,
                repo: "web".into(),
                number: 7,
            },
        })
        .unwrap()
    };
    let first = check_out();
    let records = desk.workspaces();
    assert_eq!(records[0].branch.as_deref(), Some("pull/7"));
    let here = Repository::open(&records[0].path).unwrap();
    assert_eq!(here.head().unwrap().target(), Some(head));
    assert_eq!(check_out().workspace, first.workspace);
    assert_eq!(desk.workspaces().len(), 1);
}

// ── copies, and a mission whose item changed ─────────────────────────

#[test]
fn a_copy_moves_one_field_at_a_time() {
    let (desk, binding) = desk(vec![item("1", "One", vec![me()])]);
    let one = at(&binding, "1");
    let copy = WorkPlan {
        way: Way::Copy,
        ..WorkPlan::default()
    };
    let task = desk.work_on(&one, copy.clone()).task.unwrap();
    assert_eq!(desk.work_on(&one, copy).task, Some(task));
    assert!(desk.workspaces().is_empty());

    desk.world.change("1", |held| held.body = "New body".into());
    desk.ui.send(Message::UpdateTask {
        project_id: desk.project,
        task_id: task,
        title: Some("My title".into()),
        description: None,
        priority: None,
    });
    let diff = || {
        desk.ask(
            |ask| ProvidersRequest::CopyDiff { ask, task },
            |event| match event {
                ProvidersEvent::CopyDiff { fields, .. } => Some(fields),
                _ => None,
            },
        )
        .unwrap()
    };
    let fields = diff();
    let names: Vec<&str> = fields.iter().map(|one| one.field.as_str()).collect();
    assert_eq!(names, ["title", "body"]);
    assert!(fields[0].local_changed && !fields[0].remote_changed);
    assert!(!fields[1].local_changed && fields[1].remote_changed);
    let moved = desk
        .verb(|ask| ProvidersRequest::CopyMove {
            ask,
            task,
            push: vec!["title".into()],
            pull: vec!["body".into()],
        })
        .unwrap();
    assert!(moved.all_ok(), "{moved:?}");
    assert_eq!(desk.world.item("1").title, "My title");
    assert_eq!(desk.task(task).description, "New body");
    assert!(diff().is_empty());
}

#[test]
fn a_changed_item_marks_its_mission_until_the_user_keeps_the_plan() {
    let (desk, binding) = desk(vec![item("1", "One", vec![me()])]);
    let one = at(&binding, "1");
    let task = desk.work_on(&one, local_steps(None)).task.unwrap();
    desk.world.change("1", |held| held.title = "Other".into());
    desk.send(ProvidersRequest::Item {
        ask: TaskSrcQueryId::generate(),
        item: one.clone(),
    });
    let changed = || {
        wait_for(&desk.ui, |m| match m {
            Message::TaskLinkChanged {
                task_id,
                link: Some(link),
                ..
            } if task_id == task => Some(link.changed),
            _ => None,
        })
    };
    assert!(changed());
    // The mission keeps its own text: a pass or a read never writes it.
    assert_eq!(desk.task(task).title, "One");
    desk.send(ProvidersRequest::KeepPlan {
        ask: TaskSrcQueryId::generate(),
        task,
    });
    assert!(!changed());
}

#[test]
fn a_local_task_becomes_an_item_once() {
    let (desk, binding) = desk(Vec::new());
    desk.ui.send(Message::CreateTask {
        project_id: desk.project,
        title: "Mine".into(),
        session: None,
    });
    let task = wait_for(&desk.ui, |m| match m {
        Message::TaskCreated { task, .. } => Some(task.id),
        _ => None,
    });
    let publish = || {
        desk.verb(|ask| ProvidersRequest::PublishTask {
            ask,
            task,
            provider: binding.id,
        })
    };
    assert!(publish().unwrap().all_ok());
    assert_eq!(desk.task(task).key.as_deref(), Some("#90"));
    assert!(publish().is_err());
    assert_eq!(desk.world.items.lock().unwrap().len(), 1);
}

// ── the review draft ─────────────────────────────────────────────────

#[test]
fn a_draft_is_checked_kept_and_goes_only_when_all_of_it_arrived() {
    let (desk, binding) = desk(Vec::new());
    let thread = |id: &str| Thread {
        id: id.into(),
        at: None,
        resolved: false,
        resolvable: true,
        url: String::new(),
        comments: Vec::new(),
    };
    desk.world.pulls.lock().unwrap().push(PullDetail {
        row: PullRow {
            repo: "web".into(),
            number: 7,
            author: chen(),
            ..PullRow::default()
        },
        files: vec![ChangedFile {
            path: "a.txt".into(),
            patch: Some("@@ -1,1 +1,2 @@\n a\n+b".into()),
            ..ChangedFile::default()
        }],
        threads: vec![thread("t1"), thread("t2")],
        ..PullDetail::default()
    });
    let pull = PullRef {
        provider: binding.id,
        repo: "web".into(),
        number: 7,
    };
    desk.ask(
        |ask| ProvidersRequest::Pull {
            ask,
            pull: pull.clone(),
        },
        |event| matches!(event, ProvidersEvent::Pull { .. }).then_some(()),
    )
    .unwrap();

    let draft = || {
        desk.event(|event| match event {
            ProvidersEvent::Draft { draft, .. } => Some(draft),
            _ => None,
        })
    };
    let put = |at: DraftAt| {
        let entry = DraftEntry {
            id: DraftEntryId::generate(),
            by: DraftBy::Me,
            at,
            text: "A remark".into(),
            // A window cannot say that an entry is at the provider.
            state: DraftState::Published,
            invalid: None,
        };
        desk.send(ProvidersRequest::EditDraft {
            pull: pull.clone(),
            edit: DraftEdit::Put(entry.clone()),
        });
        (entry.id, draft().unwrap())
    };
    let line = |line| {
        DraftAt::Line(Anchor {
            path: "a.txt".into(),
            side: Side::New,
            line,
        })
    };
    let (_, good) = put(line(2));
    assert_eq!(good.entries[0].state, DraftState::Accepted);
    assert!(good.entries[0].invalid.is_none());
    let (bad, held) = put(line(40));
    assert!(held.entries[1].invalid.is_some());
    put(DraftAt::Thread("t1".into()));
    put(DraftAt::Thread("t2".into()));
    // It is this machine's, beside the project and not in the shared file.
    let path = kubiq_host::store::project_dir::ProjectDirs::new(desk.root.clone())
        .data(desk.project)
        .local()
        .join("reviews.json");
    assert!(path.is_file());

    *desk.world.deaf.lock().unwrap() = "t2".into();
    let publish = || {
        desk.send(ProvidersRequest::PublishDraft {
            ask: TaskSrcQueryId::generate(),
            pull: pull.clone(),
        });
        draft()
    };
    let left = publish().unwrap();
    let states: Vec<bool> = left
        .entries
        .iter()
        .map(|one| one.state == DraftState::Published)
        .collect();
    assert_eq!(states, [true, false, true, false]);
    assert!(matches!(left.entries[3].state, DraftState::Failed(_)));

    desk.world.deaf.lock().unwrap().clear();
    desk.send(ProvidersRequest::EditDraft {
        pull: pull.clone(),
        edit: DraftEdit::SetState {
            entry: bad,
            state: DraftState::Dropped,
        },
    });
    draft();
    assert!(publish().is_none());
}

#[test]
fn a_connection_is_tried_through_its_provider() {
    let (desk, _) = desk(Vec::new());
    desk.ui.send(Message::CheckReach {
        connection: desk.connection,
    });
    let rows = wait_for(&desk.ui, |m| match m {
        Message::ConnectionReach { reach, .. } => Some(reach),
        _ => None,
    });
    assert!(rows[0].ok);
}

// ── the agents ───────────────────────────────────────────────────────

#[test]
fn an_agent_proposes_and_writes_only_what_the_user_lets_it() {
    use kubiq_host::git::worktree::Context;
    use kubiq_host::mcp::{AgentFacts, ProjectFacts, WorkspaceAsk};
    use kubiq_host::tasksrc::projects::{Projects as Providers, Sinks, agents};
    use serde_json::{Value, json};

    let (desk, binding) = desk(vec![
        item("1", "One", vec![me()]),
        item("2", "Theirs", vec![chen()]),
    ]);
    let one = desk.work_on(
        &at(&binding, "1"),
        WorkPlan {
            way: Way::Live,
            ..WorkPlan::default()
        },
    );
    let theirs = desk.work_on(
        &at(&binding, "2"),
        WorkPlan {
            way: Way::Live,
            ..WorkPlan::default()
        },
    );
    let records = desk.workspaces();
    let place = |id: Option<ProjectId>| {
        let held = records.iter().find(|held| Some(held.id) == id).unwrap();
        AgentFacts {
            name: "Rev".into(),
            cwd: held.path.clone(),
            project: ProjectFacts {
                id: desk.project.to_string(),
                ..Default::default()
            },
            ..Default::default()
        }
    };
    let (mine, other) = (place(one.workspace), place(theirs.workspace));
    desk.world.pulls.lock().unwrap().push(PullDetail {
        row: PullRow {
            repo: "web".into(),
            number: 7,
            source: "feature/1-one".into(),
            author: chen(),
            ..PullRow::default()
        },
        files: vec![ChangedFile {
            path: "a.txt".into(),
            patch: Some("@@ -1,1 +1,2 @@\n a\n+b".into()),
            ..ChangedFile::default()
        }],
        ..PullDetail::default()
    });

    // The service of the tools, over the same folder as the coordinator's.
    let settings = Settings::open(Box::new(MemorySettingsStore::new()));
    let mut registry = Registry::new();
    registry.register(Box::new(Fake(desk.world.clone())));
    settings
        .update_host(|host| {
            host.connections.push(Connection {
                id: desk.connection,
                provider: ProviderId::Github,
                label: "ada".into(),
                instance: None,
                auth: AuthKind::Token,
                scopes: Vec::new(),
                account: "ada".into(),
                client_id: None,
                oauth_app: None,
                via: None,
            });
        })
        .unwrap();
    let settings = Arc::new(settings);
    let connectors = kubiq_host::connectors::Connectors::new(settings.clone(), &desk.root);
    let (_hub, host) = bus::hub();
    let (asks, asked) = flume::unbounded();
    let (project, main, held) = (desk.project, desk.main.clone(), records.clone());
    std::thread::spawn(move || {
        while let Ok(WorkspaceAsk::List { answer, .. }) = asked.recv() {
            let _ = answer.send(Ok(Context {
                project_id: project,
                project_name: "proj".into(),
                main: main.clone(),
                records: held.clone(),
                live: Default::default(),
            }));
        }
    });
    let everyone = host.mailbox(bus::To::Everyone);
    let late = agents::Late::default();
    let _ = late.set((
        Providers::new(
            Arc::new(registry),
            settings.clone(),
            connectors.store(),
            kubiq_host::store::project_dir::ProjectDirs::new(desk.root.clone()),
            kubiq_host::work::Handle::new(Work::open(Box::new(MemoryTaskStore::new()))),
            Arc::default(),
            flume::unbounded().0,
            asks,
            host.voice(),
        ),
        Sinks {
            client: bus::HOST_VOICE,
            asker: everyone.clone(),
            everyone,
        },
    ));
    let tools = agents::reach(late);
    let call = |tool: &str, arguments: Value, who: &AgentFacts| {
        (tools.call)(tool, &arguments, who).map(|answer| answer.to_string())
    };

    assert!(call("my_item", json!({}), &mine).unwrap().contains("One"));
    assert!(
        call("my_item", json!({}), &other)
            .unwrap()
            .contains("Theirs")
    );

    // A proposal waits for the user, and a line outside the changes is refused at once.
    let line = |line: u32| json!({"path": "a.txt", "line": line, "text": "Why?"});
    assert!(call("propose_line_comment", line(40), &mine).is_err());
    call("propose_line_comment", line(2), &mine).unwrap();
    assert!(call("propose_line_comment", line(2), &other).is_err());
    desk.send(ProvidersRequest::Draft {
        pull: PullRef {
            provider: binding.id,
            repo: "web".into(),
            number: 7,
        },
    });
    let draft = desk
        .event(|event| match event {
            ProvidersEvent::Draft { draft, .. } => Some(draft),
            _ => None,
        })
        .unwrap();
    assert_eq!(draft.entries.len(), 1);
    assert_eq!(draft.entries[0].by, DraftBy::Agent("Rev".into()));
    assert_eq!(draft.entries[0].state, DraftState::Proposed);

    // The user keeps comments and states, until the settings say otherwise.
    let hello = || json!({"text": "Hello"});
    let writes = desk.world.writes.load(Ordering::SeqCst);
    assert!(call("comment_on_item", hello(), &mine).is_err());
    assert!(call("set_item_state", json!({"state": "closed"}), &mine).is_err());
    assert_eq!(desk.world.writes.load(Ordering::SeqCst), writes);
    let mut open = binding.clone();
    open.setup.agents.comment = AgentRight::Allowed;
    open.setup.agents.state = AgentRight::Allowed;
    desk.save(&open);
    call("comment_on_item", hello(), &mine).unwrap();
    assert_eq!(desk.world.writes.load(Ordering::SeqCst), writes + 1);
    // The item of another person still asks for a person.
    assert!(call("set_item_state", json!({"state": "closed"}), &other).is_err());
    assert_eq!(desk.world.writes.load(Ordering::SeqCst), writes + 1);
}
