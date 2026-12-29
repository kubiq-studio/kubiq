//! `HtmlMode::Frames`: a headless Chromium draws the pages of the origin, and the interface gets
//! pictures. For a platform with no embedded web view, and for headless runs.
//!
//! One browser for each host, started for the first page that somebody looks at, and a second one for
//! the pages that may use the graphics card (`[web] webgl`). One browser
//! context for each surface, so cookies and storage never meet. One thread for each drawn page.
//!
//! **Pictures.** `Page.startScreencast` sends a frame when the page has painted, and only then. By
//! itself it draws at scale 1 whatever the device scale is. Here the view is made `scale` times
//! larger and the page is scaled up into it, so the frame has every pixel of the screen, while the
//! page still sees its own size and its real `devicePixelRatio`. The other way, a screenshot after
//! each paint, has the same sharpness but paints again for every picture. `docs/html.md` has the
//! numbers.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use base64::Engine;
use serde_json::{Value, json};

use super::blank::placeholder;
use super::cdp::{self, Browser, Signal};
use super::meter::{self, Meter, Tree};
use super::origin::Origin;
use super::stats::{BrowserStats, HtmlStats, PageStats};
use super::{HtmlHost, HtmlOpen, HtmlSink};
use crate::manifest::Web;
use crate::proto::{ConsoleLine, Event, HtmlInput, InstanceId, Level};

/// The largest side of a page and the largest picture, in pixels.
const SIDE_CAP: u32 = 4_096;
const PIXELS_CAP: f64 = 16_000_000.;
/// A page that does not finish its load is shown after this time as it is.
const FIRST_FRAME: Duration = Duration::from_millis(1_500);
/// A page that is stuck gets no more input until it answers.
const INPUT_TIMEOUT: Duration = Duration::from_secs(2);
/// A browser that ends sooner than this after its start is not started again for this page.
const RESTART_AFTER: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, PartialEq)]
struct Size {
    w: u32,
    h: u32,
    scale: f64,
}

impl Size {
    fn new(w: u32, h: u32, scale: f32) -> Size {
        let (w, h) = (w.clamp(1, SIDE_CAP), h.clamp(1, SIDE_CAP));
        let scale = if scale.is_finite() { scale as f64 } else { 1. };
        let most = (PIXELS_CAP / (w as f64 * h as f64)).sqrt();
        // Two digits are enough for a screen, and keep a zoom from being a new size each step.
        let scale = (scale.clamp(0.5, 4.).min(most) * 100.).floor() / 100.;
        Size { w, h, scale }
    }
    fn pixels(&self) -> (u32, u32) {
        let up = |n: u32| (n as f64 * self.scale).ceil() as u32;
        (up(self.w), up(self.h))
    }
}

enum Msg {
    Size(Size),
    Input(HtmlInput),
    Dark(bool),
    Page(String, Value),
    Gone,
    Close,
}

type Key = (InstanceId, u64, String);

struct Slot {
    url: String,
    reach: String,
    webgl: bool,
    opened: Instant,
    /// The way to the thread that draws it. `None` until somebody looks at the page.
    drawn: Option<flume::Sender<Msg>>,
    meter: Arc<Meter>,
}

type Pages = Arc<Mutex<HashMap<Key, Slot>>>;

struct Shared {
    /// Used in place of what `cdp::find` would find.
    binary: Option<PathBuf>,
    /// The one without the graphics card, and the one with it. A page of the first is safe from what the
    /// second allows.
    browsers: [Mutex<Option<Result<Arc<Browser>, String>>>; 2],
    sink: OnceLock<HtmlSink>,
    theme: Mutex<(bool, BTreeMap<String, String>)>,
    /// The instances that know that there is no browser.
    told: Mutex<HashSet<InstanceId>>,
    stopped: AtomicBool,
    /// Somebody wants the numbers of the pages.
    watched: AtomicBool,
    /// The last numbers of the browser as a whole, and when they were read.
    whole: Mutex<Option<(Instant, BrowserStats)>>,
}

impl Shared {
    /// The browser of this host for these pages, started when there is none.
    fn browser(&self, webgl: bool) -> Result<Arc<Browser>, String> {
        let mut slot = self.browsers[webgl as usize].lock().unwrap();
        if self.stopped.load(Ordering::Relaxed) {
            return Err("The host has stopped.".into());
        }
        match &*slot {
            Some(Ok(browser)) if browser.alive() => return Ok(browser.clone()),
            // A browser that is not there is not looked for again for every page.
            Some(Err(why)) => return Err(why.clone()),
            _ => {}
        }
        let made = match &self.binary {
            Some(path) => Browser::launch(path, webgl),
            None => cdp::find().and_then(|path| Browser::launch(&path, webgl)),
        };
        *slot = Some(made.clone());
        made
    }
}

pub struct Frames {
    origin: Origin,
    shared: Arc<Shared>,
    pages: Pages,
    /// The switch of the thread that collects the numbers. It starts with the first use.
    collector: Mutex<Option<flume::Sender<bool>>>,
    /// What the interface asked for. A reload draws the next page at the size of the last.
    sizes: Mutex<HashMap<(InstanceId, String), Size>>,
    live: Mutex<HashMap<InstanceId, u64>>,
}

impl Default for Frames {
    fn default() -> Self {
        Frames::new()
    }
}

impl Frames {
    pub fn new() -> Frames {
        Frames::with_browser(None)
    }

    /// With this browser, or the one `cdp::find` finds.
    pub fn with_browser(binary: Option<PathBuf>) -> Frames {
        Frames {
            origin: Origin::new(),
            shared: Arc::new(Shared {
                binary,
                browsers: Default::default(),
                sink: OnceLock::new(),
                theme: Mutex::default(),
                told: Mutex::default(),
                stopped: AtomicBool::new(false),
                watched: AtomicBool::new(false),
                whole: Mutex::default(),
            }),
            pages: Pages::default(),
            collector: Mutex::default(),
            sizes: Mutex::default(),
            live: Mutex::default(),
        }
    }

    /// The browser this host would start.
    pub fn find() -> Result<PathBuf, String> {
        cdp::find()
    }

    /// The process of the browser without the graphics card, while it runs.
    pub fn pid(&self) -> Option<u32> {
        match &*self.shared.browsers[0].lock().unwrap() {
            Some(Ok(browser)) => browser.pid(),
            _ => None,
        }
    }

    fn tell(&self, instance: InstanceId, surface: &str, msg: Msg) {
        let Some(generation) = self.live.lock().unwrap().get(&instance).copied() else {
            return;
        };
        let key = (instance, generation, surface.to_string());
        if let Some(tx) = self
            .pages
            .lock()
            .unwrap()
            .get(&key)
            .and_then(|s| s.drawn.as_ref())
        {
            let _ = tx.send(msg);
        }
    }

    /// Draw a page at a size. The first size starts it.
    fn draw(&self, key: &Key, size: Size) {
        let mut pages = self.pages.lock().unwrap();
        let Some(slot) = pages.get_mut(key) else {
            return;
        };
        if let Some(tx) = &slot.drawn {
            let _ = tx.send(Msg::Size(size));
            return;
        }
        let (tx, rx) = flume::unbounded();
        let painter = Painter {
            shared: self.shared.clone(),
            instance: key.0,
            surface: key.2.clone(),
            url: slot.url.clone(),
            reach: slot.reach.clone(),
            webgl: slot.webgl,
            opened: slot.opened,
            tx: tx.clone(),
            rx,
            size,
            held: false,
            last: Vec::new(),
            meter: slot.meter.clone(),
        };
        let spawned = std::thread::Builder::new()
            .name("spaces-frames".into())
            .spawn(move || painter.run());
        if spawned.is_ok() {
            slot.drawn = Some(tx);
        }
    }
}

impl HtmlHost for Frames {
    fn attach(&self, sink: HtmlSink) {
        let _ = self.shared.sink.set(sink.clone());
        self.origin.attach(sink);
    }

    fn open(&self, open: HtmlOpen) -> Result<String, String> {
        let key = (open.instance, open.generation, open.surface.clone());
        let opened = open.opened;
        let web = open.web.clone();
        let url = self.origin.open(open)?;
        let slot = Slot {
            reach: reach(&url, &web),
            webgl: web.webgl,
            meter: Arc::new(Meter::new(base(&url))),
            url: url.clone(),
            opened,
            drawn: None,
        };
        let old = self.pages.lock().unwrap().insert(key, slot);
        if let Some(tx) = old.and_then(|o| o.drawn) {
            let _ = tx.send(Msg::Close);
        }
        Ok(url)
    }

    fn emit(&self, instance: InstanceId, generation: u64, surface: &str, name: &str, data: &Value) {
        self.origin.emit(instance, generation, surface, name, data);
    }

    fn answer(
        &self,
        instance: InstanceId,
        generation: u64,
        surface: &str,
        call: u64,
        result: Result<Value, String>,
    ) {
        self.origin
            .answer(instance, generation, surface, call, result);
    }

    fn close(&self, instance: InstanceId, generation: u64, surface: &str) {
        self.origin.close(instance, generation, surface);
        let mut pages = self.pages.lock().unwrap();
        let slot = pages.remove(&(instance, generation, surface.to_string()));
        if let Some(tx) = slot.and_then(|s| s.drawn) {
            let _ = tx.send(Msg::Close);
        }
        // The page that a reload has built takes the size over.
        if !pages.keys().any(|(i, _, s)| *i == instance && s == surface) {
            self.sizes
                .lock()
                .unwrap()
                .remove(&(instance, surface.to_string()));
        }
    }

    fn live(&self, instance: InstanceId, generation: u64) {
        self.origin.live(instance, generation);
        self.live.lock().unwrap().insert(instance, generation);
        let keys: Vec<Key> = self
            .pages
            .lock()
            .unwrap()
            .keys()
            .filter(|(i, g, _)| *i == instance && *g == generation)
            .cloned()
            .collect();
        for key in keys {
            let size = self
                .sizes
                .lock()
                .unwrap()
                .get(&(instance, key.2.clone()))
                .copied();
            if let Some(size) = size {
                self.draw(&key, size);
            }
        }
    }

    fn theme(&self, dark: bool, tokens: &BTreeMap<String, String>) {
        *self.shared.theme.lock().unwrap() = (dark, tokens.clone());
        for slot in self.pages.lock().unwrap().values() {
            if let Some(tx) = &slot.drawn {
                let _ = tx.send(Msg::Dark(dark));
            }
        }
        self.origin.theme(dark, tokens);
    }

    fn size(&self, instance: InstanceId, surface: &str, w: u32, h: u32, scale: f32) {
        let Some(generation) = self.live.lock().unwrap().get(&instance).copied() else {
            return;
        };
        let key = (instance, generation, surface.to_string());
        if !self.pages.lock().unwrap().contains_key(&key) {
            return;
        }
        let size = Size::new(w, h, scale);
        self.sizes
            .lock()
            .unwrap()
            .insert((instance, surface.to_string()), size);
        self.draw(&key, size);
    }

    fn input(&self, instance: InstanceId, surface: &str, input: &HtmlInput) {
        self.tell(instance, surface, Msg::Input(input.clone()));
    }

    fn watch_stats(&self, on: bool) {
        let mut collector = self.collector.lock().unwrap();
        if self.shared.watched.swap(on, Ordering::Relaxed) == on {
            return;
        }
        if collector.is_none() {
            let (tx, rx) = flume::unbounded();
            let (shared, pages) = (self.shared.clone(), self.pages.clone());
            let spawned = std::thread::Builder::new()
                .name("spaces-meter".into())
                .spawn(move || collect(&shared, &pages, &rx));
            *collector = spawned.is_ok().then_some(tx);
        }
        if let Some(tx) = &*collector {
            let _ = tx.send(on);
        }
    }

    fn stats(&self) -> Option<HtmlStats> {
        if !self.shared.watched.load(Ordering::Relaxed) {
            return None;
        }
        let live = self.live.lock().unwrap().clone();
        let mut pages: Vec<PageStats> = (self.pages.lock().unwrap().iter())
            .filter(|((instance, generation, _), _)| live.get(instance) == Some(generation))
            .map(|((instance, _, surface), slot)| PageStats {
                instance: *instance,
                surface: surface.clone(),
                ..slot.meter.stats()
            })
            .collect();
        pages.sort_by(|a, b| (a.instance, &a.surface).cmp(&(b.instance, &b.surface)));
        let whole = self.shared.whole.lock().unwrap().clone();
        let browser = whole.map(|(at, stats)| BrowserStats {
            age_ms: at.elapsed().as_millis() as u64,
            ..stats
        });
        Some(HtmlStats { pages, browser })
    }
}

/// The thread behind `HtmlHost::stats`. It sleeps while nobody wants the numbers. It ends with
/// `Frames`, which holds the other end of `switch`.
fn collect(shared: &Shared, pages: &Pages, switch: &flume::Receiver<bool>) {
    let mut on = false;
    let mut next = Instant::now();
    let mut trees: [Tree; 2] = Default::default();
    loop {
        let told = if on {
            switch.recv_deadline(next)
        } else {
            switch.recv().map_err(Into::into)
        };
        match told {
            Ok(now) => on = now,
            Err(flume::RecvTimeoutError::Timeout) => {}
            Err(flume::RecvTimeoutError::Disconnected) => return,
        }
        let meters: Vec<Arc<Meter>> = (pages.lock().unwrap().values())
            .map(|slot| slot.meter.clone())
            .collect();
        for meter in &meters {
            meter.switch(on);
        }
        if !on {
            trees = Default::default();
            *shared.whole.lock().unwrap() = None;
        }
        // The switch does not make a collection come sooner.
        if !on || Instant::now() < next {
            continue;
        }
        next = Instant::now() + meter::EVERY;
        for meter in &meters {
            meter.collect();
        }
        let drawn = meters.iter().filter(|m| m.drawn()).count() as u32;
        // The lock is held while a browser starts. Then there is nothing to read yet.
        let pids = shared.browsers.each_ref().map(|browser| {
            browser.try_lock().ok().and_then(|b| match &*b {
                Some(Ok(browser)) if browser.alive() => browser.pid(),
                _ => None,
            })
        });
        // This looks at each process of the machine, so it is not done under the lock of `stats`.
        let whole = (trees.iter_mut().zip(pids))
            .filter_map(|(tree, pid)| Some(tree.collect(pid?, drawn)))
            .reduce(BrowserStats::and)
            .map(|stats| (Instant::now(), stats));
        *shared.whole.lock().unwrap() = whole;
    }
}

impl Drop for Frames {
    fn drop(&mut self) {
        self.shared.stopped.store(true, Ordering::Relaxed);
        for (_, slot) in self.pages.lock().unwrap().drain() {
            if let Some(tx) = slot.drawn {
                let _ = tx.send(Msg::Close);
            }
        }
        // A poisoned lock still holds a browser that has to go.
        for browser in &self.shared.browsers {
            let browser = browser.lock().unwrap_or_else(|e| e.into_inner()).take();
            if let Some(Ok(browser)) = browser {
                browser.stop();
            }
        }
    }
}

enum End {
    Closed,
    Gone,
}

/// The thread of one drawn page.
struct Painter {
    shared: Arc<Shared>,
    instance: InstanceId,
    surface: String,
    url: String,
    reach: String,
    webgl: bool,
    opened: Instant,
    tx: flume::Sender<Msg>,
    rx: flume::Receiver<Msg>,
    size: Size,
    held: bool,
    /// The last picture sent. The browser repeats one after a resize to the same size.
    last: Vec<u8>,
    meter: Arc<Meter>,
}

/// `http://127.0.0.1:<port>/<token>/`, the part of the address that a page cannot leave.
fn base(url: &str) -> String {
    url.split_inclusive('/').take(4).collect()
}

/// A proxy that is not there. A policy and a refused navigation stop a request, but the browser
/// may look up the name and open the connection before either is asked. With this, only the
/// addresses of `reach` have a way out of the browser at all.
const NOWHERE: &str = "http://127.0.0.1:1";

/// The addresses that skip the proxy: the origin of the page and what `[web]` was granted.
fn reach(url: &str, web: &Web) -> String {
    // Chromium lets every loopback address skip a proxy, unless the list takes that back.
    let mut list = vec!["<-loopback>".to_string()];
    for origin in std::iter::once(url).chain(web.connect.iter().chain(&web.resource).map(|s| &**s))
    {
        let Some((scheme, rest)) = origin.split_once("://") else {
            continue;
        };
        let host = rest.split('/').next().unwrap_or("");
        let has_port = host.rsplit(']').next().is_some_and(|h| h.contains(':'));
        list.push(match (has_port, scheme) {
            (true, _) => host.to_string(),
            (false, "https" | "wss") => format!("{host}:443"),
            (false, _) => format!("{host}:80"),
        });
    }
    list.join(";")
}

fn say(shared: &Shared, instance: InstanceId, opened: Instant, level: Level, text: String) {
    if let Some(sink) = shared.sink.get() {
        sink.event(Event::Console {
            instance,
            line: ConsoleLine {
                level,
                text,
                at: opened.elapsed().as_millis() as u64,
                origin: None,
                stack: None,
            },
        });
    }
}

impl Painter {
    fn say(&self, level: Level, text: String) {
        say(&self.shared, self.instance, self.opened, level, text);
    }

    fn run(mut self) {
        loop {
            let began = Instant::now();
            let browser = match self.shared.browser(self.webgl) {
                Ok(browser) => browser,
                Err(why) => {
                    let first = self.shared.told.lock().unwrap().insert(self.instance);
                    if first && !self.shared.stopped.load(Ordering::Relaxed) {
                        self.say(
                            Level::Error,
                            format!("The pages of this space are not drawn. {why}"),
                        );
                    }
                    return self.blank();
                }
            };
            let ended = self.draw(&browser);
            if self.shared.stopped.load(Ordering::Relaxed) {
                return;
            }
            match ended {
                Ok(End::Closed) => return,
                Ok(End::Gone) if began.elapsed() > RESTART_AFTER => {
                    self.say(
                        Level::System,
                        "The browser that draws the pages ended. It starts again.".into(),
                    );
                }
                Ok(End::Gone) => {
                    self.say(
                        Level::Error,
                        "The browser that draws the pages ended soon after its start.".into(),
                    );
                    return self.blank();
                }
                Err(why) => {
                    self.say(
                        Level::Error,
                        format!("The page `{}` is not drawn: {why}", self.surface),
                    );
                    return self.blank();
                }
            }
        }
    }

    /// No browser: a picture that says so, at every size.
    fn blank(mut self) {
        loop {
            let png = {
                let theme = self.shared.theme.lock().unwrap();
                placeholder(self.size.w, self.size.h, &theme.1)
            };
            self.show(png);
            loop {
                match self.rx.recv() {
                    Ok(Msg::Size(size)) => {
                        self.size = size;
                        break;
                    }
                    Ok(Msg::Dark(_)) => break,
                    Ok(Msg::Close) | Err(_) => return,
                    Ok(_) => {}
                }
            }
        }
    }

    fn show(&mut self, png: Vec<u8>) {
        if png == self.last {
            return;
        }
        if let Some(sink) = self.shared.sink.get() {
            sink.event(Event::HtmlFrame {
                instance: self.instance,
                surface: self.surface.clone(),
                w: self.size.w,
                h: self.size.h,
                png: Arc::new(png.clone()),
            });
        }
        self.last = png;
    }

    fn draw(&mut self, browser: &Arc<Browser>) -> Result<End, String> {
        let text = |v: &Value, key: &str| v[key].as_str().unwrap_or_default().to_string();
        let context = browser.call(
            None,
            "Target.createBrowserContext",
            json!({
                "disposeOnDetach": true,
                "proxyServer": NOWHERE,
                "proxyBypassList": self.reach,
            }),
        )?;
        let context = text(&context, "browserContextId");
        browser.call(
            None,
            "Browser.setDownloadBehavior",
            json!({"behavior": "deny", "browserContextId": context}),
        )?;
        let target = browser.call(
            None,
            "Target.createTarget",
            json!({"url": "about:blank", "browserContextId": context}),
        )?;
        let session = browser.call(
            None,
            "Target.attachToTarget",
            json!({"targetId": target["targetId"], "flatten": true}),
        )?;
        let session = text(&session, "sessionId");
        self.listen(browser, &session);
        self.meter.begin(browser, &session, &self.shared.watched);
        let ended = self.paint(browser, &session);
        browser.forget(&session);
        self.meter.end();
        browser.post(
            None,
            "Target.disposeBrowserContext",
            json!({"browserContextId": context}),
        );
        ended
    }

    /// Hear the session. A navigation is judged on the browser's own thread, because this one
    /// waits for the answer to `Page.navigate` while the browser waits for the judgement.
    fn listen(&self, browser: &Arc<Browser>, session: &str) {
        let (tx, shared, id) = (self.tx.clone(), self.shared.clone(), session.to_string());
        let (instance, opened) = (self.instance, self.opened);
        let base = base(&self.url);
        let meter = self.meter.clone();
        browser.hear(
            session,
            Arc::new(move |browser, signal| match signal {
                Signal::Event { method, params } if method == "Fetch.requestPaused" => {
                    let url = params["request"]["url"].as_str().unwrap_or_default();
                    let request = &params["requestId"];
                    if url.starts_with(&base) {
                        browser.post(
                            Some(&id),
                            "Fetch.continueRequest",
                            json!({"requestId": request}),
                        );
                    } else {
                        meter.refused();
                        // `Aborted` leaves the document in place. Other reasons show an error page.
                        browser.post(
                            Some(&id),
                            "Fetch.failRequest",
                            json!({"requestId": request, "errorReason": "Aborted"}),
                        );
                        let short: String = url.chars().take(200).collect();
                        say(
                            &shared,
                            instance,
                            opened,
                            Level::Warn,
                            format!("A page cannot leave its space. Not opened: {short}."),
                        );
                    }
                }
                Signal::Counted(message) => meter.report(browser, &id, message),
                Signal::Event { method, params } => {
                    if method == "Page.screencastFrame" {
                        meter.frame(params["data"].as_str().map_or(0, str::len));
                    }
                    let _ = tx.send(Msg::Page(method, params));
                }
                Signal::Gone => {
                    let _ = tx.send(Msg::Gone);
                }
            }),
        );
    }

    fn metrics(&self, browser: &Browser, session: &str) -> Result<(), String> {
        let (w, h) = self.size.pixels();
        browser.call(
            Some(session),
            "Emulation.setDeviceMetricsOverride",
            json!({
                "width": self.size.w,
                "height": self.size.h,
                "deviceScaleFactor": self.size.scale,
                "scale": self.size.scale,
                "mobile": false,
            }),
        )?;
        browser.call(
            Some(session),
            "Emulation.setVisibleSize",
            json!({"width": w, "height": h}),
        )?;
        Ok(())
    }

    fn dark(browser: &Browser, session: &str, dark: bool) {
        let value = if dark { "dark" } else { "light" };
        browser.post(
            Some(session),
            "Emulation.setEmulatedMedia",
            json!({"features": [{"name": "prefers-color-scheme", "value": value}]}),
        );
    }

    fn paint(&mut self, browser: &Browser, session: &str) -> Result<End, String> {
        let on = Some(session);
        browser.call(on, "Page.enable", json!({}))?;
        browser.post(on, "Inspector.enable", json!({}));
        browser.call(
            on,
            "Fetch.enable",
            json!({"patterns": [{"urlPattern": "*", "resourceType": "Document"}]}),
        )?;
        self.metrics(browser, session)?;
        // Each page believes that it has the focus, so a caret and `:focus` work in all of them.
        browser.post(
            on,
            "Emulation.setFocusEmulationEnabled",
            json!({"enabled": true}),
        );
        let is_dark = self.shared.theme.lock().unwrap().0;
        Self::dark(browser, session, is_dark);
        let went = browser.call(on, "Page.navigate", json!({"url": self.url}))?;
        if let Some(why) = went["errorText"].as_str() {
            return Err(why.to_string());
        }

        let cast = || browser.post(on, "Page.startScreencast", json!({"format": "png"}));
        let mut casting = false;
        let start = Instant::now() + FIRST_FRAME;
        loop {
            let first = if casting {
                self.rx.recv().map_err(|_| "its channel ended")?
            } else {
                match self.rx.recv_deadline(start) {
                    Ok(msg) => msg,
                    Err(_) => {
                        cast();
                        casting = true;
                        continue;
                    }
                }
            };
            let mut batch: Vec<Msg> = Vec::new();
            for msg in std::iter::once(first).chain(self.rx.try_iter()) {
                join(&mut batch, msg);
            }
            let mut frame = None;
            for msg in batch {
                match msg {
                    Msg::Close => return Ok(End::Closed),
                    Msg::Gone => return Ok(End::Gone),
                    Msg::Dark(dark) => Self::dark(browser, session, dark),
                    Msg::Input(input) => self.input(browser, session, input),
                    Msg::Size(size) if size == self.size => {}
                    Msg::Size(size) => {
                        self.size = size;
                        self.metrics(browser, session)?;
                        if casting {
                            // A new start sends a frame also when the page did not change.
                            browser.post(on, "Page.stopScreencast", json!({}));
                            cast();
                        }
                    }
                    Msg::Page(method, mut params) => match method.as_str() {
                        "Page.loadEventFired" if !casting => {
                            cast();
                            casting = true;
                        }
                        "Page.screencastFrame" => {
                            // The answer asks for the next frame. The browser holds back until
                            // it comes, so a slow reader gets fewer pictures, not older ones.
                            browser.post(
                                on,
                                "Page.screencastFrameAck",
                                json!({"sessionId": params["sessionId"]}),
                            );
                            let seen = |k: &str| params["metadata"][k].as_f64().unwrap_or(0.);
                            let (w, h) = self.size.pixels();
                            // A frame of the size before a resize would show stretched.
                            if (seen("deviceWidth") - w as f64).abs() < 1.5
                                && (seen("deviceHeight") - h as f64).abs() < 1.5
                            {
                                frame = Some(params["data"].take());
                            }
                        }
                        "Page.javascriptDialogOpening" => {
                            browser.post(
                                on,
                                "Page.handleJavaScriptDialog",
                                json!({"accept": false}),
                            );
                        }
                        "Inspector.targetCrashed" => return Err("it crashed".into()),
                        _ => {}
                    },
                }
            }
            if let Some(Value::String(data)) = frame
                && let Ok(png) = base64::engine::general_purpose::STANDARD.decode(data)
            {
                self.show(png);
            }
        }
    }

    fn input(&mut self, browser: &Browser, session: &str, input: HtmlInput) {
        // The page is scaled up into the view, and input is in the view's pixels.
        let up = |v: f32| {
            let v = v as f64 * self.size.scale;
            if v.is_finite() { v } else { 0. }
        };
        let mouse = |kind: &str, x: f32, y: f32| json!({"type": kind, "x": up(x), "y": up(y), "pointerType": "mouse"});
        let send = |method: &str, params: Value| {
            let _ = browser.call_within(Some(session), method, params, INPUT_TIMEOUT);
        };
        const MOUSE: &str = "Input.dispatchMouseEvent";
        match input {
            HtmlInput::Move { x, y, pressed } => {
                let mut m = mouse("mouseMoved", x, y);
                if pressed && self.held {
                    m["button"] = json!("left");
                    m["buttons"] = json!(1);
                }
                send(MOUSE, m);
            }
            HtmlInput::Down { x, y, count } => {
                let mut m = mouse("mousePressed", x, y);
                m["button"] = json!("left");
                m["buttons"] = json!(1);
                m["clickCount"] = json!(count.clamp(1, 3));
                send(MOUSE, m);
                self.held = true;
            }
            HtmlInput::Up { x, y } => {
                let mut m = mouse("mouseReleased", x, y);
                m["button"] = json!("left");
                m["clickCount"] = json!(1);
                send(MOUSE, m);
                self.held = false;
            }
            HtmlInput::Wheel { x, y, dx, dy } => {
                let mut m = mouse("mouseWheel", x, y);
                // A page counts the other way: over 0 shows what is below. The browser takes the
                // distance in the page's own pixels, unlike the place.
                m["deltaX"] = json!(if dx.is_finite() { -dx } else { 0. });
                m["deltaY"] = json!(if dy.is_finite() { -dy } else { 0. });
                send(MOUSE, m);
            }
            HtmlInput::Key {
                key,
                text,
                ctrl,
                shift,
                alt,
                meta,
            } => {
                let modifiers =
                    alt as u32 | (ctrl as u32) << 1 | (meta as u32) << 2 | (shift as u32) << 3;
                let (key, code, number) = key_names(&key, text.as_deref());
                let text = match key.as_str() {
                    _ if ctrl || meta => None,
                    "Enter" => Some("\r".to_string()),
                    // Control characters are keys, not text.
                    _ => text.filter(|t| !t.is_empty() && !t.chars().any(char::is_control)),
                };
                let mut m = json!({
                    "type": if text.is_some() { "keyDown" } else { "rawKeyDown" },
                    "key": key, "code": code, "modifiers": modifiers,
                    "windowsVirtualKeyCode": number, "nativeVirtualKeyCode": number,
                });
                if let Some(text) = text {
                    m["text"] = json!(text);
                    m["unmodifiedText"] = m["text"].clone();
                }
                send("Input.dispatchKeyEvent", m.clone());
                m["type"] = json!("keyUp");
                m.as_object_mut()
                    .map(|m| (m.remove("text"), m.remove("unmodifiedText")));
                send("Input.dispatchKeyEvent", m);
            }
        }
    }
}

/// Add a message to a batch. Moves, wheels and sizes that follow each other become one.
fn join(batch: &mut Vec<Msg>, msg: Msg) {
    match (batch.last_mut(), &msg) {
        (
            Some(Msg::Input(HtmlInput::Move { x, y, pressed })),
            Msg::Input(HtmlInput::Move {
                x: x2,
                y: y2,
                pressed: p2,
            }),
        ) if pressed == p2 => (*x, *y) = (*x2, *y2),
        (
            Some(Msg::Input(HtmlInput::Wheel { dx, dy, .. })),
            Msg::Input(HtmlInput::Wheel {
                dx: dx2, dy: dy2, ..
            }),
        ) => {
            *dx += dx2;
            *dy += dy2;
        }
        (Some(Msg::Size(old)), Msg::Size(new)) => *old = *new,
        _ => batch.push(msg),
    }
}

/// From the interface's name of a key to the DOM's `key` and `code` and the Windows key number,
/// which is what the browser's own editing keys look at.
fn key_names(name: &str, text: Option<&str>) -> (String, String, u32) {
    let fixed = match name.to_ascii_lowercase().as_str() {
        "enter" | "return" => ("Enter", "Enter", 13),
        "tab" => ("Tab", "Tab", 9),
        "space" | " " => (" ", "Space", 32),
        "backspace" => ("Backspace", "Backspace", 8),
        "delete" => ("Delete", "Delete", 46),
        "escape" | "esc" => ("Escape", "Escape", 27),
        "left" | "arrowleft" => ("ArrowLeft", "ArrowLeft", 37),
        "up" | "arrowup" => ("ArrowUp", "ArrowUp", 38),
        "right" | "arrowright" => ("ArrowRight", "ArrowRight", 39),
        "down" | "arrowdown" => ("ArrowDown", "ArrowDown", 40),
        "home" => ("Home", "Home", 36),
        "end" => ("End", "End", 35),
        "pageup" => ("PageUp", "PageUp", 33),
        "pagedown" => ("PageDown", "PageDown", 34),
        "insert" => ("Insert", "Insert", 45),
        _ => ("", "", 0),
    };
    if fixed.2 != 0 {
        return (fixed.0.into(), fixed.1.into(), fixed.2);
    }
    if let Some(n) = name
        .strip_prefix(['f', 'F'])
        .and_then(|n| n.parse::<u32>().ok())
        .filter(|n| (1..=24).contains(n))
    {
        return (format!("F{n}"), format!("F{n}"), 111 + n);
    }
    let key = text.filter(|t| t.chars().count() == 1).unwrap_or(name);
    let one = name.chars().next().filter(|_| name.chars().count() == 1);
    let (code, number) = match one {
        Some(c) if c.is_ascii_alphabetic() => {
            let c = c.to_ascii_uppercase();
            (format!("Key{c}"), c as u32)
        }
        Some(c) if c.is_ascii_digit() => (format!("Digit{c}"), c as u32),
        _ => (String::new(), 0),
    };
    (key.into(), code, number)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_stay_inside_the_limits() {
        assert_eq!(Size::new(1280, 800, 2.).pixels(), (2560, 1600));
        assert_eq!(Size::new(333, 217, 1.25).pixels(), (417, 272));
        assert_eq!(Size::new(0, 9_999, f32::NAN).pixels(), (1, SIDE_CAP));
        let (w, h) = Size::new(4096, 4096, 4.).pixels();
        assert!(w as f64 * h as f64 <= PIXELS_CAP * 1.01);
    }

    #[test]
    fn a_page_reaches_its_origin_and_what_was_granted() {
        let web = Web {
            connect: vec!["https://a.example".into(), "ws://[::1]:9".into()],
            resource: vec!["http://[fd00::1]".into()],
            ..Web::default()
        };
        assert_eq!(
            reach("http://127.0.0.1:4000/token/web/x.html", &web),
            "<-loopback>;127.0.0.1:4000;a.example:443;[::1]:9;[fd00::1]:80"
        );
    }

    #[test]
    fn keys() {
        let k = |n: &str, t: Option<&str>| key_names(n, t);
        assert_eq!(k("enter", None), ("Enter".into(), "Enter".into(), 13));
        assert_eq!(k("a", Some("A")), ("A".into(), "KeyA".into(), 65));
        assert_eq!(k("f5", None), ("F5".into(), "F5".into(), 116));
        assert_eq!(k("f", Some("f")), ("f".into(), "KeyF".into(), 70));
        assert_eq!(k("è", Some("è")), ("è".into(), String::new(), 0));
    }

    #[test]
    fn a_batch_joins_moves_and_keeps_the_order() {
        let mut batch = Vec::new();
        let at = |x: f32| {
            Msg::Input(HtmlInput::Move {
                x,
                y: 0.,
                pressed: false,
            })
        };
        for msg in [
            at(1.),
            at(2.),
            Msg::Input(HtmlInput::Up { x: 2., y: 0. }),
            at(3.),
            at(4.),
        ] {
            join(&mut batch, msg);
        }
        let xs: Vec<f32> = batch
            .iter()
            .map(|m| match m {
                Msg::Input(HtmlInput::Move { x, .. } | HtmlInput::Up { x, .. }) => *x,
                _ => -1.,
            })
            .collect();
        assert_eq!(xs, vec![2., 2., 4.]);
    }
}
