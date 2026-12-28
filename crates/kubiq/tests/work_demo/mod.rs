//! A project with three project providers in use and one that refuses, its items, its pull requests
//! and a review draft. The tests of the Tasks mode and its screenshots start from it. The kinds
//! differ in what they declare: a workflow, open and closed with labels, and columns.

#![allow(dead_code)]

use std::collections::BTreeMap;

use chrono::{Duration, Utc};
use kubiq_proto::connectors::ProviderId;
use kubiq_proto::conversation::{ConvContent, ConvUpdate, StopReason};
use kubiq_proto::ids::{ConnectionId, DraftEntryId, ProjectId, SessionId, TaskId};
use kubiq_proto::messages::Message;
use kubiq_proto::projects::ProjectSnapshot;
use kubiq_proto::providers::{
    Action, Activity, Anchor, BodyFormat, Category, ChangedFile, Check, CheckState, Cycle, Depth,
    Description, DraftAt, DraftBy, DraftEntry, DraftState, Evidence, FieldInfo, FieldKind,
    FieldSetup, ItemRef, ItemShort, ItemView, Person, PriorityFact, ProviderRow, PullDetail,
    PullRef, PullRow, PullState, Refusal, ReviewDraft, Reviewer, Right, Rights, Role, Side,
    StandardField, StateInfo, StateOption, StateView, States, Steps, Strategy, Thread,
    ThreadComment, Traits, TypeInfo, Verdict, Way, Words,
};
use kubiq_proto::tasksrc::{
    Binding, ProviderCaps, ProviderInfo, RemoteComment, RemoteContainerId, RemoteItem,
    RemoteItemId, RemoteLaneId, Revision, TaskLink,
};
use kubiq_proto::work::{AgentId, WorkAgent, WorkSession};
use kubiq_proto::workspace::{WorkspaceOrigin, WorkspaceRecord};

pub const SHOP: usize = 0;
pub const WEB: usize = 1;
pub const LAUNCH: usize = 2;
pub const PAY: usize = 3;

pub struct Demo {
    pub infos: Vec<ProviderInfo>,
    pub rows: Vec<ProviderRow>,
    pub items: Vec<ItemView>,
    pub pulls: Vec<PullDetail>,
    pub mission: TaskId,
}

pub fn person(name: &str) -> Person {
    Person {
        id: name.to_lowercase(),
        name: name.into(),
        me: name == "Ada Novak",
    }
}

fn people(names: &[&str]) -> Vec<Person> {
    names.iter().map(|name| person(name)).collect()
}

fn info(
    id: &'static str,
    label: &'static str,
    connector: ProviderId,
    words: [&str; 3],
    traits: Traits,
) -> ProviderInfo {
    ProviderInfo {
        id,
        label,
        caps: ProviderCaps::default(),
        config_schema: Vec::new(),
        connector: Some(connector),
        traits: Traits {
            words: Words {
                container: words[0].into(),
                items: words[1].into(),
                cycle: words[2].into(),
                query: None,
            },
            tracker: true,
            ..traits
        },
    }
}

const ITEM: &[Action] = &[
    Action::State,
    Action::Assign,
    Action::Title,
    Action::Body,
    Action::Labels,
    Action::Comment,
    Action::Create,
    Action::Step,
    Action::CreateStep,
    Action::Field,
    Action::Cycle,
];
const FORGE: &[Action] = &[
    Action::OpenPull,
    Action::Thread,
    Action::Resolve,
    Action::Vote,
    Action::Merge,
    Action::AutoMerge,
    Action::Rerun,
];

fn states(at: usize) -> Vec<(&'static str, Category)> {
    use Category::*;
    match at {
        SHOP => vec![
            ("New", Proposed),
            ("Approved", Proposed),
            ("Active", Active),
            ("Resolved", Review),
            ("Closed", Done),
            ("Removed", Dropped),
        ],
        WEB => vec![
            ("Open", Proposed),
            ("status: doing", Active),
            ("status: review", Review),
            ("Closed", Done),
        ],
        LAUNCH => vec![
            ("To do", Proposed),
            ("Doing", Active),
            ("Waiting review", Review),
            ("Done", Done),
        ],
        _ => vec![("To Do", Proposed), ("In Progress", Active), ("Done", Done)],
    }
}

fn url(at: usize, n: &str) -> String {
    match at {
        SHOP => format!("https://dev.azure.com/contoso/Shop/_workitems/edit/{n}"),
        WEB => format!("https://github.com/contoso/web/issues/{n}"),
        _ => format!("https://trello.com/c/launch-{n}"),
    }
}

/// What one item says beside its number. The rest is empty.
#[derive(Default)]
struct Say {
    at: usize,
    n: &'static str,
    kind: &'static str,
    title: &'static str,
    state: &'static str,
    who: &'static [&'static str],
    cycle: &'static str,
    current: bool,
    minutes: i64,
    area: &'static str,
    priority: &'static str,
    estimate: &'static str,
    labels: &'static [&'static str],
    parent: Option<(&'static str, &'static str, &'static str)>,
    /// Key, title, state, done.
    steps: &'static [(&'static str, &'static str, &'static str, bool)],
    fields: &'static [(&'static str, &'static str)],
    body: &'static str,
    comments: &'static [(&'static str, &'static str, i64)],
}

fn item(rows: &[ProviderRow], say: Say) -> ItemView {
    let provider = rows[say.at].binding.id;
    let all = states(say.at);
    let category = all
        .iter()
        .find(|(name, _)| *name == say.state)
        .map(|(_, category)| *category)
        .unwrap();
    let mine = say.who.is_empty() || say.who.contains(&"Ada Novak");
    let mut rights = Rights::default();
    for action in ITEM
        .iter()
        .chain((say.at != LAUNCH).then_some(FORGE).into_iter().flatten())
    {
        let asks = matches!(action, Action::State | Action::Assign);
        rights.set(
            *action,
            if asks && !mine {
                let name = say.who[0].split(' ').next().unwrap();
                Right::Ask(format!("{name}\u{2019}s item"))
            } else {
                Right::Allowed
            },
        );
    }
    if say.at == SHOP {
        for action in [Action::Area, Action::Priority, Action::Estimate] {
            rights.set(action, Right::Allowed);
        }
    }
    let now = Utc::now();
    let short = |key: &str, title: &str, state: &str, category, kind: &str| ItemShort {
        id: RemoteItemId::new(key.trim_start_matches('#')),
        key: (!key.is_empty()).then(|| key.to_string()),
        title: title.into(),
        url: url(say.at, key.trim_start_matches('#')),
        kind: kind.into(),
        state: state.into(),
        category,
        check: None,
    };
    let known = |text: &str| (!text.is_empty()).then(|| text.to_string());
    let item = RemoteItem {
        id: RemoteItemId::new(say.n),
        key: Some(format!("#{}", say.n)),
        url: url(say.at, say.n),
        lane: RemoteLaneId::new(say.state),
        title: say.title.into(),
        body: say.body.into(),
        labels: say.labels.iter().map(|one| one.to_string()).collect(),
        assignees: say.who.iter().map(|one| one.to_string()).collect(),
        kind_hint: known(say.kind),
        priority_hint: known(say.priority),
        parent: None,
        checklist: Vec::new(),
        comments: say
            .comments
            .iter()
            .enumerate()
            .map(|(ix, (who, text, ago))| RemoteComment {
                id: RemoteItemId::new(ix.to_string()),
                author: who.to_string(),
                text: text.to_string(),
                created_at: now - Duration::minutes(*ago),
            })
            .collect(),
        revision: Revision::new("1"),
        facts: kubiq_proto::providers::Facts {
            depth: Depth::Full,
            format: BodyFormat::Markdown,
            state: say.state.into(),
            category,
            people: people(say.who),
            // One item whose people the provider did not say.
            people_read: say.n != "4720",
            priority: known(say.priority).map(|name| PriorityFact {
                rank: name.parse().unwrap_or(3),
                name,
            }),
            cycle: known(say.cycle).map(|name| Cycle {
                id: name.clone(),
                name,
                current: say.current,
                due: None,
            }),
            area: known(say.area),
            estimate: known(say.estimate),
            parent: say
                .parent
                .map(|(key, title, kind)| short(key, title, "Active", Category::Active, kind)),
            steps: say
                .steps
                .iter()
                .map(|(key, title, state, done)| {
                    let category = match *state {
                        _ if *done => Category::Done,
                        "Active" => Category::Active,
                        _ => Category::Proposed,
                    };
                    short(key, title, state, category, "Task")
                })
                .collect(),
            steps_done: say.steps.iter().filter(|step| step.3).count() as u32,
            steps_total: say.steps.len() as u32,
            fields: say
                .fields
                .iter()
                .map(|(key, value)| (key.to_string(), value.to_string()))
                .collect(),
            ..Default::default()
        },
        updated_at: now - Duration::minutes(say.minutes),
    };
    ItemView {
        provider,
        item,
        role: Role::Task,
        state: StateView {
            id: say.state.into(),
            name: say.state.into(),
            category,
            derived: None,
        },
        states: all
            .iter()
            .map(|(name, category)| StateOption {
                id: name.to_string(),
                name: name.to_string(),
                category: *category,
                reachable: say.at != SHOP || *name != "Removed" || say.state == "New",
            })
            .collect(),
        rights,
        activity: Activity::default(),
    }
}

fn check(name: &str, state: CheckState, required: bool, note: &str) -> Check {
    Check {
        id: name.into(),
        name: name.into(),
        state,
        required,
        url: "https://github.com/contoso/web/actions/1".into(),
        note: note.into(),
        rerun: true,
    }
}

fn thread(id: &str, path: &str, line: u32, who: &str, text: &str, resolved: bool) -> Thread {
    Thread {
        id: id.into(),
        at: Some(Anchor {
            path: path.into(),
            side: Side::New,
            line,
        }),
        resolved,
        resolvable: true,
        url: format!("https://github.com/contoso/web/pull/95#discussion_{id}"),
        comments: vec![ThreadComment {
            author: person(who),
            text: text.into(),
            created_at: Utc::now() - Duration::minutes(25),
        }],
    }
}

fn file(path: &str, start: u32, lines: &[&str]) -> ChangedFile {
    let count = |mark: char| lines.iter().filter(|line| line.starts_with(mark)).count() as u32;
    let (added, removed) = (count('+'), count('-'));
    let kept = lines.len() as u32 - added - removed;
    ChangedFile {
        path: path.into(),
        old_path: None,
        additions: added,
        deletions: removed,
        patch: Some(format!(
            "@@ -{start},{} +{start},{} @@\n{}",
            kept + removed,
            kept + added,
            lines.join("\n")
        )),
        url: format!("https://github.com/contoso/web/blob/main/{path}"),
    }
}

/// The number, title, author, source, repository, checks, open threads, minutes.
#[allow(clippy::too_many_arguments)]
fn pull(
    number: u64,
    title: &str,
    author: &str,
    source: &str,
    repo: &str,
    checks: CheckState,
    minutes: i64,
    reviewers: &[(&str, Option<Verdict>)],
) -> PullRow {
    let forge = repo.contains('/');
    PullRow {
        repo: repo.into(),
        repo_name: repo.into(),
        number,
        key: format!("{}{number}", if forge { "#" } else { "!" }),
        url: if forge {
            format!("https://github.com/{repo}/pull/{number}")
        } else {
            format!("https://dev.azure.com/contoso/Shop/_git/{repo}/pullrequest/{number}")
        },
        title: title.into(),
        author: person(author),
        draft: false,
        state: PullState::Open,
        source: source.into(),
        target: "main".into(),
        checks: Some(checks),
        open_threads: Some(0),
        reviewers: reviewers
            .iter()
            .map(|(name, verdict)| Reviewer {
                person: person(name),
                verdict: *verdict,
                required: false,
            })
            .collect(),
        updated_at: Utc::now() - Duration::minutes(minutes),
    }
}

fn detail(row: PullRow, body: &str, items: Vec<ItemShort>) -> PullDetail {
    PullDetail {
        row,
        body: body.into(),
        head: "9f3c1e".into(),
        base: "20c4aa".into(),
        items,
        strategies: vec![Strategy::Merge, Strategy::Squash, Strategy::Rebase],
        auto_merge: true,
        ..PullDetail::default()
    }
}

fn as_short(view: &ItemView) -> ItemShort {
    ItemShort {
        id: view.item.id.clone(),
        key: view.item.key.clone(),
        title: view.item.title.clone(),
        url: view.item.url.clone(),
        kind: view.item.kind_hint.clone().unwrap_or_default(),
        state: view.state.name.clone(),
        category: view.state.category,
        check: None,
    }
}

impl Demo {
    pub fn new() -> Self {
        let every: std::collections::BTreeSet<Action> = ITEM.iter().chain(FORGE).copied().collect();
        let infos = vec![
            info(
                "azure-devops",
                "Azure DevOps",
                ProviderId::AzureDevops,
                ["Project", "Work items", "Sprint"],
                Traits {
                    forge: true,
                    repos: true,
                    teams: true,
                    steps: Steps::Items,
                    states: States::Workflow,
                    actions: every.clone(),
                    verdicts: vec![
                        Verdict::Approve,
                        Verdict::ApproveWithNotes,
                        Verdict::Wait,
                        Verdict::Reject,
                    ],
                    ..Traits::default()
                },
            ),
            info(
                "github",
                "GitHub",
                ProviderId::Github,
                ["Repository", "Issues", "Milestone"],
                Traits {
                    forge: true,
                    steps: Steps::Items,
                    states: States::OpenClosed,
                    actions: every,
                    verdicts: vec![Verdict::Approve, Verdict::Reject],
                    review_whole: true,
                    ..Traits::default()
                },
            ),
            info(
                "trello",
                "Trello",
                ProviderId::Trello,
                ["Board", "Cards", "Due date"],
                Traits {
                    states: States::Columns,
                    steps: Steps::Checks,
                    actions: ITEM.iter().copied().collect(),
                    ..Traits::default()
                },
            ),
            info(
                "jira",
                "Jira",
                ProviderId::Atlassian,
                ["Project", "Issues", "Sprint"],
                Traits {
                    states: States::Workflow,
                    actions: ITEM.iter().copied().collect(),
                    ..Traits::default()
                },
            ),
        ];
        let named = [
            ("Shop", "Shop", 0),
            ("web", "contoso/web", 2),
            ("Launch", "Launch", 3),
            ("Payments", "PAY", 4),
        ];
        let rows: Vec<ProviderRow> = named
            .iter()
            .enumerate()
            .map(|(at, (name, container, colour))| {
                let mut binding = Binding::draft(&infos[at], ConnectionId::generate());
                binding.container = RemoteContainerId::new(*container);
                binding.setup.container_name = container.to_string();
                binding.setup.name = name.to_string();
                binding.setup.colour = *colour;
                binding.setup.draft = false;
                binding.setup.forge = infos[at].traits.forge;
                if at == SHOP {
                    let shown = |fills| FieldSetup {
                        detail: true,
                        filter: true,
                        fills,
                        ..FieldSetup::default()
                    };
                    binding.setup.fields = BTreeMap::from([
                        ("Squad".to_string(), shown(Some(StandardField::Area))),
                        ("Story points".into(), shown(Some(StandardField::Estimate))),
                        ("Customer impact".into(), shown(None)),
                    ]);
                }
                ProviderRow {
                    binding,
                    refused: (at == PAY).then(|| {
                        Refusal::Auth("Jira refused the token: it expired 2 h ago".into())
                    }),
                }
            })
            .collect();

        let mut items = says();
        let mut items: Vec<ItemView> = items.drain(..).map(|say| item(&rows, say)).collect();
        let mission = TaskId::generate();
        let pulls = pulls(&items);
        let row = |number: u64| {
            pulls
                .iter()
                .find(|one| one.row.number == number)
                .map(|one| one.row.clone())
        };
        let mut does = |n: &str, activity: Activity| {
            items
                .iter_mut()
                .find(|one| one.item.id.as_str() == n)
                .unwrap()
                .activity = activity;
        };
        does(
            "4711",
            Activity {
                workspace: Some(ProjectId::generate()),
                branch: Some("feature/4711-retry-failed-payments".into()),
                evidence: Some(Evidence::Bound),
                pull: row(312),
                task: Some(mission),
                way: Some(Way::LocalSteps),
                summary: None,
            },
        );
        does(
            "4698",
            Activity {
                branch: Some("feature/4698-saved-addresses".into()),
                evidence: Some(Evidence::Linked),
                pull: row(305),
                ..Activity::default()
            },
        );
        does(
            "88",
            Activity {
                branch: Some("fix/88-empty-search".into()),
                evidence: Some(Evidence::Linked),
                pull: row(95),
                ..Activity::default()
            },
        );
        does(
            "91",
            Activity {
                workspace: Some(ProjectId::generate()),
                branch: Some("feature/91-dark-mode-flash".into()),
                evidence: Some(Evidence::Bound),
                ..Activity::default()
            },
        );
        does(
            "94",
            Activity {
                workspace: Some(ProjectId::generate()),
                branch: Some("feature/94-focus-search".into()),
                evidence: Some(Evidence::Guess),
                ..Activity::default()
            },
        );
        does(
            "85",
            Activity {
                branch: Some("chore/router-v7".into()),
                evidence: Some(Evidence::Linked),
                pull: row(93),
                ..Activity::default()
            },
        );
        for view in &mut items {
            let derived = match view.item.id.as_str() {
                "94" => (
                    Category::Active,
                    "A workspace on this machine makes it Active here.",
                ),
                "85" => (
                    Category::Review,
                    "The open pull request #93 makes it Review here.",
                ),
                _ => continue,
            };
            view.state.category = derived.0;
            view.state.derived = Some(derived.1.into());
        }
        let locked = items.iter_mut().find(|one| one.item.id.as_str() == "85");
        locked.unwrap().rights.set(
            Action::Comment,
            Right::Denied("The conversation is locked on GitHub".into()),
        );
        Self {
            infos,
            rows,
            items,
            pulls,
            mission,
        }
    }

    pub fn item(&self, n: &str) -> &ItemView {
        self.items
            .iter()
            .find(|one| one.item.id.as_str() == n)
            .unwrap()
    }

    pub fn at(&self, n: &str) -> ItemRef {
        self.item(n).re()
    }

    pub fn pull(&self, number: u64) -> &PullDetail {
        self.pulls
            .iter()
            .find(|one| one.row.number == number)
            .unwrap()
    }

    /// The place of the project provider that holds a pull request.
    pub fn forge_of(&self, detail: &PullDetail) -> usize {
        if detail.row.repo.contains('/') {
            WEB
        } else {
            SHOP
        }
    }

    pub fn pull_rights() -> Rights {
        let mut rights = Rights::default();
        for action in FORGE {
            rights.set(*action, Right::Allowed);
        }
        rights
    }

    /// The link of a task that stands for an item.
    pub fn link(&self, task: TaskId, n: &str, way: Way, changed: bool) -> TaskLink {
        let view = self.item(n);
        let row = self
            .rows
            .iter()
            .find(|row| row.binding.id == view.provider)
            .unwrap();
        TaskLink {
            binding: view.provider,
            task,
            item: view.item.id.clone(),
            container: row.binding.container.clone(),
            revision: Revision::new("1"),
            hash: BTreeMap::new(),
            local: BTreeMap::new(),
            drift: Vec::new(),
            synced_at: Utc::now(),
            state: Default::default(),
            way,
            changed,
        }
    }

    pub fn description(&self, at: usize) -> Description {
        let kinds: &[&str] = match at {
            SHOP => &["User Story", "Bug"],
            WEB => &["Issue"],
            _ => &["Card"],
        };
        let field = |label: &str, kind, values: &[&str]| FieldInfo {
            key: label.into(),
            label: label.into(),
            kind,
            values: values.iter().map(|one| one.to_string()).collect(),
            writable: true,
        };
        Description {
            types: kinds
                .iter()
                .map(|name| TypeInfo {
                    name: name.to_string(),
                    role: Role::Task,
                    ..TypeInfo::default()
                })
                .collect(),
            states: states(at)
                .into_iter()
                .map(|(name, category)| StateInfo {
                    id: name.into(),
                    name: name.into(),
                    category,
                })
                .collect(),
            fields: if at == SHOP {
                vec![
                    field(
                        "Squad",
                        FieldKind::Choice,
                        &["Payments", "Accounts", "Back office"],
                    ),
                    field("Story points", FieldKind::Number, &[]),
                    field("Customer impact", FieldKind::Choice, &["High", "Low"]),
                ]
            } else {
                Vec::new()
            },
            people: people(&["Ada Novak", "Bea Lindqvist", "Chen Wei", "Dario Ferri"]),
            labels: ["checkout", "emails", "i18n"].map(String::from).to_vec(),
            ..Description::default()
        }
    }

    /// The project with the workspaces of two items, and an agent in each one: the agent of #4711
    /// works, and the one of #91 ended its turn.
    pub fn agents(&self, mut snapshot: ProjectSnapshot) -> Vec<Message> {
        let project_id = snapshot.record.id;
        let mut out = Vec::new();
        for (key, works) in [("4711", true), ("91", false)] {
            let activity = &self.item(key).activity;
            let branch = activity.branch.clone().unwrap();
            snapshot.record.workspaces.push(WorkspaceRecord {
                id: activity.workspace.unwrap(),
                name: format!("item-{key}"),
                path: format!("/tmp/kubiq.worktrees/item-{key}"),
                branch: Some(branch.clone()),
                base: Some("main".into()),
                origin: WorkspaceOrigin::Created,
                binding: None,
                item: None,
            });
            let session = WorkSession {
                id: SessionId::generate(),
                name: format!("item-{key}"),
                branch: branch.clone(),
                worktree: true,
            };
            let agent = WorkAgent {
                id: AgentId::generate(),
                session: session.id,
                task: None,
                parent: None,
                name: format!("agent-{key}"),
                summary: None,
                title: None,
                definition: None,
                activity: kubiq_proto::work::Activity::Thinking,
                branch,
                tokens: 0.0,
                harness: "Claude Code".into(),
                account: "work".into(),
                model: "claude-opus".into(),
                context_pct: 10,
                persistent: false,
                accept_all: false,
                restorable: false,
                debug_dump: None,
                run_dir: None,
                config_dir: None,
                control: Default::default(),
                thread: Vec::new(),
            };
            let agent_id = agent.id;
            out.push(Message::ConversationStarted {
                project_id,
                agent: Box::new(agent),
                session,
                accepts_input: true,
            });
            let mut updates = vec![ConvUpdate::Started {
                session_id: None,
                model: None,
                mode: None,
                tools: Vec::new(),
                agents: Vec::new(),
                steers: false,
            }];
            updates.push(ConvUpdate::AgentChunk {
                content: ConvContent::Text("I read the item.".into()),
                message_id: Some("m1".into()),
                subagent: None,
                at: None,
            });
            if !works {
                updates.push(ConvUpdate::TurnEnded {
                    stop_reason: StopReason::EndTurn,
                    error: None,
                });
            }
            out.extend(updates.into_iter().zip(1..).map(|(update, seq)| {
                Message::ConversationUpdate {
                    agent_id,
                    seq,
                    update: Box::new(update),
                    raw: None,
                }
            }));
        }
        out.insert(0, Message::ProjectChanged { project: snapshot });
        out
    }

    /// The draft of the review of the pull request 95: two entries of an agent, and one that does
    /// not fit the diff.
    pub fn draft(&self) -> ReviewDraft {
        let held = self.pull(95);
        let entry = |line: u32, text: &str, invalid: Option<&str>| DraftEntry {
            id: DraftEntryId::generate(),
            by: DraftBy::Agent("Claude Code".into()),
            at: DraftAt::Line(Anchor {
                path: "src/search/query.ts".into(),
                side: Side::New,
                line,
            }),
            text: text.into(),
            state: DraftState::Proposed,
            invalid: invalid.map(str::to_string),
        };
        let mut good = entry(
            13,
            "`split` drops empty terms now. Please add a test with two spaces.",
            None,
        );
        good.state = DraftState::Accepted;
        ReviewDraft {
            pull: self.pull_ref(95),
            verdict: Some(Verdict::Approve),
            entries: vec![
                good,
                entry(
                    40,
                    "The caller still passes `undefined`.",
                    Some(&format!("Line 40 is not in the diff of {}", held.row.key)),
                ),
            ],
        }
    }

    pub fn pull_ref(&self, number: u64) -> PullRef {
        let held = self.pull(number);
        PullRef {
            provider: self.rows[self.forge_of(held)].binding.id,
            repo: held.row.repo.clone(),
            number,
        }
    }
}

fn says() -> Vec<Say> {
    const ADA: &[&str] = &["Ada Novak"];
    const BEA: &[&str] = &["Bea Lindqvist"];
    const CHEN: &[&str] = &["Chen Wei"];
    let story = |n, title, state, who, minutes| Say {
        at: SHOP,
        n,
        kind: "User Story",
        title,
        state,
        who,
        cycle: "Sprint 12",
        current: true,
        minutes,
        ..Say::default()
    };
    let issue = |n, title, state, who, minutes, labels| Say {
        at: WEB,
        n,
        kind: "Issue",
        title,
        state,
        who,
        cycle: "v2.1",
        current: true,
        minutes,
        labels,
        ..Say::default()
    };
    let card = |n, title, state, who, cycle, minutes| Say {
        at: LAUNCH,
        n,
        kind: "Card",
        title,
        state,
        who,
        cycle,
        current: true,
        minutes,
        ..Say::default()
    };
    vec![
        Say {
            area: "Shop\\Checkout",
            priority: "2",
            estimate: "5",
            parent: Some(("#4600", "Reliable checkout", "Epic")),
            steps: &[
                (
                    "#4712",
                    "Add a retry policy to the payment client",
                    "Closed",
                    true,
                ),
                (
                    "#4713",
                    "Store retry attempts for each order",
                    "Closed",
                    true,
                ),
                (
                    "#4714",
                    "Show \u{201c}retrying\u{201d} on the order page",
                    "Active",
                    false,
                ),
            ],
            fields: &[
                ("Squad", "Payments"),
                ("Story points", "5"),
                ("Customer impact", "High"),
            ],
            body: "When the payment provider answers **503**, the order fails at once. Retry up to \
                   three times with backoff, and keep the order in `Pending payment` meanwhile.",
            comments: &[
                (
                    "Bea Lindqvist",
                    "Please cap the total wait: the checkout page times out at 30 s.",
                    180,
                ),
                ("Ada Novak", "Capped at 20 s, see !312.", 95),
            ],
            ..story("4711", "Retry failed payments", "Active", ADA, 12)
        },
        Say {
            kind: "Bug",
            area: "Shop\\Checkout",
            priority: "1",
            parent: Some(("#4600", "Reliable checkout", "Epic")),
            fields: &[("Squad", "Payments")],
            body: "Choose a shipping method, then apply `SPRING10`. The line items show the \
                   discount, the total does not.",
            ..story(
                "4720",
                "Cart total ignores discount codes added after shipping",
                "New",
                &[],
                40,
            )
        },
        Say {
            area: "Shop\\Account",
            priority: "3",
            estimate: "3",
            steps: &[
                ("#4734", "Balance endpoint", "New", false),
                ("#4735", "Form on the account page", "New", false),
            ],
            fields: &[("Squad", "Accounts")],
            body: "A customer types the card number and sees the balance and expiry date.",
            ..story(
                "4733",
                "Check the balance of a gift card",
                "Approved",
                ADA,
                300,
            )
        },
        Say {
            area: "Shop\\Account",
            priority: "2",
            estimate: "8",
            body: "Returning customers pick one of their saved addresses at checkout.",
            comments: &[("Bea Lindqvist", "Ready for review in !305.", 75)],
            ..story(
                "4698",
                "Saved addresses for returning customers",
                "Resolved",
                BEA,
                75,
            )
        },
        Say {
            area: "Shop\\Back office",
            priority: "3",
            estimate: "3",
            steps: &[(
                "#4703",
                "Stream rows instead of building the file",
                "Active",
                false,
            )],
            body: "Back office staff export the filtered order list.",
            ..story("4702", "Export orders as CSV", "Active", CHEN, 220)
        },
        Say {
            kind: "Bug",
            cycle: "Sprint 11",
            current: false,
            body: "Rendering the invoice for very large orders takes more than 30 s.",
            ..story(
                "4650",
                "Invoice PDF times out for orders with 200+ lines",
                "Closed",
                ADA,
                4300,
            )
        },
        Say {
            body: "Pressing Enter in an empty search box throws a `TypeError`.",
            comments: &[("Chen Wei", "Fix in #95.", 30)],
            ..issue(
                "88",
                "Crash on empty search input",
                "Open",
                &[],
                25,
                &["bug"],
            )
        },
        Say {
            steps: &[("#92", "Inline the theme script in <head>", "Open", false)],
            body: "The theme class is set after the first paint, so dark mode users see a flash.",
            ..issue(
                "91",
                "Dark mode flashes white on first load",
                "status: doing",
                ADA,
                55,
                &["ui"],
            )
        },
        Say {
            body: "Press `/` to focus the search box from anywhere.",
            ..issue(
                "94",
                "Keyboard shortcut to focus search",
                "Open",
                ADA,
                140,
                &["enhancement"],
            )
        },
        Say {
            cycle: "v2.2",
            current: false,
            body: "Move to the v7 data APIs and drop the compatibility package.",
            ..issue(
                "85",
                "Upgrade the router to v7",
                "Open",
                CHEN,
                600,
                &["chore"],
            )
        },
        Say {
            steps: &[
                ("", "First draft", "", true),
                ("", "Quotes from the founders", "", true),
                ("", "Legal review", "", false),
            ],
            body: "One page, for the launch on 15 January.",
            comments: &[("In\u{ea}s Costa", "Legal can look at it on Thursday.", 400)],
            ..card("12", "Write the press note", "Doing", ADA, "Due Friday", 90)
        },
        card(
            "15",
            "Book the launch webinar slot",
            "To do",
            &[],
            "Due 9 Jan",
            1500,
        ),
        Say {
            steps: &[("", "Plans table", "", true), ("", "FAQ", "", true)],
            ..card(
                "9",
                "Final copy for the pricing page",
                "Waiting review",
                BEA,
                "Due 6 Jan",
                260,
            )
        },
    ]
}

fn pulls(items: &[ItemView]) -> Vec<PullDetail> {
    let linked = |n: &str| {
        items
            .iter()
            .filter(|one| one.item.id.as_str() == n)
            .map(as_short)
            .collect::<Vec<_>>()
    };
    let policy = "src/Payments/RetryPolicy.cs";
    let query = "src/search/query.ts";
    let test = "src/search/query.test.ts";
    let mut all = vec![
        PullDetail {
            checks: vec![
                check("Build", CheckState::Passed, true, ""),
                check(
                    "Unit tests",
                    CheckState::Failed,
                    true,
                    "2 failed in RetryPolicyTests",
                ),
                check("Code coverage", CheckState::Passed, false, ""),
            ],
            files: vec![file(
                policy,
                1,
                &[
                    "+public sealed class RetryPolicy",
                    "+{",
                    "+    public static readonly TimeSpan Cap = TimeSpan.FromSeconds(20);",
                    "+}",
                ],
            )],
            threads: vec![thread(
                "p1",
                policy,
                3,
                "Bea Lindqvist",
                "Use the clock abstraction, so the tests do not sleep.",
                false,
            )],
            ..detail(
                pull(
                    312,
                    "Retry failed payments with backoff",
                    "Ada Novak",
                    "feature/4711-retry-failed-payments",
                    "shop-api",
                    CheckState::Failed,
                    15,
                    &[
                        ("Bea Lindqvist", Some(Verdict::Wait)),
                        ("Chen Wei", Some(Verdict::Approve)),
                    ],
                ),
                "Adds `RetryPolicy` to the payment client: three attempts, exponential backoff, at \
                 most 20 s in total.",
                linked("4711"),
            )
        },
        PullDetail {
            checks: vec![
                check("ci / build", CheckState::Passed, true, ""),
                check("ci / lint", CheckState::Passed, true, ""),
                check("e2e", CheckState::Running, false, ""),
            ],
            files: vec![
                file(
                    query,
                    10,
                    &[
                        " export function parseQuery(q: string | undefined) {",
                        "-  const text = q.trim();",
                        "+  if (!q) return EMPTY_QUERY;",
                        "+  const text = q.trim();",
                        "   if (text.length === 0) return EMPTY_QUERY;",
                        "+  const terms = text.split(/\\s+/).filter(Boolean);",
                        "-  return { text, terms: text.split(\" \") };",
                        "+  return { text, terms };",
                        " }",
                    ],
                ),
                file(
                    test,
                    1,
                    &[
                        "+import { parseQuery, EMPTY_QUERY } from \"./query\";",
                        "+",
                        "+test(\"undefined input is the empty query\", () => {",
                        "+  expect(parseQuery(undefined)).toBe(EMPTY_QUERY);",
                        "+});",
                        "+test(\"blank input is the empty query\", () => {",
                        "+  expect(parseQuery(\"   \")).toBe(EMPTY_QUERY);",
                        "+});",
                    ],
                ),
            ],
            threads: vec![
                thread(
                    "t1",
                    query,
                    11,
                    "Dario Ferri",
                    "Is `EMPTY_QUERY` frozen? A caller that changes it would leak between searches. \
                     The early return is @src/search/query.ts:11, and the bug report is \
                     https://github.com/contoso/web/issues/88",
                    false,
                ),
                thread(
                    "t2",
                    test,
                    6,
                    "Chen Wei",
                    "Renamed the second test to say \u{201c}blank\u{201d}.",
                    true,
                ),
            ],
            ..detail(
                pull(
                    95,
                    "Fix crash on empty search input",
                    "Chen Wei",
                    "fix/88-empty-search",
                    "contoso/web",
                    CheckState::Running,
                    30,
                    &[("Ada Novak", None), ("Dario Ferri", None)],
                ),
                "Returns the empty query when the input is undefined or blank, and adds tests for \
                 both.",
                linked("88"),
            )
        },
        detail(
            pull(
                305,
                "Saved addresses for returning customers",
                "Bea Lindqvist",
                "feature/4698-saved-addresses",
                "shop-web",
                CheckState::Passed,
                75,
                &[("Ada Novak", None), ("Chen Wei", Some(Verdict::Approve))],
            ),
            "Address book on the account page, and a picker at checkout.",
            linked("4698"),
        ),
        detail(
            pull(
                93,
                "Upgrade the router to v7",
                "Chen Wei",
                "chore/router-v7",
                "contoso/web",
                CheckState::Failed,
                600,
                &[("Dario Ferri", Some(Verdict::Reject))],
            ),
            "Moves every route to the v7 data APIs.",
            linked("85"),
        ),
    ];
    for one in &mut all {
        let open = one.threads.iter().filter(|thread| !thread.resolved).count();
        one.row.open_threads = Some(open as u32);
    }
    all
}
