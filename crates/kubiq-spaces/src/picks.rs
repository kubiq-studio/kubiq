//! The instances that the user selected for a space: a connection, a project, an agent, a file.
//!
//! The dialog is one of Kubiq. The script says only that it wants one, and the answer of the user is
//! the permission for that one instance. The host sends the list and takes nothing that is not on it.
//!
//! What the user selects is bound to the ask that it was selected for
//! ([`crate::grants::Grants::stamp`]), so other code, another project and a changed ask do not get it.
//! It holds until the space closes. With "Remember for this space" it is kept beside the grants, in
//! [`FILE`]. Both are read for each check, so a removal holds at the next call. An agent, a tab and a
//! file are never kept in the file.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::agent_runs::{self, AgentHost, Offer, RunKind, Start, count_start};
use crate::dialogs::{Confirm, Reply, Turn, Way};
use crate::grants::{self, Grants};
use crate::instances::{self, InstanceKind};
use crate::manifest::hidden;
use crate::powers::{self, CallError, Code, Env, text};
use crate::proto::{Candidate, FileSelect, Held, PickAsk, PickWhat, Quoted, Setup, SetupAsk};
use crate::services::Caller;
use crate::{connections, secrets, workbench};

pub const FILE: &str = "picks.json";
/// The instances that one source of code keeps.
const HELD_CAP: usize = 200;
/// The files of one answer, and of one open space.
pub const FILES_PER_PICK: usize = 64;
pub const FILES_CAP: usize = 512;
const AGENTS_CAP: usize = 64;
/// The candidates of one dialog.
const CANDIDATES_CAP: usize = 1_000;
/// The longest text of the script in the dialog.
const REASON_CHARS: usize = 300;
/// The text of one confirm. A larger one is refused, because the dialog never cuts it.
pub const CONFIRM_CAP: usize = 256 << 10;

/// The calls that open the dialog.
pub fn is_pick(op: &str) -> bool {
    matches!(
        op,
        "connections.pick"
            | "projects.pick"
            | "agents.pick"
            | "fs.pick"
            | "secrets.ask"
            | "tools.pick"
    )
}

/// What the user selects and the host holds under an ask.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Connection,
    Project,
    Database,
    Store,
    Tab,
    /// The id is the origin.
    Site,
    /// How to start an agent. The id is [`request`] of the start that it is for.
    Setup,
}

impl Kind {
    /// For the card.
    fn name(self) -> &'static str {
        match self {
            Kind::Connection => "Connection",
            Kind::Project => "Project",
            Kind::Database => "Database",
            Kind::Store => "Store",
            Kind::Tab => "Browser tab",
            Kind::Site => "Site",
            Kind::Setup => "Agent setup",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
struct Kept {
    kind: Kind,
    id: String,
    /// The consent row that it belongs to, and [`Grants::stamp`] of it.
    row: String,
    stamp: String,
    label: String,
    #[serde(default)]
    detail: String,
    /// Only for [`Kind::Setup`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    setup: Option<KeptSetup>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
struct KeptSetup {
    setup: Setup,
    /// [`AgentHost::mark`] at the time of the answer.
    mark: String,
}

impl Kept {
    fn key(&self) -> String {
        format!("{}:{}", self.stamp, self.id)
    }
    fn counts(&self, grants: &Grants) -> bool {
        grants.stamp(&self.row).as_ref() == Some(&self.stamp)
    }
}

/// A file or a folder that the user selected. The real path never leaves the host.
pub struct PickedFile {
    pub(crate) real: PathBuf,
    pub(crate) name: String,
    pub(crate) dir: bool,
    /// Decided when the user selected it, so a later ask changes nothing about it.
    pub(crate) write: bool,
}

#[derive(Default)]
struct Session {
    files: Vec<Arc<PickedFile>>,
    /// Each agent with its project.
    agents: Vec<(String, String)>,
    /// The tabs of the browser that the space opened. The card does not list them, because the user
    /// did not give them. The user closes one in the browser.
    tabs: Vec<String>,
    /// What the user selected and did not say to remember.
    kept: Vec<Kept>,
    /// The keys of what the user selected, the last one at the end.
    latest: Vec<String>,
}

/// What a space may use of the browser of Kubiq.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Browsing {
    /// The tabs that the space opened or the user selected, the last one at the end.
    pub tabs: Vec<String>,
    /// The ones of `tabs` that the space opened.
    pub opened: Vec<String>,
    /// The origins that the user allowed.
    pub sites: Vec<String>,
}

#[derive(Default)]
pub struct Picks {
    dir: PathBuf,
    session: Mutex<Session>,
}

impl fmt::Debug for Picks {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Picks")
    }
}

/// One change of a file at a time, also from two windows.
static WRITING: Mutex<()> = Mutex::new(());

fn load(dir: &Path) -> Vec<Kept> {
    let bytes = std::fs::read(dir.join(FILE)).ok();
    bytes
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn change(dir: &Path, change: impl FnOnce(&mut Vec<Kept>)) -> std::io::Result<()> {
    let _one = WRITING.lock().unwrap_or_else(|e| e.into_inner());
    let mut all = load(dir);
    change(&mut all);
    let over = all.len().saturating_sub(HELD_CAP);
    all.drain(..over);
    std::fs::create_dir_all(dir)?;
    powers::write_atomic(&dir.join(FILE), &serde_json::to_vec_pretty(&all)?)
}

impl Picks {
    pub fn new(dir: PathBuf) -> Picks {
        Picks {
            dir,
            ..Picks::default()
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// What still counts, and if it goes when the space closes. The last one selected is at the end.
    fn counting(&self, grants: &Grants) -> Vec<(Kept, bool)> {
        let session = self.session.lock().unwrap();
        let file = load(&self.dir).into_iter().map(|k| (k, false));
        let short = session.kept.iter().map(|k| (k.clone(), true));
        let mut all: Vec<_> = file.chain(short).collect();
        all.retain(|(k, _)| k.counts(grants));
        all.sort_by_key(|(k, _)| session.latest.iter().position(|key| *key == k.key()));
        all
    }

    /// The ids that the user selected for the consent row `row`, the last one selected at the end.
    pub fn ids(&self, grants: &Grants, kind: Kind, row: &str) -> Vec<String> {
        let all = self.counting(grants).into_iter().map(|(k, _)| k);
        all.filter(|k| k.kind == kind && k.row == row)
            .map(|k| k.id)
            .collect()
    }

    /// What the user selected and what still counts, for the card.
    pub fn held(&self, grants: &Grants) -> Vec<Held> {
        let all = self.counting(grants).into_iter();
        all.map(|(kept, until_close)| Held {
            key: kept.key(),
            kind: kept.kind.name().into(),
            label: kept.label,
            detail: kept.detail,
            until_close,
        })
        .collect()
    }

    /// Take one back.
    pub fn forget(&self, key: &str) -> std::io::Result<()> {
        self.session.lock().unwrap().kept.retain(|k| k.key() != key);
        change(&self.dir, |all| all.retain(|k| k.key() != key))
    }

    fn keep(&self, kept: Kept, remember: bool) -> std::io::Result<()> {
        let key = kept.key();
        let mut session = self.session.lock().unwrap();
        if remember {
            session.kept.retain(|k| k.key() != key);
            change(&self.dir, |all| {
                all.retain(|k| k.key() != key);
                all.push(kept);
            })?;
        } else if !load(&self.dir).iter().any(|k| k.key() == key) {
            session.kept.retain(|k| k.key() != key);
            session.kept.push(kept);
        }
        session.latest.retain(|k| *k != key);
        session.latest.push(key);
        let Session { kept, latest, .. } = &mut *session;
        kept.drain(..kept.len().saturating_sub(HELD_CAP));
        latest.drain(..latest.len().saturating_sub(HELD_CAP));
        Ok(())
    }

    /// The project of an agent that the user selected.
    pub fn agent(&self, id: &str) -> Option<String> {
        let session = self.session.lock().unwrap();
        let found = session.agents.iter().find(|(agent, _)| agent == id);
        found.map(|(_, project)| project.clone())
    }

    /// The space opened this tab.
    fn opened(&self, tab: &str) {
        let mut session = self.session.lock().unwrap();
        let Session { tabs, latest, .. } = &mut *session;
        for list in [tabs, latest] {
            list.retain(|t| t != tab);
            list.push(tab.into());
            list.drain(..list.len().saturating_sub(HELD_CAP));
        }
    }

    pub(crate) fn file(&self, n: usize) -> Option<Arc<PickedFile>> {
        self.session.lock().unwrap().files.get(n).cloned()
    }
}

/// A dialog, with what only the host knows about its list.
struct Asking {
    ask: PickAsk,
    /// The row that allows it.
    row: String,
    /// What the script gets for each candidate, and the project of an agent.
    records: BTreeMap<String, (Value, String)>,
}

/// Two calls with the same one need the same answer.
fn key(op: &str, args: &Value) -> String {
    let of = ["provider", "name", "kind"].map(|key| args.get(key).and_then(Value::as_str));
    let of = of.into_iter().flatten().next().unwrap_or_default();
    format!("{op}:{}", crate::runtime::cut(of, 128))
}

/// A place for a call of the script that opens a dialog ([`is_pick`]).
pub(crate) fn claim(env: &Env, op: &str, args: &Value) -> Result<Turn, CallError> {
    let turn = env.dialogs.claim(&key(op, args), Way::Asked);
    turn.map_err(|mut e| {
        e.message = format!("{op}: {}", e.message);
        e
    })
}

/// The call of the script behind a [`claim`].
pub(crate) fn run(env: &Env, turn: Turn, op: &str, args: &Value) -> Result<Value, CallError> {
    turn.run(|turn| dialog(env, turn, op, args))
}

/// Show the dialog of `op` in this turn, and take the answer.
fn dialog(env: &Env, turn: &Turn, op: &str, args: &Value) -> Result<Value, CallError> {
    let asking = prepare(env, op, args)?;
    let reply = turn.show(asking.ask.clone())?;
    accept(env, &asking, reply.unwrap_or_default())
}

/// What the user selected already, which `now` finds, or else the dialog of `op`. A cancel is an error.
pub(crate) fn need(
    env: &Env,
    op: &str,
    args: &Value,
    now: impl Fn() -> Result<Option<Value>, CallError>,
) -> Result<Value, CallError> {
    if let Some(found) = now()? {
        return Ok(found);
    }
    let turn = env.dialogs.claim(&key(op, args), Way::Needed)?;
    // The dialog before this one can have given it.
    let found = turn.run(|turn| match now()? {
        Some(found) => Ok(found),
        None => dialog(env, turn, op, args),
    })?;
    match found {
        Value::Null => Err(CallError::denied(
            "dialog",
            "Dialog cancelled. Nothing is selected.",
        )),
        found => Ok(found),
    }
}

/// Ask the user about one step of a tool.
pub(crate) fn confirm(env: &Env, step: Confirm) -> Result<(), CallError> {
    if step.body.len() > CONFIRM_CAP {
        return Err(CallError::new(
            Code::TooLarge,
            format!(
                "The text of the dialog is larger than {} KiB. Use smaller steps.",
                CONFIRM_CAP >> 10
            ),
        ));
    }
    let ask = PickAsk {
        what: PickWhat::Confirm {
            title: plain(&step.title).unwrap_or_default(),
            body: Quoted(visible(&step.body)),
            verb: step.verb,
        },
        gives: "Valid one time, for this text only. The next one needs a new confirmation.".into(),
        reason: None,
        candidates: Vec::new(),
    };
    let turn = env.dialogs.claim("", Way::Needed)?;
    let yes = turn.run(|turn| Ok(json!(turn.show(ask)?.is_some())))?;
    match yes == json!(true) {
        true => Ok(()),
        false => Err(CallError::denied(
            "dialog",
            "Dialog cancelled. The step was not allowed.",
        )),
    }
}

/// What the space may use of the browser now. The row is the one that a site is bound to.
pub(crate) fn browsing(env: &Env) -> Result<Browsing, CallError> {
    let (row, _) = instances::row(env, InstanceKind::Tab)?;
    let ids = |kind| env.live.picks.ids(&env.grants, kind, &row);
    let (selected, sites) = (ids(Kind::Tab), ids(Kind::Site));
    let stamp = env.grants.stamp(&row).unwrap_or_default();
    let session = env.live.picks.session.lock().unwrap();
    let opened = session.tabs.clone();
    let mut tabs = opened.clone();
    tabs.extend(selected.into_iter().filter(|id| !opened.contains(id)));
    // One that the space opened and the user selected later counts from the later time.
    tabs.sort_by_key(|id| {
        let kept = format!("{stamp}:{id}");
        session.latest.iter().rposition(|k| *k == kept || k == id)
    });
    Ok(Browsing {
        tabs,
        opened,
        sites,
    })
}

/// The space opened a tab.
pub(crate) fn opened(env: &Env, tab: &str) {
    env.live.picks.opened(tab);
}

/// May the space use this origin in the browser of Kubiq? Ask when nobody said so. With `name_it`,
/// a no names the origin.
pub(crate) fn site(env: &Env, origin: &str, name_it: bool) -> Result<(), CallError> {
    let web = ["https://", "http://"]
        .iter()
        .any(|s| origin.starts_with(s));
    if !web || origin.len() > 300 || !origin.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(CallError::fail("This is not the origin of a web page."));
    }
    let (row, _) = instances::row(env, InstanceKind::Tab)?;
    let held = || {
        let sites = env.live.picks.ids(&env.grants, Kind::Site, &row);
        sites.iter().any(|site| site == origin)
    };
    if held() {
        return Ok(());
    }
    let turn = env.dialogs.claim(&format!("site:{origin}"), Way::Needed)?;
    let yes = turn.run(|turn| {
        if held() {
            return Ok(json!(true));
        }
        let ask = PickAsk {
            what: PickWhat::Site {
                origin: origin.into(),
            },
            gives: "Read and act on this site as you can, with your sign-ins.".into(),
            reason: None,
            candidates: Vec::new(),
        };
        let Some(reply) = turn.show(ask)? else {
            return Ok(json!(false));
        };
        keep(env, Kind::Site, &row, origin, origin, "", reply.remember)?;
        Ok(json!(true))
    })?;
    match yes == json!(true) {
        true => Ok(()),
        false if name_it => Err(CallError::denied(
            "dialog",
            format!("The site {origin} is not allowed in the browser."),
        )),
        false => Err(CallError::denied(
            "dialog",
            "Dialog cancelled. The site is not allowed.",
        )),
    }
}

/// Hold what the user selected, bound to the ask `row`.
fn keep(
    env: &Env,
    kind: Kind,
    row: &str,
    id: &str,
    label: &str,
    detail: &str,
    remember: bool,
) -> Result<(), CallError> {
    let kept = Kept {
        kind,
        id: id.into(),
        stamp: env.grants.stamp(row).unwrap_or_default(),
        row: row.into(),
        label: label.into(),
        detail: detail.into(),
        setup: None,
    };
    save(env, kept, remember)
}

fn save(env: &Env, kept: Kept, remember: bool) -> Result<(), CallError> {
    let kept = env.live.picks.keep(kept, remember);
    kept.map_err(|e| CallError::fail(format!("The selection was not saved: {}", e.kind())))
}

/// All that a script asks for in a start and that a remembered setup answers. The prompt is not in it,
/// and the dialog says so.
fn request(start: &Start) -> String {
    let project = &start.project;
    let all = json!([start.wish(), start.kind, project]);
    grants::sha256_hex(all.to_string().as_bytes())
}

/// How an agent starts: as the user said for the same request, or else as the user says now. Only a
/// remembered answer counts for another start. The text is the mark of the definition.
pub(crate) fn setup(
    env: &Env,
    host: &dyn AgentHost,
    caller: &Caller,
    start: &Start,
) -> Result<(Setup, String), CallError> {
    let (row, id) = (start.kind.row(), request(start));
    let held = || {
        let all = env.live.picks.counting(&env.grants).into_iter();
        let mut all = all.map(|(kept, _)| kept);
        let kept = all.find(|k| k.kind == Kind::Setup && k.row == row && k.id == id)?;
        let KeptSetup { setup, mark } = kept.setup?;
        // The account can be gone, and the definition can be another one now.
        let now = host.mark(caller, start, &setup).ok();
        // This cost the host work, so it counts also when it gives nothing.
        let counted = count_start(env.live.picks.dir(), 1);
        (now.as_ref() == Some(&mark)).then(|| counted.map(|()| (setup, mark)))
    };
    if let Some(found) = held() {
        return found;
    }
    // With no key, so that no two starts share one answer.
    let turn = env.dialogs.claim("", Way::Needed)?;
    let mut given = None;
    turn.run(|turn| {
        // The dialog before this one can have given it.
        given = held().transpose()?;
        if given.is_some() {
            return Ok(Value::Null);
        }
        // To fill the dialog costs the host much, so a script in a loop stops before it.
        turn.may_show()?;
        count_start(env.live.picks.dir(), 1)?;
        let offer = host.offer(caller, start)?;
        let projects = env.desk.projects()?;
        let project = projects.iter().find(|p| Some(&p.id) == start.project.as_ref());
        let project = project.map(|p| p.name.clone()).unwrap_or_default();
        let headless = start.kind == RunKind::Headless;
        let ask = PickAsk {
            what: PickWhat::Setup {
                start: Box::new(SetupAsk {
                    prompt: Quoted(visible(&start.prompt)),
                    headless,
                    project: project.clone(),
                    name: start.name.clone(),
                    first: offer.first.clone(),
                    definitions: offer.definitions.clone(),
                    harnesses: offer.harnesses.clone(),
                    always: offer.always.clone(),
                }),
            },
            gives: match headless {
                false => "Start a chat with your account and these instructions. Permission requests come to you, as in your own chats. The chat stays when the space closes.",
                true => "Start an agent with no tab, with your account and these instructions. All that needs your permission is refused. The agent ends when the space closes.",
            }
            .into(),
            reason: None,
            candidates: Vec::new(),
        };
        let Some(reply) = turn.show(ask)? else {
            return Ok(Value::Null);
        };
        let setup = *reply.setup.ok_or_else(|| CallError::fail("The dialog has no such answer."))?;
        let label = fits(&offer, &setup)?;
        let mark = host.mark(caller, start, &setup)?;
        let of = setup.definition.clone().unwrap_or_default();
        if offer.marks.get(&of) != Some(&mark) {
            return Err(CallError::fail(
                "agents: the agent definition changed while the dialog was open.",
            ));
        }
        if reply.remember {
            let kind = if headless { "headless" } else { "chat" };
            let account = setup.account.as_deref().unwrap_or("default account");
            let detail = [Some(kind), Some(&project), Some(account)];
            let detail = detail.into_iter().chain([setup.model.as_deref(), setup.mode.as_deref()]);
            let kept = Kept {
                kind: Kind::Setup,
                id: id.clone(),
                row: row.into(),
                stamp: env.grants.stamp(row).unwrap_or_default(),
                label,
                detail: detail.flatten().collect::<Vec<_>>().join(" · "),
                setup: Some(KeptSetup {
                    setup: setup.clone(),
                    mark: mark.clone(),
                }),
            };
            save(env, kept, true)?;
        }
        given = Some((setup, mark));
        Ok(Value::Null)
    })?;
    given.ok_or_else(|| CallError::denied("dialog", "Dialog cancelled. The agent did not start."))
}

/// Is each part of the answer one that the dialog had? Gives the name of what starts, for the card.
fn fits(offer: &Offer, setup: &Setup) -> Result<String, CallError> {
    let bad = |what: &str| CallError::fail(format!("The dialog did not offer this {what}."));
    let harness = offer.harnesses.iter();
    let harness = harness.filter(|h| h.refused.is_none());
    let harness = harness
        .clone()
        .find(|h| Some(&h.id) == setup.harness.as_ref());
    let harness = harness.ok_or_else(|| bad("harness"))?;
    let (label, bare) = match &setup.definition {
        None => (harness.label.clone(), harness.bare),
        Some(id) => {
            let mut all = offer.definitions.iter().filter(|d| d.refused.is_none());
            let found = all.find(|d| d.id == *id && d.own.harness == setup.harness);
            (id.clone(), found.ok_or_else(|| bad("agent"))?.bare)
        }
    };
    let known = match &setup.account {
        Some(account) => harness.accounts.contains(account),
        None => bare,
    };
    if !known {
        return Err(bad("account"));
    }
    if !harness
        .modes
        .iter()
        .any(|m| Some(&m.id) == setup.mode.as_ref())
    {
        return Err(bad("permission mode"));
    }
    if setup.mcps.iter().any(|m| !offer.first.mcps.contains(m)) {
        return Err(bad("MCP server"));
    }
    // The window has the models of the harness, and the host has not.
    let mut words = [&setup.model, &setup.thinking].into_iter().flatten();
    if !words.all(|text| agent_runs::word(text)) {
        return Err(bad("model"));
    }
    Ok(label)
}

/// Check that the space may ask, and collect what there is to select. This may wait.
fn prepare(env: &Env, op: &str, args: &Value) -> Result<Asking, CallError> {
    let mut records = BTreeMap::new();
    let mut candidates = Vec::new();
    let mut add = |id: &str, label: &str, detail: String, record: Value, place: &str| {
        if candidates.len() < CANDIDATES_CAP {
            candidates.push(Candidate {
                id: id.into(),
                label: label.into(),
                detail,
            });
            records.insert(id.to_string(), (record, place.to_string()));
        }
    };
    let reason = words(args, "reason").or_else(|| words(args, "title"));
    let (what, gives, row) = match op {
        "connections.pick" => {
            let provider = text(args, "provider")?;
            let (spec, row) = connections::row(env, &provider)?;
            for c in connections::known(env)? {
                if c.provider == provider {
                    let place = c.instance.iter().chain([&c.account]);
                    let place: Vec<&str> = place.map(String::as_str).collect();
                    add(&c.id, &c.label, place.join(" · "), json!(c), "");
                }
            }
            let gives = connections::gives(spec);
            (PickWhat::Connection { provider }, gives, row)
        }
        "projects.pick" => {
            let (gives, row) = workbench::may_pick_project(env)?;
            for p in env.desk.projects()?.iter() {
                add(&p.id, &p.name, String::new(), json!(p), "");
            }
            (PickWhat::Project, gives, row.into())
        }
        "agents.pick" => {
            let row = workbench::may_message(env)?;
            for (project, agent) in workbench::agents_to_pick(env)? {
                let name = agent.title.as_ref().unwrap_or(&agent.name);
                let detail = format!("{} · {}", project.name, agent.harness);
                add(&agent.id, name, detail, json!(agent), &project.id);
            }
            let gives = "Send texts to the selected agent until the space closes. The agent acts on them as if you wrote them.";
            (PickWhat::Agent, gives.into(), row.into())
        }
        "tools.pick" => {
            let kind = instances::kind(args)?;
            let (row, gives) = instances::row(env, kind)?;
            for one in instances::known(env, kind)? {
                add(&one.id, &one.name, one.detail.clone(), one.record(kind), "");
            }
            let what = match kind {
                InstanceKind::Database => PickWhat::Database,
                InstanceKind::Store => PickWhat::Store,
                InstanceKind::Tab => PickWhat::Tab,
            };
            (what, gives.into(), row)
        }
        "fs.pick" => file_ask(env, args)?,
        "secrets.ask" => {
            let spec = secrets::may_ask(env, &text(args, "name")?)?;
            let what = PickWhat::Secret {
                name: spec.name.clone(),
                label: spec.label.clone(),
                hosts: spec.hosts.clone(),
            };
            let gives = format!(
                "Store the value in Kubiq and send it to {} only. The script gets no value. A service that received the value can use it{}.",
                spec.hosts.join(", "),
                match spec.body {
                    true => ", and can keep it as a text that a later answer brings back",
                    false => "",
                }
            );
            (what, gives, grants::secret_key(&spec.name))
        }
        _ => return Err(CallError::fail(format!("unknown call `{op}`"))),
    };
    Ok(Asking {
        ask: PickAsk {
            what,
            gives,
            reason,
            candidates,
        },
        row,
        records,
    })
}

/// A text of the script for the dialog: on one line, with nothing that cannot be seen.
pub(crate) fn words(args: &Value, key: &str) -> Option<String> {
    plain(args.get(key)?.as_str()?)
}

pub(crate) fn plain(text: &str) -> Option<String> {
    let text = text.replace(['\n', '\t'], " ");
    let plain: String = text.chars().filter(|c| !hidden(*c)).collect();
    let short: String = plain.trim().chars().take(REASON_CHARS).collect();
    (!short.is_empty()).then_some(short)
}

/// A text with a mark in the place of each character that a person cannot see, so what runs is what
/// the dialog shows.
fn visible(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.replace("\r\n", "\n").chars() {
        match c {
            '\n' | '\t' => out.push(c),
            c if hidden(c) => out.push_str(&format!("\u{27e8}U+{:04X}\u{27e9}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

fn file_ask(env: &Env, args: &Value) -> Result<(PickWhat, String, String), CallError> {
    let pick = may_open(env)?;
    let select = match args.get("kind") {
        None | Some(Value::Null) => FileSelect::File,
        Some(kind) => FileSelect::deserialize(kind).map_err(|_| {
            CallError::fail("fs: `kind` must be `file`, `files`, `folder` or `save`.")
        })?,
    };
    if select != FileSelect::Save && !pick.read {
        return Err(CallError::not_granted(
            "pick",
            "fs: not allowed in the manifest: read a selected file. Only `kind: \"save\"` is allowed. Add `read = true` to `[permissions.pick]` in space.toml.",
        ));
    }
    let extensions = args.get("extensions").and_then(Value::as_array);
    let extensions = extensions.into_iter().flatten().filter_map(Value::as_str);
    let plain = |e: &&str| {
        !e.is_empty() && e.len() <= 16 && e.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.')
    };
    let extensions = extensions.map(|e| e.trim_start_matches('.')).filter(plain);
    let name = words(args, "name").filter(|n| !n.contains(['/', '\\']) && !n.starts_with('.'));
    let gives = match (select, pick.write) {
        (FileSelect::Save, _) => "Write the selected file until the space closes.",
        (FileSelect::Folder, false) => {
            "Read all that is in the selected folder until the space closes."
        }
        (FileSelect::Folder, true) => {
            "Read and change all that is in the selected folder until the space closes."
        }
        (_, false) => "Read the selected files until the space closes.",
        (_, true) => "Read and change the selected files until the space closes.",
    };
    let what = PickWhat::File {
        select,
        extensions: extensions.take(32).map(str::to_string).collect(),
        name,
    };
    Ok((what, gives.into(), grants::PICK.into()))
}

/// Did the user allow `[permissions.pick]`?
pub(crate) fn may_open(env: &Env) -> Result<&crate::manifest::Pick, CallError> {
    let Some(pick) = &env.manifest.permissions.pick else {
        return Err(CallError::not_granted(
            "pick",
            "fs: not allowed in the manifest: select files. Add `[permissions.pick]` to space.toml.",
        ));
    };
    if !env.grants.allowed(grants::PICK) {
        return Err(CallError::denied(
            "pick",
            "fs: denied by the user: select files.",
        ));
    }
    Ok(pick)
}

/// Take the answer of the user. Each part of it is checked here, because it comes in a message.
fn accept(env: &Env, asking: &Asking, reply: Reply) -> Result<Value, CallError> {
    let Asking { ask, row, records } = asking;
    let Reply {
        chosen, remember, ..
    } = reply;
    let Some(first) = chosen.0.first() else {
        return Ok(match ask.what {
            PickWhat::File { .. } => json!([]),
            PickWhat::Secret { .. } => json!(false),
            _ => Value::Null,
        });
    };
    let one = chosen.0.len() == 1;
    match &ask.what {
        PickWhat::File { select, .. } => {
            let most = match select {
                FileSelect::Files => FILES_PER_PICK,
                _ => 1,
            };
            if chosen.0.len() > most {
                return Err(CallError::new(
                    Code::TooLarge,
                    format!("fs: {most} is the limit for one selection."),
                ));
            }
            let write = env.manifest.permissions.pick.as_ref();
            let write = write.is_some_and(|p| p.write) || *select == FileSelect::Save;
            let found: Result<Vec<_>, _> = chosen
                .0
                .iter()
                .map(|path| look(Path::new(path), *select, write))
                .collect();
            let mut session = env.live.picks.session.lock().unwrap();
            let found = found?;
            if session.files.len() + found.len() > FILES_CAP {
                return Err(CallError::fail(format!(
                    "fs: {FILES_CAP} selected files is the limit for one space."
                )));
            }
            let mut out = Vec::new();
            for (file, size) in found {
                let n = session.files.len();
                out.push(json!({
                    "path": format!("$picked/{n}/{}", file.name),
                    "name": file.name,
                    "size": size,
                    "dir": file.dir,
                }));
                session.files.push(Arc::new(file));
            }
            Ok(Value::Array(out))
        }
        PickWhat::Secret { name, .. } if one => {
            secrets::put(env, name, first)?;
            Ok(json!(true))
        }
        _ => {
            let offered = records.get(first).filter(|_| one);
            let (record, place) = offered.ok_or_else(|| {
                CallError::fail("The answer of the dialog is not one of the entries of its list.")
            })?;
            let kind = match ask.what {
                PickWhat::Connection { .. } => Kind::Connection,
                PickWhat::Agent => {
                    let mut session = env.live.picks.session.lock().unwrap();
                    session.agents.retain(|(agent, _)| agent != first);
                    let over = (session.agents.len() + 1).saturating_sub(AGENTS_CAP);
                    session.agents.drain(..over);
                    session.agents.push((first.clone(), place.clone()));
                    return Ok(record.clone());
                }
                PickWhat::Project => Kind::Project,
                PickWhat::Database => Kind::Database,
                PickWhat::Store => Kind::Store,
                PickWhat::Tab => Kind::Tab,
                _ => return Err(CallError::fail("The dialog has no such answer.")),
            };
            let named = ask.candidates.iter().find(|c| c.id == *first);
            let (label, detail) = named.map_or(("", ""), |c| (&c.label, &c.detail));
            let remember = remember && ask.what.keeps();
            keep(env, kind, row, first, label, detail, remember)?;
            Ok(record.clone())
        }
    }
}

/// One selected path, as it is on the disk now. An error says nothing about the path.
fn look(path: &Path, select: FileSelect, write: bool) -> Result<(PickedFile, u64), CallError> {
    let bad = |why: &str| CallError::fail(format!("fs: the selection {why}"));
    let climbs = path.components().any(|c| matches!(c, Component::ParentDir));
    if !path.is_absolute() || climbs {
        return Err(bad("is not a full path."));
    }
    let gone = |e: std::io::Error| bad(&format!("cannot be opened: {}.", e.kind()));
    let (real, meta) = if select == FileSelect::Save {
        let parent = path.parent().ok_or_else(|| bad("names no file."))?;
        let name = path.file_name().ok_or_else(|| bad("names no file."))?;
        let real = parent.canonicalize().map_err(gone)?.join(name);
        let meta = real.symlink_metadata().ok();
        if meta.as_ref().is_some_and(|m| m.file_type().is_symlink()) {
            return Err(bad("is a link. A write never follows one."));
        }
        (real, meta)
    } else {
        let real = path.canonicalize().map_err(gone)?;
        let meta = std::fs::metadata(&real).map_err(gone)?;
        (real, Some(meta))
    };
    let dir = select == FileSelect::Folder;
    if let Some(meta) = &meta
        && (meta.is_dir() != dir || !(dir || meta.is_file()))
    {
        return Err(bad(match dir {
            true => "is not a folder.",
            false => "is not a file.",
        }));
    }
    let name = match real.file_name() {
        Some(name) => name.to_string_lossy().into_owned(),
        None => "root".into(),
    };
    let size = meta.filter(|_| !dir).map_or(0, |m| m.len());
    let file = PickedFile {
        real,
        name,
        dir,
        write,
    };
    Ok((file, size))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dialogs::{Dialogs, Show};
    use crate::grants::{Asker, Policy};
    use crate::services::{Live, Services};
    use crate::workbench::{Desk, Fake};

    /// A user who gives `reply` to each dialog, and the count of the dialogs.
    fn env(dir: &Path, reply: Reply) -> (Arc<Env>, Arc<Mutex<Vec<String>>>) {
        let toml = "manifest = 1\n[space]\nid = \"a.b\"\nname = \"A\"\nversion = \"1.0.0\"\napi = \"0.5\"\n[[permissions.tools]]\nserver = \"kubiq-browser\"\ntools = [\"browser_open\"]\n";
        std::fs::write(dir.join("space.toml"), toml).unwrap();
        let bundle = Arc::new(crate::bundle::Bundle::folder(dir).unwrap());
        let manifest = bundle.manifest().unwrap();
        let home = dir.join("home");
        let grants = Grants::load(&manifest, &home, Policy::AllowAll, &Asker::default());
        let said = Arc::<Mutex<Vec<String>>>::default();
        let env = Arc::new_cyclic(|env: &std::sync::Weak<Env>| {
            let (env, said) = (env.clone(), said.clone());
            let notice = move || {
                let env = env.upgrade().unwrap();
                for show in env.dialogs.take() {
                    if let Show::Open(pick, ask) = show {
                        said.lock().unwrap().push(format!("{:?}", ask.what));
                        assert!(env.dialogs.answer(pick, reply.clone()));
                    }
                }
            };
            Env {
                bundle,
                manifest,
                line: crate::api::newest(crate::api::lines()),
                grants,
                data: home.join("files"),
                project: None,
                home: None,
                desk: Desk::default(),
                services: Services::fake(&Arc::new(Fake::default())),
                live: Arc::new(Live::new(home.clone())),
                dialogs: Arc::new(Dialogs::new(home, 1, Arc::new(notice))),
            }
        });
        (env, said)
    }

    fn yes(remember: bool) -> Reply {
        Reply {
            chosen: crate::proto::Chosen(vec!["yes".into()]),
            remember,
            setup: None,
        }
    }

    #[test]
    fn each_site_needs_a_yes() {
        let dir = tempfile::tempdir().unwrap();
        let (env, said) = env(dir.path(), yes(true));
        for _ in 0..2 {
            site(&env, "https://a.example", true).unwrap();
        }
        site(&env, "https://a.example:8443", true).unwrap();
        site(&env, "http://a.example", true).unwrap();
        assert_eq!(said.lock().unwrap().len(), 3);
        assert_eq!(env.live.picks.held(&env.grants).len(), 3);
        for bad in [
            "file:///etc",
            "a.example",
            "https://a\u{202e}b",
            "https://a b",
        ] {
            assert!(site(&env, bad, true).is_err(), "{bad}");
        }
        assert_eq!(said.lock().unwrap().len(), 3);
        // The user takes one back.
        let held = env.live.picks.held(&env.grants);
        env.live.picks.forget(&held[0].key).unwrap();
        site(&env, "https://a.example", true).unwrap();
        assert_eq!(said.lock().unwrap().len(), 4);
    }

    /// The tabs that the space opened and the ones that the user selected, in the order of time.
    #[test]
    fn a_space_has_its_own_tabs_and_the_selected_ones() {
        let dir = tempfile::tempdir().unwrap();
        let (env, _) = env(dir.path(), yes(false));
        assert_eq!(browsing(&env).unwrap(), Browsing::default());
        let (row, _) = instances::row(&env, InstanceKind::Tab).unwrap();
        let select = |id| keep(&env, Kind::Tab, &row, id, "Mail", "", false).unwrap();
        opened(&env, "browser:1");
        select("browser:7");
        opened(&env, "browser:2");
        site(&env, "https://a.example", true).unwrap();
        let now = browsing(&env).unwrap();
        assert_eq!(now.tabs, ["browser:1", "browser:7", "browser:2"]);
        assert_eq!(now.opened, ["browser:1", "browser:2"]);
        assert_eq!(now.sites, ["https://a.example"]);
        // The user selects one that the space opened. It is there one time, and it is the last one.
        select("browser:1");
        let now = browsing(&env).unwrap();
        assert_eq!(now.tabs, ["browser:7", "browser:2", "browser:1"]);
        // A tab holds until the space closes, and the user can take a selected one back.
        assert!(load(dir.path().join("home").as_path()).is_empty());
        let held = env.live.picks.held(&env.grants);
        let mail = held.iter().find(|h| h.key.ends_with("browser:7")).unwrap();
        env.live.picks.forget(&mail.key).unwrap();
        assert_eq!(browsing(&env).unwrap().tabs, ["browser:2", "browser:1"]);
    }

    #[test]
    fn a_site_that_the_user_refused_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let (env, said) = env(dir.path(), Reply::default());
        for _ in 0..3 {
            let e = site(&env, "https://a.example", true).unwrap_err();
            assert_eq!(e.code, Code::Denied);
        }
        let e = site(&env, "https://b.example", true).unwrap_err();
        assert!(e.message.contains("b.example"), "{}", e.message);
        let e = site(&env, "https://c.example", false).unwrap_err();
        assert!(!e.message.contains("c.example"), "{}", e.message);
        // The next ones for the same site are too soon for a dialog.
        assert_eq!(said.lock().unwrap().len(), 3);
        assert!(env.live.picks.held(&env.grants).is_empty());
    }

    /// Only `agents.start` opens the dialog of a setup, so no call of a script does it alone.
    #[test]
    fn no_call_opens_the_setup_of_an_agent() {
        let dir = tempfile::tempdir().unwrap();
        let (env, said) = env(dir.path(), yes(false));
        assert!(!is_pick("agents.setup"));
        let turn = claim(&env, "agents.setup", &Value::Null).unwrap();
        let e = run(&env, turn, "agents.setup", &Value::Null).unwrap_err();
        assert!(e.message.contains("unknown call"), "{}", e.message);
        assert!(said.lock().unwrap().is_empty());
    }

    /// The next dialog can open after a call that failed in the middle.
    #[test]
    fn a_call_that_panics_gives_its_turn_back() {
        let dir = tempfile::tempdir().unwrap();
        let (env, _) = env(dir.path(), yes(false));
        let turn = env.dialogs.claim("", Way::Asked).unwrap();
        let bad = std::panic::AssertUnwindSafe(|| turn.run(|_| panic!("on purpose")));
        assert!(std::panic::catch_unwind(bad).is_err());
        env.dialogs.claim("", Way::Asked).unwrap();
    }
}
