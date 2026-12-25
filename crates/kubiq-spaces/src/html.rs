//! The seam for HTML surfaces. The runtime talks to a page only through `HtmlHost`.
//!
//! An implementation serves the pages of a space on its own origin and carries the bridge. It
//! sends what a page says through the `HtmlSink` it was given, and the host routes that to the
//! script's `on` and `expose`. `StubHtml` serves nothing: it gives each surface a URL and keeps
//! what the script sent, which is enough for a headless run. `origin::Origin` serves pages for a
//! web view, and `frames::Frames` lets a headless browser draw what the origin serves.
//!
//! A page belongs to one **generation**, one loaded runtime of the instance. A reload builds the
//! next runtime while the old one runs, so both can hold a page with one surface id.

pub mod blank;
#[cfg(unix)]
mod cdp;
#[cfg(unix)]
pub mod frames;
#[cfg(unix)]
mod meter;
pub mod origin;
pub use crate::html_stats as stats;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use serde_json::Value;

use crate::api::Line;
use crate::bundle::Bundle;
use crate::manifest::{Lib, Web};
use crate::proto::{Event, HtmlInput, InstanceId};
use stats::HtmlStats;

/// How HTML surfaces are shown. The host half builds the `HtmlHost` for it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HtmlMode {
    /// No page is served. `ui.html` works and answers with a URL that leads nowhere.
    #[default]
    Stub,
    /// A loopback origin for a browser that somebody opens by hand (`spaces-cli --html origin`).
    /// The interface never uses it. See `docs/html.md`, "Picture and live".
    Origin,
    /// A headless browser draws each page, and the interface gets pictures.
    Frames,
}

/// Everything an implementation needs to serve one surface.
#[derive(Clone, Debug)]
pub struct HtmlOpen {
    pub instance: InstanceId,
    pub generation: u64,
    pub surface: String,
    /// The id of the space.
    pub space: String,
    /// The version of the API that the script runs on. The page gets the files of the same one.
    pub line: &'static Line,
    /// A plain path inside the bundle. The host checked that the file exists.
    pub page: String,
    /// The `data` option of `ui.html`, for `window.space.data`.
    pub data: Value,
    /// Read the page and what it loads from here, never from the disk.
    pub bundle: Arc<Bundle>,
    /// What the page may reach, for the CSP: the origins of `[web]` that the user granted.
    pub web: Web,
    /// `[libs]`, for the import map.
    pub libs: BTreeMap<String, Lib>,
    /// The clock of the instance, for the console lines of the page.
    pub opened: Instant,
}

/// What a page said.
#[derive(Clone, Debug, PartialEq)]
pub enum HtmlMessage {
    /// `space.emit(name, data)` in the page.
    Emit {
        instance: InstanceId,
        surface: String,
        name: String,
        data: Value,
    },
    /// `space.call(name, ...args)` in the page. The answer comes through `HtmlHost::answer`.
    Call {
        instance: InstanceId,
        surface: String,
        call: u64,
        name: String,
        args: Vec<Value>,
    },
}

/// The way back from an implementation into the host. Cheap to clone, usable from any thread.
#[derive(Clone)]
pub struct HtmlSink {
    pub(crate) messages: flume::Sender<HtmlMessage>,
    pub(crate) events: flume::Sender<Event>,
    /// Is this instance behind with its messages?
    pub(crate) busy: Arc<dyn Fn(InstanceId) -> bool + Send + Sync>,
}

impl HtmlSink {
    /// A page event or call, for the script.
    pub fn message(&self, message: HtmlMessage) {
        let _ = self.messages.send(message);
    }
    /// An event for the interface, for example `Event::HtmlFrame`.
    pub fn event(&self, event: Event) {
        let _ = self.events.send(event);
    }
    /// True when an implementation must hold back what a page says. The script has not read what
    /// it already has.
    pub fn busy(&self, instance: InstanceId) -> bool {
        (self.busy)(instance)
    }
}

pub trait HtmlHost: Send + Sync + 'static {
    /// Called once, before any surface opens.
    fn attach(&self, _sink: HtmlSink) {}
    /// Start to serve a surface. The answer is its URL, or the reason it cannot be served.
    fn open(&self, open: HtmlOpen) -> Result<String, String>;
    /// `surface.emit(name, data)` in the script.
    fn emit(&self, instance: InstanceId, generation: u64, surface: &str, name: &str, data: &Value);
    /// The answer to `HtmlMessage::Call`. `Err` is the message of what the function threw.
    fn answer(
        &self,
        instance: InstanceId,
        generation: u64,
        surface: &str,
        call: u64,
        result: Result<Value, String>,
    );
    fn close(&self, instance: InstanceId, generation: u64, surface: &str);
    /// The runtime `generation` is the one in use from now on. `size` and `input` mean its pages.
    fn live(&self, _instance: InstanceId, _generation: u64) {}
    fn theme(&self, _dark: bool, _tokens: &BTreeMap<String, String>) {}
    /// Frame mode: the size the interface draws the surface at.
    fn size(&self, _instance: InstanceId, _surface: &str, _w: u32, _h: u32, _scale: f32) {}
    /// Frame mode: a pointer or key event for the page.
    fn input(&self, _instance: InstanceId, _surface: &str, _input: &HtmlInput) {}
    /// Somebody wants the numbers of the pages, or nobody does any more. Off at the start.
    fn watch_stats(&self, _on: bool) {}
    /// The numbers of the last collection. It never waits for a page or for the browser. `None`
    /// while the switch is off, and from an implementation that has no numbers.
    fn stats(&self) -> Option<HtmlStats> {
        None
    }
}

/// One thing the script sent to a page, as `StubHtml` keeps it.
#[derive(Clone, Debug, PartialEq)]
pub enum Sent {
    Open {
        instance: InstanceId,
        surface: String,
        page: String,
        data: Value,
    },
    Emit {
        instance: InstanceId,
        surface: String,
        name: String,
        data: Value,
    },
    Answer {
        instance: InstanceId,
        surface: String,
        call: u64,
        result: Result<Value, String>,
    },
    Close {
        instance: InstanceId,
        surface: String,
    },
}

#[derive(Default)]
pub struct StubHtml {
    pub sent: Mutex<Vec<Sent>>,
    sink: Mutex<Option<HtmlSink>>,
}

impl StubHtml {
    /// Act as the page: send a message to the script. For tests.
    pub fn from_page(&self, message: HtmlMessage) {
        if let Some(sink) = self.sink.lock().unwrap().as_ref() {
            sink.message(message);
        }
    }
    fn keep(&self, sent: Sent) {
        self.sent.lock().unwrap().push(sent);
    }
}

impl HtmlHost for StubHtml {
    fn attach(&self, sink: HtmlSink) {
        *self.sink.lock().unwrap() = Some(sink);
    }
    fn open(&self, open: HtmlOpen) -> Result<String, String> {
        let url = format!(
            "kubiq-space://{}/{}/{}",
            open.instance, open.surface, open.page
        );
        self.keep(Sent::Open {
            instance: open.instance,
            surface: open.surface,
            page: open.page,
            data: open.data,
        });
        Ok(url)
    }
    fn emit(&self, instance: InstanceId, _: u64, surface: &str, name: &str, data: &Value) {
        self.keep(Sent::Emit {
            instance,
            surface: surface.into(),
            name: name.into(),
            data: data.clone(),
        });
    }
    fn answer(
        &self,
        instance: InstanceId,
        _: u64,
        surface: &str,
        call: u64,
        result: Result<Value, String>,
    ) {
        self.keep(Sent::Answer {
            instance,
            surface: surface.into(),
            call,
            result,
        });
    }
    fn close(&self, instance: InstanceId, _: u64, surface: &str) {
        self.keep(Sent::Close {
            instance,
            surface: surface.into(),
        });
    }
}

/// The `HtmlHost` for a mode.
pub fn build(mode: HtmlMode) -> Arc<dyn HtmlHost> {
    match mode {
        HtmlMode::Stub => Arc::new(StubHtml::default()),
        HtmlMode::Origin => Arc::new(origin::Origin::new()),
        #[cfg(unix)]
        HtmlMode::Frames => Arc::new(frames::Frames::new()),
        // The pipes to the browser are Unix only. Nothing takes the place of the frames: a page in
        // the web view of the system would have no guard.
        #[cfg(not(unix))]
        HtmlMode::Frames => Arc::new(blank::Blank::default()),
    }
}
