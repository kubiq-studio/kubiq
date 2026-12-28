//! The tools of `kubiq-spaces` for a **running** space: its functions and its events (`D339`).
//!
//! The servers of an agent are fixed when it starts, and a space can start later. So four tools
//! reach the functions and events of each running space, and no space has a server of its own.
//!
//! They reach also a package and an example. The author exposes a function, and the user allows it
//! on the card (`[permissions.channel]`). The engine has nothing in the channel without that.

use std::time::{Duration, Instant};

use kubiq_spaces::proto::Channel;
use serde_json::{Map, Value, json};

use super::format::Format;
use super::registry::AgentFacts;
use super::spaces::{ANSWER, cursor, find, need, text, word};
use crate::spaces::listen::{Subscription, cut};
use crate::spaces::talk::Happened;
use crate::spaces::{Live, NOT_RUNNING, Place, Spaces};

/// The longest arguments of one call, as text and as JSON.
const ARGS: usize = 256 << 10;
/// How long a function has for its answer, in seconds: the usual time, and the most.
const CALL: u64 = 30;
const LONGEST_CALL: u64 = 120;
/// How long `space_events` waits at most, in seconds. The client of an agent has a limit too.
const LONGEST_WAIT: u64 = 25;
const LOOK_EVERY: Duration = Duration::from_millis(50);

/// `None` for a tool of the other half of the server.
pub fn call(
    spaces: &Spaces,
    place: &Place,
    tool: &str,
    args: &Value,
    facts: &AgentFacts,
) -> Option<Result<Value, String>> {
    Some(match tool {
        "space_functions" => functions(spaces, place, args, facts),
        "space_call" => run(spaces, place, args, facts),
        "space_subscribe" => subscribe(spaces, place, args, facts),
        "space_events" => events(spaces, place, args, facts),
        _ => return None,
    })
}

/// The format under `key`. `text` is one only for the arguments of a call.
fn format(args: &Value, key: &str, usual: Format, texts: bool) -> Result<Format, String> {
    let Some(name) = text(args, key) else {
        return Ok(usual);
    };
    let found = Format::named(name).filter(|f| texts || *f != Format::Text);
    found.ok_or_else(|| {
        let more = if texts { ", or text" } else { "" };
        format!("`{key}` is toon, yaml, json or toml{more}. It is not `{name}`.")
    })
}

/// The answer in the format that the agent selected. The server writes TOON by itself.
fn answer(value: Value, format: Format) -> Value {
    match format {
        Format::Toon => value,
        other => other.write(&value).into(),
    }
}

/// The path of the space that `given` names: the path, the id or the name of one that runs, or what
/// [`find`] knows for the other tools. The author writes the id and the name, so a space that has
/// the name of another one does not take its place.
fn reach(spaces: &Spaces, place: &Place, given: &str) -> Result<String, String> {
    let running = spaces.each_live(place, |l| (l.path.clone(), l.id.clone(), l.name.clone()));
    if running.iter().any(|(path, ..)| path == given) {
        return Ok(given.into());
    }
    let paths = |same: &dyn Fn(&str, &str) -> bool| {
        let found = running.iter().filter(|(_, id, name)| same(id, name));
        let mut paths: Vec<String> = found.map(|(path, ..)| path.clone()).collect();
        paths.sort();
        paths.dedup();
        paths
    };
    let mut found = paths(&|id, _| id == given);
    if found.is_empty() {
        found = paths(&|_, name| !name.is_empty() && name.eq_ignore_ascii_case(given));
    }
    if let Ok(own) = find(spaces, place, given)
        && !found.contains(&own.path)
    {
        found.push(own.path);
    }
    match found.len() {
        0 => Err(format!(
            "No running space has this path, id or name: `{given}`. space_functions has the running spaces."
        )),
        1 => Ok(found.remove(0)),
        _ => Err(format!(
            "More than one space has this name: `{given}`. Give one of the paths: {}.",
            found.join(", ")
        )),
    }
}

/// The names of what a space has, each with what it is for.
fn names(channel: &Channel) -> (Vec<Value>, Vec<Value>) {
    let row = |name: &str, about: &str| json!({ "name": name, "about": about });
    let functions = channel.functions.iter().map(|f| row(&f.name, &f.about));
    let events = channel.events.iter().map(|e| row(&e.name, &e.about));
    (functions.collect(), events.collect())
}

fn functions(
    spaces: &Spaces,
    place: &Place,
    args: &Value,
    facts: &AgentFacts,
) -> Result<Value, String> {
    let to = format(args, "format", Format::Toon, false)?;
    let Some(given) = text(args, "path") else {
        let rows = spaces.each_live(place, |live| {
            let (functions, events) = names(&live.mirror.channel);
            let some = !live.mirror.channel.is_empty();
            some.then(|| {
                json!({
                    "path": live.path,
                    "name": live.name,
                    "functions": functions,
                    "events": events,
                })
            })
        });
        let rows: Vec<Value> = rows.into_iter().flatten().collect();
        return Ok(answer(json!({ "spaces": rows }), to));
    };
    let path = reach(spaces, place, given)?;
    let held = spaces.subscription(place, &path, &facts.key);
    let found = spaces.with_live(place, &path, |_, live, _| {
        json!({
            "path": live.path,
            "id": live.id,
            "name": live.name,
            "status": word(live, true),
            "functions": live.mirror.channel.functions,
            "events": live.mirror.channel.events,
            "subscription": held.as_ref().map(|s| told(s, &live.mirror.channel)),
            "cursor": format!("{}:{}", live.run, live.talk.next()),
        })
    });
    found.map(|v| answer(v, to)).ok_or(NOT_RUNNING.into())
}

/// A subscription, as an answer says it.
fn told(held: &Subscription, channel: &Channel) -> Value {
    let all = || channel.events.iter().map(|e| e.name.clone()).collect();
    let events: Vec<String> = match held.events.is_empty() {
        true => all(),
        false => held.events.clone(),
    };
    json!({
        "events": events,
        "format": held.format.name(),
        "delivery": if held.push.is_some() { "push" } else { "poll" },
    })
}

/// The value of `args`: as it is, or read from a text.
fn arguments(args: &Value) -> Result<Value, String> {
    let from = format(args, "format", Format::Yaml, true)?;
    let too_long = || format!("`args` is longer than {} KiB.", ARGS >> 10);
    let value = match &args["args"] {
        Value::String(text) if text.len() > ARGS => return Err(too_long()),
        Value::String(text) => from.parse(text).map_err(|e| format!("`args`: {e}"))?,
        other => other.clone(),
    };
    // Aliases of YAML can make a short text large.
    match value.to_string().len() > ARGS {
        true => Err(too_long()),
        false => Ok(value),
    }
}

fn run(spaces: &Spaces, place: &Place, args: &Value, facts: &AgentFacts) -> Result<Value, String> {
    let function = need(args, "function")?;
    let to = format(args, "answer", Format::Toon, false)?;
    let value = arguments(args)?;
    let wait = args["timeout"].as_u64().unwrap_or(CALL);
    let wait = Duration::from_secs(wait.clamp(1, LONGEST_CALL));
    let path = reach(spaces, place, need(args, "path")?)?;
    let name = match facts.name.is_empty() {
        true => &facts.harness,
        false => &facts.name,
    };
    let done = spaces.call(place, &path, (&facts.key, name), function, value, wait)?;
    let held = spaces.subscription(place, &path, &facts.key);
    let missed: Vec<&str> = match held.filter(|s| s.push.is_some()) {
        Some(held) => {
            let all = done.during.iter().filter(|e| held.has(e));
            all.map(String::as_str).collect()
        }
        None => Vec::new(),
    };
    let failed = done.result.is_err();
    let mut text = match done.result {
        Ok(value) => to.show(&value).1,
        Err(error) => format!("The function failed. {error}"),
    };
    let whole = text.len();
    if cut(&mut text, ANSWER) {
        text.push_str(&format!(
            "\n\u{2026} cut: {whole} bytes in all. Ask the function for less."
        ));
    }
    if !missed.is_empty() {
        text.push_str(&format!(
            "\n\n[Kubiq: these events came during the call and are not sent to this agent: {}. space_events has them.]",
            missed.join(", ")
        ));
    }
    match failed {
        true => Err(text),
        false => Ok(text.into()),
    }
}

fn wanted(args: &Value) -> Result<Vec<String>, String> {
    let bad = "`events` is a list of names";
    match &args["events"] {
        Value::Null => Ok(Vec::new()),
        Value::Array(list) => {
            let names = list.iter().map(|e| e.as_str().map(str::to_string));
            names.collect::<Option<_>>().ok_or(bad.into())
        }
        _ => Err(bad.into()),
    }
}

fn subscribe(
    spaces: &Spaces,
    place: &Place,
    args: &Value,
    facts: &AgentFacts,
) -> Result<Value, String> {
    let to = format(args, "format", Format::Toon, false)?;
    let events = wanted(args)?;
    let path = reach(spaces, place, need(args, "path")?)?;
    if args["on"] == false {
        let was = spaces.unsubscribe(place, &path, &facts.key)?;
        return Ok(json!({ "path": path, "subscribed": false, "was_subscribed": was }));
    }
    let push = spaces.conversation(place, &facts.key)?;
    let push = push.map(|agent| (agent, place.root));
    let next = match push {
        Some(_) => {
            "Kubiq sends each event to this conversation between two turns. End the turn to get them."
        }
        None => {
            "Kubiq cannot send a text to this agent. Read the events with space_events, and give this cursor as `after`."
        }
    };
    let cursor = spaces.subscribe(place, &path, &facts.key, events, to, push)?;
    let held = spaces.subscription(place, &path, &facts.key);
    let held = held.ok_or(NOT_RUNNING)?;
    let said = spaces.with_live(place, &path, |_, live, _| told(&held, &live.mirror.channel));
    let mut said = said.ok_or(NOT_RUNNING)?;
    said["path"] = path.into();
    said["subscribed"] = true.into();
    said["cursor"] = cursor.into();
    said["next"] = next.into();
    Ok(said)
}

fn events(
    spaces: &Spaces,
    place: &Place,
    args: &Value,
    facts: &AgentFacts,
) -> Result<Value, String> {
    let after = cursor(args)?;
    let mut only = wanted(args)?;
    let wait = args["wait"].as_u64().unwrap_or(0).min(LONGEST_WAIT);
    let path = reach(spaces, place, need(args, "path")?)?;
    let held = spaces.subscription(place, &path, &facts.key);
    let usual = held.as_ref().map_or(Format::Toon, |s| s.format);
    let to = format(args, "format", usual, false)?;
    if let Some(held) = held
        && only.is_empty()
    {
        only = held.events;
    }
    let end = Instant::now() + Duration::from_secs(wait);
    loop {
        let read = spaces.with_live(place, &path, |_, live, _| happened(live, after, &only));
        let (some, value) = read.ok_or(NOT_RUNNING)?;
        if some || Instant::now() >= end {
            return Ok(answer(value, to));
        }
        std::thread::sleep(LOOK_EVERY);
    }
}

/// The events after a cursor, the oldest first, and whether there is one.
fn happened(live: &Live, after: Option<(u64, u64)>, only: &[String]) -> (bool, Value) {
    let id = live.run;
    let (talk, end) = (&live.talk, live.talk.next());
    // The space was opened again, so the cursor says nothing about these events.
    let from = match after {
        Some((of, n)) if of == id => n.min(end),
        _ => 0,
    };
    let is = |e: &Happened| only.is_empty() || only.contains(&e.event);
    let mut left = talk.since(from).filter(|(_, e)| is(e)).peekable();
    let (mut rows, mut room, mut next) = (Vec::new(), ANSWER, end);
    while let Some((n, one)) = left.peek() {
        let row = row(*n, one);
        let size = row.to_string().len();
        if size > room && !rows.is_empty() {
            next = *n;
            break;
        }
        room = room.saturating_sub(size);
        rows.push(row);
        left.next();
    }
    let value = json!({
        "status": word(live, true),
        "cursor": format!("{id}:{next}"),
        "dropped": talk.gone.saturating_sub(from),
        "more": left.count(),
        "opened_again": after.is_some_and(|(of, _)| of != id),
        "events": rows,
    });
    (value["events"][0].is_object(), value)
}

fn row(n: u64, one: &Happened) -> Value {
    let mut row = Map::new();
    row.insert("n".into(), n.into());
    row.insert("at".into(), one.at.format("%H:%M:%SZ").to_string().into());
    row.insert("event".into(), one.event.clone().into());
    let mut text = one.data.to_string();
    let data = match cut(&mut text, ANSWER / 2) {
        true => format!("{text}\u{2026} cut").into(),
        false => one.data.clone(),
    };
    row.insert("data".into(), data);
    row.into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use kubiq_spaces::proto::Event;

    #[test]
    fn arguments_come_as_a_value_or_as_a_text() {
        let read = |args: Value| arguments(&args);
        assert_eq!(read(json!({})).unwrap(), Value::Null);
        assert_eq!(
            read(json!({ "args": { "a": 1 } })).unwrap(),
            json!({ "a": 1 })
        );
        assert_eq!(read(json!({ "args": "a: 1" })).unwrap(), json!({ "a": 1 }));
        let toml = json!({ "args": "a = 1", "format": "toml" });
        assert_eq!(read(toml).unwrap(), json!({ "a": 1 }));
        let text = json!({ "args": "a: 1", "format": "text" });
        assert_eq!(read(text).unwrap(), json!("a: 1"));
        let error = read(json!({ "args": "a: [", "format": "yaml" })).unwrap_err();
        assert!(
            error.contains("`args`") && error.contains("yaml"),
            "{error}"
        );
        assert!(read(json!({ "args": "", "format": "xml" })).is_err());
        assert!(read(json!({ "args": "x".repeat(ARGS + 1) })).is_err());
        assert!(read(json!({ "args": { "x": "x".repeat(ARGS) } })).is_err());
    }

    #[test]
    fn events_come_in_parts_and_none_twice() {
        let mut live = Live::default();
        live.run = 7;
        for n in 0..5 {
            let event = if n == 1 { "moved" } else { "saved" };
            live.talk.take(&Event::Emitted {
                instance: 7,
                event: event.into(),
                data: json!(n.to_string().repeat(25_000)),
            });
        }
        let first = |v: &Value| v["events"][0]["n"].clone();
        let (some, one) = happened(&live, None, &[]);
        assert!(some);
        assert_eq!((&one["cursor"], &one["more"]), (&json!("7:2"), &json!(3)));
        let (_, two) = happened(&live, Some((7, 2)), &[]);
        assert_eq!((first(&two), &two["cursor"]), (json!(2), &json!("7:4")));
        let (_, last) = happened(&live, Some((7, 4)), &[]);
        assert_eq!((first(&last), &last["cursor"]), (json!(4), &json!("7:5")));
        let (some, none) = happened(&live, Some((7, 5)), &[]);
        assert!(!some && none["cursor"] == "7:5");

        let (_, moved) = happened(&live, None, &["moved".into()]);
        assert_eq!((first(&moved), &moved["more"]), (json!(1), &json!(0)));
        assert_eq!(moved["cursor"], "7:5");
        let (_, again) = happened(&live, Some((6, 90)), &[]);
        assert_eq!(
            (first(&again), &again["opened_again"]),
            (json!(0), &json!(true))
        );
    }
}
