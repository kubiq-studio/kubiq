//! `agents`: messages to an agent that the user selected, and agents that the space starts.
//!
//! The text of an agent that the space did not start never comes here. `agents.next` is how the
//! script hears its own ones: a call that waits for news, so nothing has to be pushed. Its answer is
//! `{ "events": [ { "n": 7, "type": "text", "text": "…" } ], "gone": false }`, with the fields of
//! [`Said`] beside `n`. `gone` is true after the last news of an agent that ended, and `dropped` is
//! there when the host forgot old news before the script asked for them.
//!
//! A text is one complete message of the agent. Its thoughts, its tool calls and their results are
//! never news.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::grants::{AGENTS_CHAT, AGENTS_HEADLESS};
use crate::manifest::Agents;
use crate::powers::{CallError, Code, Env, text};
use crate::services::{self, Caller, Services};
use crate::workbench::{self, Activity, Fake};

/// One prompt or one message.
pub const TEXT_CAP: usize = 32 << 10;
/// The own agents of a space that run at the same time, and its starts in one hour.
pub const OWN_CAP: usize = 4;
pub const STARTS_PER_HOUR: usize = 20;
/// The texts that one source of code sends in one minute.
pub const SENDS_PER_MINUTE: usize = 20;
/// The longest that one `agents.next` waits. The script then asks again.
pub const NEXT_WAIT: Duration = Duration::from_secs(20);

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum RunKind {
    #[default]
    Chat,
    Headless,
}

/// What a script may say about an agent that it starts. An unknown key is an error, so a script that
/// asks for a permission mode or an account hears that it cannot.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Start {
    pub prompt: String,
    pub kind: RunKind,
    /// After the check: the project that the agent works in.
    pub project: Option<String>,
    pub definition: Option<String>,
    pub harness: Option<String>,
    pub model: Option<String>,
    pub mcps: Vec<String>,
    pub name: Option<String>,
}

/// One thing that an own agent did, with a number that only grows.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Said {
    Text {
        text: String,
    },
    Activity {
        activity: Activity,
    },
    /// The turn ended. `text` is the last text of it.
    End {
        ok: bool,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
}

/// The agents of the application. An implementation gives a start the defaults of the user, and
/// refuses when the permission mode that comes out asks for nothing.
pub trait AgentHost: Send + Sync {
    /// Start one and answer with its id.
    fn start(&self, caller: &Caller, start: &Start) -> Result<String, CallError>;
    /// `project` is the one of the agent. The transcript shows the name of the caller.
    fn send(
        &self,
        caller: &Caller,
        project: &str,
        agent: &str,
        text: &str,
    ) -> Result<(), CallError>;
    /// Stop the turn that runs.
    fn cancel(&self, caller: &Caller, project: &str, agent: &str) -> Result<(), CallError>;
    /// End the agent.
    fn stop(&self, caller: &Caller, agent: &str) -> Result<(), CallError>;
    /// The space is gone. End its headless agents and forget its chats, which stay for the user.
    /// This never waits.
    fn leave(&self, own: &[Own]);
    /// What the agent did after the number `after`. Wait for `wait` at most. A later call for the
    /// same agent ends the wait of an earlier one.
    fn next(&self, agent: &str, after: u64, wait: Duration) -> Result<News, CallError>;
}

/// Each thing with its number, from 1.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct News {
    pub said: Vec<(u64, Said)>,
    /// The agent ended, and nothing comes after this.
    pub gone: bool,
    /// The first of these does not follow `after`: older news are forgotten.
    pub dropped: bool,
}

/// An agent that the space started.
#[derive(Clone, Debug, PartialEq)]
pub struct Own {
    pub agent: String,
    pub project: String,
    pub kind: RunKind,
}

/// The agents that one open space started. It survives a reload.
#[derive(Debug, Default)]
pub struct Runs {
    held: Mutex<Held>,
}

#[derive(Debug, Default)]
struct Held {
    own: Vec<Own>,
    /// Starts that the host has not answered yet. Each one counts against [`OWN_CAP`].
    starting: usize,
    /// Grows when the space goes. A start of an older age belongs to nobody.
    age: u64,
}

impl Runs {
    pub fn own(&self, agent: &str) -> Option<Own> {
        let held = self.held.lock().unwrap();
        held.own.iter().find(|o| o.agent == agent).cloned()
    }

    /// The code is gone, by a close or a crash. Its headless agents end, also one that starts now.
    pub fn close(&self, services: &Services) {
        let own = {
            let mut held = self.held.lock().unwrap();
            held.age += 1;
            std::mem::take(&mut held.own)
        };
        leave(services, &own);
    }

    /// The user took the permission for headless agents back, so they end.
    pub fn end_headless(&self, services: &Services) {
        let ends: Vec<Own> = {
            let mut held = self.held.lock().unwrap();
            // The one that starts now, too.
            held.age += 1;
            let own = std::mem::take(&mut held.own);
            let (ends, stay) = own.into_iter().partition(|o| o.kind == RunKind::Headless);
            held.own = stay;
            ends
        };
        leave(services, &ends);
    }

    fn forget(&self, agent: &str) {
        self.held.lock().unwrap().own.retain(|o| o.agent != agent);
    }

    /// After a reload no script listens to the agents of the one before, so nobody heard that they
    /// ended. They give their places back here.
    fn sweep(&self, host: &dyn AgentHost) {
        let own = self.held.lock().unwrap().own.clone();
        if own.len() < OWN_CAP {
            return;
        }
        for own in own {
            if host
                .next(&own.agent, u64::MAX, Duration::ZERO)
                .is_ok_and(|n| n.gone)
            {
                self.forget(&own.agent);
            }
        }
    }

    /// Take a place for one more agent, and give it to what `start` makes.
    fn start(
        &self,
        host: &dyn AgentHost,
        start: impl FnOnce() -> Result<Own, CallError>,
    ) -> Result<String, CallError> {
        self.sweep(host);
        let age = {
            let mut held = self.held.lock().unwrap();
            if held.own.len() + held.starting >= OWN_CAP {
                return Err(CallError::fail(format!(
                    "agents: {OWN_CAP} own agents run, which is the limit. Stop one first."
                )));
            }
            held.starting += 1;
            held.age
        };
        // The place comes back also when `start` panics.
        struct Place<'a>(&'a Runs);
        impl Drop for Place<'_> {
            fn drop(&mut self) {
                self.0.held.lock().unwrap().starting -= 1;
            }
        }
        let _place = Place(self);
        let own = start()?;
        let agent = own.agent.clone();
        let mut held = self.held.lock().unwrap();
        if held.age == age {
            held.own.push(own);
            return Ok(agent);
        }
        drop(held);
        host.leave(&[own]);
        Err(CallError::fail("agents: the space closed."))
    }
}

fn leave(services: &Services, own: &[Own]) {
    if let Some(host) = &services.agents
        && !own.is_empty()
    {
        host.leave(own);
    }
}

/// What one source of code did a short time ago. It is kept for the process, so that a reload and a
/// second window do not start a new count.
#[derive(Default)]
struct Rate {
    starts: VecDeque<Instant>,
    sends: VecDeque<Instant>,
}

static RATES: Mutex<Option<HashMap<PathBuf, Rate>>> = Mutex::new(None);

/// Count one more, or say no.
fn count(
    dir: &Path,
    which: fn(&mut Rate) -> &mut VecDeque<Instant>,
    cap: usize,
    span: Duration,
    text: impl FnOnce() -> String,
) -> Result<(), CallError> {
    let mut rates = RATES.lock().unwrap_or_else(|e| e.into_inner());
    let rate = rates.get_or_insert_default().entry(dir.into()).or_default();
    let times = which(rate);
    let now = Instant::now();
    while times
        .front()
        .is_some_and(|t| now.duration_since(*t) >= span)
    {
        times.pop_front();
    }
    if times.len() >= cap {
        return Err(CallError::fail(text()));
    }
    times.push_back(now);
    Ok(())
}

fn sized(args: &Value, key: &str) -> Result<String, CallError> {
    let text = text(args, key)?;
    if text.trim().is_empty() {
        return Err(CallError::fail(format!("agents: `{key}` is empty.")));
    }
    if text.len() > TEXT_CAP {
        return Err(CallError::new(
            Code::TooLarge,
            format!("agents: `{key}` is larger than {} KiB.", TEXT_CAP >> 10),
        ));
    }
    Ok(text)
}

/// The project of an agent that the space may write to: one of its own, or one that the user
/// selected and that still runs in a project that the space sees.
fn reachable(env: &Env, agent: &str) -> Result<String, CallError> {
    if let Some(own) = env.live.runs.own(agent) {
        return Ok(own.project);
    }
    workbench::may_message(env)?;
    let picked = env.live.picks.agent(agent);
    let project = picked.ok_or_else(|| {
        CallError::not_granted(
            "agents",
            "agents: this agent is not selected. Call `agents.pick`.",
        )
    })?;
    let runs = workbench::agents_to_pick(env)?;
    if !runs.iter().any(|(p, a)| p.id == project && a.id == agent) {
        return Err(CallError::fail(
            "agents: this agent does not run in an allowed project.",
        ));
    }
    Ok(project)
}

fn own(env: &Env, args: &Value) -> Result<Own, CallError> {
    let own = env.live.runs.own(&text(args, "agent")?);
    own.ok_or_else(|| {
        CallError::not_granted(
            "agents",
            "agents: this is not an own agent, started with `agents.start`.",
        )
    })
}

/// The row of the card for one kind.
fn row(env: &Env, kind: RunKind) -> Result<(), CallError> {
    let key = match kind {
        RunKind::Chat => AGENTS_CHAT,
        RunKind::Headless => AGENTS_HEADLESS,
    };
    if env.grants.allowed(key) {
        return Ok(());
    }
    Err(CallError::denied(
        "agents",
        "agents: denied by the user: start such an agent.",
    ))
}

/// Every check of `agents.start` that needs only the manifest and the answers.
fn checked(env: &Env, args: &Value) -> Result<Start, CallError> {
    let Some(spec) = &env.manifest.permissions.agents else {
        return Err(CallError::not_granted(
            "agents",
            "agents: not allowed in the manifest: start an agent. Add `[permissions.agents]` to space.toml.",
        ));
    };
    let mut start: Start = serde_json::from_value(args.clone())
        .map_err(|e| CallError::fail(format!("agents: the options are not valid: {e}")))?;
    let Agents { chat, headless, .. } = *spec;
    let (asked, line) = match start.kind {
        RunKind::Chat => (chat, "chat = true"),
        RunKind::Headless => (headless, "headless = true"),
    };
    if !asked {
        return Err(CallError::not_granted(
            "agents",
            format!(
                "agents: not allowed in the manifest: start such an agent. Add `{line}` to `[permissions.agents]` in space.toml."
            ),
        ));
    }
    row(env, start.kind)?;
    sized(args, "prompt")?;
    let allowed = |list: &[String], name: &str, key: &str| match list.iter().any(|m| m == name) {
        true => Ok(()),
        false => Err(CallError::not_granted(
            "agents",
            format!(
                "agents: not allowed in the manifest: `{}`. Add it to `{key}` of `[permissions.agents]` in space.toml.",
                crate::runtime::cut(name, 64)
            ),
        )),
    };
    for mcp in &start.mcps {
        allowed(&spec.mcps, mcp, "mcps")?;
    }
    if let Some(definition) = &start.definition {
        allowed(&spec.definitions, definition, "definitions")?;
    }
    for text in [&start.harness, &start.model, &start.name]
        .into_iter()
        .flatten()
    {
        if text.chars().count() > 100
            || text
                .chars()
                .any(|c| crate::manifest::hidden(c) && c != '\u{fe0f}')
        {
            return Err(CallError::fail(
                "agents: `harness`, `model` and `name` are short plain names.",
            ));
        }
    }
    // They become words of a command line.
    let word = |text: &&String| {
        text.starts_with(|c: char| c.is_ascii_alphanumeric())
            && text
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "._:/@[]-".contains(c))
    };
    if ![&start.harness, &start.model]
        .into_iter()
        .flatten()
        .all(|t| word(&t))
    {
        return Err(CallError::fail(
            "agents: `harness` and `model` are ids, with no spaces.",
        ));
    }
    let project = workbench::project_for(env, args)?;
    start.project = Some(project.ok_or_else(|| {
        CallError::fail(
            "agents: the window shows no project, so the agent has no place to work in.",
        )
    })?);
    Ok(start)
}

pub(crate) fn run(env: &Env, op: &str, args: &Value) -> Result<Value, CallError> {
    let host = || services::of(&env.services.agents, "agents");
    let caller = Caller::of(env);
    let dir = env.live.picks.dir();
    match op {
        "agents.start" => {
            let start = checked(env, args)?;
            let host = host()?;
            let agent = env.live.runs.start(&**host, || {
                let hour = Duration::from_secs(3600);
                count(dir, |r| &mut r.starts, STARTS_PER_HOUR, hour, || {
                    format!("agents: {STARTS_PER_HOUR} agents started in one hour, which is the limit. Try it later.")
                })?;
                Ok(Own {
                    agent: host.start(&caller, &start)?,
                    project: start.project.clone().unwrap_or_default(),
                    kind: start.kind,
                })
            })?;
            Ok(json!({ "agent": agent }))
        }
        "agents.send" => {
            let agent = text(args, "agent")?;
            let project = reachable(env, &agent)?;
            if let Some(own) = env.live.runs.own(&agent) {
                row(env, own.kind)?;
            }
            let text = sized(args, "text")?;
            let host = host()?;
            let minute = Duration::from_secs(60);
            count(
                dir,
                |r| &mut r.sends,
                SENDS_PER_MINUTE,
                minute,
                || {
                    format!(
                        "agents: {SENDS_PER_MINUTE} texts sent in one minute, which is the limit. Wait before the next one."
                    )
                },
            )?;
            host.send(&caller, &project, &agent, &text)?;
            Ok(Value::Null)
        }
        "agents.cancel" => {
            let agent = text(args, "agent")?;
            let project = reachable(env, &agent)?;
            host()?.cancel(&caller, &project, &agent)?;
            Ok(Value::Null)
        }
        "agents.stop" => {
            let own = own(env, args)?;
            // It is an own one until the script heard that it is gone.
            host()?.stop(&caller, &own.agent)?;
            Ok(Value::Null)
        }
        "agents.next" => {
            let after = args.get("after").and_then(Value::as_u64).unwrap_or(0);
            let own = own(env, args)?;
            row(env, own.kind)?;
            let news = host()?.next(&own.agent, after, NEXT_WAIT)?;
            if news.gone {
                env.live.runs.forget(&own.agent);
            }
            let events = news.said.into_iter().map(|(n, said)| {
                let mut event = json!(said);
                event["n"] = n.into();
                event
            });
            let mut out = json!({ "events": events.collect::<Vec<_>>(), "gone": news.gone });
            if news.dropped {
                out["dropped"] = true.into();
            }
            Ok(out)
        }
        _ => Err(CallError::fail(format!("unknown call `{op}`"))),
    }
}

// ── the fake ────────────────────────────────────────────────────────────────────────────────────

/// `runs` of the scene of a test.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Scene {
    /// What each agent that the space starts says, in order.
    pub says: Vec<Said>,
    /// What the space did, for the test to read: `start fake-1 chat: the prompt`.
    pub did: Vec<String>,
    /// The agents that ended.
    ended: Vec<String>,
}

impl Fake {
    fn did(&self, line: String) {
        self.scene(|s| s.runs.did.push(line));
    }

    /// What the space did with agents.
    pub fn agents_did(&self) -> Vec<String> {
        self.scene(|s| s.runs.did.clone())
    }
}

impl AgentHost for Fake {
    fn start(&self, _: &Caller, start: &Start) -> Result<String, CallError> {
        let kind = match start.kind {
            RunKind::Chat => "chat",
            RunKind::Headless => "headless",
        };
        Ok(self.scene(|s| {
            let did = &mut s.runs.did;
            let n = did.iter().filter(|d| d.starts_with("start ")).count() + 1;
            did.push(format!("start fake-{n} {kind}: {}", start.prompt));
            format!("fake-{n}")
        }))
    }
    fn send(&self, _: &Caller, _: &str, agent: &str, text: &str) -> Result<(), CallError> {
        self.did(format!("send {agent}: {text}"));
        Ok(())
    }
    fn cancel(&self, _: &Caller, _: &str, agent: &str) -> Result<(), CallError> {
        self.did(format!("cancel {agent}"));
        Ok(())
    }
    fn stop(&self, _: &Caller, agent: &str) -> Result<(), CallError> {
        self.did(format!("stop {agent}"));
        self.scene(|s| s.runs.ended.push(agent.into()));
        Ok(())
    }
    fn leave(&self, own: &[Own]) {
        for own in own.iter().filter(|o| o.kind == RunKind::Headless) {
            self.did(format!("end {}", own.agent));
            self.scene(|s| s.runs.ended.push(own.agent.clone()));
        }
    }
    fn next(&self, agent: &str, after: u64, wait: Duration) -> Result<News, CallError> {
        let end = Instant::now() + wait;
        loop {
            let news = self.scene(|s| News {
                said: (1..)
                    .zip(s.runs.says.iter().cloned())
                    .skip(after as usize)
                    .collect(),
                gone: s.runs.ended.iter().any(|a| a == agent),
                dropped: false,
            });
            if !news.said.is_empty() || news.gone || Instant::now() >= end {
                return Ok(news);
            }
            // The scene can say more after a step `kubiq`.
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
