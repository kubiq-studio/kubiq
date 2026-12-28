//! The calls and the events of a running space, as the copy of the space holds them (`D339`). The
//! mirror has the list of its functions and events (`Mirror::channel`). `kubiq_spaces::channel`
//! checks what the script sends and what the user allowed, so nothing here asks again.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use kubiq_proto::ids::ProjectId;
use kubiq_proto::spaces::{Event, Request};
use kubiq_proto::work::AgentId;
use serde_json::Value;

use super::listen::{At, Subscription};
use super::{Live, NOT_RUNNING, Place, Spaces, SpacesAsk};

/// The events that a space keeps for `space_events`, and their size as JSON.
const EVENTS_KEPT: usize = 200;
const BYTES_KEPT: usize = 1 << 20;

/// An event of the script.
pub struct Happened {
    pub event: String,
    pub data: Value,
    pub at: DateTime<Utc>,
    size: usize,
}

/// The value of a function, or its error, and the events that came while it ran.
pub struct Answer {
    pub result: Result<Value, String>,
    pub during: Vec<String>,
}

struct Calling {
    /// `AgentFacts::key`.
    agent: String,
    during: Vec<String>,
    answer: flume::Sender<Answer>,
}

#[derive(Default)]
pub struct Talk {
    calls: HashMap<u64, Calling>,
    events: VecDeque<Happened>,
    bytes: usize,
    /// The events before the ones that are here.
    pub gone: u64,
}

/// What the agents who subscribed have to know.
pub(crate) enum Heard {
    Sent {
        event: String,
        data: Value,
        /// The agents whose call runs now.
        calling: Vec<String>,
    },
    Closed,
}

impl Talk {
    /// Take an event of the engine. The caller holds the lock of the copies, so this only notes.
    pub(crate) fn take(&mut self, event: &Event) -> Option<Heard> {
        match event {
            Event::Called { ask, ok, value, .. } => {
                if let Some(call) = self.calls.remove(ask) {
                    let result = match (ok, value) {
                        (true, value) => Ok(value.clone()),
                        (false, Value::String(error)) => Err(error.clone()),
                        (false, other) => Err(other.to_string()),
                    };
                    let during = call.during;
                    let _ = call.answer.send(Answer { result, during });
                }
            }
            Event::Emitted { event, data, .. } => {
                self.keep(event, data);
                for call in self.calls.values_mut() {
                    if !call.during.contains(event) {
                        call.during.push(event.clone());
                    }
                }
                return Some(Heard::Sent {
                    event: event.clone(),
                    data: data.clone(),
                    calling: self.calls.values().map(|c| c.agent.clone()).collect(),
                });
            }
            _ => {}
        }
        None
    }

    fn keep(&mut self, event: &str, data: &Value) {
        let size = event.len() + data.to_string().len();
        self.bytes += size;
        self.events.push_back(Happened {
            event: event.into(),
            data: data.clone(),
            at: Utc::now(),
            size,
        });
        while self.events.len() > EVENTS_KEPT || (self.bytes > BYTES_KEPT && self.events.len() > 1)
        {
            let Some(old) = self.events.pop_front() else {
                break;
            };
            self.bytes -= old.size;
            self.gone += 1;
        }
    }

    /// Drop the events that are here. The numbers go on.
    pub(crate) fn forget(&mut self) {
        self.gone += self.events.len() as u64;
        self.events.clear();
        self.bytes = 0;
    }

    /// The number of the next event.
    pub fn next(&self) -> u64 {
        self.gone + self.events.len() as u64
    }

    /// The events from this number on, the oldest first, each with its number.
    pub fn since(&self, from: u64) -> impl Iterator<Item = (u64, &Happened)> {
        let numbered = (self.gone..).zip(&self.events);
        numbered.filter(move |(n, _)| *n >= from)
    }
}

impl Live {
    /// The same space for the subscriptions. `None` when its window is gone.
    fn at(&self, instance: u64) -> Option<At> {
        Some((self.window.as_ref()?.0, instance))
    }
}

impl Spaces {
    /// Call a function of a running space and wait for its answer.
    pub fn call(
        &self,
        place: &Place,
        path: &str,
        (agent, name): (&str, &str),
        function: &str,
        args: Value,
        wait: Duration,
    ) -> Result<Answer, String> {
        let ask = self.ticket();
        let (answer, answered) = flume::bounded(1);
        let sent = self.with_live(place, path, |instance, live, client| {
            if let Some(why) = live.refuses() {
                return Err(why);
            }
            if !live.mirror.ready {
                return Err("still loading".into());
            }
            let known = &live.mirror.channel.functions;
            let names: Vec<&str> = known.iter().map(|f| f.name.as_str()).collect();
            if names.is_empty() {
                return Err("The space has no functions for agents.".into());
            }
            if !names.contains(&function) {
                return Err(format!(
                    "The space has no function `{function}`. Its functions: {}.",
                    names.join(", ")
                ));
            }
            let calling = Calling {
                agent: agent.into(),
                during: Vec::new(),
                answer,
            };
            live.talk.calls.insert(ask, calling);
            let _ = client.send(Request::Call {
                instance,
                ask,
                function: function.into(),
                args,
                agent: name.into(),
            });
            Ok(())
        });
        sent.ok_or(NOT_RUNNING)??;
        answered.recv_timeout(wait).map_err(|e| {
            self.gave_up(place, path, e, wait, "the function", |live| {
                live.talk.calls.remove(&ask);
            })
        })
    }

    /// The conversation of this agent, when it can get a text between two turns.
    pub fn conversation(&self, place: &Place, key: &str) -> Result<Option<AgentId>, String> {
        self.shared.ask(|answer| SpacesAsk::Conversation {
            project: place.root,
            key: key.into(),
            answer,
        })
    }

    /// Subscribe an agent to events of a running space. The answer is the cursor for the next one.
    pub fn subscribe(
        &self,
        place: &Place,
        path: &str,
        agent: &str,
        events: Vec<String>,
        format: crate::mcp::format::Format,
        push: Option<(AgentId, ProjectId)>,
    ) -> Result<String, String> {
        // Under the lock of the copies, so the end of the space comes before this or after it.
        let done = self.with_live(place, path, |instance, live, _| {
            let known = &live.mirror.channel.events;
            if known.is_empty() {
                return Err("The space has no events for agents.".to_string());
            }
            if let Some(odd) = events.iter().find(|e| known.iter().all(|k| k.name != **e)) {
                let names: Vec<&str> = known.iter().map(|k| k.name.as_str()).collect();
                return Err(format!(
                    "The space has no event `{odd}`. Its events: {}.",
                    names.join(", ")
                ));
            }
            let new = Subscription {
                at: live.at(instance).ok_or(NOT_RUNNING)?,
                agent: agent.into(),
                path: live.path.clone(),
                events,
                format,
                push,
            };
            self.shared.listeners.add(new, Instant::now())?;
            Ok(format!("{}:{}", live.run, live.talk.next()))
        });
        done.ok_or(NOT_RUNNING)?
    }

    /// `false` when the agent had no subscription there.
    pub fn unsubscribe(&self, place: &Place, path: &str, agent: &str) -> Result<bool, String> {
        let at = self.with_live(place, path, |instance, live, _| live.at(instance));
        let at = at.flatten().ok_or(NOT_RUNNING)?;
        let was = self.shared.listeners.remove(at, agent);
        if let Ok(agent) = agent.parse() {
            let path = path.into();
            self.shared.tell(SpacesAsk::DropEvents { agent, path });
        }
        Ok(was)
    }

    pub fn subscription(&self, place: &Place, path: &str, agent: &str) -> Option<Subscription> {
        let at = self.with_live(place, path, |instance, live, _| live.at(instance))??;
        self.shared.listeners.of(at, agent)
    }

    /// The agent ended, and its subscriptions with it. `key` is `AgentFacts::key`.
    pub(crate) fn agent_gone(&self, key: &str) {
        self.shared.listeners.agent_gone(key);
    }

    /// This conversation waits for events of a space.
    pub(crate) fn waits_for_events(&self, agent: AgentId) -> bool {
        self.shared.listeners.waits(agent)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn emitted(event: &str, data: Value) -> Event {
        Event::Emitted {
            instance: 1,
            event: event.into(),
            data,
        }
    }

    #[test]
    fn a_space_keeps_the_newest_events() {
        let mut talk = Talk::default();
        for n in 0..EVENTS_KEPT + 5 {
            talk.take(&emitted("tick", json!(n)));
        }
        assert_eq!((talk.gone, talk.next()), (5, 205));
        let since: Vec<_> = talk.since(203).map(|(n, e)| (n, e.data.clone())).collect();
        assert_eq!(since, [(203, json!(203)), (204, json!(204))]);
        assert_eq!(talk.since(0).next().unwrap().0, 5);

        for _ in 0..40 {
            talk.take(&emitted("big", json!("x".repeat(60_000))));
        }
        assert!(talk.bytes <= BYTES_KEPT && talk.events.len() < 40);
        talk.take(&emitted("huge", json!("x".repeat(2 << 20))));
        assert_eq!(talk.events.len(), 1, "the newest one stays");
    }

    #[test]
    fn an_answer_says_what_came_during_the_call() {
        let mut talk = Talk::default();
        let (answer, answered) = flume::bounded(1);
        let calling = Calling {
            agent: "ada".into(),
            during: Vec::new(),
            answer,
        };
        talk.calls.insert(4, calling);
        for _ in 0..2 {
            let heard = talk.take(&emitted("saved", json!(1)));
            let Some(Heard::Sent { calling, .. }) = heard else {
                panic!("an event");
            };
            assert_eq!(calling, ["ada"]);
        }
        let called = Event::Called {
            instance: 1,
            ask: 4,
            ok: false,
            value: json!("Error: no"),
        };
        assert!(talk.take(&called).is_none());
        let answer = answered.try_recv().unwrap();
        assert_eq!(answer.result, Err("Error: no".into()));
        assert_eq!(answer.during, ["saved"]);
        let Some(Heard::Sent { calling, .. }) = talk.take(&emitted("saved", json!(1))) else {
            panic!("an event");
        };
        assert!(calling.is_empty());
    }
}
