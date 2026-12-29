//! One open space: its surfaces, its layout, its console, and what it waits for.
//!
//! It is fed with [`Event`]s and emits [`Request`]s. It knows neither the workbench nor the host, so
//! the rail mode and a test draw the same thing.

use std::cell::Cell;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::time::Duration;
use web_time::Instant;

use crate::state::a2ui::action::Fired;
use crate::state::a2ui::live::{Host, Live};
use crate::theme;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, AppContext as _, ClipboardItem, Context, ElementId, Entity, EventEmitter, FocusHandle,
    Focusable, InteractiveElement, IntoElement, ParentElement, Render, Rgba, StyleRefinement,
    Styled, Subscription, WeakEntity, Window, canvas, div, px,
};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::{Icon, IconName};
use kubiq_proto::ids::ProjectId;
use kubiq_spaces::canvas::{CanvasEvent, Op, Tone};
use kubiq_spaces::grants;
use kubiq_spaces::limits::{self as cap, Over};
use kubiq_spaces::manifest::Manifest;
use kubiq_spaces::permissions::{PermissionRow, Risk};
use kubiq_spaces::proto::{
    Chosen, Command, ConsoleLine, Dialog, Event, Held, InstanceId, Layout, LayoutChange, Level,
    PickAsk, PickWhat, Region, Request, Setup, Source, StatusItem,
};
use serde_json::Value;

use crate::ui::spaces::canvas::CanvasState;
use crate::ui::spaces::dev::{Dev, Message};
use crate::ui::spaces::front::{self, Shown};
use crate::ui::spaces::html::Page;
use crate::ui::spaces::limits::{self, Size};
use crate::ui::spaces::metrics::Metrics;
use crate::ui::spaces::nsh;
use crate::ui::spaces::places::Spot;
use crate::ui::spaces::stats::{Meter, SurfaceSize, SurfaceStats};
use crate::ui::spaces::step::Step;
use crate::ui::spaces::{overlay, panels, setup, tone};

/// One frame of a moving mark or a pulse.
const FRAME: Duration = Duration::from_millis(33);
/// A dialog that comes takes no yes for this long.
const SETTLE: Duration = Duration::from_millis(500);
const TOAST: Duration = Duration::from_millis(3500);
/// Toasts on the screen at one time. The oldest one goes.
const TOASTS: usize = 3;

/// The most lines of one load about components that have nothing to draw.
const PROBLEMS: usize = 50;

/// One toast on the screen.
pub struct Toast {
    number: u64,
    id: Option<String>,
    pub tone: Tone,
    pub text: String,
}
const CONSOLE_MAX: usize = 2000;
const MESSAGES_MAX: usize = 200;

/// The letters of a message that the Messages tab keeps.
const BODY: usize = 4000;

/// Opens a file of a project in the editor: the project, the path in it, and the line. `None` is the
/// project in front. `false` when there is no such project.
pub type OpenFile = Rc<dyn Fn(Option<ProjectId>, String, Option<u32>, &mut App) -> bool>;
/// Opens a web address of this instance in the browser that the user selects. `false` while another dialog of the window
/// is open.
pub type OpenLink = Rc<dyn Fn(InstanceId, String, &mut App) -> bool>;
pub type Send = Rc<dyn Fn(Request)>;

/// The start of a message as JSON, and its whole size. The rest is counted and not kept.
#[derive(Default)]
struct Written {
    start: Vec<u8>,
    size: usize,
}

impl Written {
    const START: usize = 64 << 10;

    fn of(message: &impl serde::Serialize) -> Written {
        let mut out = Written::default();
        // A write into memory does not fail, and what does not serialize has no size.
        let _ = serde_json::to_writer(&mut out, message);
        out
    }

    /// A text field by its name, in the start of a message that is too large to parse.
    fn field(&self, name: &str) -> String {
        let text = String::from_utf8_lossy(&self.start);
        let after = text.split_once(&format!("\"{name}\":\""));
        let value = after.and_then(|(_, rest)| rest.split('"').next());
        value.unwrap_or_default().to_string()
    }
}

impl std::io::Write for Written {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let room = Self::START.saturating_sub(self.start.len());
        self.start
            .extend_from_slice(&bytes[..bytes.len().min(room)]);
        self.size += bytes.len();
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[derive(Clone, PartialEq, Debug)]
pub enum Phase {
    Loading,
    /// Waits for the user's answer to what the space asks for.
    Consent,
    Ready,
    Crashed(String),
    Closed,
}

impl Phase {
    /// The state in the status line and in the list of running spaces.
    pub fn word(&self) -> (Rgba, &'static str) {
        match self {
            Phase::Loading => (theme::warning(), "Loading"),
            Phase::Consent => (theme::warning(), "Permission required"),
            Phase::Ready => (theme::success(), "Running"),
            Phase::Crashed(_) => (theme::danger(), "Stopped"),
            Phase::Closed => (theme::text_faint(), "Closed"),
        }
    }
}

pub struct SpaceView {
    pub instance: InstanceId,
    pub path: String,
    /// The project that it runs under. `None` for a space of the application.
    pub project: Option<ProjectId>,
    /// The project that it was opened in, for a new start and for the work on its files.
    pub opened_in: Option<ProjectId>,
    send: Send,
    pub focus: FocusHandle,
    pub phase: Phase,
    pub source: Source,
    pub manifest: Option<Box<Manifest>>,
    pub layout: Layout,
    pub forms: HashMap<String, Live>,
    /// The components of each form as the script sent them, for the inspector. The parsed form keeps
    /// only what it draws.
    pub raw: HashMap<String, HashMap<String, Value>>,
    /// The size of each form, or the cap that it passes.
    measured: HashMap<String, Result<Size, Over>>,
    /// The bytes that each surface got since they were last counted.
    fed: HashMap<String, usize>,
    /// The changes that wait for [`SpaceView::settle`], with the time that each surface took.
    canvas_ops: HashMap<String, Vec<Op>>,
    touched: BTreeMap<String, Duration>,
    /// The components that this frame has drawn.
    drawn: Cell<usize>,
    pub(crate) meter: Rc<Meter>,
    pub canvases: HashMap<String, CanvasState>,
    pub pages: HashMap<String, Page>,
    pub views: HashMap<String, nsh::View>,
    /// Which surface came first, for the lists.
    pub order: Vec<String>,
    pub commands: Vec<Command>,
    pub status: Vec<StatusItem>,
    pub toasts: Vec<Toast>,
    /// The toasts wait until the dialog of Kubiq is gone. Their time starts then.
    toasts_held: bool,
    /// What the surfaces ask for and do not get, as far as the console has said it.
    problems: HashSet<String>,
    pub dialogs: VecDeque<(u64, Dialog)>,
    /// The buffer of the prompt in front.
    pub prompt: Entity<InputState>,
    /// The dialog of Kubiq where the user selects something for the space, and the candidate that is
    /// marked in it. It stands over the dialogs of the script.
    pub pick: Option<(u64, Box<PickAsk>)>,
    pub marked: Option<String>,
    /// The tick "Remember for this space" of that dialog. It is off in each new one.
    pub keep: bool,
    /// The text of a confirm or the instructions of an agent, while such a dialog is open.
    pub step: Option<Step>,
    /// The dialog for the start of an agent.
    pub setup: Option<setup::Form>,
    /// The filter of its lists.
    pub(super) setup_search: Entity<InputState>,
    /// Whoever holds the space gives this.
    pub probe: Option<setup::Probe>,
    /// Whoever holds the space gives this too.
    pub files: Option<OpenFile>,
    /// And this.
    pub links: Option<OpenLink>,
    /// When the dialog of Kubiq or the card came on screen. It is dead when none is drawn.
    pub(super) shown: Option<WeakEntity<Shown>>,
    /// Waits for the dialog of another space to go.
    behind: Option<Subscription>,
    /// The body of the dialog of Kubiq goes on below what is on screen.
    pub(super) more_below: bool,
    /// Why the dialog of the system for files did not open.
    pub(super) trouble: Option<String>,
    /// The buffer of a secret. It is masked, and it is empty while no dialog asks for one.
    pub secret: Entity<InputState>,
    /// The keyboard of the dialog of Kubiq, so that Escape reaches it, and who had it before.
    pub(crate) picker: FocusHandle,
    before_pick: Option<FocusHandle>,
    prompt_waits: bool,
    /// What the user selected for the space before and the secrets that it has, for the card.
    pub selected: Vec<Held>,
    pub consent: Vec<PermissionRow>,
    /// The phase before a person opened the permissions again. `None` when the space itself asks.
    pub review: Option<Phase>,
    /// Is there something for the card: does the manifest ask for anything, or is a secret kept?
    pub asks: bool,
    pub denied: HashSet<String>,
    /// The number of the card. It grows when its rows change.
    card: u64,
    /// What the user answered in the cards before, by row, with the hash of what it asked.
    chosen: HashMap<String, (String, bool)>,
    /// The fingerprint of the key that signed the package.
    pub signer: Option<String>,
    /// The host sends its requests through a proxy.
    pub proxy: bool,
    pub remember: bool,
    /// The panels, as a view of their own.
    body: Entity<Body>,
    /// The numbers of the space. They change each second, so they are not a part of this entity.
    pub metrics: Entity<Metrics>,
    pub inspected: Option<Value>,
    pub console: VecDeque<ConsoleLine>,
    pub errors: usize,
    pub load_ms: Option<u64>,
    pub loads: u32,
    /// Why the last reload failed. The interface that was there stays.
    pub load_error: Option<String>,
    pub reloading: bool,
    pub dev: Dev,
    /// The files are the user's to change. The list of spaces says it.
    pub editable: bool,
    pub menu: bool,
    /// The hairline that the pointer holds.
    pub held: Option<panels::Held>,
    /// The parts of each split that the user gave, by its path. They win over what the script says,
    /// for as long as the split has as many groups.
    pub shares: HashMap<String, Vec<f32>>,
    /// The panels that stand in the docks of the window (`docks.rs`).
    pub docked: HashSet<String>,
    /// Sizes that the user gave, by region. They win over what the script says.
    pub sizes: BTreeMap<&'static str, f32>,
    /// The regions that stand as tabs in the centre, because the frame is narrow.
    pub narrow_tab: Option<String>,
    opened: Instant,
    ticking: bool,
    next_toast: u64,
}

/// What the user asks for in the menu of a space, for whoever holds the space.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Wish {
    Edit,
    Publish,
    Agent,
}

impl EventEmitter<Wish> for SpaceView {}

/// How the view owns the live A2UI surface `id`.
pub fn host_of(id: &str) -> Host<SpaceView> {
    let (reach, fired, wrote) = (id.to_string(), id.to_string(), id.to_string());
    Host::new(
        move |view: &mut SpaceView| view.forms.get_mut(&reach),
        move |view, what, _, cx| match what {
            Fired::Event(sent) => view.request(
                Request::Action {
                    instance: view.instance,
                    surface: fired.clone(),
                    component: sent.component_id,
                    name: sent.name,
                    context: Value::Object(sent.context),
                },
                cx,
            ),
            Fired::Blocked(_) => {}
            other => view.log(Level::Warn, other.entry(), cx),
        },
    )
    .on_write(move |view, pointer, value, _, cx| {
        view.request(
            Request::Input {
                instance: view.instance,
                surface: wrote.clone(),
                pointer: pointer.to_string(),
                value: value.clone(),
            },
            cx,
        )
    })
}

impl SpaceView {
    pub fn new(
        instance: InstanceId,
        path: String,
        project: Option<ProjectId>,
        send: Send,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let prompt = cx.new(|cx| InputState::new(window, cx));
        cx.subscribe_in(
            &prompt,
            window,
            |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.answer_prompt(window, cx);
                }
            },
        )
        .detach();
        let secret = cx.new(|cx| {
            let input = InputState::new(window, cx).masked(true);
            input.placeholder("Click here, then type or paste the value")
        });
        cx.subscribe_in(
            &secret,
            window,
            |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.answer_secret(window, cx);
                }
            },
        )
        .detach();
        let dev = Dev::new(window, cx);
        let this = cx.entity();
        let body = cx.new(|cx| {
            cx.observe(&this, |_, _, cx| cx.notify()).detach();
            Body(this.downgrade())
        });
        let (told, space) = (send.clone(), cx.weak_entity());
        let metrics = cx.new(|_| Metrics::new(instance, told, space));
        SpaceView {
            instance,
            path,
            project,
            opened_in: project,
            send,
            focus: cx.focus_handle(),
            phase: Phase::Loading,
            source: Source::Folder,
            manifest: None,
            layout: Layout::default(),
            forms: HashMap::new(),
            raw: HashMap::new(),
            measured: HashMap::new(),
            fed: HashMap::new(),
            canvas_ops: HashMap::new(),
            touched: BTreeMap::new(),
            drawn: Cell::new(0),
            meter: Rc::default(),
            canvases: HashMap::new(),
            pages: HashMap::new(),
            views: HashMap::new(),
            order: Vec::new(),
            commands: Vec::new(),
            status: Vec::new(),
            toasts: Vec::new(),
            toasts_held: false,
            problems: HashSet::new(),
            dialogs: VecDeque::new(),
            prompt,
            pick: None,
            marked: None,
            keep: false,
            step: None,
            setup: None,
            setup_search: cx.new(|cx| InputState::new(window, cx)),
            probe: None,
            files: None,
            links: None,
            shown: None,
            behind: None,
            more_below: false,
            trouble: None,
            secret,
            picker: cx.focus_handle(),
            before_pick: None,
            prompt_waits: false,
            selected: Vec::new(),
            consent: Vec::new(),
            review: None,
            asks: false,
            denied: HashSet::new(),
            card: 0,
            chosen: HashMap::new(),
            signer: None,
            proxy: false,
            remember: true,
            body,
            metrics,
            inspected: None,
            console: VecDeque::new(),
            errors: 0,
            load_ms: None,
            loads: 0,
            load_error: None,
            reloading: false,
            dev,
            editable: false,
            menu: false,
            held: None,
            shares: HashMap::new(),
            docked: HashSet::new(),
            sizes: BTreeMap::new(),
            narrow_tab: None,
            opened: cx.background_executor().now(),
            ticking: false,
            next_toast: 0,
        }
    }

    /// Is it a space of the application, and so of no project? Its manifest says it, so nobody knows
    /// it before that is read.
    pub fn is_app(&self) -> bool {
        let manifest = self.manifest.as_ref();
        manifest.is_some_and(|m| m.space.scope.is_app())
    }

    pub fn name(&self) -> String {
        match &self.manifest {
            Some(m) if !m.space.name.is_empty() => m.space.name.clone(),
            _ => self
                .path
                .trim_end_matches(['/', '\\'])
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or("Space")
                .to_string(),
        }
    }

    /// The icon that the manifest names.
    pub fn icon_name(&self) -> Option<String> {
        self.manifest.as_ref()?.space.icon.clone()
    }

    pub fn icon(&self) -> Icon {
        let own = self.icon_name().and_then(|name| tone::icon(&name));
        own.unwrap_or_else(|| Icon::new(IconName::Frame))
    }

    pub fn wish(&mut self, wish: Wish, cx: &mut Context<Self>) {
        self.menu = false;
        cx.emit(wish);
        cx.notify();
    }

    pub fn seconds(&self, cx: &App) -> f32 {
        (cx.background_executor().now() - self.opened).as_secs_f32()
    }

    /// Send a request, and keep a line of it for the Messages tab.
    pub fn request(&mut self, request: Request, cx: &mut Context<Self>) {
        self.trace(true, &request, cx);
        (self.send)(request);
        cx.notify();
    }

    /// Send what a frame found out. It asks for no new frame, or frames would never end.
    pub fn tell_canvas(&mut self, id: &str, event: CanvasEvent, cx: &App) {
        let (instance, surface) = (self.instance, id.to_string());
        let request = Request::Canvas {
            instance,
            surface,
            event,
        };
        self.trace(true, &request, cx);
        (self.send)(request);
    }

    fn trace(&mut self, out: bool, message: &impl serde::Serialize, cx: &App) {
        if !self.dev.paused {
            self.trace_written(out, &Written::of(message), cx);
        }
    }

    fn trace_written(&mut self, out: bool, written: &Written, cx: &App) {
        if self.dev.paused {
            return;
        }
        if written.size > written.start.len() {
            let text = String::from_utf8_lossy(&written.start);
            self.keep_message(Message {
                out,
                at: self.seconds(cx),
                kind: written.field("t"),
                subject: written.field("surface"),
                view: false,
                size: written.size,
                body: text.chars().take(BODY).collect(),
            });
            return;
        }
        let body: Value = serde_json::from_slice(&written.start).unwrap_or_default();
        let kind = body
            .get("t")
            .and_then(Value::as_str)
            .unwrap_or("?")
            .to_string();
        // A pan is one message a frame. The last one says it all.
        let pans = |body: &Value| body.pointer("/event/type").is_some_and(|t| t == "view");
        if pans(&body) && self.dev.messages.back().is_some_and(|m| m.view) {
            self.dev.messages.pop_back();
        }
        let text = body.to_string();
        self.keep_message(Message {
            out,
            at: self.seconds(cx),
            subject: [
                "/surface",
                "/line/text",
                "/id",
                "/source",
                "/text",
                "/path",
                "/reason",
            ]
            .iter()
            .find_map(|at| body.pointer(at).and_then(Value::as_str))
            .unwrap_or_default()
            .to_string(),
            kind,
            view: pans(&body),
            size: text.len(),
            body: text.chars().take(BODY).collect(),
        });
    }

    fn keep_message(&mut self, message: Message) {
        self.dev.messages.push_back(message);
        while self.dev.messages.len() > MESSAGES_MAX {
            self.dev.messages.pop_front();
        }
    }

    /// A line of the interface itself in the console.
    pub fn log(&mut self, level: Level, text: String, cx: &mut Context<Self>) {
        let at = (self.seconds(cx) * 1000.0) as u64;
        self.push_line(ConsoleLine {
            level,
            text,
            at,
            origin: None,
            stack: None,
        });
        cx.notify();
    }

    fn push_line(&mut self, line: ConsoleLine) {
        self.errors += usize::from(line.level == Level::Error);
        self.console.push_back(line);
        while self.console.len() > CONSOLE_MAX {
            self.console.pop_front();
        }
    }

    fn known(&mut self, surface: &str) {
        if !self.order.iter().any(|s| s == surface) {
            self.order.push(surface.to_string());
        }
    }

    /// Take one event of the host. [`Self::settle`] has to follow the last one of a batch, before
    /// the next frame.
    pub fn take(&mut self, event: Event, window: &mut Window, cx: &mut Context<Self>) {
        if let Event::Stats { stats, .. } = event {
            let watched = self.metrics.read(cx).watched();
            let drawn = if watched {
                self.draw_stats(true)
            } else {
                Default::default()
            };
            return self.metrics.update(cx, |m, cx| m.take(stats, drawn, cx));
        }
        let begun = Instant::now();
        let written = Written::of(&event);
        self.trace_written(false, &written, cx);
        // The changes of one canvas wait for each other. A click or a page does not look at them.
        let fed = match &event {
            Event::A2ui { surface, .. } | Event::Canvas { surface, .. } => Some(surface.clone()),
            _ => None,
        };
        match event {
            Event::Opened {
                manifest,
                source,
                signer,
                keeps,
                ..
            } => {
                self.signer = signer;
                self.asks = keeps || !grants::asks(&manifest, &Default::default()).is_empty();
                self.project = self.opened_in.filter(|_| !manifest.space.scope.is_app());
                self.manifest = Some(manifest);
                self.source = source;
                self.reloading = self.phase == Phase::Ready;
                if !self.reloading {
                    self.phase = Phase::Loading;
                }
            }
            Event::Consent {
                mut rows,
                proxy,
                held,
                ..
            } => {
                self.proxy = proxy;
                self.selected = held;
                // The rows of one program stand together.
                rows.sort_by(|a, b| b.risk.cmp(&a.risk).then_with(|| a.program.cmp(&b.program)));
                // The host can send the open card again. What the user has set in it stays.
                if self.consent != rows {
                    self.keep_chosen();
                    let denied = rows.iter().filter(|r| self.starts_denied(r));
                    self.denied = denied.map(|r| r.key.clone()).collect();
                    self.consent = rows;
                    self.card += 1;
                    self.shown = None;
                }
                self.phase = Phase::Consent;
                self.clear_way(window, cx);
                self.reloading = false;
            }
            Event::Ready { ms, .. } => {
                self.phase = Phase::Ready;
                self.review = None;
                self.metrics.update(cx, |m, cx| m.restart(cx));
                self.load_ms = Some(ms);
                self.loads += 1;
                self.problems.clear();
                self.load_error = None;
                self.reloading = false;
            }
            Event::Layout { layout, .. } => self.layout = layout,
            Event::A2ui {
                surface, envelope, ..
            } => {
                if envelope.get("deleteSurface").is_some() {
                    self.close_surface(&surface, cx);
                } else {
                    self.known(&surface);
                    if envelope.get("createSurface").is_some() {
                        self.fed.remove(&surface);
                    }
                    let form = self.forms.entry(surface.clone()).or_default();
                    let path = envelope.pointer("/updateDataModel/path");
                    let gap = match path.and_then(Value::as_str) {
                        Some(path) if form.surface.is_some() => cap::gap(&form.model, path),
                        _ => 0,
                    };
                    let done = match gap > cap::GAP {
                        true => Err(format!(
                            "the write is {gap} places past the end of a list. The limit is {}.",
                            cap::GAP
                        )),
                        false => form.apply(&envelope).map(|_| ()),
                    };
                    // A few bytes of a path can make many values.
                    *self.fed.entry(surface.clone()).or_default() += gap.min(cap::GAP) * 5;
                    if let Err(why) = done {
                        self.log(
                            Level::Error,
                            format!("Surface `{surface}`: {why}"),
                            cx,
                        );
                    }
                    self.keep_raw(&surface, envelope);
                    *self.touched.entry(surface).or_default() += begun.elapsed();
                }
            }
            Event::Canvas { surface, ops, .. } => {
                self.known(&surface);
                self.canvases
                    .entry(surface.clone())
                    .or_insert_with(|| CanvasState::new(cx.focus_handle()));
                let waiting = self.canvas_ops.entry(surface.clone()).or_default();
                if ops.iter().any(|op| matches!(op, Op::Reset { .. })) {
                    self.fed.remove(&surface);
                }
                waiting.extend(ops);
                *self.touched.entry(surface).or_default() += begun.elapsed();
            }
            Event::Html {
                surface, url, live, ..
            } => {
                self.known(&surface);
                let page = Page::new(url, live, cx.focus_handle());
                // The browser of the page before goes. Its picture stays until the next one comes.
                let page = match self.pages.remove(&surface) {
                    Some(old) => page.after(old),
                    None => page,
                };
                self.pages.insert(surface, page);
            }
            Event::HtmlFrame {
                surface, w, h, png, ..
            } => {
                if let Some(page) = self.pages.get_mut(&surface) {
                    page.picture((w, h), &png, window, cx);
                }
            }
            Event::Nsh {
                surface,
                modules,
                data,
                look,
                ..
            } => {
                self.known(&surface);
                let view = nsh::View::open(surface.clone(), modules, data, look, window, cx);
                if let Some(old) = self.views.insert(surface, view) {
                    old.close(cx);
                }
            }
            Event::NshTold { surface, told, .. } => {
                if let Some(view) = self.views.get_mut(&surface) {
                    view.told(told, cx);
                }
            }
            Event::SurfaceClosed { surface, .. } => self.close_surface(&surface, cx),
            Event::Commands { commands, .. } => self.commands = commands,
            Event::Status { items, .. } => self.status = items,
            Event::Toast { tone, text, id, .. } => {
                // A name that a space gives never meets one of the interface.
                let id = id.map(|id| format!("space {id}"));
                self.toast(tone, text, id, cx);
            }
            Event::Clipboard { text, .. } => self.copy(text, cx),
            Event::OpenFile { path, line, .. } => self.open_file(path, line, cx),
            Event::OpenLink { url, .. } => self.open_link(url, cx),
            Event::Dialog { dialog, spec, .. } => {
                self.dialogs.push_back((dialog, spec));
                if self.dialogs.len() == 1 {
                    self.seed_prompt(window, cx);
                }
            }
            Event::Pick { pick, ask, .. } => {
                self.close_pick(window, cx);
                // The keyboard never goes into the field of a secret, because the user can be in the
                // middle of a word for another place. It leaves the panels of the space, so that
                // Escape closes the dialog, and it does not leave a terminal.
                if self.has_keyboard(window, cx) {
                    self.before_pick = window.focused(cx);
                    self.picker.focus(window, cx);
                }
                match &ask.what {
                    PickWhat::Confirm { body, .. } => self.step = Some(Step::new(&body.0)),
                    PickWhat::Setup { start } => {
                        self.step = Some(Step::new(&start.prompt.0));
                        self.open_setup(start.first.clone(), cx);
                    }
                    _ => {}
                }
                self.shown = None;
                self.pick = Some((pick, ask));
                self.clear_way(window, cx);
            }
            Event::PickOver { pick, .. } => {
                if self.pick.as_ref().is_some_and(|(open, _)| *open == pick) {
                    self.close_pick(window, cx);
                    self.show_waiting_prompt(window, cx);
                }
            }
            Event::Console { line, .. } => {
                // A reload that fails says why as an error while the old run goes on.
                if self.reloading && line.level == Level::Error {
                    self.load_error = Some(line.text.clone());
                    self.reloading = false;
                    // The card of the new version was answered. The old one is still there.
                    if self.phase == Phase::Loading {
                        self.phase = Phase::Ready;
                    }
                }
                self.push_line(line);
                self.dev.follow();
            }
            Event::Stats { .. }
            | Event::Work { .. }
            | Event::WorkProgress { .. }
            // The host keeps the answer for the agent that asked.
            | Event::Evaluated { .. }
            | Event::Channel { .. }
            | Event::Called { .. }
            | Event::Emitted { .. } => {}
            Event::Inspect { value, .. } => self.inspected = Some(value),
            Event::Crashed { reason, .. } => {
                self.dialogs.clear();
                for view in self.views.values_mut() {
                    view.end("The program of the space stopped.", cx);
                }
                // A new version that never loaded leaves the last good interface on screen.
                match self.reloading {
                    true => self.load_error = Some(reason),
                    false => {
                        self.close_pick(window, cx);
                        self.phase = Phase::Crashed(reason);
                    }
                }
                self.reloading = false;
            }
            Event::Closed { .. } => self.phase = Phase::Closed,
        }
        if let Some(surface) = fed {
            *self.fed.entry(surface).or_default() += written.size;
        }
        cx.notify();
    }

    /// Do what is for a surface and not for a message: the geometry of a canvas, the inputs of a
    /// form, its size and what it asks for and does not get.
    pub fn settle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for (surface, took) in std::mem::take(&mut self.touched) {
            let begun = Instant::now();
            let full = self.too_heavy(&surface);
            let over = match self.canvases.get_mut(&surface) {
                Some(canvas) => {
                    canvas.apply(self.canvas_ops.remove(&surface).unwrap_or_default());
                    if let Some(full) = full {
                        canvas.drop_all(full);
                    }
                    canvas.over()
                }
                None => self.settle_form(&surface, full, window, cx),
            };
            if let Some(over) = over {
                self.warn_once(
                    format!("{surface} {}", over.what),
                    &surface,
                    &over.to_string(),
                    cx,
                );
            }
            let stats = self.meter.of(&surface);
            stats.borrow_mut().applied(took + begun.elapsed());
        }
    }

    fn settle_form(
        &mut self,
        surface: &str,
        full: Option<Over>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Over> {
        let form = self.forms.get_mut(surface)?;
        if full.is_some() {
            *form = Live::default();
            self.raw.remove(surface);
        }
        let size = match full {
            Some(full) => Err(full),
            None => limits::form(form),
        };
        self.measured.insert(surface.to_string(), size);
        if let Err(over) = size {
            return Some(over);
        }
        host_of(surface).sync(self, window, cx);
        let form = self.forms.get(surface);
        for problem in form.map(Live::problems).unwrap_or_default() {
            let text = format!("Surface `{surface}`: {problem}.");
            // Each one once for a load, or a surface that is drawn often fills the console.
            if self.problems.len() < PROBLEMS && self.problems.insert(text.clone()) {
                self.log(Level::Warn, text, cx);
            }
        }
        None
    }

    /// A surface with more bytes than the interface keeps. They are counted when as many have come,
    /// so the count costs a part of what it cost to take them.
    fn too_heavy(&mut self, surface: &str) -> Option<Over> {
        let fed = self.fed.get_mut(surface)?;
        if *fed <= cap::HELD_BYTES {
            return None;
        }
        let waits = self.canvas_ops.get(surface);
        let form = self.forms.get(surface);
        let canvas = self.canvases.get(surface);
        *fed = Written::of(&form.map(|f| &f.model)).size
            + Written::of(&self.raw.get(surface)).size
            + Written::of(&canvas.map(|c| &*c.doc)).size
            + Written::of(&waits).size;
        Over::check("bytes of data", *fed, cap::HELD_BYTES).err()
    }

    /// A warning of the interface about a surface, once for a load. It can come from a draw, so it
    /// asks for no new frame.
    pub fn warn_once(&mut self, key: String, surface: &str, text: &str, cx: &App) {
        if self.problems.insert(key) {
            self.push_line(ConsoleLine {
                level: Level::Warn,
                text: format!("Surface `{surface}`: {text}"),
                at: (self.seconds(cx) * 1000.0) as u64,
                origin: None,
                stack: None,
            });
        }
    }

    /// The size of a form, or why it is not drawn.
    pub fn size_of(&self, surface: &str) -> Result<Size, Over> {
        self.measured
            .get(surface)
            .copied()
            .unwrap_or(Ok(Size::default()))
    }

    /// Whether this frame has room for so many components more. The first surface always has.
    pub fn fits(&self, work: usize) -> bool {
        let drawn = self.drawn.get();
        let fits = drawn == 0 || drawn + work <= cap::FRAME;
        if fits {
            self.drawn.set(drawn + work);
        }
        fits
    }

    /// What each surface costs the interface. With `reset`, the counts and the longest times start
    /// again, so that the next call tells of the time since this one.
    pub fn draw_stats(&self, reset: bool) -> BTreeMap<String, SurfaceStats> {
        let mut all = self.meter.read(reset);
        all.retain(|id, stats| {
            let mut over = None;
            if let Some(canvas) = self.canvases.get(id) {
                let doc = &canvas.doc;
                stats.kind = "canvas";
                stats.size = SurfaceSize {
                    nodes: doc.nodes.len(),
                    edges: doc.edges.len(),
                    groups: doc.groups.len(),
                    ..Default::default()
                };
                over = canvas.over();
            } else if self.forms.contains_key(id) {
                stats.kind = "a2ui";
                match self.size_of(id) {
                    Ok(size) => {
                        stats.size = SurfaceSize {
                            components: size.components,
                            layout: size.work,
                            depth: size.depth,
                            rows: size.rows,
                            points: size.points,
                            ..Default::default()
                        }
                    }
                    Err(why) => over = Some(why),
                }
            } else if self.pages.contains_key(id) {
                stats.kind = "html";
            } else if self.views.contains_key(id) {
                stats.kind = "nsh";
            } else {
                // A panel of a surface that is not open.
                return false;
            }
            stats.over = over.map(|over| over.to_string());
            true
        });
        all
    }

    fn keep_raw(&mut self, surface: &str, mut envelope: Value) {
        let held = self.raw.entry(surface.to_string()).or_default();
        let create = envelope.get("createSurface").is_some();
        let name = match create {
            true => "createSurface",
            false => "updateComponents",
        };
        let Some(body) = envelope.get_mut(name) else {
            return;
        };
        if create {
            held.clear();
        }
        let mut list = |name: &str| match body.get_mut(name).map(Value::take) {
            Some(Value::Array(items)) => items,
            _ => Vec::new(),
        };
        for id in list("removed").iter().filter_map(Value::as_str) {
            held.remove(id);
        }
        for component in list("components") {
            if let Some(id) = component.get("id").and_then(Value::as_str) {
                held.insert(id.to_string(), component);
            }
        }
    }

    fn close_surface(&mut self, surface: &str, cx: &mut App) {
        self.forms.remove(surface);
        self.raw.remove(surface);
        self.measured.remove(surface);
        self.fed.remove(surface);
        self.canvas_ops.remove(surface);
        self.touched.remove(surface);
        self.meter.forget(surface);
        self.canvases.remove(surface);
        if let Some(page) = self.pages.remove(surface) {
            page.close();
        }
        if let Some(view) = self.views.remove(surface) {
            view.close(cx);
        }
        self.order.retain(|s| s != surface);
    }

    /// Tell the host that nobody looks at the space any more.
    pub fn close(&mut self, cx: &mut App) {
        for (_, page) in self.pages.drain() {
            page.close();
        }
        for (_, view) in self.views.drain() {
            view.close(cx);
        }
        (self.send)(Request::Close {
            instance: self.instance,
        });
    }

    /// The parts of the split at `path`, 1 together.
    pub fn shares_of(&self, path: &str, split: &Region) -> Vec<f32> {
        match self.shares.get(path) {
            Some(own) if own.len() == split.groups.len() => {
                panels::parts(own.iter().copied().map(Some))
            }
            _ => panels::parts(split.groups.iter().map(|g| g.share)),
        }
    }

    /// Something of the interface stands over the panels. A native browser would cover it.
    pub fn covered(&self) -> bool {
        self.menu
            || !self.dialogs.is_empty()
            || self.pick.is_some()
            || matches!(self.phase, Phase::Consent | Phase::Crashed(_))
    }

    pub fn canvas_mut(&mut self, id: &str) -> Option<&mut CanvasState> {
        self.canvases.get_mut(id)
    }

    /// Do something to a canvas and send what came of it.
    pub fn on_canvas(
        &mut self,
        id: &str,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut CanvasState) -> Vec<CanvasEvent>,
    ) {
        let Some(canvas) = self.canvases.get_mut(id) else {
            return;
        };
        for event in f(canvas) {
            let (instance, surface) = (self.instance, id.to_string());
            self.request(
                Request::Canvas {
                    instance,
                    surface,
                    event,
                },
                cx,
            );
        }
        cx.notify();
    }

    /// Draw again in a frame's time. Many callers in one frame make one tick.
    pub fn animate(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.ticking, true) {
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FRAME).await;
            let _ = this.update(cx, |this, cx| {
                this.ticking = false;
                cx.notify();
            });
        })
        .detach();
    }

    /// Show a toast. One with the `id` of a toast on the screen takes its place and its own time.
    pub fn toast(&mut self, tone: Tone, text: String, id: Option<String>, cx: &mut Context<Self>) {
        self.next_toast += 1;
        let number = self.next_toast;
        let toast = Toast {
            number,
            id,
            tone,
            text,
        };
        let same = |t: &&mut Toast| toast.id.is_some() && t.id == toast.id;
        match self.toasts.iter_mut().find(same) {
            Some(old) => *old = toast,
            None => self.toasts.push(toast),
        }
        if self.toasts.len() > TOASTS {
            self.toasts.remove(0);
        }
        if !self.toasts_held {
            self.time_toast(number, cx);
        }
    }

    /// A dialog of Kubiq is open: the user decides something about this space in it.
    pub(super) fn trusted(&self) -> bool {
        self.pick.is_some() || self.phase == Phase::Consent
    }

    /// Take away what the script can have over the dialog of Kubiq that comes now.
    fn clear_way(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = false;
        // What the pointer drags is painted over all.
        cx.stop_active_drag(window);
        self.hold_toasts(cx);
    }

    /// No toast is over a dialog of Kubiq. The ones that waited get their whole time after it.
    fn hold_toasts(&mut self, cx: &mut Context<Self>) {
        let hold = self.trusted();
        if self.toasts_held == hold {
            return;
        }
        self.toasts_held = hold;
        // With a new number, no timer from before takes them away.
        for ix in 0..self.toasts.len() {
            self.next_toast += 1;
            let number = self.next_toast;
            self.toasts[ix].number = number;
            if !hold {
                self.time_toast(number, cx);
            }
        }
    }

    fn time_toast(&self, number: u64, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TOAST).await;
            let _ = this.update(cx, |this, cx| {
                this.toasts.retain(|t| t.number != number);
                cx.notify();
            });
        })
        .detach();
    }

    /// Is the keyboard in this space, or nowhere? Else a dialog of the space does not take it: what
    /// the user types is for another place, such as a terminal.
    fn has_keyboard(&self, window: &Window, cx: &App) -> bool {
        window.focused(cx).is_none() || self.focus.contains_focused(window, cx)
    }

    /// Fill the prompt in front. While the dialog of Kubiq is over it, it waits.
    fn seed_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.prompt_waits = self.pick.is_some();
        if self.prompt_waits {
            return;
        }
        let take = self.has_keyboard(window, cx);
        if let Some((
            _,
            Dialog::Prompt {
                value, placeholder, ..
            },
        )) = self.dialogs.front()
        {
            let (value, placeholder) = (value.clone(), placeholder.clone());
            self.prompt.update(cx, |input, cx| {
                input.set_placeholder(placeholder, window, cx);
                input.set_value(value, window, cx);
                if take {
                    input.focus(window, cx);
                }
            });
        }
    }

    pub fn answer_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.prompt.read(cx).value().to_string();
        self.answer(Some(Value::String(typed)), window, cx);
    }

    /// Answer the dialog in front. The next one takes its place.
    pub fn answer(&mut self, value: Option<Value>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((dialog, _)) = self.dialogs.pop_front() {
            self.request(
                Request::Answer {
                    instance: self.instance,
                    dialog,
                    value,
                },
                cx,
            );
            self.seed_prompt(window, cx);
        }
    }

    /// A prompt that came while the dialog of Kubiq was open has not been filled yet.
    fn show_waiting_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.prompt_waits {
            self.seed_prompt(window, cx);
        }
    }

    fn close_pick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        (self.pick, self.marked, self.step) = (None, None, None);
        (self.setup, self.trouble) = (None, None);
        self.more_below = false;
        self.keep = false;
        self.secret
            .update(cx, |input, cx| input.set_value("", window, cx));
        // The field keeps no keyboard for the next dialog.
        let before = self.before_pick.take();
        if self.picker.contains_focused(window, cx)
            || self.secret.focus_handle(cx).is_focused(window)
        {
            before
                .unwrap_or_else(|| self.focus.clone())
                .focus(window, cx);
        }
    }

    /// Answer the dialog of the picker. An empty list is a cancel. The Messages tab does not get the
    /// answer, because it can be a path or a secret.
    pub fn choose(&mut self, chosen: Vec<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.reply(chosen, None, window, cx);
    }

    /// Answer the dialog of an agent's setup with a yes, when each question has an answer.
    pub fn answer_setup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, ask)) = &self.pick else {
            return;
        };
        if let (PickWhat::Setup { start }, Some(form)) = (&ask.what, &self.setup)
            && form.ready(start)
        {
            let setup = Box::new(form.setup.clone());
            self.reply(Vec::new(), Some(setup), window, cx);
        }
    }

    /// Escape: close the list that is down, or else cancel the dialog.
    pub fn escape_pick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.shut_list(window, cx) {
            self.choose(Vec::new(), window, cx);
        }
    }

    /// Did the dialog or the card just come on screen? A click then was for what stood there before
    /// it. The time starts with the first frame that shows it, and again after a frame without it.
    pub fn just_asked(&self, cx: &App) -> bool {
        let shown = self.shown.as_ref().and_then(|it| it.upgrade());
        let since = shown.and_then(|it| *it.read(cx));
        since.is_none_or(|at| cx.background_executor().now() - at < SETTLE)
    }

    /// Does the dialog of Kubiq go on below what is on screen?
    pub fn more_below(&self) -> bool {
        self.more_below
    }

    /// May this frame draw the dialog of Kubiq or the card? It can only when no other space has one in
    /// front of this window.
    fn come_to_front(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        (self.shown, self.behind) = (None, None);
        if !self.trusted() {
            return;
        }
        let me = cx.entity_id();
        if let Some((_, other)) = front::holder(window, cx).filter(|(space, _)| *space != me) {
            let other = other.upgrade();
            self.behind = other.map(|it| cx.observe_release(&it, |_, _, cx| cx.notify()));
            return;
        }
        let key = match (&self.phase, &self.pick) {
            (Phase::Consent, _) => ElementId::NamedInteger("space-card".into(), self.card),
            (_, Some((pick, _))) => ElementId::NamedInteger("space-dialog".into(), *pick),
            _ => return,
        };
        let shown = window
            .use_keyed_state(key, cx, |_, _| Shown::None)
            .downgrade();
        front::take(me, shown.clone(), window, cx);
        self.shown = Some(shown);
    }

    fn reply(
        &mut self,
        chosen: Vec<String>,
        setup: Option<Box<Setup>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((pick, ask)) = &self.pick else {
            return;
        };
        let pick = *pick;
        let remember = self.keep && ask.what.keeps() && (!chosen.is_empty() || setup.is_some());
        self.close_pick(window, cx);
        self.show_waiting_prompt(window, cx);
        let instance = self.instance;
        let answer = |chosen, setup| Request::Picked {
            instance,
            pick,
            chosen: Chosen(chosen),
            remember,
            setup,
        };
        self.trace(true, &answer(Vec::new(), None), cx);
        (self.send)(answer(chosen, setup));
        cx.notify();
    }

    pub fn answer_secret(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.secret.read(cx).value().to_string();
        if !typed.is_empty() {
            self.choose(vec![typed], window, cx);
        }
    }

    /// Take back what the user selected before. It holds at the next call.
    pub fn unpick(&mut self, key: String, cx: &mut Context<Self>) {
        self.selected.retain(|held| held.key != key);
        let instance = self.instance;
        self.request(Request::Unpick { instance, key }, cx);
    }

    /// Remember what the user chose in the card, for the next one.
    fn keep_chosen(&mut self) {
        for row in &self.consent {
            let allow = !self.denied.contains(&row.key);
            let chosen = (row.hash.clone(), allow);
            self.chosen.insert(row.key.clone(), chosen);
        }
    }

    /// Does the row start with a no? A strong one does, so that an allow is always a choice. A row that
    /// is new or that changed since the user answered does too, or it would pass as one from before.
    fn starts_denied(&self, row: &PermissionRow) -> bool {
        if let Some(allowed) = row.answered {
            return !allowed;
        }
        match self.chosen.get(&row.key) {
            Some((hash, allow)) if *hash == row.hash => !allow,
            _ => row.risk == Risk::High || row.again || !self.chosen.is_empty(),
        }
    }

    /// Set one row of the card. A yes needs a click for this card.
    pub fn set_grant(&mut self, key: &str, allow: bool, cx: &mut Context<Self>) {
        match allow {
            false => self.denied.insert(key.to_string()),
            true if self.just_asked(cx) => false,
            true => self.denied.remove(key),
        };
        cx.notify();
    }

    /// The button of the card.
    pub fn press_consent(&mut self, cx: &mut Context<Self>) {
        if !self.just_asked(cx) {
            self.answer_consent(cx);
        }
    }

    pub fn answer_consent(&mut self, cx: &mut Context<Self>) {
        self.keep_chosen();
        let grants = std::mem::take(&mut self.consent)
            .into_iter()
            .map(|r| r.answer(!self.denied.contains(&r.key)))
            .collect();
        self.phase = Phase::Loading;
        self.review = None;
        let (instance, remember) = (self.instance, self.remember);
        self.request(
            Request::Consent {
                instance,
                grants,
                remember,
            },
            cx,
        );
    }

    /// Open the card again with every answer, to change one.
    pub fn review_permissions(&mut self, cx: &mut Context<Self>) {
        if matches!(self.phase, Phase::Ready | Phase::Crashed(_)) {
            self.review = Some(self.phase.clone());
            let (instance, open) = (self.instance, true);
            self.request(Request::Permissions { instance, open }, cx);
        }
    }

    /// Close the card with no change.
    pub fn keep_permissions(&mut self, cx: &mut Context<Self>) {
        if let Some(phase) = self.review.take() {
            self.phase = phase;
            self.consent.clear();
            self.reloading = false;
            let (instance, open) = (self.instance, false);
            self.request(Request::Permissions { instance, open }, cx);
            cx.notify();
        }
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.load_error = None;
        if matches!(self.phase, Phase::Crashed(_)) {
            self.phase = Phase::Loading;
        }
        self.reloading = self.phase == Phase::Ready;
        self.request(
            Request::Reload {
                instance: self.instance,
            },
            cx,
        );
    }

    /// The commands of the script as the menu lists them: the pinned ones first.
    pub fn menu_commands(&self) -> Vec<&Command> {
        let mut all: Vec<&Command> = self.commands.iter().collect();
        all.sort_by_key(|c| !c.pinned);
        all
    }

    pub fn run_command(&mut self, id: String, cx: &mut Context<Self>) {
        self.menu = false;
        self.request(
            Request::Command {
                instance: self.instance,
                id,
            },
            cx,
        );
    }

    pub fn change_layout(&mut self, change: LayoutChange, cx: &mut Context<Self>) {
        panels::commit(&mut self.layout, &change);
        self.request(
            Request::Layout {
                instance: self.instance,
                change,
            },
            cx,
        );
    }

    pub fn copy(&mut self, text: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        // Of the interface and not of the space: a person sees each time that the clipboard changed.
        self.toast(Tone::Info, "Copied".into(), Some("copied".into()), cx);
        cx.notify();
    }

    /// Show a file in the editor: of the project of this space, or of the one in front for a space of
    /// the application.
    pub fn open_file(&mut self, path: String, line: Option<u32>, cx: &mut Context<Self>) {
        let project = self.project;
        let text = format!("`{path}` cannot open. This space is open in no project.");
        let files = self.files.clone();
        let Some(files) = files.filter(|_| project.is_some() || self.is_app()) else {
            return self.log(Level::Warn, text, cx);
        };
        let this = cx.weak_entity();
        // The window is in the middle of its own change, and the editor is a part of it.
        cx.defer(move |cx| {
            if !files(project, path, line, cx) {
                let _ = this.update(cx, |this, cx| this.log(Level::Warn, text, cx));
            }
        });
    }

    /// Open a web address. Kubiq shows it, and the user selects the browser.
    fn open_link(&mut self, url: String, cx: &mut Context<Self>) {
        let Some(links) = self.links.clone() else {
            return;
        };
        let (this, instance) = (cx.weak_entity(), self.instance);
        // The window is in the middle of its own change.
        cx.defer(move |cx| {
            if !links(instance, url, cx) {
                let text = "A link was not opened, because a dialog of Kubiq is open.".to_string();
                let _ = this.update(cx, |this, cx| this.log(Level::Warn, text, cx));
            }
        });
    }

    /// A click on a link in a text of the space: a file of the project, or a web page.
    pub fn follow(&mut self, link: &str, cx: &mut Context<Self>) {
        if let Some((path, line)) = kubiq_spaces::editor::parse(link) {
            self.open_file(path, line, cx);
        } else if let Some(url) = kubiq_spaces::links::clean(link) {
            self.open_link(url.to_string(), cx);
        } else {
            let text = "A link names no web address and no file of the project.".to_string();
            self.log(Level::Warn, text, cx);
        }
    }

    /// Run a command by its key. A canvas asks before it takes a key, and a field takes its own
    /// keys before anyone asks.
    pub fn command_key(&mut self, key: &gpui::Keystroke, cx: &mut Context<Self>) -> bool {
        let m = key.modifiers;
        // A plain letter belongs to whoever types it.
        if !(m.secondary(cx) || m.control || m.alt) && key.key.len() == 1 {
            return false;
        }
        let mut name = String::new();
        for (on, word) in [
            (m.secondary(cx) || m.control, "mod+"),
            (m.alt, "alt+"),
            (m.shift, "shift+"),
        ] {
            if on {
                name.push_str(word);
            }
        }
        name.push_str(&key.key);
        let hit = self
            .commands
            .iter()
            .find(|c| {
                c.key
                    .as_ref()
                    .is_some_and(|k| k.eq_ignore_ascii_case(&name))
            })
            .map(|c| c.id.clone());
        hit.map(|id| self.run_command(id, cx)).is_some()
    }
}

impl Focusable for SpaceView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// The panels of a space. Each change of the space draws them again. A frame for something else, as
/// a new reading in the Stats tab, uses what they drew last.
struct Body(WeakEntity<SpaceView>);

impl Render for Body {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let drawn = self.0.update(cx, |s, cx| {
            s.drawn.set(0);
            panels::body(s, cx).into_any_element()
        });
        div().size_full().children(drawn.ok())
    }
}

impl Render for SpaceView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.hold_toasts(cx);
        self.come_to_front(window, cx);
        let places = self.meter.places.clone();
        let whole = canvas(
            move |bounds, window, _| places.stands(Spot::Space, bounds, window),
            |_, _, _, _| {},
        );
        div()
            .size_full()
            .flex()
            .flex_col()
            .relative()
            .bg(theme::app_bg())
            .child(whole.absolute().inset_0())
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, _, cx| {
                if this.command_key(&e.keystroke, cx) {
                    cx.stop_propagation();
                }
            }))
            .child(panels::title_row(self, cx))
            .children(overlay::banner(self, cx))
            .child(div().flex_1().min_h(px(0.)).relative().map(|this| {
                // A native browser is shown for as long as each frame of the window lays it
                // out, and a cached view skips that.
                match self.pages.values().any(Page::is_live) {
                    true => this.child(self.body.clone()),
                    false => this.child(
                        self.body
                            .clone()
                            .cached(StyleRefinement::default().size_full()),
                    ),
                }
            }))
            .child(panels::status_line(self, cx))
            .children(overlay::layers(self, window, cx))
    }
}
