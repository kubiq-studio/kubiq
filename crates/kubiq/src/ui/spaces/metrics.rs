//! The numbers of one space: the last reading, a short history, and the Stats tab that shows them.
//!
//! This is an entity of its own, so a reading each second draws the open tool and not the space. It
//! asks the host for numbers only while somebody looks at them: who draws them says so with
//! [`Metrics::look`], and the watch ends when nobody has drawn them for [`AWAY`].

use std::collections::{BTreeMap, VecDeque};
use std::time::{Duration, Instant};

use crate::theme::{self, Family, Role};
use crate::ui::kit::{self, mono, section_label};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Context, InteractiveElement, IntoElement, ParentElement, Render, Rgba,
    SharedString, StatefulInteractiveElement, Styled, WeakEntity, Window, div, px,
};
use kubiq_spaces::html_stats::{BrowserStats, PageStats, Tally};
use kubiq_spaces::proto::{Hot, InstanceId, Request, Stats, WorkerStats};

use crate::ui::spaces::stats::SurfaceStats;
use crate::ui::spaces::view::{Phase, Send, SpaceView};

/// Readings that the history holds. One comes each second.
const HISTORY: usize = 60;
/// A history with a hole as long as this starts again, because its line would hide the hole.
const HOLE: Duration = Duration::from_secs(4);
/// Several readings can come before one frame, so one that nobody drew says nothing yet.
const AWAY: Duration = Duration::from_secs(3);
/// Handlers that the tab names.
const HANDLERS: usize = 8;
/// A step or a page that has not ended or answered for this long is worth a word.
pub const HANGS_MS: u64 = 1_500;

pub struct Reading {
    pub at: Instant,
    pub stats: Stats,
    /// What the interface spent on each surface since the reading before.
    pub drawn: BTreeMap<String, SurfaceStats>,
}

impl Reading {
    /// What the space says about its own loop. `None` until its first report came, and while it
    /// hangs, because then the report is an old one.
    pub fn worker(&self) -> Option<&WorkerStats> {
        if self.stats.host.step_ms.is_some_and(|ms| ms >= HANGS_MS) {
            return None;
        }
        (self.stats.worker != WorkerStats::default()).then_some(&self.stats.worker)
    }

    /// The time to draw all surfaces once, when they were last on the screen.
    pub fn frame_us(&self) -> Option<u64> {
        let all = self.drawn.values();
        let sum: u64 = all.map(|s| s.layout.last_us + s.paint.last_us).sum();
        (sum > 0).then_some(sum)
    }
}

/// Who looks at the numbers.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Eye {
    /// The Stats tab. It also wants the counts of the heap.
    Tab,
    /// The list of the spaces that run.
    List,
}

pub struct Metrics {
    instance: InstanceId,
    send: Send,
    space: WeakEntity<SpaceView>,
    /// Oldest first.
    history: VecDeque<Reading>,
    /// What the host was asked for: the numbers, and the counts of the heap.
    asked: (bool, bool),
    /// When each of them drew last.
    tab: Option<Instant>,
    list: Option<Instant>,
}

impl Metrics {
    pub fn new(instance: InstanceId, send: Send, space: WeakEntity<SpaceView>) -> Self {
        Metrics {
            instance,
            send,
            space,
            history: VecDeque::new(),
            asked: (false, false),
            tab: None,
            list: None,
        }
    }

    /// Whoever draws the numbers calls this in each frame.
    pub fn look(&mut self, eye: Eye, cx: &App) {
        let now = cx.background_executor().now();
        match eye {
            Eye::Tab => self.tab = Some(now),
            Eye::List => self.list = Some(now),
        }
        let more = self.wanted(now);
        // Less is asked for only with the next reading, because the other one may still draw.
        if (more.0 && !self.asked.0) || (more.1 && !self.asked.1) {
            self.ask(more);
        }
    }

    fn wanted(&self, now: Instant) -> (bool, bool) {
        let looks =
            |at: Option<Instant>| at.is_some_and(|at| now.saturating_duration_since(at) < AWAY);
        (looks(self.tab) || looks(self.list), looks(self.tab))
    }

    fn ask(&mut self, wanted: (bool, bool)) {
        self.asked = wanted;
        (self.send)(Request::Watch {
            instance: self.instance,
            on: wanted.0,
            heap: wanted.1,
        });
    }

    pub fn watched(&self) -> bool {
        self.asked.0
    }

    pub fn take(
        &mut self,
        stats: Stats,
        drawn: BTreeMap<String, SurfaceStats>,
        cx: &mut Context<Self>,
    ) {
        let at = cx.background_executor().now();
        let wanted = self.wanted(at);
        if wanted != self.asked {
            self.ask(wanted);
        }
        let hole = |last: &Reading| at.saturating_duration_since(last.at) > HOLE;
        if self.history.back().is_some_and(hole) {
            self.history.clear();
        }
        // With nobody looking, a report comes only when something happened. The numbers of the space
        // about itself are then old, so only the last one stays.
        if !wanted.0 {
            self.history.clear();
        }
        self.history.push_back(Reading { at, stats, drawn });
        while self.history.len() > HISTORY {
            self.history.pop_front();
        }
        cx.notify();
    }

    /// Numbers of a runtime that is gone are not the ones of the next.
    pub fn restart(&mut self, cx: &mut Context<Self>) {
        self.history.clear();
        cx.notify();
    }

    pub fn last(&self) -> Option<&Reading> {
        self.history.back()
    }

    /// The mean of the last few readings, so that an order by it does not jump each second.
    pub fn steady(&self, of: impl Fn(&Reading) -> Option<f64>) -> Option<f64> {
        let last: Vec<f64> = self.history.iter().rev().take(5).filter_map(of).collect();
        (!last.is_empty()).then(|| last.iter().sum::<f64>() / last.len() as f64)
    }

    fn series(&self, of: impl Fn(&Reading) -> Option<f64>) -> Vec<f64> {
        self.history.iter().filter_map(of).collect()
    }

    /// The handlers over the whole history, the most expensive one first.
    fn handlers(&self) -> Vec<Hot> {
        let mut all: BTreeMap<&str, Hot> = BTreeMap::new();
        for hot in self.history.iter().flat_map(|r| &r.stats.worker.top) {
            let sum = all.entry(&hot.name).or_default();
            sum.count += hot.count;
            sum.total_us += hot.total_us;
            sum.longest_us = sum.longest_us.max(hot.longest_us);
        }
        let mut all: Vec<Hot> = all
            .into_iter()
            .map(|(name, hot)| Hot {
                name: name.to_string(),
                ..hot
            })
            .collect();
        all.sort_by_key(|hot| std::cmp::Reverse(hot.total_us));
        all
    }

    /// The share of one processor that a program used between the last two readings.
    fn program_percent(&self, pid: Option<u32>) -> Option<f64> {
        let mut last = self.history.iter().rev().take(2);
        let (now, before) = (last.next()?, last.next()?);
        let cpu = |r: &Reading| {
            let mut all = r.stats.host.programs.iter();
            all.find(|p| p.pid == pid && pid.is_some())?.cpu_ms
        };
        let span = now.at.saturating_duration_since(before.at).as_secs_f64();
        let used = cpu(now)?.saturating_sub(cpu(before)?) as f64 / 1e3;
        (span > 0.1).then(|| 100. * used / span)
    }

    /// The last reading as the host sent it.
    pub fn json(&self) -> String {
        let all = self
            .last()
            .map(|r| serde_json::json!({ "stats": r.stats, "surfaces": r.drawn }));
        serde_json::to_string_pretty(&all).unwrap_or_default()
    }
}

// ---- Words for numbers ----

pub fn bytes(n: u64) -> String {
    let n = n as f64;
    match n {
        n if n < 1024. => format!("{n} B"),
        n if n < 1_048_576. => format!("{:.1} KB", n / 1024.),
        n if n < 1_073_741_824. => format!("{:.1} MB", n / 1_048_576.),
        n => format!("{:.2} GB", n / 1_073_741_824.),
    }
}

pub fn time(us: u64) -> String {
    match us {
        0 => "0 ms".into(),
        1..100 => "< 0.1 ms".into(),
        100..10_000 => format!("{:.1} ms", us as f64 / 1e3),
        10_000..1_000_000 => format!("{} ms", us / 1_000),
        _ => format!("{:.1} s", us as f64 / 1e6),
    }
}

pub fn percent(n: f64) -> String {
    match n {
        n if n > 0. && n < 0.1 => "< 0.1 %".into(),
        n if n > 0. && n < 10. => format!("{n:.1} %"),
        n => format!("{n:.0} %"),
    }
}

fn count(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// A value and its colour. A number that nobody has is "n/a" and never 0.
#[derive(Clone)]
pub struct Word(pub SharedString, pub Rgba);

impl Word {
    pub fn plain(text: impl Into<SharedString>) -> Self {
        Word(text.into(), theme::text())
    }

    pub fn of<T>(value: Option<T>, say: impl FnOnce(T) -> String) -> Self {
        value.map_or_else(
            || Word("n/a".into(), theme::text_faint()),
            |v| Word::plain(say(v)),
        )
    }

    /// The colour of a number near its limit.
    pub fn near(self, value: Option<f64>, warn: f64, danger: f64) -> Self {
        match value {
            Some(v) if v >= danger => Word(self.0, theme::danger()),
            Some(v) if v >= warn => Word(self.0, theme::warning()),
            _ => self,
        }
    }
}

/// The processor, against the share that the host allows.
pub fn processor(stats: &Stats) -> Word {
    let (now, limit) = (stats.host.cpu_percent, stats.host.cpu_limit);
    let part = now.zip(limit).map(|(n, l)| f64::from(n / l.max(1.)));
    Word::of(now, |n| percent(n.into())).near(part, 0.8, 1.0)
}

pub fn busy(worker: Option<&WorkerStats>) -> Word {
    let part = worker.map(|w| f64::from(w.busy));
    Word::of(part, |b| percent(b * 100.)).near(part, 0.5, 0.8)
}

fn tally(value: Option<Tally>, say: impl FnOnce(u64) -> String) -> Word {
    Word::of(value, |t| say(t.total))
}

// ---- Parts of the tab ----

fn meta() -> gpui::Pixels {
    theme::font(Family::Chrome, Role::Meta)
}

fn micro() -> gpui::Pixels {
    theme::font(Family::Chrome, Role::Micro)
}

fn small(text: impl Into<SharedString>, ink: Rgba) -> gpui::Div {
    div().text_size(micro()).text_color(ink).child(text.into())
}

/// A number with its name over it. Cells stand in a row that wraps.
fn cell(name: &str, value: Word) -> AnyElement {
    div()
        .min_w(px(theme::scaled(70.)))
        .flex()
        .flex_col()
        .child(small(name.to_string(), theme::text_muted()).whitespace_nowrap())
        .child(mono(value.0, value.1).whitespace_nowrap().text_size(meta()))
        .into_any_element()
}

fn cells(all: Vec<AnyElement>) -> AnyElement {
    div()
        .flex()
        .flex_wrap()
        .gap_x_3()
        .gap_y_2()
        .children(all)
        .into_any_element()
}

/// Rows with a name that takes the room, and numbers in columns of a fixed width.
fn table(id: &str, name: &str, columns: &[(&str, f32)], rows: Vec<Vec<Word>>) -> AnyElement {
    let right = |width: f32| {
        div()
            .w(px(theme::scaled(width)))
            .flex_none()
            .text_right()
            .whitespace_nowrap()
    };
    let head = div()
        .flex()
        .gap_2()
        .pb_1()
        .border_b_1()
        .border_color(theme::border())
        .child(small(name.to_string(), theme::text_muted()).flex_1())
        .children(columns.iter().map(|(name, width)| {
            right(*width).child(small(name.to_string(), theme::text_muted()))
        }));
    let rows = rows.into_iter().enumerate().map(|(ix, row)| {
        let mut row = row.into_iter();
        let first = row.next().unwrap_or(Word::plain(""));
        let numbers = row.zip(columns).map(|(value, (_, width))| {
            right(*width).child(mono(value.0, value.1).text_size(meta()))
        });
        div()
            .h(px(theme::scaled(20.)))
            .flex()
            .items_center()
            .gap_2()
            .child(
                kit::elided_middle(
                    SharedString::from(format!("{id}-{ix}")),
                    first.0,
                    first.1,
                    meta(),
                )
                .font_family(theme::MONO_FONT),
            )
            .children(numbers)
            .into_any_element()
    });
    let rows: Vec<AnyElement> = rows.collect();
    div()
        .flex()
        .flex_col()
        .child(head)
        .children(rows)
        .into_any_element()
}

fn section(title: &str, note: Option<String>, body: Vec<AnyElement>) -> AnyElement {
    div()
        .p_3()
        .flex()
        .flex_col()
        .gap_2()
        .bg(theme::surface())
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(section_label(title))
                .children(note.map(|note| small(note, theme::text_faint()))),
        )
        .children(body)
        .into_any_element()
}

/// Round to whole steps, so that noise under one step is a flat line.
fn steps(line: Vec<f64>, step: f64) -> Vec<f64> {
    line.into_iter().map(|v| (v / step).round()).collect()
}

/// One of the four numbers at the top.
struct Tile {
    name: &'static str,
    value: Word,
    /// At the right of the name: the limit, or what the number is a part of.
    beside: String,
    line: Vec<f64>,
    under: String,
}

impl Tile {
    fn draw(self) -> AnyElement {
        let ink = match self.value.1 {
            ink if ink == theme::text() || ink == theme::text_faint() => theme::accent(),
            ink => ink,
        };
        div()
            .flex_1()
            .min_w(px(theme::scaled(150.)))
            .px_3()
            .py_2()
            .flex()
            .flex_col()
            .bg(theme::surface())
            .child(
                div()
                    .flex()
                    .justify_between()
                    .gap_2()
                    .whitespace_nowrap()
                    .child(
                        div()
                            .text_size(meta())
                            .text_color(theme::text_muted())
                            .child(self.name),
                    )
                    .child(small(self.beside, theme::text_faint())),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        mono(self.value.0, self.value.1)
                            .flex_none()
                            .min_w(px(theme::scaled(64.)))
                            .whitespace_nowrap()
                            .text_size(theme::font(Family::Chrome, Role::Title)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .h(px(theme::scaled(24.)))
                            .child(kit::spark_fill(self.line, ink, true)),
                    ),
            )
            .child(small(self.under, theme::text_faint()).truncate())
            .into_any_element()
    }
}

impl Metrics {
    fn overview(&self, now: &Reading) -> AnyElement {
        let host = &now.stats.host;
        let span = format!("in {} s", self.history.len());
        let highest = |line: &[f64], say: &dyn Fn(f64) -> String| match line.len() {
            0 => "No numbers".to_string(),
            1 => "First reading".to_string(),
            _ => format!(
                "Highest {} {span}",
                say(line.iter().copied().fold(0., f64::max))
            ),
        };
        let cpu = self.series(|r| {
            let now = r.stats.host.cpu_percent?;
            Some(f64::from(now))
        });
        let held: u64 = self.history.iter().map(|r| r.stats.host.paused_ms).sum();
        let rss = self.series(|r| Some(r.stats.host.rss? as f64));
        let part = self.series(|r| Some(f64::from(r.worker()?.busy) * 100.));
        let late = self.series(|r| Some(r.worker()?.timer_delay_us as f64));
        let delay = now.worker().map(|w| w.timer_delay_us);
        let tiles = [
            Tile {
                name: "Processor",
                value: processor(&now.stats),
                beside: match host.cpu_limit {
                    Some(limit) => format!("limit {}", percent(limit.into())),
                    None => String::new(),
                },
                under: match held {
                    0 => highest(&cpu, &percent),
                    held => format!("Held back {} {span}", time(held * 1_000)),
                },
                line: steps(cpu, 2.),
            },
            Tile {
                name: "Real memory",
                value: Word::of(host.rss, bytes),
                beside: "process".into(),
                under: highest(&rss, &|v| bytes(v as u64)),
                line: steps(rss, 2. * 1_048_576.),
            },
            Tile {
                name: "Busy",
                value: busy(now.worker()),
                beside: "of the time".into(),
                under: highest(&part, &percent),
                line: steps(part, 2.),
            },
            Tile {
                name: "Timer delay",
                value: Word::of(delay, time).near(delay.map(|d| d as f64), 50e3, 200e3),
                beside: "worst".into(),
                under: highest(&late, &|v| time(v as u64)),
                line: steps(late, 5e3),
            },
        ];
        div()
            .flex()
            .flex_wrap()
            .gap_2()
            .children(tiles.map(Tile::draw))
            .into_any_element()
    }

    fn event_loop(&self, now: &Reading, step_limit: Option<u64>) -> AnyElement {
        let (stats, worker) = (&now.stats, now.worker());
        let slow = |us: Option<u64>| {
            let most = step_limit.map_or(1e6, |ms| ms as f64 * 500.);
            Word::of(us, time).near(us.map(|us| us as f64), 50e3, most.max(50e3))
        };
        let longest = self.history.iter().map(|r| r.stats.longest_us).max();
        // No step ran, so there is no longest one.
        let longest = longest.filter(|us| *us > 0);
        let mut all = vec![
            cell("Median step", slow(worker.map(|w| w.step_median_us))),
            cell("p95 step", slow(worker.map(|w| w.step_p95_us))),
            cell("Longest step", slow(longest)),
        ];
        if let Some(ms) = stats.host.step_ms.filter(|ms| *ms >= HANGS_MS) {
            all.push(cell(
                "Runs now for",
                Word(time(ms * 1_000).into(), theme::danger()),
            ));
        }
        all.extend([
            cell("Queue", Word::of(worker.map(|w| w.queue.into()), count)),
            cell("Timers", Word::plain(count(stats.timers.into()))),
            cell("Open calls", Word::plain(count(stats.pending.into()))),
            cell("Events in", Word::plain(count(stats.events))),
            cell("Messages out", Word::plain(count(stats.messages))),
        ]);
        let handlers = self.handlers();
        let rows: Vec<Vec<Word>> = handlers
            .iter()
            .take(HANDLERS)
            .map(|hot| {
                vec![
                    Word::plain(hot.name.clone()),
                    Word::plain(count(hot.count)),
                    slow(Some(hot.total_us / hot.count.max(1))),
                    slow(Some(hot.longest_us)),
                    Word::plain(time(hot.total_us)),
                ]
            })
            .collect();
        let mut body = vec![cells(all)];
        if !rows.is_empty() {
            let columns = [
                ("Runs", 48.),
                ("Mean", 60.),
                ("Longest", 60.),
                ("Total", 60.),
            ];
            body.push(table("handler", "Handler", &columns, rows));
        }
        let note = step_limit.map(|ms| format!("step limit {}", time(ms * 1_000)));
        section("Event loop", note, body)
    }

    fn memory(&self, now: &Reading) -> AnyElement {
        let stats = &now.stats;
        let part = match stats.memory_limit {
            0 => None,
            limit => Some(stats.memory as f64 / limit as f64),
        };
        let used = Word::plain(bytes(stats.memory)).near(part, 0.7, 0.9);
        let ink = if used.1 == theme::text() {
            theme::accent()
        } else {
            used.1
        };
        let line = self.series(|r| Some((r.stats.memory as f64 / 104_857.6).round()));
        let mut body = vec![
            div()
                .flex()
                .items_end()
                .gap_4()
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .flex()
                                .items_baseline()
                                .gap_1p5()
                                .child(mono(used.0, used.1).text_size(meta()))
                                .child(small(
                                    format!("of {}", bytes(stats.memory_limit)),
                                    theme::text_faint(),
                                )),
                        )
                        .child(kit::meter(part.unwrap_or(0.) as f32, ink)),
                )
                .child(kit::spark(line, ink, 120., 20.))
                .into_any_element(),
        ];
        if let Some(heap) = now.worker().and_then(|w| w.heap.as_ref()) {
            let counts = [
                ("Objects", heap.objects),
                ("Strings", heap.strings),
                ("Functions", heap.functions),
                ("Arrays", heap.arrays),
                ("Shapes", heap.shapes),
                ("Atoms", heap.atoms),
            ];
            let counts = counts.map(|(name, n)| cell(name, Word::plain(count(n))));
            body.push(cells(counts.into()));
        }
        section("Heap", None, body)
    }

    fn powers(&self, now: &Reading) -> Option<AnyElement> {
        let rows: Vec<Vec<Word>> = now
            .stats
            .host
            .powers
            .iter()
            .map(|(name, p)| {
                let errors = Word::plain(count(p.errors));
                let mean = (p.total_us > 0).then(|| p.total_us / p.calls.max(1));
                vec![
                    Word::plain(name.clone()),
                    Word::plain(count(p.calls)),
                    errors.near(Some(p.errors as f64), 1., f64::INFINITY),
                    Word::plain(bytes(p.bytes_in)),
                    Word::plain(bytes(p.bytes_out)),
                    Word::of(mean, time),
                    Word::of((p.longest_us > 0).then_some(p.longest_us), time),
                ]
            })
            .collect();
        let columns = [
            ("Calls", 48.),
            ("Errors", 48.),
            ("Sent", 64.),
            ("Received", 64.),
            ("Mean", 56.),
            ("Longest", 56.),
        ];
        (!rows.is_empty()).then(|| {
            let note = Some("since the load".into());
            section(
                "Powers",
                note,
                vec![table("power", "Power", &columns, rows)],
            )
        })
    }

    fn programs(&self, now: &Reading) -> Option<AnyElement> {
        let rows: Vec<Vec<Word>> = now
            .stats
            .host
            .programs
            .iter()
            .map(|p| {
                vec![
                    Word::plain(p.name.clone()),
                    Word::of(p.pid, |pid| pid.to_string()),
                    Word::of(self.program_percent(p.pid), percent),
                    Word::of(p.cpu_ms, |ms| time(ms * 1_000)),
                    Word::of(p.rss, bytes),
                ]
            })
            .collect();
        let columns = [
            ("PID", 60.),
            ("Processor", 64.),
            ("Time", 56.),
            ("Memory", 64.),
        ];
        (!rows.is_empty()).then(|| {
            section(
                "Running programs",
                None,
                vec![table("program", "Program", &columns, rows)],
            )
        })
    }

    /// What the interface spends on the surfaces. The space has no part in it but their size.
    fn drawing(&self, now: &Reading) -> Option<AnyElement> {
        let rows: Vec<Vec<Word>> = now
            .drawn
            .iter()
            .map(|(id, s)| {
                let past = || self.history.iter().filter_map(|r| r.drawn.get(id));
                let longest = |s: &SurfaceStats| s.layout.longest_us + s.paint.longest_us;
                let ever = s.layout.last_us > 0;
                let part = |us: u64| Word::of(ever.then_some(us), time);
                let size = &s.size;
                let parts = size.nodes
                    + size.edges
                    + size.groups
                    + size.components
                    + size.rows
                    + size.points;
                let most = past().map(longest).max().filter(|us| *us > 0);
                let name = Word::plain(id.clone());
                vec![
                    match &s.over {
                        Some(over) => Word(format!("{id}: {over}").into(), theme::warning()),
                        None => name,
                    },
                    Word(s.kind.into(), theme::text_muted()),
                    Word::of((s.kind != "html").then_some(parts as u64), count),
                    Word::plain(count(past().map(|s| s.draws).sum())),
                    Word::of((s.apply.last_us > 0).then_some(s.apply.last_us), time),
                    part(s.layout.last_us),
                    part(s.paint.last_us),
                    Word::of(most, time).near(most.map(|us| us as f64), 33e3, 100e3),
                ]
            })
            .collect();
        let columns = [
            ("Kind", 44.),
            ("Parts", 44.),
            ("Draws", 40.),
            ("Change", 52.),
            ("Layout", 52.),
            ("Paint", 52.),
            ("Longest", 52.),
        ];
        (!rows.is_empty()).then(|| {
            section(
                "Drawing",
                Some("draws and longest in the last minute".into()),
                vec![table("surface", "Surface", &columns, rows)],
            )
        })
    }

    fn pages(&self, now: &Reading) -> Option<AnyElement> {
        let html = now.stats.html.as_ref()?;
        if html.pages.is_empty() {
            return None;
        }
        let mut body: Vec<AnyElement> = html.pages.iter().enumerate().map(page).collect();
        body.extend(html.browser.as_ref().map(browser_line));
        Some(section("Pages", None, body))
    }
}

fn page((ix, p): (usize, &PageStats)) -> AnyElement {
    let blocked = p.blocked_requests.filter(|t| t.total > 0);
    let state = match p.age_ms {
        None => Some(("Not on the screen yet".to_string(), theme::text_faint())),
        Some(ms) if ms > 2 * HANGS_MS => Some((
            format!("No answer for {}", time(ms * 1_000)),
            theme::danger(),
        )),
        _ if p.flooded => Some(("Too many requests to count".to_string(), theme::warning())),
        _ => None,
    };
    let cpu = Word::of(p.cpu_percent, |n| format!("about {}", percent(n)));
    let mut all = vec![
        cell("Processor", cpu.near(p.cpu_percent, 50., 90.)),
        cell("Heap", tally(p.heap_used, bytes)),
        cell("Nodes", tally(p.nodes, count)),
        cell("Listeners", tally(p.listeners, count)),
        cell("Layout", tally(p.layout_us, time)),
        cell("Style", tally(p.style_us, time)),
        cell("Script", tally(p.script_us, time)),
        cell(
            "Pictures",
            Word::of(p.frames_per_second, |n| {
                if n > 0. {
                    format!("{n:.1} / s")
                } else {
                    "0 / s".into()
                }
            }),
        ),
        cell("Requests", tally(p.requests, count)),
        cell("Bridge calls", tally(p.bridge_requests, count)),
        cell("Received", tally(p.answer_bytes, bytes)),
    ];
    if let Some(blocked) = blocked {
        all.push(cell(
            "Blocked",
            Word(count(blocked.total).into(), theme::warning()),
        ));
    }
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    kit::elided(("page", ix), p.surface.clone(), theme::text(), meta())
                        .font_family(theme::MONO_FONT),
                )
                .children(state.map(|(text, ink)| small(text, ink).flex_none())),
        )
        .child(cells(all))
        .into_any_element()
}

pub const BROWSER_TIP: &str = "One browser draws the pages of all spaces. Its memory is the sum over \
its processes. Memory that they share counts once for each of them, so the real number is lower.";

pub fn browser_words(b: &BrowserStats) -> (Word, Word) {
    (
        Word::of(b.cpu_percent, percent),
        Word::of(b.memory, |n| format!("at most {}", bytes(n))),
    )
}

fn browser_line(b: &BrowserStats) -> AnyElement {
    let (cpu, memory) = browser_words(b);
    let processes = Word::of(b.processes, |n| n.to_string());
    let text = format!(
        "Browser, shared by all spaces: processor {}, memory {}, {} processes",
        cpu.0, memory.0, processes.0
    );
    div()
        .pt_2()
        .border_t_1()
        .border_color(theme::border())
        .flex()
        .child(kit::elided_with(
            "browser-line",
            text,
            BROWSER_TIP,
            theme::text_faint(),
            micro(),
        ))
        .into_any_element()
}

fn quiet(text: &str) -> AnyElement {
    div()
        .text_size(meta())
        .text_color(theme::text_faint())
        .child(text.to_string())
        .into_any_element()
}

impl Render for Metrics {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.look(Eye::Tab, cx);
        let cx: &App = cx;
        let space = self.space.upgrade();
        let space = space.as_ref().map(|s| s.read(cx));
        let phase = space.map(|s| s.phase.clone()).unwrap_or(Phase::Closed);
        let step_limit = space
            .and_then(|s| s.manifest.as_ref())
            .map(|m| u64::from(m.limits.step_ms));
        let page = div()
            .id("stats")
            .size_full()
            .overflow_y_scroll()
            .p_2()
            .flex()
            .flex_col()
            .gap_2();
        let Some(now) = self.last() else {
            return crate::ui::kit::scroll_area(match phase {
                Phase::Ready | Phase::Loading => page.p_3().child(kit::loading(
                    "stats-wait",
                    Some("Waiting for the first numbers"),
                )),
                _ => page.p_3().child(quiet("The space does not run.")),
            });
        };
        let stopped = matches!(phase, Phase::Crashed(_) | Phase::Closed);
        let column = |all: Vec<AnyElement>| {
            div()
                .flex_1()
                .min_w(px(theme::scaled(430.)))
                .flex()
                .flex_col()
                .gap_2()
                .children(all)
        };
        let right = [
            self.powers(now),
            self.programs(now),
            self.pages(now),
            self.drawing(now),
        ];
        let right: Vec<AnyElement> = right.into_iter().flatten().collect();
        crate::ui::kit::scroll_area(
            page.when(stopped, |this| {
                this.child(small(
                    "The space stopped. These are its last numbers.",
                    theme::warning(),
                ))
            })
            .child(self.overview(now))
            .child(
                small(
                    "The space reports busy time, timers, steps, handlers and heap about itself. \
                 Kubiq measures the rest.",
                    theme::text_faint(),
                )
                .px_1(),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_start()
                    .gap_2()
                    .child(column(vec![
                        self.event_loop(now, step_limit),
                        self.memory(now),
                    ]))
                    .when(!right.is_empty(), |this| this.child(column(right))),
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_number_reads_at_a_glance() {
        assert_eq!(
            [count(7), count(1_234), count(1_234_567)],
            ["7", "1,234", "1,234,567"]
        );
        assert_eq!(
            [
                time(0),
                time(40),
                time(1_250),
                time(48_000),
                time(2_340_000)
            ],
            ["0 ms", "< 0.1 ms", "1.2 ms", "48 ms", "2.3 s"]
        );
        assert_eq!(
            [percent(0.), percent(0.04), percent(3.25), percent(99.6)],
            ["0 %", "< 0.1 %", "3.2 %", "100 %"]
        );
        assert_eq!(bytes(1_395_864_371), "1.30 GB");
    }

    #[test]
    fn a_number_that_nobody_has_is_not_zero() {
        assert_eq!(Word::of(None::<u64>, count).0, "n/a");
        assert_eq!(processor(&Stats::default()).0, "n/a");
        let reading = Reading {
            at: Instant::now(),
            stats: Stats::default(),
            drawn: BTreeMap::new(),
        };
        assert_eq!(busy(reading.worker()).0, "n/a");
    }
}
