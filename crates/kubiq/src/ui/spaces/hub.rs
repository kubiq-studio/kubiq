//! The open spaces of one window.
//!
//! One loop takes every event and gives it to the space it names. Whoever makes the hub gives the
//! two ends of the channel, so a test can feed it by hand.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use crate::theme;
use gpui::{App, AppContext as _, Context, Entity, Rgba, Window};
use kubiq_proto::ids::ProjectId;
use kubiq_proto::spaces::SpaceSettings;
use kubiq_spaces::proto::{Event, InstanceId, Request};
use kubiq_spaces::scopes::Effective;
use kubiq_spaces::work::{Progress, WorkOp, WorkReply};

use crate::ui::spaces::setup::Probe;
use crate::ui::spaces::view::{OpenFile, OpenLink, Phase, Send, SpaceView};

/// The time between two batches of events. The window draws at most once for each batch, whatever a
/// script sends.
const FRAME: Duration = Duration::from_millis(16);
/// How long one batch may take. What is left comes in the next one, in order.
const BATCH: Duration = Duration::from_millis(8);

/// What to do with the answer to a [`WorkOp`]. The error is a sentence for the user.
type Then = Box<dyn FnOnce(Result<WorkReply, String>, &mut Window, &mut App)>;

/// Whoever waits for a long work hears how far it is.
type Heard = Rc<dyn Fn(Progress, &mut App)>;

pub struct Hub {
    send: Send,
    /// Who waits for which answer.
    asked: HashMap<u64, Then>,
    tickets: u64,
    /// Who hears how far a long work is.
    heard: HashMap<u64, Heard>,
    /// The files with changes that the editors of the window did not save, by their full path.
    pub unsaved: BTreeSet<PathBuf>,
    /// The space whose tab comes forward. The docks take it.
    pub raise: Option<InstanceId>,
    /// In the order of their tabs.
    pub open: Vec<(InstanceId, Entity<SpaceView>)>,
    pub active: Option<InstanceId>,
    /// The spaces that an agent opened in a project that was not in front. One of the application
    /// comes forward when its manifest says that it is one.
    pub behind: BTreeSet<InstanceId>,
    /// The project in front. For a linked workspace it is the project that owns it.
    project: Option<ProjectId>,
    /// The folder that holds the project in front, when it is on this machine. A new space goes
    /// beside the project until the user picks another place.
    pub beside: Option<String>,
    /// The projects of this machine that the window has open, with their folders.
    pub projects: Vec<(ProjectId, String)>,
    /// The switches of the settings.
    rules: SpaceSettings,
    /// Does the library show the built-in examples?
    examples: bool,
    next: InstanceId,
    dark: Option<bool>,
    /// Asks for the models of a harness, for the dialog of a start.
    pub probe: Option<Probe>,
    /// Opens a file of a project in the editor of the window.
    pub files: Option<OpenFile>,
    /// Opens a web address in the browser that the user selects.
    pub links: Option<OpenLink>,
}

impl Hub {
    pub fn new(send: Send) -> Self {
        crate::ui::spaces::kit::register();
        Hub {
            send,
            asked: HashMap::new(),
            tickets: 0,
            heard: HashMap::new(),
            unsaved: BTreeSet::new(),
            raise: None,
            open: Vec::new(),
            active: None,
            behind: BTreeSet::new(),
            project: None,
            beside: None,
            projects: Vec::new(),
            rules: SpaceSettings::default(),
            examples: false,
            next: 1,
            dark: None,
            probe: None,
            files: None,
            links: None,
        }
    }

    /// A hub that takes every event of `rx`, in one loop. It closes its spaces when it goes.
    pub fn connected(
        send: Send,
        rx: flume::Receiver<Event>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.on_release(|hub, cx| {
            for (_, view) in std::mem::take(&mut hub.open) {
                view.update(cx, |view, cx| view.close(cx));
            }
        })
        .detach();
        cx.spawn_in(window, async move |hub, cx| {
            let mut waiting = VecDeque::new();
            loop {
                if waiting.is_empty() {
                    match rx.recv_async().await {
                        Ok(first) => waiting.push_back(first),
                        Err(_) => break,
                    }
                }
                // What a step of the script sent comes as one frame, and not as many.
                waiting.extend(rx.try_iter());
                let begun = Instant::now();
                let kept = hub.update_in(cx, |hub, window, cx| {
                    hub.tell_theme();
                    hub.deliver_some(&mut waiting, BATCH, window, cx);
                });
                if kept.is_err() {
                    break;
                }
                // A batch that took long is followed by a pause of the same length, so that the
                // window draws and the other panels have half of the thread.
                let pause = begun.elapsed().max(FRAME);
                cx.background_executor().timer(pause).await;
            }
        })
        .detach();
        Hub::new(send)
    }

    /// Take what the window shows now: its project, and the switches of the settings. `examples` is
    /// `Enable dev settings`.
    pub fn follow(
        &mut self,
        project: Option<ProjectId>,
        rules: &SpaceSettings,
        examples: bool,
        cx: &mut Context<Self>,
    ) {
        if self.project != project {
            self.project = project;
            cx.notify();
        }
        if self.rules != *rules {
            self.rules = rules.clone();
            cx.notify();
        }
        if self.examples != examples {
            self.examples = examples;
            cx.notify();
        }
    }

    /// Does the library show the built-in examples?
    pub fn examples(&self) -> bool {
        self.examples
    }

    /// The project in front. A space that opens now runs under it.
    pub fn project(&self) -> Option<ProjectId> {
        self.project
    }

    /// Do the settings let the space `id` run under the project in front?
    pub fn allows(&self, id: &str) -> bool {
        self.effective(self.project, id).enabled
    }

    /// What the settings say about the space `id` under a project.
    pub fn effective(&self, project: Option<ProjectId>, id: &str) -> Effective {
        self.rules.effective(project, id)
    }

    /// The space of this path under this project, when it is open. One of the application is under
    /// each project.
    pub fn find(
        &self,
        path: &str,
        project: Option<ProjectId>,
        cx: &App,
    ) -> Option<(InstanceId, Entity<SpaceView>)> {
        let of = |v: &Entity<SpaceView>| {
            let v = v.read(cx);
            v.path == path && (v.is_app() || v.project == project)
        };
        self.open.iter().find(|(_, v)| of(v)).cloned()
    }

    /// Open a space under a project and bring it forward. One that is open already comes forward as
    /// it is. The same path under another project is another space, unless it is one of the
    /// application.
    pub fn open(
        &mut self,
        path: String,
        project: Option<ProjectId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<SpaceView> {
        if let Some((id, view)) = self.find(&path, project, cx) {
            self.show(id, cx);
            return view;
        }
        self.tell_theme();
        let instance = self.next;
        self.next += 1;
        let send = self.send.clone();
        let (probe, files) = (self.probe.clone(), self.files.clone());
        let links = self.links.clone();
        let view = cx.new(|cx| {
            let mut view = SpaceView::new(instance, path.clone(), project, send, window, cx);
            view.probe = probe;
            view.files = files;
            view.links = links;
            view
        });
        self.open.push((instance, view.clone()));
        self.show(instance, cx);
        (self.send)(Request::Open {
            instance,
            path,
            project: project.map(|id| id.to_string()),
        });
        view
    }

    /// Bring a space that is open to the front.
    pub fn show(&mut self, instance: InstanceId, cx: &mut Context<Self>) {
        (self.active, self.raise) = (Some(instance), Some(instance));
        cx.notify();
    }

    /// Ask the host about files. The own spaces of `project` are on its list too. `then` runs after
    /// the update in which the answer came, so it may use the hub.
    pub fn ask(
        &mut self,
        project: Option<ProjectId>,
        op: WorkOp,
        then: impl FnOnce(Result<WorkReply, String>, &mut Window, &mut App) + 'static,
    ) -> u64 {
        self.tickets += 1;
        self.asked.insert(self.tickets, Box::new(then));
        (self.send)(Request::Work {
            ticket: self.tickets,
            project: project.map(|id| id.to_string()),
            op,
        });
        self.tickets
    }

    /// Hear how far the work of a ticket is, until its answer comes.
    pub fn hear(&mut self, ticket: u64, heard: impl Fn(Progress, &mut App) + 'static) {
        self.heard.insert(ticket, Rc::new(heard));
    }

    /// Ask the host to stop a work. Its answer still comes.
    pub fn stop(&mut self, ticket: u64) {
        (self.send)(Request::CancelWork { ticket });
    }

    /// Run the source of an open space again, also when its instance has ended.
    pub fn restart(&mut self, instance: InstanceId, cx: &mut Context<Self>) {
        let Some((_, view)) = self.open.iter().find(|(id, _)| *id == instance) else {
            return;
        };
        let (path, project) = {
            let view = view.read(cx);
            (view.path.clone(), view.opened_in.map(|id| id.to_string()))
        };
        let ended = view.read(cx).phase == Phase::Closed;
        view.update(cx, |view, cx| match ended {
            true => {
                view.phase = Phase::Loading;
                let open = Request::Open {
                    instance,
                    path,
                    project,
                };
                view.request(open, cx);
            }
            false => view.reload(cx),
        });
    }

    /// Has an editor changes in a file of this folder that it did not save?
    pub fn has_unsaved(&self, folder: &str) -> bool {
        let within = |file: &PathBuf| crate::app::relative_to_root(file, folder).is_some();
        self.unsaved.iter().any(within)
    }

    pub fn close(&mut self, instance: InstanceId, cx: &mut Context<Self>) {
        let Some(at) = self.open.iter().position(|(id, _)| *id == instance) else {
            return;
        };
        let (_, view) = self.open.remove(at);
        self.behind.remove(&instance);
        view.update(cx, |v, cx| v.close(cx));
        if self.active == Some(instance) {
            self.active = self
                .open
                .get(at.min(self.open.len().saturating_sub(1)))
                .map(|o| o.0);
        }
        cx.notify();
    }

    pub fn front(&self) -> Option<&Entity<SpaceView>> {
        self.open
            .iter()
            .find(|(id, _)| Some(*id) == self.active)
            .map(|(_, v)| v)
    }

    /// Take what came since the last frame.
    pub fn deliver_all(&mut self, events: Vec<Event>, window: &mut Window, cx: &mut Context<Self>) {
        self.deliver_some(&mut events.into(), Duration::MAX, window, cx);
    }

    /// Take events from the front until the time is up, one at least. The spaces do the work that is
    /// for a surface and not for an event once, at the end.
    ///
    /// Of the pictures of one page only the last one is seen, so only that one is decoded.
    pub fn deliver_some(
        &mut self,
        events: &mut VecDeque<Event>,
        time: Duration,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let page = |event: &Event| match event {
            Event::HtmlFrame {
                instance, surface, ..
            } => Some((*instance, surface.clone())),
            _ => None,
        };
        let last: HashMap<_, usize> = events
            .iter()
            .enumerate()
            .filter_map(|(i, event)| Some((page(event)?, i)))
            .collect();
        let begun = Instant::now();
        let mut touched: Vec<Entity<SpaceView>> = Vec::new();
        let mut i = 0;
        while let Some(event) = events.pop_front() {
            let event = match event {
                Event::WorkProgress { ticket, progress } => {
                    if let Some(heard) = self.heard.get(&ticket).cloned() {
                        window.defer(cx, move |_, cx| heard(progress, cx));
                    }
                    i += 1;
                    continue;
                }
                Event::Work { ticket, result } => {
                    self.heard.remove(&ticket);
                    if let Some(then) = self.asked.remove(&ticket) {
                        window.defer(cx, move |window, cx| then(result, window, cx));
                    }
                    i += 1;
                    continue;
                }
                event => event,
            };
            let to = event.instance();
            let read = matches!(event, Event::Opened { .. });
            let seen = page(&event).is_none_or(|p| last[&p] == i);
            if let Some((_, view)) = self.open.iter().find(|(id, _)| Some(*id) == to && seen) {
                view.update(cx, |view, cx| view.take(event, window, cx));
                if !touched.contains(view) {
                    touched.push(view.clone());
                }
            }
            if let Some(id) = to.filter(|_| read) {
                self.settle_app(id, cx);
            }
            i += 1;
            if begun.elapsed() >= time {
                break;
            }
        }
        for view in touched {
            view.update(cx, |view, cx| view.settle(window, cx));
        }
    }

    /// The manifest of a space was read. One of the application runs once in the window, so a second
    /// one of the same path closes, and the first one stands for it.
    fn settle_app(&mut self, instance: InstanceId, cx: &mut Context<Self>) {
        let behind = self.behind.remove(&instance);
        let view = self.open.iter().find(|(id, _)| *id == instance);
        let Some(view) = view.map(|(_, view)| view.read(cx)).filter(|v| v.is_app()) else {
            return;
        };
        let path = view.path.clone();
        let same = |v: &SpaceView| v.instance != instance && v.is_app() && v.path == path;
        let first = self.open.iter().find(|(_, v)| same(v.read(cx)));
        let first = first.map(|(id, _)| *id);
        let front = behind || self.active == Some(instance);
        if first.is_some() {
            self.close(instance, cx);
        }
        if front && (behind || first.is_some()) {
            self.show(first.unwrap_or(instance), cx);
        }
    }

    pub fn deliver(&mut self, event: Event, window: &mut Window, cx: &mut Context<Self>) {
        self.deliver_all(vec![event], window, cx);
    }

    /// Tell the scripts the palette, when it changed.
    pub fn tell_theme(&mut self) {
        let dark = theme::Theme::current().is_dark();
        if self.dark.replace(dark) != Some(dark) {
            (self.send)(Request::Theme {
                dark,
                tokens: tokens(),
            });
        }
    }
}

/// The theme's tokens for a page, as `#rrggbb`. A soft colour is laid over the panel first, because
/// a page has no ground of ours to let through.
fn tokens() -> BTreeMap<String, String> {
    let ground = theme::pane_bg();
    let hex = |c: Rgba| {
        let over = |top: f32, under: f32| {
            ((top * c.a + under * (1.0 - c.a)).clamp(0.0, 1.0) * 255.0).round() as u8
        };
        format!(
            "#{:02x}{:02x}{:02x}",
            over(c.r, ground.r),
            over(c.g, ground.g),
            over(c.b, ground.b)
        )
    };
    [
        ("app-bg", theme::app_bg()),
        ("pane-bg", theme::pane_bg()),
        ("surface", theme::surface()),
        ("surface-raised", theme::surface_raised()),
        ("hover", theme::hover()),
        ("selected", theme::selected()),
        ("text", theme::text()),
        ("text-muted", theme::text_muted()),
        ("text-faint", theme::text_faint()),
        ("on-accent", theme::on_accent()),
        ("accent", theme::accent()),
        ("accent-soft", theme::accent_soft()),
        ("border", theme::border()),
        ("border-focus", theme::border_focus()),
        ("success", theme::success()),
        ("success-soft", theme::success_soft()),
        ("warning", theme::warning()),
        ("warning-soft", theme::warning_soft()),
        ("danger", theme::danger()),
        ("danger-soft", theme::danger_soft()),
        ("info", theme::info()),
        ("info-soft", theme::info_soft()),
        ("chart-1", theme::db_chart(1)),
        ("chart-2", theme::db_chart(2)),
        ("chart-3", theme::db_chart(3)),
        ("chart-4", theme::db_chart(4)),
    ]
    .into_iter()
    .map(|(name, colour)| (name.to_string(), hex(colour)))
    .collect()
}
