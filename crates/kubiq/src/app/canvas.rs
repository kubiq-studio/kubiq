//! An agent's canvas, as the window runs it: the tab, the web panel behind it, the requests of the
//! toolbar and of the prompt line, and the two directions of messages.
//!
//! ```text
//! Open ── Watch ──▶ host ── Doc, Comments ──▶ the tab
//!   the document names its packs ── EnsureWebBundle ──▶ the local host
//!   open_session ▸ set_pack_root ▸ a child webview, or the external browser
//!              ◀── Ready                 the chrome mounted
//!   ToCanvas::Open { doc, comments } ──▶
//!              ◀── Event, Comment, …     each one a `CanvasRequest`, after its limits
//! ```
//!
//! The frames come from a page that an agent wrote, so [`AppState::canvas_frame`] trusts none of
//! them. An event of the page goes to the host as data. A picture goes into the conversation only
//! after the user pressed *Pin to chat*.
//!
//! The card and the tab are `ui/conversation/canvas.rs`. The state is `state/canvas.rs`.

use std::sync::Arc;
use std::time::Duration;
use web_time::Instant;

use gpui::{AppContext as _, Context, Window};
use gpui_component::input::{InputEvent, InputState};
use kubiq_proto::canvas::{CanvasEvent, CanvasId, CanvasRecord, CanvasRequest, Pack};
use kubiq_proto::messages::Message;
use kubiq_proto::work::AgentId;

use super::{AppState, HostRef};
use crate::state::canvas::{self, Prompt, Session, Tab, panel_key};
use crate::state::dock::PanelKind;
use crate::state::settings::Status;
use crate::state::web_panel::BundleState;
use crate::theme::Theme;
use crate::ui::web_view;
use crate::web_export::{
    self,
    bridge::{self, CanvasPalette, FromCanvas, ToCanvas},
};

/// How often the window reads the frames that the chrome sent. See `web_panel::DRAIN`.
const DRAIN: Duration = Duration::from_millis(250);
/// How long a page has for a look. The chrome gives up after 13 s, and the host after
/// [`kubiq_proto::canvas::LOOK_TIMEOUT_SECS`]. The answer in words must arrive before that.
const LOOK_WAIT: Duration = Duration::from_millis(13_800);
/// How long a page has for the picture that *Pin to chat* asks for.
const PIN_WAIT: Duration = Duration::from_secs(10);

impl AppState {
    // ── The record ──────────────────────────────────────────────

    /// The record of a canvas, from the transcript that has its card.
    pub fn canvas_record(&self, agent: AgentId, id: &CanvasId) -> Option<&Arc<CanvasRecord>> {
        self.projects
            .values()
            .find_map(|open| open.conversations.get(&agent))?
            .canvas(id)
    }

    /// Ask something of a canvas. The host that runs the conversation gets it.
    pub fn ask_canvas(&self, agent_id: AgentId, id: &CanvasId, request: CanvasRequest) {
        self.bus.send(Message::Canvas {
            agent_id,
            canvas_id: id.clone(),
            request: Box::new(request),
        });
    }

    fn ask_tab(&self, key: &str, request: CanvasRequest) {
        if let Some(tab) = self.canvases.tabs.get(key) {
            self.ask_canvas(tab.agent, &tab.canvas, request);
        }
    }

    // ── The tab ─────────────────────────────────────────────────

    /// Open the tab of a canvas, or bring it forward.
    pub fn open_canvas(&mut self, agent: AgentId, id: &CanvasId, cx: &mut Context<Self>) {
        if self.place(cx).is_none() {
            return;
        }
        let key = panel_key(agent, id);
        self.canvases
            .tabs
            .entry(key.clone())
            .or_insert_with(|| Tab::new(agent, id.clone()));
        self.open_ext_panel(key.clone(), cx);
        self.advance_canvas(&key, cx);
    }

    /// The panel of a canvas closed. The canvas itself stays.
    pub fn closed_canvas(&mut self, key: &str) {
        self.ask_tab(key, CanvasRequest::Leave);
        self.canvases.tabs.remove(key);
        web_view::close(key);
    }

    /// The conversation is gone, so its canvases are too.
    pub(super) fn close_canvases_of(&mut self, agent: AgentId, cx: &mut Context<Self>) {
        for key in self.canvas_keys(|tab| tab.agent == agent) {
            self.close_ext_panel(PanelKind::Extension(key), cx);
        }
    }

    /// The host stopped the canvases of this conversation, and with them the changes to this
    /// window. The next frame asks for them again.
    pub(super) fn rewatch_canvases(&mut self, agent: AgentId) {
        for tab in self.canvases.tabs.values_mut() {
            if tab.agent == agent {
                tab.watched = None;
            }
        }
    }

    fn canvas_keys(&self, pick: impl Fn(&Tab) -> bool) -> Vec<String> {
        let tabs = self.canvases.tabs.iter();
        tabs.filter(|(_, tab)| pick(tab))
            .map(|(key, _)| key.clone())
            .collect()
    }

    /// Give each tab what it waits for. Run from `render`, because a field and a browser need a
    /// `Window`.
    pub(super) fn settle_canvases(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let enabled = self.workbench.settings.host.canvas;
        let returned = enabled && !std::mem::replace(&mut self.canvases.enabled, enabled);
        for key in self.canvas_keys(|_| true) {
            if let Some(tab) = self.canvases.tabs.get_mut(&key) {
                if returned {
                    tab.watched = None;
                }
                if tab.prompt.is_none() {
                    tab.prompt = Some(prompt_field(&key, window, cx));
                }
            }
            self.advance_canvas(&key, cx);
            let Some(tab) = self.canvases.tabs.get_mut(&key) else {
                continue;
            };
            if web_view::SUPPORTED
                && tab.failed.is_none()
                && !web_view::is_open(&key)
                && let Some(session) = &tab.session
                && let Err(error) = web_view::open(&key, &session.url, window, cx)
            {
                tracing::warn!("canvas: no embedded browser: {error}");
                tab.failed = Some(error);
                cx.notify();
            }
        }
    }

    /// Take a tab as far as it can go now: watch the canvas, ask for its packs, open the session,
    /// and send the document to a chrome that is ready.
    fn advance_canvas(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(tab) = self.canvases.tabs.get(key) else {
            return;
        };
        let (agent, id) = (tab.agent, tab.canvas.clone());
        // A host that connects again is a new host, so this also watches after a reconnect.
        let host = Some(self.bus.host_of_agent(agent));
        if tab.watched != host && self.canvas_record(agent, &id).is_some() {
            self.ask_canvas(agent, &id, CanvasRequest::Watch);
            if let Some(tab) = self.canvases.tabs.get_mut(key) {
                tab.watched = host;
            }
        }

        let Some(tab) = self.canvases.tabs.get(key) else {
            return;
        };
        let packs = tab.packs();
        if packs.is_empty() || tab.failed.is_some() {
            return;
        }
        let mut roots = Vec::new();
        for pack in &packs {
            match self.web_panels.bundle(pack.app()) {
                BundleState::Ready { path } => roots.push((*pack, path)),
                BundleState::Unknown => self.ask_pack(*pack, cx),
                BundleState::Fetching { .. } | BundleState::Unavailable { .. } => {}
            }
        }
        if roots.len() < packs.len() {
            return;
        }

        let Some(tab) = self.canvases.tabs.get_mut(key) else {
            return;
        };
        let opened = match &mut tab.session {
            Some(session) => Ok(session),
            None => web_export::open_session(bridge::CANVAS_APP).map(|made| {
                // With no embedded browser the page is a window beside this one.
                if !web_view::SUPPORTED {
                    cx.open_url(&made.url);
                }
                cx.notify();
                tab.session.insert(Session {
                    token: made.token,
                    url: made.url,
                    ready: false,
                    packs: Default::default(),
                    stale: true,
                    palette: None,
                })
            }),
        };
        let served = opened.and_then(|session| {
            for (pack, root) in roots {
                if !session.packs.contains(&pack) {
                    web_export::set_pack_root(&session.token, pack, root)?;
                    session.packs.insert(pack);
                }
            }
            Ok(session)
        });
        let session = match served {
            Ok(session) => session,
            Err(error) => {
                tracing::warn!("canvas: the web panel cannot start: {error}");
                tab.failed = Some(format!("The canvas cannot start: {error}."));
                tab.session = None;
                web_view::close(key);
                cx.notify();
                return;
            }
        };
        if session.ready
            && session.stale
            && let Some(doc) = tab.doc.clone()
        {
            session.stale = false;
            let known = session.palette.is_some();
            let frame = match session.palette {
                Some(_) => ToCanvas::Doc { doc },
                None => {
                    let palette = CanvasPalette::of(&Theme::current());
                    session.palette = Some(palette.clone());
                    ToCanvas::Open {
                        doc,
                        comments: tab.comments.clone(),
                        palette,
                    }
                }
            };
            web_export::send(&session.token, bridge::canvas_to_value(&frame));
            // A comment that changed while the document waited for a pack was not sent.
            if known {
                let comments = tab.comments.clone();
                let frame = ToCanvas::Comments { comments };
                web_export::send(&session.token, bridge::canvas_to_value(&frame));
            }
            cx.notify();
        }
        self.drain_canvases_loop(cx);
    }

    /// Ask for the bundle of a pack. The browser is on this machine, so the local host fetches it,
    /// also for a canvas of a remote host.
    fn ask_pack(&mut self, pack: Pack, cx: &mut Context<Self>) {
        self.web_panels.bundles.insert(
            pack.app().to_string(),
            BundleState::Fetching {
                done: 0,
                total: 0,
                file: String::new(),
            },
        );
        let app = pack.app().to_string();
        self.bus
            .send_to(HostRef::Local, Message::EnsureWebBundle { app });
        cx.notify();
    }

    /// Send one frame to a chrome that has its document.
    fn send_canvas(&self, key: &str, frame: ToCanvas) -> bool {
        let tab = self.canvases.tabs.get(key).filter(|tab| tab.live());
        let session = tab.and_then(|tab| tab.session.as_ref());
        if let Some(session) = session {
            web_export::send(&session.token, bridge::canvas_to_value(&frame));
        }
        session.is_some()
    }

    // ── The toolbar and the prompt line ─────────────────────────

    /// Show the revision `by` places after the current one.
    pub fn step_canvas(&mut self, key: &str, by: isize) {
        let Some(tab) = self.canvases.tabs.get(key) else {
            return;
        };
        let next = self
            .canvas_record(tab.agent, &tab.canvas)
            .and_then(|record| canvas::neighbour(record, by));
        if let Some(number) = next {
            self.ask_tab(key, CanvasRequest::ShowRevision { number });
        }
    }

    pub fn toggle_canvas_comments(&mut self, key: &str, cx: &mut Context<Self>) {
        let on = self
            .canvases
            .tabs
            .get(key)
            .is_some_and(|tab| !tab.comment_mode);
        if self.send_canvas(key, ToCanvas::CommentMode { on })
            && let Some(tab) = self.canvases.tabs.get_mut(key)
        {
            tab.comment_mode = on;
            cx.notify();
        }
    }

    /// Start the page again. After a failure this starts everything again that failed.
    pub fn reload_canvas(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(tab) = self.canvases.tabs.get_mut(key) else {
            return;
        };
        tab.notice = None;
        // A page in a loop can stop the chrome too, which then hears no frame.
        let stuck = std::mem::take(&mut tab.hung);
        if tab.failed.take().is_some() || stuck {
            tab.session = None;
            web_view::close(key);
        }
        if tab.doc.is_none() {
            tab.watched = None;
        }
        for pack in tab.packs() {
            if let BundleState::Unavailable { .. } = self.web_panels.bundle(pack.app()) {
                self.web_panels.bundles.remove(pack.app());
            }
        }
        self.send_canvas(key, ToCanvas::Reload);
        self.advance_canvas(key, cx);
        cx.notify();
    }

    /// Open the page in the external browser again, after the user closed that window.
    pub fn show_canvas_outside(&self, key: &str, cx: &mut Context<Self>) {
        let tab = self.canvases.tabs.get(key);
        if let Some(session) = tab.and_then(|tab| tab.session.as_ref()) {
            cx.open_url(&session.url);
        }
    }

    /// Ask the page for a picture of itself, for the conversation. Only the user's click runs this.
    pub fn pin_canvas(&mut self, key: &str, cx: &mut Context<Self>) {
        let sent = self.send_canvas(key, ToCanvas::Snapshot);
        let Some(tab) = self.canvases.tabs.get_mut(key) else {
            return;
        };
        if !sent {
            tab.error("The page is not on screen yet, so there is no picture to pin.");
            cx.notify();
            return;
        }
        let asked = Instant::now();
        tab.pinning = Some(asked);
        cx.notify();
        let key = key.to_string();
        cx.spawn(async move |this: gpui::WeakEntity<Self>, cx| {
            cx.background_executor().timer(PIN_WAIT).await;
            let _ = this.update(cx, |this, cx| {
                if let Some(tab) = this.canvases.tabs.get_mut(&key)
                    && tab.pinning == Some(asked)
                {
                    tab.pinning = None;
                    tab.error("The page did not make a picture of itself.");
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// A request of the toolbar that needs no answer from the page.
    pub fn canvas_action(&mut self, key: &str, request: CanvasRequest, cx: &mut Context<Self>) {
        self.ask_tab(key, request);
        if let Some(tab) = self.canvases.tabs.get_mut(key) {
            tab.confirm_close = false;
        }
        cx.notify();
    }

    pub fn confirm_close_canvas(&mut self, key: &str, on: bool, cx: &mut Context<Self>) {
        if let Some(tab) = self.canvases.tabs.get_mut(key) {
            tab.confirm_close = on;
            cx.notify();
        }
    }

    pub fn dismiss_canvas_notice(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(tab) = self.canvases.tabs.get_mut(key) {
            tab.notice = None;
            cx.notify();
        }
    }

    /// Send the prompt line to the canvas agent. While the agent works, the host queues it.
    pub fn send_canvas_prompt(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.canvases.tabs.get_mut(key) else {
            return;
        };
        let Some(input) = tab.prompt.as_ref().map(|prompt| prompt.input.clone()) else {
            return;
        };
        let text = input.read(cx).value().to_string();
        if text.trim().is_empty() {
            return;
        }
        match canvas::message(&text) {
            Ok(text) => {
                tab.notice = None;
                self.ask_tab(key, CanvasRequest::Prompt { text });
                input.update(cx, |input, cx| input.set_value("", window, cx));
            }
            Err(reason) => tab.error(reason),
        }
        cx.notify();
    }

    // ── From the host ───────────────────────────────────────────

    /// The canvas family. Answers with the message when it belongs to another family.
    pub(super) fn receive_canvas(
        &mut self,
        message: Message,
        cx: &mut Context<Self>,
    ) -> Option<Message> {
        let Message::CanvasEvent {
            agent_id,
            canvas_id,
            event,
        } = message
        else {
            return Some(message);
        };
        let key = panel_key(agent_id, &canvas_id);
        let tab = self.canvases.tabs.get_mut(&key);
        match *event {
            // The record can be here before its card. The card then brings it.
            CanvasEvent::Changed(record) => {
                if let Some(held) = self
                    .projects
                    .values_mut()
                    .find_map(|open| open.conversations.get_mut(&agent_id))
                {
                    held.update_canvas(*record);
                }
            }
            CanvasEvent::Doc(doc) => {
                let tab = tab?;
                // The answer to a second `Watch`. The page keeps what the user did in it.
                if tab.doc.as_ref() == Some(&*doc) {
                    return None;
                }
                tab.doc = Some(*doc);
                (tab.comment_mode, tab.notice) = (false, None);
                // A chrome that hangs does not get the new page. In the external browser it gets
                // one from the user, because a new window for each revision is worse.
                if std::mem::take(&mut tab.hung) && web_view::SUPPORTED {
                    tab.session = None;
                    web_view::close(&key);
                }
                if let Some(session) = &mut tab.session {
                    session.stale = true;
                }
                self.advance_canvas(&key, cx);
            }
            CanvasEvent::Data { revision, data } => {
                let doc = tab?.doc.as_mut().filter(|doc| doc.revision == revision)?;
                doc.data = data.clone();
                self.send_canvas(&key, ToCanvas::Data { revision, data });
            }
            CanvasEvent::Comments(comments) => {
                tab?.comments = comments.clone();
                self.send_canvas(&key, ToCanvas::Comments { comments });
            }
            CanvasEvent::Look { look } => self.look_at_canvas(agent_id, &canvas_id, look, cx),
            CanvasEvent::Saved { path } => {
                self.toast(Status::Ok, &format!("Canvas saved in {path}"), cx);
            }
            CanvasEvent::Refused { reason } => match tab {
                Some(tab) => tab.error(reason),
                None => self.toast(Status::Error, &reason, cx),
            },
        }
        cx.notify();
        None
    }

    /// The agent wants to see its page. Only a live page can answer. For every other state the
    /// agent gets the reason at once.
    fn look_at_canvas(&mut self, agent: AgentId, id: &CanvasId, look: u64, cx: &mut Context<Self>) {
        let key = panel_key(agent, id);
        let reason = match self.canvases.tabs.get(&key) {
            None => Some("The canvas is not open in a window, so nobody can look at it."),
            Some(tab) if tab.failed.is_some() => Some("The window cannot show the page."),
            Some(tab) if tab.hung => Some("The page hangs. A script in it does not end."),
            Some(tab) if !tab.live() => {
                Some("The window still loads the page. Look again in a few seconds.")
            }
            Some(_) => None,
        };
        if let Some(reason) = reason {
            let result = Err(reason.to_string());
            self.ask_canvas(agent, id, CanvasRequest::Looked { look, result });
            return;
        }
        self.send_canvas(&key, ToCanvas::Look { look });
        if let Some(tab) = self.canvases.tabs.get_mut(&key) {
            tab.looks.insert(look);
        }
        cx.spawn(async move |this: gpui::WeakEntity<Self>, cx| {
            cx.background_executor().timer(LOOK_WAIT).await;
            let _ = this.update(cx, |this, _| {
                this.answer_look(&key, look, Err("The page did not answer in time.".into()));
            });
        })
        .detach();
    }

    /// Answer a look that is still open. Each look gets one answer.
    fn answer_look(
        &mut self,
        key: &str,
        look: u64,
        result: Result<Box<kubiq_proto::canvas::Looked>, String>,
    ) {
        let tab = self.canvases.tabs.get_mut(key);
        if tab.is_some_and(|tab| tab.looks.remove(&look)) {
            self.ask_tab(key, CanvasRequest::Looked { look, result });
        }
    }

    // ── From the page ───────────────────────────────────────────

    /// The loop that reads the frames, in the shape of `drain_web_frames_loop`.
    fn drain_canvases_loop(&mut self, cx: &mut Context<Self>) {
        if self.canvases.polling {
            return;
        }
        self.canvases.polling = true;
        cx.spawn(async move |this: gpui::WeakEntity<Self>, cx| {
            loop {
                cx.background_executor().timer(DRAIN).await;
                let running = this.update(cx, |this, cx| {
                    this.drain_canvases(cx);
                    let tabs = &mut this.canvases;
                    tabs.polling = tabs.tabs.values().any(|tab| tab.session.is_some());
                    tabs.polling
                });
                if !matches!(running, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    /// One pass: send a new palette, and act on the frames that came in.
    fn drain_canvases(&mut self, cx: &mut Context<Self>) {
        let palette = CanvasPalette::of(&Theme::current());
        for key in self.canvas_keys(|tab| tab.session.is_some()) {
            let Some(session) = self
                .canvases
                .tabs
                .get_mut(&key)
                .and_then(|tab| tab.session.as_mut())
            else {
                continue;
            };
            let token = session.token.clone();
            if session.palette.as_ref().is_some_and(|it| *it != palette) {
                session.palette = Some(palette.clone());
                let palette = palette.clone();
                let frame = bridge::canvas_to_value(&ToCanvas::Palette { palette });
                web_export::send(&token, frame);
            }
            for frame in web_export::receive(&token) {
                if let Some(frame) = bridge::decode_from_canvas(&frame) {
                    self.canvas_frame(&key, frame, cx);
                }
            }
        }
    }

    /// One frame of the chrome. The page can forge what is in it.
    pub fn canvas_frame(&mut self, key: &str, frame: FromCanvas, cx: &mut Context<Self>) {
        let Some(tab) = self.canvases.tabs.get_mut(key) else {
            return;
        };
        match frame {
            // It comes again when the browser loads the chrome again.
            FromCanvas::Ready => {
                if let Some(session) = &mut tab.session {
                    (session.ready, session.stale, session.palette) = (true, true, None);
                }
                (tab.comment_mode, tab.hung) = (false, false);
                self.advance_canvas(key, cx);
                cx.notify();
            }
            FromCanvas::Awake => {
                tab.hung = false;
                cx.notify();
            }
            FromCanvas::Event {
                revision,
                name,
                value,
            } => {
                if canvas::event_fits(&name, &value) {
                    let event = CanvasRequest::PageEvent {
                        revision,
                        name,
                        value,
                    };
                    self.ask_tab(key, event);
                } else {
                    tracing::debug!("canvas: dropped an event that is too large");
                }
            }
            FromCanvas::Comment { anchor, text } => {
                let anchor = canvas::trim_anchor(anchor);
                self.ask_with(key, &text, cx, |text| CanvasRequest::Comment {
                    anchor,
                    text,
                });
            }
            FromCanvas::Reply { number, text } => {
                self.ask_with(key, &text, cx, |text| CanvasRequest::ReplyComment {
                    number,
                    text,
                });
            }
            FromCanvas::Resolve { number, resolved } => {
                self.ask_tab(key, CanvasRequest::ResolveComment { number, resolved });
            }
            FromCanvas::CommentMode { on } => {
                tab.comment_mode = on;
                cx.notify();
            }
            FromCanvas::Looked { look, looked } => {
                self.answer_look(key, look, Ok(Box::new(canvas::trim_looked(looked))));
            }
            FromCanvas::Snapshot { snapshot } => {
                if tab.pinning.take().is_none() {
                    tracing::debug!("canvas: dropped a picture that nobody asked for");
                    return;
                }
                cx.notify();
                if canvas::snapshot_fits(&snapshot) {
                    self.ask_tab(key, CanvasRequest::Pin { snapshot });
                } else {
                    tab.error("The picture of the page is too large to pin.");
                }
            }
            FromCanvas::Error { message, page } => {
                let message = canvas::trim_error(&message);
                if page {
                    // The page wrote this text, so it must not look like a text of Kubiq.
                    tab.error(format!("The page reports: {message}"));
                } else {
                    tab.pinning = None;
                    tab.error(message);
                }
                cx.notify();
            }
            FromCanvas::Hung => {
                tab.hung = true;
                tab.pinning = None;
                for look in tab.looks.clone() {
                    let reason = "The page hangs. A script in it does not end.";
                    self.answer_look(key, look, Err(reason.to_string()));
                }
                cx.notify();
            }
            FromCanvas::Shortcut { key: chord } => match chord.as_str() {
                "w" => self.close_ext_panel(PanelKind::Extension(key.to_string()), cx),
                // The navigator needs a `Window`, so it waits for `apply_web_documents`.
                "k" => {
                    self.web_panels.shortcuts.push(chord);
                    cx.notify();
                }
                _ => {}
            },
            FromCanvas::Unknown => {}
        }
    }

    /// Send a text that the user wrote in the chrome, or say why it cannot go.
    fn ask_with(
        &mut self,
        key: &str,
        text: &str,
        cx: &mut Context<Self>,
        request: impl FnOnce(String) -> CanvasRequest,
    ) {
        match canvas::message(text) {
            Ok(text) => self.ask_tab(key, request(text)),
            Err(reason) => {
                if let Some(tab) = self.canvases.tabs.get_mut(key) {
                    tab.error(reason);
                    cx.notify();
                }
            }
        }
    }
}

fn prompt_field(key: &str, window: &mut Window, cx: &mut Context<AppState>) -> Prompt {
    let input = cx.new(|cx| {
        InputState::new(window, cx).placeholder("Ask for a change to this canvas\u{2026}")
    });
    let key = key.to_string();
    let changes = cx.subscribe_in(
        &input,
        window,
        move |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::PressEnter { .. } => this.send_canvas_prompt(&key, window, cx),
            // The underline and the Send button are drawn by the tab.
            _ => cx.notify(),
        },
    );
    Prompt {
        input,
        _changes: changes,
    }
}
