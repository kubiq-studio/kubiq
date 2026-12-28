//! What a running space has for the agents of Kubiq: functions that they call, and events that they
//! subscribe to (`channel` in the API).
//!
//! The worker is not trusted, so [`Talk`] in the host decides: which functions are in the list,
//! which call reaches the script, which answer counts and which event leaves. [`Calls`] makes sure
//! that each `Request::Call` gets exactly one `Event::Called`, also when the runtime goes away.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::grants::{CHANNEL_EVENTS, CHANNEL_FUNCTIONS, Grants};
use crate::limits::{
    CHANNEL_ABOUT, CHANNEL_BURST, CHANNEL_CALL, CHANNEL_DATA, CHANNEL_EVENTS as EVENTS,
    CHANNEL_FUNCTIONS as FUNCTIONS, CHANNEL_PER_SECOND, CHANNEL_SHAPE, CHANNEL_VALUE,
};
use crate::manifest::hidden;
use crate::proto::{Channel, Event, InstanceId};
use crate::runtime::{CONSOLE_LINE_CAP, cut};
use crate::scopes::SpaceScope;

/// The console says at most this often that events were dropped.
const SAY_EVERY: Duration = Duration::from_secs(1);
/// Why a call that waits gets no answer of its function.
pub const GONE: &str =
    "The space closed, stopped or started again before the function gave its answer.";

/// A name of a function or an event. It holds nothing that a line of text could hide.
fn plain_name(name: &str) -> bool {
    let rest = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-');
    name.len() <= 64 && name.starts_with(|c: char| c.is_ascii_lowercase()) && name.bytes().all(rest)
}

/// The size of a value as JSON must not pass `cap`.
fn fits(value: &Value, cap: usize, what: &str) -> Result<(), String> {
    let size = value.to_string().len();
    match size > cap {
        true => Err(format!(
            "{what} is {} KiB as JSON. The limit is {} KiB.",
            size.div_ceil(1 << 10),
            cap >> 10
        )),
        false => Ok(()),
    }
}

/// The list of a `channel` message, after its checks.
pub(crate) fn listed(value: Value) -> Result<Channel, String> {
    let mut channel: Channel = serde_json::from_value(value)
        .map_err(|e| format!("The `channel` message is not valid: {e}"))?;
    if channel.functions.len() > FUNCTIONS || channel.events.len() > EVENTS {
        return Err(format!(
            "A space has {FUNCTIONS} functions and {EVENTS} events for agents at most."
        ));
    }
    let mut names = HashSet::new();
    let mut check = |kind: &str, name: &str, about: &mut String, shapes: &[&Value]| {
        if !plain_name(name) || !names.insert(format!("{kind} {name}")) {
            return Err(format!("`{}` is not a name for one {kind}.", cut(name, 64)));
        }
        if about.chars().count() > CHANNEL_ABOUT {
            return Err(format!(
                "`about` of the {kind} `{name}` is longer than {CHANNEL_ABOUT} characters."
            ));
        }
        about.retain(|c| matches!(c, '\n' | '\t') || !hidden(c));
        let what = format!("A description of the {kind} `{name}`");
        (shapes.iter()).try_for_each(|shape| fits(shape, CHANNEL_SHAPE, &what))
    };
    for f in &mut channel.functions {
        check("function", &f.name, &mut f.about, &[&f.input, &f.output])?;
    }
    for e in &mut channel.events {
        check("event", &e.name, &mut e.about, &[&e.data])?;
    }
    Ok(channel)
}

/// The event of an `emit` message.
pub(crate) fn emitted(instance: InstanceId, mut value: Value) -> Result<Event, String> {
    let event = value["event"].as_str().unwrap_or_default().to_string();
    if !plain_name(&event) {
        return Err("The name of the event is not valid.".into());
    }
    let data = value["data"].take();
    fits(&data, CHANNEL_DATA, &format!("The data of `{event}`"))?;
    Ok(Event::Emitted {
        instance,
        event,
        data,
    })
}

/// The answer in a `called` message. The number is a text, because a number of the script is not
/// exact past 2^53.
pub(crate) fn called(instance: InstanceId, mut value: Value) -> Result<Event, String> {
    let ask = value["ask"].as_str().and_then(|ask| ask.parse().ok());
    let ask = ask.ok_or("The `called` message has no number.")?;
    let ok = value["ok"] == true;
    let mut value = value["value"].take();
    match ok {
        true => fits(&value, CHANNEL_VALUE, "The result")?,
        false => value = cut(value.as_str().unwrap_or_default(), CONSOLE_LINE_CAP).into(),
    }
    Ok(Event::Called {
        instance,
        ask,
        ok,
        value,
    })
}

/// The part of one runtime.
pub(crate) struct Talk {
    /// The list that agents have now. It holds only what the user allowed.
    now: Channel,
    /// The calls that the script has and did not answer.
    asked: HashSet<u64>,
    /// The console said that functions, or events, are not allowed.
    said: [bool; 2],
    tokens: f64,
    tokens_at: Instant,
    dropped: usize,
    dropped_said: Option<Instant>,
}

impl Default for Talk {
    fn default() -> Talk {
        Talk {
            now: Channel::default(),
            asked: HashSet::new(),
            said: [false; 2],
            tokens: CHANNEL_BURST,
            tokens_at: Instant::now(),
            dropped: 0,
            dropped_said: None,
        }
    }
}

/// Why the row `key` does not count.
fn refusal(grants: &Grants) -> &'static str {
    match grants.is_off(SpaceScope::Channel) {
        true => "the scope `channel` is off in the settings of this space or of all spaces",
        false => "denied by the user",
    }
}

impl Talk {
    pub fn is_empty(&self) -> bool {
        self.now.is_empty()
    }

    /// Take a new list without what is not allowed. The answer is the list when it changed, and
    /// lines for the console.
    pub fn list(&mut self, mut next: Channel, grants: &Grants) -> (Option<Channel>, Vec<String>) {
        let mut notes = Vec::new();
        let mut denied = |at: usize, some: bool, key: &str, text: &str| {
            if !some || grants.allowed(key) {
                return false;
            }
            if !std::mem::replace(&mut self.said[at], true) {
                notes.push(format!("{text}: {}.", refusal(grants)));
            }
            true
        };
        let some = !next.functions.is_empty();
        if denied(
            0,
            some,
            CHANNEL_FUNCTIONS,
            "channel.expose: no agent can call a function",
        ) {
            next.functions.clear();
        }
        let some = !next.events.is_empty();
        if denied(1, some, CHANNEL_EVENTS, "channel.event: no event is sent") {
            next.events.clear();
        }
        if next == self.now {
            return (None, notes);
        }
        self.now = next.clone();
        (Some(next), notes)
    }

    /// Can this call go to the script? With a yes, it waits for its answer from now on.
    pub fn ask(
        &mut self,
        ask: u64,
        function: &str,
        args: &Value,
        grants: &Grants,
    ) -> Result<(), String> {
        if !self.now.functions.iter().any(|f| f.name == function) {
            return Err(match grants.allowed(CHANNEL_FUNCTIONS) {
                true => format!(
                    "The space has no function `{}`.",
                    crate::picks::plain(&cut(function, 64)).unwrap_or_default()
                ),
                false => "The space has no functions for agents, or they are not allowed.".into(),
            });
        }
        fits(args, CHANNEL_VALUE, "`args`")?;
        self.asked.insert(ask);
        Ok(())
    }

    /// Does this answer belong to a call that waits here? Only the first one does.
    pub fn answers(&mut self, ask: u64) -> bool {
        self.asked.remove(&ask)
    }

    /// Can this event leave now? A no can have a line for the console.
    pub fn sends(&mut self, event: &str) -> Result<(), Option<String>> {
        // The list has no event that is not allowed.
        if !self.now.events.iter().any(|e| e.name == event) {
            return Err(None);
        }
        let now = Instant::now();
        let passed = now.duration_since(self.tokens_at).as_secs_f64();
        self.tokens_at = now;
        self.tokens = (self.tokens + passed * CHANNEL_PER_SECOND).min(CHANNEL_BURST);
        if self.tokens >= 1. {
            self.tokens -= 1.;
            return Ok(());
        }
        self.dropped += 1;
        if self.dropped_said.is_some_and(|t| t.elapsed() < SAY_EVERY) {
            return Err(None);
        }
        self.dropped_said = Some(now);
        let dropped = std::mem::take(&mut self.dropped);
        Err(Some(format!(
            "More than {CHANNEL_PER_SECOND} events for agents in one second. Dropped: {dropped}, the last one is `{event}`."
        )))
    }
}

/// The calls of one instance that have no answer yet, each with the generation of the runtime that
/// has it, and its start. 0 is a call that waits for a runtime.
pub(crate) struct Calls {
    instance: InstanceId,
    events: flume::Sender<Event>,
    open: Mutex<HashMap<u64, (u64, Instant)>>,
}

impl Calls {
    pub fn new(instance: InstanceId, events: flume::Sender<Event>) -> Calls {
        Calls {
            instance,
            events,
            open: Mutex::default(),
        }
    }

    pub fn open(&self, ask: u64) {
        self.open.lock().unwrap().insert(ask, (0, Instant::now()));
    }

    /// The runtime `generation` has the call now.
    pub fn given(&self, ask: u64, generation: u64) {
        if let Some(at) = self.open.lock().unwrap().get_mut(&ask) {
            at.0 = generation;
        }
    }

    /// Is this the first answer? It is then the only one.
    pub fn close(&self, ask: u64) -> bool {
        self.open.lock().unwrap().remove(&ask).is_some()
    }

    pub fn fail(&self, ask: u64, why: &str) {
        if self.close(ask) {
            let _ = self.events.send(failed(self.instance, ask, why));
        }
    }

    /// The runtime `generation` is gone, or with `None` the whole instance.
    pub fn end(&self, generation: Option<u64>) {
        let open = self.open.lock().unwrap().clone();
        for (ask, (at, _)) in open {
            if generation.is_none_or(|g| g == at) {
                self.fail(ask, GONE);
            }
        }
    }

    /// A promise can stay open for ever, for example when its step was stopped after an `await`.
    pub fn expire(&self, now: Instant) {
        let open = self.open.lock().unwrap().clone();
        for (ask, (_, since)) in open {
            if now.duration_since(since) >= CHANNEL_CALL {
                let limit = CHANNEL_CALL.as_secs();
                self.fail(ask, &format!("The function gave no answer in {limit} s."));
            }
        }
    }
}

pub(crate) fn failed(instance: InstanceId, ask: u64, why: &str) -> Event {
    Event::Called {
        instance,
        ask,
        ok: false,
        value: why.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_with_no_answer_ends() {
        let (events, seen) = flume::unbounded();
        let calls = Calls::new(1, events);
        calls.open(7);
        calls.expire(Instant::now());
        assert!(seen.is_empty());
        calls.expire(Instant::now() + CHANNEL_CALL);
        assert!(matches!(
            seen.try_recv(),
            Ok(Event::Called {
                ask: 7,
                ok: false,
                ..
            })
        ));
        assert!(!calls.close(7));
    }
}
