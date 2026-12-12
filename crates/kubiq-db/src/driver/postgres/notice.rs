//! The server notices of one statement (`NOTICE`, `INFO`, `WARNING`), as they arrive.
//!
//! `sqlx-postgres` 0.9 has no notice handler. Its stream reader turns each `NoticeResponse` into
//! a `tracing` event with the target `sqlx::postgres::notice`, at a level that follows the
//! severity, and drops it. [`capture`] makes a subscriber of its own the thread's default for the
//! length of one call. The statement runs on this thread (the runtime is current-thread), so
//! every notice it causes reaches that subscriber. The subscriber hands each one to the sink, and
//! forwards every other event and span to the subscriber that was the default before, so the
//! host's own log loses nothing.
//!
//! Severity from the level: `ERROR`, `WARNING`, `NOTICE` and `DEBUG` map one to one. `INFO` and
//! `LOG` share the lowest level, and are both told as `INFO`.

use tracing::dispatcher::{self, Dispatch};
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::subscriber::{Interest, Subscriber};
use tracing::{Event, Level, Metadata};

use super::super::NoticeSink;
use crate::pg::maintenance::PgNotice;

const TARGET: &str = "sqlx::postgres::notice";

/// Run `body` with this thread's notices going to `sink`.
pub(super) fn capture<T>(sink: NoticeSink, body: impl FnOnce() -> T) -> T {
    let inner = dispatcher::get_default(Dispatch::clone);
    let capture = Dispatch::new(Capture { inner, sink });
    dispatcher::with_default(&capture, body)
}

struct Capture {
    inner: Dispatch,
    sink: NoticeSink,
}

fn is_notice(meta: &Metadata<'_>) -> bool {
    meta.target() == TARGET
}

fn severity(level: &Level) -> &'static str {
    match *level {
        Level::ERROR => "ERROR",
        Level::WARN => "WARNING",
        Level::INFO => "NOTICE",
        Level::DEBUG => "DEBUG",
        Level::TRACE => "INFO",
    }
}

#[derive(Default)]
struct Message(String);

impl Visit for Message {
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "message" {
            self.0 = value.to_string();
        }
    }

    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" && self.0.is_empty() {
            self.0 = format!("{value:?}");
        }
    }
}

impl Subscriber for Capture {
    fn register_callsite(&self, meta: &'static Metadata<'static>) -> Interest {
        if is_notice(meta) {
            Interest::always()
        } else {
            self.inner.register_callsite(meta)
        }
    }

    fn enabled(&self, meta: &Metadata<'_>) -> bool {
        is_notice(meta) || self.inner.enabled(meta)
    }

    fn new_span(&self, span: &Attributes<'_>) -> Id {
        self.inner.new_span(span)
    }

    fn record(&self, span: &Id, values: &Record<'_>) {
        self.inner.record(span, values)
    }

    fn record_follows_from(&self, span: &Id, follows: &Id) {
        self.inner.record_follows_from(span, follows)
    }

    fn event(&self, event: &Event<'_>) {
        let meta = event.metadata();
        if !is_notice(meta) {
            if self.inner.enabled(meta) {
                self.inner.event(event);
            }
            return;
        }
        let mut message = Message::default();
        event.record(&mut message);
        (self.sink)(PgNotice {
            severity: severity(meta.level()).to_string(),
            message: message.0,
        });
    }

    fn enter(&self, span: &Id) {
        self.inner.enter(span)
    }

    fn exit(&self, span: &Id) {
        self.inner.exit(span)
    }

    fn clone_span(&self, id: &Id) -> Id {
        self.inner.clone_span(id)
    }

    fn try_close(&self, id: Id) -> bool {
        self.inner.try_close(id)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;

    /// What `sqlx-postgres` does with a notice, done here: the capture hands it to the sink with
    /// its severity, and nothing else.
    #[test]
    fn a_notice_event_reaches_the_sink() {
        let got = Arc::new(Mutex::new(Vec::new()));
        let into = got.clone();
        let sink: NoticeSink = Arc::new(move |n: PgNotice| into.lock().unwrap().push(n.line()));
        capture(sink, || {
            tracing::event!(target: "sqlx::postgres::notice", Level::TRACE, message = "vacuuming \"shop.public.t\"");
            tracing::event!(target: "sqlx::postgres::notice", Level::WARN, message = "skipping \"t\"");
            tracing::event!(target: "kubiq", Level::INFO, message = "not a notice");
        });
        tracing::event!(target: "sqlx::postgres::notice", Level::TRACE, message = "after");
        assert_eq!(
            *got.lock().unwrap(),
            ["INFO: vacuuming \"shop.public.t\"", "WARNING: skipping \"t\""]
        );
    }
}
