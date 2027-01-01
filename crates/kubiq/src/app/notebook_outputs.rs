//! The live outputs of a notebook on the window's side: the tab of an interactive chart, and what a
//! widget of the user's sends to its kernel.
//!
//! ```text
//! Open chart ── EnsureWebBundle ──▶ the local host
//!   open_session ▸ set_vendor_root ▸ a child webview, or the external browser
//!              ◀── Ready                 the chrome mounted
//!   ToChart::Open { figure, palette } ──▶
//! ```
//!
//! Only the data of a figure crosses. The page sends no content back, so a frame of it can only say
//! that it is ready, that it failed, or that the user pressed a chord of Kubiq.

use std::sync::Arc;
use std::time::Duration;

use gpui::{Context, Window};
use kubiq_notebook::chart::Figure;
use kubiq_proto::messages::Message;
use kubiq_proto::notebook::NotebookRequest;
use serde_json::{Map, Value};
use web_time::Instant;

use super::{AppState, HostRef};
use crate::state::dock::PanelKind;
use crate::state::notebook::{Key, notebooks};
use crate::state::notebook_charts::{Chart, Session, notice, panel_key};
use crate::state::notebook_widgets::GAP;
use crate::state::web_panel::BundleState;
use crate::theme::Theme;
use crate::ui::web_view;
use crate::web_export::{
    self,
    bridge::{self, CanvasPalette, FromWeb, PLOTLY_APP, ToChart},
};

/// How often the window reads the frames that the chrome sent. See `web_panel::DRAIN`.
const DRAIN: Duration = Duration::from_millis(250);
/// The most characters of an error that the tab shows. The text can quote the notebook.
const ERROR_MAX: usize = 500;

impl AppState {
    /// Open the tab of a chart, or bring it forward with the figure that the cell has now.
    pub fn open_chart(
        &mut self,
        key: &Key,
        cell: &str,
        i: usize,
        figure: Arc<Figure>,
        plain: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.place(cx).is_none() {
            return;
        }
        let panel = panel_key(key, cell, i);
        let chart = self
            .charts
            .tabs
            .entry(panel.clone())
            .or_insert_with(|| Chart::new(figure.clone(), plain));
        chart.refresh(&figure);
        self.open_ext_panel(panel.clone(), cx);
        self.advance_chart(&panel, cx);
    }

    /// The panel of a chart closed.
    pub fn closed_chart(&mut self, panel: &str) {
        self.charts.tabs.remove(panel);
        web_view::close(panel);
    }

    /// Start a chart that failed again.
    pub fn retry_chart(&mut self, panel: &str, cx: &mut Context<Self>) {
        let Some(chart) = self.charts.tabs.get_mut(panel) else {
            return;
        };
        (chart.failed, chart.session) = (None, None);
        web_view::close(panel);
        if let BundleState::Unavailable { .. } = self.web_panels.bundle(PLOTLY_APP) {
            self.web_panels.bundles.remove(PLOTLY_APP);
        }
        self.advance_chart(panel, cx);
        cx.notify();
    }

    /// Open the page in the external browser again, after the user closed that window.
    pub fn show_chart_outside(&self, panel: &str, cx: &mut Context<Self>) {
        let chart = self.charts.tabs.get(panel);
        if let Some(session) = chart.and_then(|chart| chart.session.as_ref()) {
            cx.open_url(&session.url);
        }
    }

    /// Give each tab what it waits for. Run from `render`, because a browser needs a `Window`.
    pub(super) fn settle_charts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let panels: Vec<String> = self.charts.tabs.keys().cloned().collect();
        for panel in panels {
            self.advance_chart(&panel, cx);
            let Some(chart) = self.charts.tabs.get_mut(&panel) else {
                continue;
            };
            // The guarded browser refuses every address but the page's own, every new window and
            // every download, so a link that gets past the page goes nowhere.
            if web_view::SUPPORTED
                && chart.failed.is_none()
                && !web_view::is_open(&panel)
                && let Some(session) = &chart.session
                && let Err(error) =
                    web_view::open_guarded(&panel, &session.url, &session.url, window, cx)
            {
                tracing::warn!("chart: no embedded browser: {error}");
                chart.failed = Some(format!("The chart cannot open: {error}."));
                cx.notify();
            }
        }
    }

    /// Take a tab as far as it can go now: ask for the bundle, open the session, and send the
    /// figure to a chrome that is ready.
    fn advance_chart(&mut self, panel: &str, cx: &mut Context<Self>) {
        let Some(chart) = self.charts.tabs.get(panel) else {
            return;
        };
        if chart.failed.is_some() {
            return;
        }
        let root = match self.web_panels.bundle(PLOTLY_APP) {
            BundleState::Ready { path } => path,
            BundleState::Unknown => return self.ask_plotly(cx),
            BundleState::Fetching { .. } | BundleState::Unavailable { .. } => return,
        };
        let Some(chart) = self.charts.tabs.get_mut(panel) else {
            return;
        };
        if chart.session.is_none() {
            match web_export::open_session(PLOTLY_APP) {
                Ok(made) => {
                    web_export::set_vendor_root(&made.token, Some(root));
                    // With no embedded browser the page is a window beside this one.
                    if !web_view::SUPPORTED {
                        cx.open_url(&made.url);
                    }
                    chart.session = Some(Session {
                        token: made.token,
                        url: made.url,
                        ready: false,
                        stale: true,
                        palette: None,
                    });
                }
                Err(error) => {
                    tracing::warn!("chart: the web panel cannot start: {error}");
                    chart.failed = Some(format!("The chart cannot start: {error}."));
                }
            }
            cx.notify();
        }
        if let Some(session) = &mut chart.session
            && session.ready
            && session.stale
        {
            session.stale = false;
            let palette = CanvasPalette::of(&Theme::current());
            session.palette = Some(palette.clone());
            let frame = ToChart::Open {
                figure: serde_json::from_str(&chart.figure.json).unwrap_or_default(),
                palette,
                notice: notice(&chart.figure),
            };
            web_export::send(&session.token, bridge::chart_to_value(&frame));
        }
        self.drain_charts_loop(cx);
    }

    /// Ask for the chart library. The browser is on this machine, so the local host fetches it,
    /// also for a notebook of a remote host.
    fn ask_plotly(&mut self, cx: &mut Context<Self>) {
        self.web_panels.bundles.insert(
            PLOTLY_APP.to_string(),
            BundleState::Fetching {
                done: 0,
                total: 0,
                file: String::new(),
            },
        );
        let app = PLOTLY_APP.to_string();
        self.bus
            .send_to(HostRef::Local, Message::EnsureWebBundle { app });
        cx.notify();
    }

    /// The loop that reads the frames, in the shape of `drain_web_frames_loop`.
    fn drain_charts_loop(&mut self, cx: &mut Context<Self>) {
        if self.charts.polling {
            return;
        }
        self.charts.polling = true;
        cx.spawn(async move |this: gpui::WeakEntity<Self>, cx| {
            loop {
                cx.background_executor().timer(DRAIN).await;
                let running = this.update(cx, |this, cx| {
                    this.drain_charts(cx);
                    let charts = &mut this.charts;
                    charts.polling = charts.tabs.values().any(|chart| chart.session.is_some());
                    charts.polling
                });
                if !matches!(running, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    /// One pass: send a new palette, and act on the frames that came in.
    fn drain_charts(&mut self, cx: &mut Context<Self>) {
        let palette = CanvasPalette::of(&Theme::current());
        let mut frames = Vec::new();
        for (panel, chart) in &mut self.charts.tabs {
            let Some(session) = &mut chart.session else {
                continue;
            };
            if session.palette.as_ref().is_some_and(|it| *it != palette) {
                session.palette = Some(palette.clone());
                let palette = palette.clone();
                let frame = bridge::chart_to_value(&ToChart::Palette { palette });
                web_export::send(&session.token, frame);
            }
            for frame in web_export::receive(&session.token) {
                if let Some(frame) = bridge::decode_from_web(&frame) {
                    frames.push((panel.clone(), frame));
                }
            }
        }
        for (panel, frame) in frames {
            self.chart_frame(&panel, frame, cx);
        }
    }

    /// One frame of the chrome.
    pub fn chart_frame(&mut self, panel: &str, frame: FromWeb, cx: &mut Context<Self>) {
        let Some(chart) = self.charts.tabs.get_mut(panel) else {
            return;
        };
        match frame {
            // It comes again when the browser loads the chrome again.
            FromWeb::Ready => {
                if let Some(session) = &mut chart.session {
                    (session.ready, session.stale, session.palette) = (true, true, None);
                }
                self.advance_chart(panel, cx);
                cx.notify();
            }
            FromWeb::Error { message } => {
                chart.failed = Some(message.chars().take(ERROR_MAX).collect());
                chart.session = None;
                web_view::close(panel);
                cx.notify();
            }
            FromWeb::Shortcut { key } => match key.as_str() {
                "w" => self.close_ext_panel(PanelKind::Extension(panel.to_string()), cx),
                // The navigator needs a `Window`, so it waits for `apply_web_documents`.
                "k" => {
                    self.web_panels.shortcuts.push(key);
                    cx.notify();
                }
                _ => {}
            },
            // A chart is not a document: the page has nothing to save.
            FromWeb::Changed { .. }
            | FromWeb::Dirty
            | FromWeb::Save { .. }
            | FromWeb::Preview { .. }
            | FromWeb::Unknown => {}
        }
    }

    // ── Widgets ─────────────────────────────────────────────────

    /// A person moved a control. The window shows it at once, and the kernel hears of it in steps
    /// that it can follow (`state::notebook_widgets`).
    pub fn set_widget(
        &mut self,
        key: &Key,
        widget: &str,
        change: Map<String, Value>,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = notebooks(cx).tabs.get_mut(key) else {
            return;
        };
        let now = tab.widgets.edit(widget, change, Instant::now());
        let start = !std::mem::replace(&mut tab.widgets.ticking, true);
        if let Some(change) = now {
            self.send_widget(key, widget.to_string(), change);
        }
        if start {
            self.tick_widgets_loop(key.clone(), cx);
        }
        cx.notify();
    }

    /// A custom message to a model: the click of a button, Enter in a text field. The values that
    /// wait for their turn go first, because what runs on the event reads them.
    pub fn press_widget(&self, key: &Key, widget: &str, content: Value, cx: &mut Context<Self>) {
        if let Some(tab) = notebooks(cx).tabs.get_mut(key) {
            for (widget, change) in tab.widgets.flush(Instant::now()) {
                self.send_widget(key, widget, change);
            }
        }
        self.notebook_send(
            key,
            NotebookRequest::WidgetMessage {
                widget: widget.to_string(),
                content: content.to_string(),
            },
        );
    }

    fn send_widget(&self, key: &Key, widget: String, change: Map<String, Value>) {
        let state = Value::Object(change).to_string();
        self.notebook_send(key, NotebookRequest::WidgetUpdate { widget, state });
    }

    /// Runs while a position waits to go out, or a value of the kernel waits to come in.
    fn tick_widgets_loop(&self, key: Key, cx: &mut Context<Self>) {
        cx.spawn(async move |this: gpui::WeakEntity<Self>, cx| {
            loop {
                cx.background_executor().timer(GAP).await;
                let running = this.update(cx, |this, cx| {
                    let Some(tab) = notebooks(cx).tabs.get_mut(&key) else {
                        return false;
                    };
                    let tick = tab.widgets.tick(Instant::now());
                    tab.widgets.ticking = tick.more;
                    for (widget, change) in tick.send {
                        this.send_widget(&key, widget, change);
                    }
                    if tick.changed {
                        cx.notify();
                    }
                    tick.more
                });
                if !matches!(running, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }
}
