//! The `kubiq-browser` server: an agent driving the project's internal browser tabs.
//!
//! The host holds no web view, so every tool is a round trip to a window: the call files a row in
//! [`crate::browser::Commands`], says [`Message::BrowserCommand`] through the host's own voice —
//! the coordinator addresses it to the window that owns the calling agent, or one that has the
//! project open — and waits for that window's [`Message::BrowserReply`], at most
//! [`BROWSER_TIMEOUT_SECS`]. Always on a thread [`super::server`] spawned for the call, never the
//! listener's own.
//!
//! The window's answer is JSON text; it is handed to the model as JSON when it parses, as text
//! when it does not. An `Err` from the window is the tool's in-band error, as written.
//!
//! `browser_wait_load` is the one tool with no command of its own: it polls
//! [`BrowserCmd::Info`] until the tab says it is no longer loading.
//!
//! A call of a space goes through [`space`], which adds what the user allowed.

pub(crate) mod space;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use kubiq_proto::browser::{
    BROWSER_TIMEOUT_SECS, BrowserCmd, BrowserContentFormat, SCREENSHOT_MAX_DIMENSION, SpaceReach,
    VIEWPORT_MAX, VIEWPORT_MIN,
};
use kubiq_proto::bus::{ClientId, Voice};
use kubiq_proto::ids::ProjectId;
use kubiq_proto::messages::Message;

use super::BrowserReach;
use super::registry::AgentFacts;

/// The most browser calls served at once; the next is refused as busy.
pub const MAX_CALLS: usize = 8;

/// A claimed place among the [`MAX_CALLS`]; released on drop.
pub struct Slot(Arc<AtomicUsize>);

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl BrowserReach {
    pub fn new(commands: Arc<crate::browser::Commands>) -> Self {
        Self {
            commands,
            inflight: Arc::new(AtomicUsize::new(0)),
        }
    }

    /// A place for one more call, or `None` when [`MAX_CALLS`] are running.
    pub fn claim(&self) -> Option<Slot> {
        let taken = self.inflight.fetch_add(1, Ordering::SeqCst);
        if taken >= MAX_CALLS {
            self.inflight.fetch_sub(1, Ordering::SeqCst);
            return None;
        }
        Some(Slot(Arc::clone(&self.inflight)))
    }
}

/// How often `browser_wait_load` asks again.
const POLL: Duration = Duration::from_millis(250);

/// `browser_wait_load`'s default and ceiling.
const WAIT_DEFAULT_MS: u64 = 30_000;
const WAIT_MAX_MS: u64 = 120_000;

pub fn call(
    tool: &str,
    arguments: &Value,
    facts: &AgentFacts,
    voice: &Voice,
    reach: &BrowserReach,
) -> Result<Value, String> {
    let project_id: ProjectId = facts
        .project
        .id
        .parse()
        .map_err(|_| "this agent is not in a project with a browser".to_string())?;
    if let Some(user) = &facts.space_user {
        let project = project_id;
        let call = space::Call {
            facts,
            project,
            user,
            voice,
            reach,
        };
        return call.run(tool, arguments);
    }
    let ask = |cmd, bound| send(facts, project_id, cmd, None, voice, reach, bound);
    match tool {
        "browser_wait_load" => wait_load(arguments, ask),
        _ => ask(
            command(tool, arguments)?,
            Duration::from_secs(BROWSER_TIMEOUT_SECS),
        ),
    }
}

/// The command of a tool that has one.
fn command(tool: &str, arguments: &Value) -> Result<BrowserCmd, String> {
    let tab = || optional(arguments, "tab");
    Ok(match tool {
        "browser_list_tabs" => BrowserCmd::ListTabs,
        "browser_open" => BrowserCmd::Open {
            url: required(arguments, "url")?,
            new_tab: arguments
                .get("new_tab")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        },
        "browser_navigate" => BrowserCmd::Navigate {
            tab: tab(),
            url: required(arguments, "url")?,
        },
        "browser_back" => BrowserCmd::Back { tab: tab() },
        "browser_forward" => BrowserCmd::Forward { tab: tab() },
        "browser_reload" => BrowserCmd::Reload { tab: tab() },
        "browser_stop" => BrowserCmd::Stop { tab: tab() },
        "browser_close" => BrowserCmd::Close { tab: tab() },
        "browser_get_content" => BrowserCmd::GetContent {
            tab: tab(),
            format: match arguments.get("format").and_then(Value::as_str) {
                None | Some("text") => BrowserContentFormat::Text,
                Some("html") => BrowserContentFormat::Html,
                Some(other) => {
                    return Err(format!("unknown format '{other}': use text or html"));
                }
            },
        },
        "browser_eval" => BrowserCmd::Eval {
            tab: tab(),
            script: required(arguments, "script")?,
        },
        "browser_info" => BrowserCmd::Info { tab: tab() },
        "browser_screenshot" => BrowserCmd::Screenshot {
            tab: tab(),
            max_dimension: match arguments.get("max_dimension") {
                None | Some(Value::Null) => SCREENSHOT_MAX_DIMENSION,
                Some(value) => value
                    .as_u64()
                    .filter(|px| (16..=16_384).contains(px))
                    .ok_or("max_dimension must be a whole number of pixels from 16 to 16384")?
                    as u32,
            },
        },
        "browser_set_viewport" => BrowserCmd::SetViewport {
            tab: tab(),
            width: match arguments.get("width") {
                None | Some(Value::Null) => None,
                Some(value) => Some(
                    value
                        .as_u64()
                        .filter(|px| {
                            (u64::from(VIEWPORT_MIN)..=u64::from(VIEWPORT_MAX)).contains(px)
                        })
                        .ok_or(format!(
                            "width must be a whole number of pixels from {VIEWPORT_MIN} to \
                             {VIEWPORT_MAX}, or null to fill the tab"
                        ))? as u32,
                ),
            },
        },
        _ => return Err(format!("unknown tool: kubiq-browser/{tool}")),
    })
}

/// One round trip: file the row, say the command, wait for the window at most `bound`. A space names
/// its window and what it may use.
fn send(
    facts: &AgentFacts,
    project_id: ProjectId,
    cmd: BrowserCmd,
    space: Option<(ClientId, SpaceReach)>,
    voice: &Voice,
    reach: &BrowserReach,
    bound: Duration,
) -> Result<Value, String> {
    let name = cmd.name();
    let (window, space) = space.unzip();
    let (req_id, waiting) = reach.commands.raise_in(&facts.key, window);
    tracing::debug!(agent = %facts.key, req = %req_id, cmd = name, "browser command");
    voice.say(Message::BrowserCommand {
        project_id,
        req_id,
        cmd,
        space: space.map(Box::new),
    });
    let text = reach.commands.wait(req_id, &waiting, bound)?;
    Ok(serde_json::from_str(&text).unwrap_or(Value::String(text)))
}

/// Poll `Info` until the tab is no longer loading, or the caller's bound passes.
fn wait_load(
    arguments: &Value,
    ask: impl Fn(BrowserCmd, Duration) -> Result<Value, String>,
) -> Result<Value, String> {
    let bound = arguments
        .get("timeout_ms")
        .and_then(Value::as_u64)
        .unwrap_or(WAIT_DEFAULT_MS)
        .clamp(100, WAIT_MAX_MS);
    let tab = optional(arguments, "tab");
    let started = Instant::now();
    let deadline = started + Duration::from_millis(bound);
    loop {
        // Each poll waits no longer than what is left of the caller's bound, so the whole call
        // never overruns `timeout_ms` by more than a lock.
        let left = deadline
            .saturating_duration_since(Instant::now())
            .min(Duration::from_secs(BROWSER_TIMEOUT_SECS));
        if left.is_zero() {
            return Err(format!("the page was still loading after {bound}ms"));
        }
        let mut info = ask(BrowserCmd::Info { tab: tab.clone() }, left)?;
        let loading = info
            .get("loading")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if !loading {
            let waited = started.elapsed().as_millis() as u64;
            if let Some(object) = info.as_object_mut() {
                object.insert("waited_ms".to_string(), json!(waited));
            }
            return Ok(info);
        }
        if Instant::now() + POLL >= deadline {
            return Err(format!("the page was still loading after {bound}ms"));
        }
        std::thread::sleep(POLL);
    }
}

fn required(arguments: &Value, key: &str) -> Result<String, String> {
    arguments
        .get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .map(str::to_string)
        .ok_or_else(|| format!("needs a non-empty '{key}' argument"))
}

fn optional(arguments: &Value, key: &str) -> Option<String> {
    arguments
        .get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .map(str::to_string)
}
