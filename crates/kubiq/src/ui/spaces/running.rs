//! The list of the spaces that run in the window, of every project, with what each one runs in, what it
//! costs and a Stop button.

use std::rc::Rc;

use crate::theme::{self, Family, Role};
use crate::ui::kit::{self, mono};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, EventEmitter, InteractiveElement, IntoElement,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Window,
    div, px,
};
use gpui_component::{Icon, IconName, Sizable as _};
use kubiq_spaces::html_stats::BrowserStats;
use kubiq_spaces::proto::InstanceId;

use crate::ui::spaces::hub::{Hub, scope_name};
use crate::ui::spaces::metrics::{self, Eye, HANGS_MS, Metrics, Reading, Word};
use crate::ui::spaces::tone;
use crate::ui::spaces::view::{Phase, SpaceView};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Sort {
    Processor,
    Memory,
}

pub type Open = Rc<dyn Fn(InstanceId, &mut Window, &mut App)>;

/// The user goes back to the list of spaces.
pub struct ToHome;

impl EventEmitter<ToHome> for Running {}

pub struct Running {
    hub: Entity<Hub>,
    /// Bring a space to the front, with its project.
    open: Open,
    sort: Sort,
    /// The order while the pointer is over the list, so that no row moves away under a click.
    held: Option<Vec<InstanceId>>,
    watched: Vec<(InstanceId, Subscription)>,
}

const STATE: f32 = 150.;
const PROCESSOR: f32 = 80.;
const MEMORY: f32 = 104.;
const BUSY: f32 = 56.;
const PAGES: f32 = 48.;
const DRAWING: f32 = 64.;
const STOP: f32 = 52.;
const SCOPE: f32 = 160.;
/// In a window narrower than this the state stands under the name.
const NARROW: f32 = 900.;

impl Running {
    pub fn new(hub: Entity<Hub>, open: Open, cx: &mut Context<Self>) -> Self {
        cx.observe(&hub, |this, _, cx| {
            this.follow(cx);
            cx.notify();
        })
        .detach();
        let mut this = Running {
            hub,
            open,
            sort: Sort::Processor,
            held: None,
            watched: Vec::new(),
        };
        this.follow(cx);
        this
    }

    /// Listen to the numbers of each open space.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let open = self.hub.read(cx).open.clone();
        self.watched
            .retain(|(id, _)| open.iter().any(|(o, _)| o == id));
        for (id, view) in open {
            if !self.watched.iter().any(|(w, _)| *w == id) {
                let numbers = view.read(cx).metrics.clone();
                let heard = cx.observe(&numbers, |_, _, cx| cx.notify());
                self.watched.push((id, heard));
            }
        }
    }

    fn order(&self, cx: &App) -> Vec<InstanceId> {
        let mut all: Vec<(InstanceId, Option<f64>)> = self
            .hub
            .read(cx)
            .open
            .iter()
            .map(|(id, view)| {
                let s = view.read(cx);
                let value = match runs(s) {
                    false => None,
                    true => s.metrics.read(cx).steady(|r: &Reading| match self.sort {
                        Sort::Processor => r.stats.host.cpu_percent.map(f64::from),
                        Sort::Memory => r.stats.host.rss.map(|n| n as f64),
                    }),
                };
                (*id, value)
            })
            .collect();
        all.sort_by(|a, b| {
            let of = |v: Option<f64>| v.unwrap_or(-1.);
            of(b.1).total_cmp(&of(a.1)).then(a.0.cmp(&b.0))
        });
        all.into_iter().map(|(id, _)| id).collect()
    }

    fn sort_by(&mut self, sort: Sort, cx: &mut Context<Self>) {
        self.sort = sort;
        if self.held.is_some() {
            self.held = Some(self.order(cx));
        }
        cx.notify();
    }

    fn head(&self, narrow: bool, cx: &mut Context<Self>) -> AnyElement {
        let plain = |name: &str, width: f32| {
            number(width).child(
                div()
                    .text_size(small())
                    .text_color(theme::text_muted())
                    .child(name.to_string()),
            )
        };
        let sorted = |id: &'static str, name: &str, width: f32, sort: Sort| {
            let on = self.sort == sort;
            let ink = if on {
                theme::text()
            } else {
                theme::text_muted()
            };
            number(width)
                .id(id)
                .flex()
                .items_center()
                .justify_end()
                .gap_1()
                .cursor_pointer()
                .text_size(small())
                .text_color(ink)
                .hover(|this| this.text_color(theme::accent()))
                .when(on, |this| {
                    this.child(
                        Icon::new(IconName::ArrowDown)
                            .with_size(theme::icon_sm())
                            .text_color(theme::accent()),
                    )
                })
                .child(name.to_string())
                .tooltip(|window, cx| {
                    gpui_component::tooltip::Tooltip::new("Highest first").build(window, cx)
                })
        };
        line()
            .h(px(theme::scaled(28.)))
            .border_b_1()
            .border_color(theme::border())
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .text_size(small())
                    .text_color(theme::text_muted())
                    .child("Space"),
            )
            .when(!narrow, |this| {
                this.child(plain("State", STATE).text_left())
            })
            .child(
                sorted("sort-processor", "Processor", PROCESSOR, Sort::Processor)
                    .on_click(cx.listener(|this, _, _, cx| this.sort_by(Sort::Processor, cx))),
            )
            .child(
                sorted("sort-memory", "Real memory", MEMORY, Sort::Memory)
                    .on_click(cx.listener(|this, _, _, cx| this.sort_by(Sort::Memory, cx))),
            )
            .child(plain("Busy", BUSY))
            .child(plain("Pages", PAGES))
            .child(plain("Drawing", DRAWING))
            .child(div().w(px(theme::scaled(STOP))).flex_none())
            .into_any_element()
    }

    fn row(
        &self,
        id: InstanceId,
        view: &Entity<SpaceView>,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (s, open) = (view.read(cx), self.open.clone());
        let last = s.metrics.read(cx).last().filter(|_| runs(s));
        let hangs = last
            .and_then(|r| r.stats.host.step_ms)
            .filter(|ms| *ms >= HANGS_MS);
        let (ink, state) = match hangs {
            Some(ms) => (
                theme::danger(),
                format!("Hangs for {}", metrics::time(ms * 1_000)),
            ),
            None => {
                let (ink, word) = s.phase.word();
                (ink, word.to_string())
            }
        };
        let icon = s
            .manifest
            .as_ref()
            .and_then(|m| m.space.icon.as_deref())
            .and_then(tone::icon)
            .unwrap_or_else(|| Icon::new(IconName::Frame));
        let none = || Word::of(None::<u64>, |_| String::new());
        let processor = last.map_or_else(none, |r| metrics::processor(&r.stats));
        let memory = Word::of(last.and_then(|r| r.stats.host.rss), metrics::bytes);
        let busy = metrics::busy(last.and_then(Reading::worker));
        let pages = Word::plain(s.pages.len().to_string());
        let frame = last.and_then(Reading::frame_us);
        let drawing = Word::of(frame, metrics::time);
        let hub = self.hub.clone();
        // Two instances of one space differ only in this. A long name of a project does not push the
        // name of the space out.
        let scope = div()
            .max_w(px(theme::scaled(SCOPE)))
            .truncate()
            .child(kit::type_tag(&scope_name(s, cx)));
        let name = div()
            .flex_1()
            .min_w(px(0.))
            .flex()
            .items_center()
            .gap_2()
            .child(
                kit::elided(
                    ("running-name", id as usize),
                    s.name(),
                    theme::text(),
                    theme::font(Family::Chrome, Role::Body),
                )
                .flex_initial(),
            )
            .child(scope.flex_none());
        let state = div().flex().child(kit::state_chip(state, ink, 1.0));
        line()
            .id(("running", id as usize))
            .h(px(theme::scaled(if narrow { 56. } else { 38. })))
            .border_b_1()
            .border_color(theme::border())
            .cursor_pointer()
            .hover(|this| this.bg(theme::hover()))
            .child(icon.with_size(theme::icon_md()).text_color(theme::accent()))
            .map(|this| match narrow {
                true => this.child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(div().flex().child(name))
                        .child(state),
                ),
                false => this
                    .child(name)
                    .child(state.w(px(theme::scaled(STATE))).flex_none()),
            })
            .child(value(PROCESSOR, processor))
            .child(value(MEMORY, memory))
            .child(value(BUSY, busy))
            .child(value(PAGES, pages))
            .child(value(DRAWING, drawing))
            .child(
                div()
                    .w(px(theme::scaled(STOP)))
                    .flex()
                    .flex_none()
                    .justify_end()
                    .child(
                        kit::ghost_button(
                            ("running-stop", id as usize),
                            None,
                            "Stop",
                            move |_, _, cx: &mut App| {
                                cx.stop_propagation();
                                hub.update(cx, |hub, cx| hub.close(id, cx));
                            },
                        )
                        .h(px(24.))
                        .tooltip(|window, cx| {
                            gpui_component::tooltip::Tooltip::new(
                                "End the process of the space and close its tab",
                            )
                            .build(window, cx)
                        }),
                    ),
            )
            .on_click(move |_: &ClickEvent, window, cx| open(id, window, cx))
            .into_any_element()
    }

    /// The browser has one line, because all pages share it.
    fn browser(&self, b: &BrowserStats, narrow: bool) -> AnyElement {
        let (processor, memory) = metrics::browser_words(b);
        let note = match b.processes {
            Some(n) => format!("shared, {n} processes"),
            None => "shared".to_string(),
        };
        line()
            .id("running-browser")
            .h(px(theme::scaled(if narrow { 56. } else { 38. })))
            .bg(theme::app_bg())
            .child(
                Icon::new(IconName::Globe)
                    .with_size(theme::icon_md())
                    .text_color(theme::text_faint()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .map(|this| match narrow {
                        true => this.flex_col(),
                        false => this.items_baseline().gap_2(),
                    })
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .text_color(theme::text_muted())
                    .text_size(theme::font(Family::Chrome, Role::Body))
                    .child("Browser")
                    .child(
                        div()
                            .text_size(small())
                            .text_color(theme::text_faint())
                            .child(note),
                    ),
            )
            .child(value(PROCESSOR, processor))
            .child(value(MEMORY, memory))
            .child(value(BUSY, Word::plain("")))
            .child(value(PAGES, Word::plain(b.pages.to_string())))
            .child(value(DRAWING, Word::plain("")))
            .child(div().w(px(theme::scaled(STOP))).flex_none())
            .tooltip(|window, cx| {
                gpui_component::tooltip::Tooltip::new(metrics::BROWSER_TIP).build(window, cx)
            })
            .into_any_element()
    }
}

fn runs(s: &SpaceView) -> bool {
    matches!(s.phase, Phase::Ready | Phase::Loading)
}

fn small() -> gpui::Pixels {
    theme::font(Family::Chrome, Role::Meta)
}

fn line() -> gpui::Div {
    div().px_3().flex().flex_none().items_center().gap_2()
}

fn number(width: f32) -> gpui::Div {
    div()
        .w(px(theme::scaled(width)))
        .flex_none()
        .text_right()
        .whitespace_nowrap()
}

fn value(width: f32, word: Word) -> gpui::Div {
    number(width).child(mono(word.0, word.1).text_size(small()))
}

impl Render for Running {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let open = self.hub.read(cx).open.clone();
        for (_, view) in &open {
            let numbers = view.read(cx).metrics.clone();
            numbers.update(cx, |m: &mut Metrics, cx| m.look(Eye::List, cx));
        }
        let narrow = window.viewport_size().width < px(theme::scaled(NARROW));
        let mut order = self.held.clone().unwrap_or_else(|| self.order(cx));
        order.extend(open.iter().map(|(id, _)| *id).filter(|id| {
            // One that opened while the order was held.
            self.held.as_ref().is_some_and(|held| !held.contains(id))
        }));
        let rows: Vec<AnyElement> = order
            .iter()
            .filter_map(|id| open.iter().find(|(o, _)| o == id))
            .map(|(id, view)| self.row(*id, view, narrow, cx))
            .collect();
        // Every space has the same browser. The one that heard of it last is right.
        let browser = open
            .iter()
            .filter_map(|(_, view)| {
                let last = view.read(cx).metrics.read(cx).last()?;
                Some((last.at, last.stats.html.as_ref()?.browser.clone()?))
            })
            .max_by_key(|(at, _)| *at)
            .map(|(_, browser)| browser);
        let count = match open.len() {
            1 => "1 space".to_string(),
            n => format!("{n} spaces"),
        };
        let head = self.head(narrow, cx);
        crate::ui::kit::scroll_area(
            div()
                .id("running-page")
                .size_full()
                .overflow_y_scroll()
                .map(|this| if narrow { this.p_3() } else { this.p_6() })
                .flex()
                .flex_col()
                .gap_4()
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .gap_3()
                        .child(
                            div()
                                .text_size(theme::font_display())
                                .text_color(theme::text())
                                .child("Running spaces"),
                        )
                        .child(
                            div()
                                .text_size(theme::font(Family::Chrome, Role::Body))
                                .text_color(theme::text_faint())
                                .child(SharedString::from(count)),
                        )
                        .child(div().flex_1())
                        .child(kit::icon_button(
                            "spaces-home",
                            IconName::LayoutDashboard,
                            "All spaces",
                            false,
                            cx.listener(|_, _, _, cx| cx.emit(ToHome)),
                        )),
                )
                .child(match rows.is_empty() {
                    true => div()
                        .text_size(theme::font(Family::Chrome, Role::Body))
                        .text_color(theme::text_muted())
                        .child("No space runs.")
                        .into_any_element(),
                    false => div()
                        .id("running-list")
                        .flex()
                        .flex_col()
                        .bg(theme::pane_bg())
                        .on_hover(cx.listener(|this, over: &bool, _, cx| {
                            this.held = over.then(|| this.order(cx));
                            cx.notify();
                        }))
                        .child(head)
                        .children(rows)
                        .children(browser.as_ref().map(|b| self.browser(b, narrow)))
                        .into_any_element(),
                }),
        )
    }
}
