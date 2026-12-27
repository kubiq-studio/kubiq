//! `agents`: messages to an agent that the user selected, and agents that the space starts.
//!
//! The text of an agent that the space did not start never comes here. `agents.next` is how the
//! script hears its own ones: a call that waits for news, so nothing has to be pushed. Its answer is
//! `{ "events": [ { "n": 7, "type": "text", "text": "…" } ], "gone": false }`, with the fields of
//! [`Said`] beside `n`. `gone` is true after the last news of an agent that ended.

use std::sync::Mutex;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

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
    /// What the agent did after the number `after`. Wait for `wait` at most.
    fn next(&self, agent: &str, after: u64, wait: Duration) -> Result<News, CallError>;
}

/// Each thing with its number, from 1.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct News {
    pub said: Vec<(u64, Said)>,
    /// The agent ended, and nothing comes after this.
    pub gone: bool,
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
    own: Mutex<Vec<Own>>,
}

impl Runs {
    pub fn own(&self, agent: &str) -> Option<Own> {
        let own = self.own.lock().unwrap();
        own.iter().find(|o| o.agent == agent).cloned()
    }

    /// The space closes, so its headless agents end.
    pub fn close(&self, _services: &Services) {
        self.own.lock().unwrap().clear();
    }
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
/// selected.
fn reachable(env: &Env, agent: &str) -> Result<String, CallError> {
    if let Some(own) = env.live.runs.own(agent) {
        return Ok(own.project);
    }
    workbench::may_message(env)?;
    let picked = env.live.picks.agent(agent);
    picked.ok_or_else(|| {
        CallError::not_granted(
            "agents",
            "agents: the user did not select this agent for the space. Call `agents.pick`.",
        )
    })
}

/// Every check of `agents.start` that needs only the manifest and the answers.
fn checked(env: &Env, args: &Value) -> Result<Start, CallError> {
    let Some(spec) = &env.manifest.permissions.agents else {
        return Err(CallError::not_granted(
            "agents",
            "agents: this space may not start an agent. Add `[permissions.agents]` to space.toml.",
        ));
    };
    let mut start: Start = serde_json::from_value(args.clone())
        .map_err(|e| CallError::fail(format!("agents: the options are not valid: {e}")))?;
    let Agents { chat, headless, .. } = *spec;
    let (asked, key, line) = match start.kind {
        RunKind::Chat => (chat, AGENTS_CHAT, "chat = true"),
        RunKind::Headless => (headless, AGENTS_HEADLESS, "headless = true"),
    };
    if !asked {
        return Err(CallError::not_granted(
            "agents",
            format!(
                "agents: this space may not start such an agent. Add `{line}` to `[permissions.agents]` in space.toml."
            ),
        ));
    }
    if !env.grants.allowed(key) {
        return Err(CallError::denied(
            "agents",
            "agents: the user does not let this space start such an agent.",
        ));
    }
    sized(args, "prompt")?;
    let allowed = |list: &[String], name: &str, key: &str| match list.iter().any(|m| m == name) {
        true => Ok(()),
        false => Err(CallError::not_granted(
            "agents",
            format!(
                "agents: this space may not use `{}`. Add it to `{key}` of `[permissions.agents]` in space.toml.",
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
        if text.chars().count() > 100 || text.chars().any(crate::manifest::hidden) {
            return Err(CallError::fail(
                "agents: `harness`, `model` and `name` are short plain names.",
            ));
        }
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
    match op {
        "agents.start" => {
            let _start = checked(env, args)?;
            let _ = (host()?, Caller::of(env));
            Err(services::not_built(op))
        }
        "agents.send" | "agents.cancel" => {
            let _project = reachable(env, &text(args, "agent")?)?;
            if op == "agents.send" {
                sized(args, "text")?;
            }
            let _ = host()?;
            Err(services::not_built(op))
        }
        "agents.stop" | "agents.next" => {
            let own = env.live.runs.own(&text(args, "agent")?);
            let _own = own.ok_or_else(|| {
                CallError::not_granted("agents", "agents: this space did not start this agent.")
            })?;
            Err(services::not_built(op))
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
}

impl AgentHost for Fake {
    fn start(&self, _: &Caller, _: &Start) -> Result<String, CallError> {
        Err(services::not_built("agents.start"))
    }
    fn send(&self, _: &Caller, _: &str, _: &str, _: &str) -> Result<(), CallError> {
        Err(services::not_built("agents.send"))
    }
    fn cancel(&self, _: &Caller, _: &str, _: &str) -> Result<(), CallError> {
        Err(services::not_built("agents.cancel"))
    }
    fn stop(&self, _: &Caller, _: &str) -> Result<(), CallError> {
        Err(services::not_built("agents.stop"))
    }
    fn next(&self, _: &str, _: u64, _: Duration) -> Result<News, CallError> {
        Err(services::not_built("agents.next"))
    }
}
