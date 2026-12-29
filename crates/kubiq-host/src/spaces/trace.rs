//! The last messages between the interface and the script of a running space, for
//! `space_devtools`.
//!
//! The Messages tab of the window has a list of its own. This one is in the host, so an agent reads
//! it without a question to the window. It leaves out more than the tab does, because an agent reads
//! it: what the user selected, answered, typed into a page or copied has its kind and its size
//! alone.

use std::collections::VecDeque;
use std::time::Instant;

use kubiq_proto::spaces::{Event, Request};
use serde::Serialize;
use serde_json::{Value, json};

/// How many messages a space keeps, and how many bytes of text they have together.
const ROWS: usize = 200;
const BYTES: usize = 256 << 10;
/// The longest text of one message.
const BODY: usize = 2 << 10;
/// A message up to this size is read whole, for its subject.
const START: usize = 32 << 10;

pub struct Row {
    /// Its number since the space opened.
    n: u64,
    /// From the interface to the script.
    out: bool,
    /// Milliseconds since the space opened.
    at: u64,
    kind: String,
    subject: String,
    size: usize,
    body: String,
    /// The next one of the same kind takes its place.
    moves: bool,
}

impl Row {
    fn json(&self) -> Value {
        json!({
            "n": self.n,
            "to": if self.out { "script" } else { "interface" },
            "at": self.at,
            "kind": self.kind,
            "subject": self.subject,
            "size": self.size,
            "body": self.body,
        })
    }
}

pub struct Trace {
    rows: VecDeque<Row>,
    bytes: usize,
    next: u64,
    began: Instant,
}

impl Default for Trace {
    fn default() -> Trace {
        Trace {
            rows: VecDeque::new(),
            bytes: 0,
            next: 0,
            began: Instant::now(),
        }
    }
}

/// The start of a message as JSON, and its whole size. The rest is counted and not kept.
#[derive(Default)]
struct Written {
    start: Vec<u8>,
    size: usize,
}

impl std::io::Write for Written {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let room = START.saturating_sub(self.start.len());
        self.start
            .extend_from_slice(&bytes[..bytes.len().min(room)]);
        self.size += bytes.len();
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// What the window sent and the copy keeps, without what an agent must not read. `None` when it is
/// no message to the script, or when it is an agent that asks.
pub fn request(request: &Request) -> Option<Request> {
    Some(match request {
        Request::Open { .. }
        | Request::Rules
        | Request::Theme { .. }
        | Request::Work { .. }
        | Request::CancelWork { .. }
        | Request::Inspect { .. }
        | Request::Look { .. }
        | Request::Watch { .. }
        | Request::Call { .. } => return None,
        // The copy needs only that the dialog closed. A path and a secret stay out of it.
        Request::Picked { instance, pick, .. } => Request::Picked {
            instance: *instance,
            pick: *pick,
            chosen: Default::default(),
            remember: false,
            setup: None,
        },
        other => other.clone(),
    })
}

impl Trace {
    /// `by_user` is for what a person did in the window. Its body stays out, because it can hold what the
    /// person typed or selected.
    pub fn sent(&mut self, request: &Request, by_user: bool) {
        let typed = by_user
            && matches!(
                request,
                Request::Input { .. }
                    | Request::Action { .. }
                    | Request::Nsh { .. }
                    | Request::Canvas { .. }
            );
        let hidden = matches!(
            request,
            Request::Consent { .. }
                | Request::Answer { .. }
                | Request::Picked { .. }
                | Request::Unpick { .. }
                | Request::HtmlInput { .. }
        );
        self.add(true, request, hidden, typed);
    }

    pub fn came(&mut self, event: &Event) {
        // The console and the numbers have tools of their own. An answer is for the agent that asked.
        if matches!(
            event,
            Event::Console { .. }
                | Event::Stats { .. }
                | Event::Inspect { .. }
                | Event::HtmlFrame { .. }
                | Event::Evaluated { .. }
                | Event::Channel { .. }
                | Event::Called { .. }
                | Event::Emitted { .. }
                | Event::Work { .. }
                | Event::WorkProgress { .. }
        ) {
            return;
        }
        let hidden = matches!(
            event,
            Event::Consent { .. }
                | Event::Pick { .. }
                | Event::Clipboard { .. }
                | Event::Nsh { .. }
        );
        self.add(false, event, hidden, false);
    }

    fn add(&mut self, out: bool, message: &impl Serialize, hidden: bool, typed: bool) {
        let mut written = Written::default();
        // A write into memory does not fail, and what does not serialize has no size.
        let _ = serde_json::to_writer(&mut written, message);
        let text = String::from_utf8_lossy(&written.start);
        let whole: Value = serde_json::from_str(&text).unwrap_or_default();
        // The first field of each message is its kind.
        let field = |name: &str| {
            let after = text.split_once(&format!("\"{name}\":\""));
            let value = after.and_then(|(_, rest)| rest.split('"').next());
            value.unwrap_or_default().to_string()
        };
        let known = ["/surface", "/id", "/path", "/reason", "/text"];
        let subject = match (hidden, whole.is_null()) {
            (true, _) => String::new(),
            (_, true) => field("surface"),
            _ => {
                let mut found = known.iter().filter_map(|at| whole.pointer(at)?.as_str());
                kubiq_spaces::runtime::cut(found.next().unwrap_or_default(), 200)
            }
        };
        let kind = field("t");
        // A pan and a pointer are one message a frame. The last one says it all.
        let pans = whole.pointer("/event/type").is_some_and(|t| t == "view");
        let row = Row {
            n: self.next,
            out,
            at: self.began.elapsed().as_millis() as u64,
            moves: pans || kind == "htmlInput" || kind == "htmlSize",
            kind,
            subject,
            size: written.size,
            body: match hidden || typed {
                true => String::new(),
                false => kubiq_spaces::runtime::cut(&text, BODY),
            },
        };
        if row.moves
            && self
                .rows
                .back()
                .is_some_and(|b| b.moves && b.kind == row.kind)
        {
            self.pop(true);
        }
        self.next += 1;
        self.bytes += row.body.len();
        self.rows.push_back(row);
        while self.rows.len() > ROWS || self.bytes > BYTES {
            self.pop(false);
        }
    }

    fn pop(&mut self, last: bool) {
        let row = match last {
            true => self.rows.pop_back(),
            false => self.rows.pop_front(),
        };
        self.bytes -= row.map_or(0, |row| row.body.len());
    }

    /// The messages from the number `after`, the oldest first, or the newest ones without it. The
    /// answer has the number of the next message, and how many wait or were left out.
    pub fn since(&self, after: Option<u64>, limit: usize, room: usize) -> (Vec<Value>, u64, usize) {
        let from = after.unwrap_or(0);
        let all: Vec<&Row> = self.rows.iter().filter(|r| r.n >= from).collect();
        let mut left = room;
        let mut fits = |row: &&Row| {
            let size = row.body.len() + 200;
            let fits = size <= left;
            left = left.saturating_sub(size);
            fits
        };
        let taken: Vec<&Row> = match after {
            Some(_) => {
                let rows = all.iter().copied().take(limit);
                rows.take_while(&mut fits).collect()
            }
            None => {
                let rows = all.iter().rev().copied().take(limit);
                let mut rows: Vec<_> = rows.take_while(&mut fits).collect();
                rows.reverse();
                rows
            }
        };
        let rest = all.len() - taken.len();
        let next = match (after, taken.last()) {
            (Some(_), Some(row)) if rest > 0 => row.n + 1,
            _ => self.next,
        };
        (taken.into_iter().map(Row::json).collect(), next, rest)
    }

    pub fn count(&self) -> u64 {
        self.next
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn toast(text: String) -> Event {
        serde_json::from_value(json!({
            "t": "toast", "instance": 1, "tone": "info", "text": text,
        }))
        .unwrap()
    }

    #[test]
    fn a_ring_has_an_end_and_a_cursor() {
        let mut trace = Trace::default();
        for i in 0..ROWS + 10 {
            trace.came(&toast(format!("{i}")));
        }
        let (rows, next, rest) = trace.since(None, 5, 60_000);
        assert_eq!((rows.len(), next, rest), (5, 210, 195));
        assert_eq!(rows[4]["subject"], "209");
        let (rows, next, rest) = trace.since(Some(200), 4, 60_000);
        assert_eq!((rows.len(), next, rest), (4, 204, 6));
        assert_eq!(trace.since(Some(210), 4, 60_000), (vec![], 210, 0));

        for _ in 0..ROWS {
            trace.came(&toast("x".repeat(100_000)));
        }
        assert!(trace.bytes <= BYTES);
        let (rows, ..) = trace.since(None, 1, 60_000);
        assert!(rows[0]["size"].as_u64().unwrap() > 100_000);
        assert!(rows[0]["body"].as_str().unwrap().len() < BODY + 20);
    }

    #[test]
    fn what_the_user_answered_stays_out() {
        let mut trace = Trace::default();
        for one in [
            json!({"t": "answer", "instance": 1, "dialog": 1, "value": "pass word"}),
            json!({"t": "picked", "instance": 1, "pick": 1, "chosen": ["pass word"]}),
            json!({"t": "unpick", "instance": 1, "key": "pass word"}),
        ] {
            let read: Request = serde_json::from_value(one).unwrap();
            trace.sent(&request(&read).unwrap(), true);
        }
        trace.came(&Event::Clipboard {
            instance: 1,
            text: "pass word".into(),
        });
        let (rows, ..) = trace.since(None, 10, 60_000);
        assert_eq!(rows.len(), 4);
        assert!(!json!(rows).to_string().contains("pass word"), "{rows:?}");
    }

    /// What an agent does itself has its body, and what the user does has the place alone.
    #[test]
    fn what_the_user_typed_stays_out() {
        let mut trace = Trace::default();
        let input: Request = serde_json::from_value(json!({
            "t": "input", "instance": 1, "surface": "form", "pointer": "/key", "value": "pass word",
        }))
        .unwrap();
        trace.sent(&input, true);
        let (rows, ..) = trace.since(None, 10, 60_000);
        assert_eq!(rows[0]["subject"], "form");
        assert!(!json!(rows).to_string().contains("pass word"), "{rows:?}");
        trace.sent(&input, false);
        let (rows, ..) = trace.since(None, 10, 60_000);
        assert!(json!(rows).to_string().contains("pass word"), "{rows:?}");
    }

    #[test]
    fn a_pan_is_one_message() {
        let mut trace = Trace::default();
        for x in 0..5 {
            let pan = json!({"t": "canvas", "instance": 1, "surface": "c", "event": {"type": "view", "x": x, "y": 0, "zoom": 1, "w": 1, "h": 1}});
            trace.sent(&serde_json::from_value(pan).unwrap(), true);
        }
        assert_eq!(trace.since(None, 10, 60_000).0.len(), 1);
    }
}
