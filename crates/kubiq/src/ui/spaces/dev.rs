//! The developer tools of a space: one panel in the bottom dock of the window (`docks.rs`), with a tab
//! for each tool.

use std::collections::{HashMap, HashSet, VecDeque};

use crate::theme::{self, Family, Role};
use crate::ui::kit::{self, Tab, Width, icon_button, mono, tab_strip};
use crate::ui::spaces::checks::Checks;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, Rgba, ScrollHandle, SharedString, StatefulInteractiveElement,
    Styled, Window, div, px,
};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::{IconName, Sizable as _};
use kubiq_spaces::canvas::{Doc, Edge, Group, Node};
use kubiq_spaces::proto::{ConsoleLine, Level, Request, Source};
use serde_json::Value;

use crate::ui::spaces::metrics::bytes;
use crate::ui::spaces::view::SpaceView;

/// More rows than this are not drawn. The search finds the rest.
const ROWS: usize = 400;
const HISTORY: usize = 100;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum Tool {
    #[default]
    Console,
    /// The surfaces with their data.
    Inspector,
    Messages,
    Stats,
    /// The problems of the source and its tests.
    Checks,
}

/// The name of the panel.
pub const TITLE: &str = "Developer tools";

/// In the order of their tabs.
const TOOLS: [Tool; 5] = [
    Tool::Console,
    Tool::Inspector,
    Tool::Messages,
    Tool::Stats,
    Tool::Checks,
];

impl Tool {
    pub fn name(self) -> &'static str {
        match self {
            Tool::Console => "Console",
            Tool::Inspector => "Inspector",
            Tool::Messages => "Messages",
            Tool::Stats => "Stats",
            Tool::Checks => "Checks",
        }
    }

    /// Does a space from this source have the tool? A package never changes, so there is nothing to
    /// check.
    pub fn fits(self, source: Source) -> bool {
        self != Tool::Checks || source == Source::Folder
    }
}

/// What the Console shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Filter {
    #[default]
    All,
    Errors,
    Warnings,
    Info,
    System,
}

const FILTERS: [(Filter, &str); 5] = [
    (Filter::All, "All"),
    (Filter::Errors, "Errors"),
    (Filter::Warnings, "Warnings"),
    (Filter::Info, "Info"),
    (Filter::System, "System"),
];

/// One request or event, as the Messages tab lists it.
pub struct Message {
    /// From the interface to the script.
    pub out: bool,
    pub at: f32,
    pub kind: String,
    /// What it is about: a surface, a line of the console, a command.
    pub subject: String,
    /// A new view of a canvas. The next one takes its place.
    pub view: bool,
    pub size: usize,
    pub body: String,
}

pub struct Dev {
    pub open: bool,
    /// The tool that the user looked at last. [`SpaceView::tool`] is the one that shows.
    pub tool: Tool,
    /// The panel comes forward. The docks take it.
    pub asked: bool,
    pub filter: Filter,
    pub search: Entity<InputState>,
    pub prompt: Entity<InputState>,
    history: Vec<String>,
    recalled: Option<usize>,
    /// The lines whose stack shows, by their time and text.
    unfolded: HashSet<(u64, String)>,
    scroll: ScrollHandle,
    pub messages: VecDeque<Message>,
    pub paused: bool,
    message: Option<usize>,
    pub surface: Option<String>,
    folded: HashSet<String>,
}

impl Dev {
    pub fn new(window: &mut Window, cx: &mut Context<SpaceView>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search the console"));
        cx.subscribe(&search, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        let prompt =
            cx.new(|cx| InputState::new(window, cx).placeholder("Evaluate in the running space"));
        cx.subscribe_in(
            &prompt,
            window,
            |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    evaluate(this, window, cx);
                }
            },
        )
        .detach();
        Dev {
            open: false,
            tool: Tool::Console,
            asked: false,
            filter: Filter::All,
            search,
            prompt,
            history: Vec::new(),
            recalled: None,
            unfolded: HashSet::new(),
            scroll: ScrollHandle::new(),
            messages: VecDeque::new(),
            paused: false,
            message: None,
            surface: None,
            folded: HashSet::new(),
        }
    }

    pub fn show(&mut self, tool: Tool) {
        (self.open, self.tool, self.asked) = (true, tool, true);
        self.scroll.scroll_to_bottom();
    }

    pub fn toggle(&mut self) {
        match self.open {
            true => self.open = false,
            false => self.show(self.tool),
        }
    }

    /// Stay with the newest line, unless the reader has scrolled up to an older one.
    pub fn follow(&self) {
        let away = self.scroll.max_offset().y + self.scroll.offset().y;
        if away < px(24.) {
            self.scroll.scroll_to_bottom();
        }
    }

    pub fn show_errors(&mut self) {
        self.show(Tool::Console);
        self.filter = Filter::Errors;
    }
}

fn evaluate(s: &mut SpaceView, window: &mut Window, cx: &mut Context<SpaceView>) {
    let source = s.dev.prompt.read(cx).value().trim().to_string();
    if source.is_empty() {
        return;
    }
    if s.dev.history.last() != Some(&source) {
        s.dev.history.push(source.clone());
        if s.dev.history.len() > HISTORY {
            s.dev.history.remove(0);
        }
    }
    s.dev.recalled = None;
    s.dev.filter = Filter::All;
    s.dev
        .prompt
        .update(cx, |input, cx| input.set_value("", window, cx));
    s.dev.scroll.scroll_to_bottom();
    s.request(
        Request::Eval {
            instance: s.instance,
            source,
            ask: None,
        },
        cx,
    );
}

/// Bring an earlier line back into the prompt. `None` past the newest is an empty prompt.
fn recall(s: &mut SpaceView, back: bool, window: &mut Window, cx: &mut Context<SpaceView>) {
    let count = s.dev.history.len();
    let next = match (s.dev.recalled, back) {
        (None, true) => count.checked_sub(1),
        (None, false) => return,
        (Some(i), true) => Some(i.saturating_sub(1)),
        (Some(i), false) => Some(i + 1).filter(|i| *i < count),
    };
    s.dev.recalled = next;
    let text = next
        .and_then(|i| s.dev.history.get(i).cloned())
        .unwrap_or_default();
    s.dev
        .prompt
        .update(cx, |input, cx| input.set_value(text, window, cx));
}

fn meta() -> gpui::Pixels {
    theme::font(Family::Chrome, Role::Meta)
}

fn micro() -> gpui::Pixels {
    theme::font(Family::Chrome, Role::Micro)
}

impl SpaceView {
    /// The tools of this space, in the order of their tabs.
    pub fn tools(&self) -> Vec<Tool> {
        let all = TOOLS.into_iter();
        all.filter(|tool| tool.fits(self.source)).collect()
    }

    /// The tool that the panel shows.
    pub fn tool(&self) -> Tool {
        match self.dev.tool.fits(self.source) {
            true => self.dev.tool,
            false => Tool::default(),
        }
    }

    /// The user looks at the tool in front now.
    pub fn look_at_tool(&mut self, cx: &mut Context<Self>) {
        if self.tool() == Tool::Inspector {
            let instance = self.instance;
            self.request(Request::Inspect { instance }, cx);
        }
    }
}

/// The panel: the tabs, and under them the tool in front. `checks` is the view of [`Tool::Checks`],
/// which the window makes.
pub fn panel(
    s: &SpaceView,
    checks: Option<Entity<Checks>>,
    window: &mut Window,
    cx: &mut Context<SpaceView>,
) -> AnyElement {
    let (tools, now) = (s.tools(), s.tool());
    let tabs = tools.iter().map(|tool| {
        let tab = Tab::new(tool.name());
        match *tool == Tool::Console && s.errors > 0 {
            true => tab.dot(theme::danger()),
            false => tab,
        }
    });
    let tabs = tabs.collect();
    let active = tools.iter().position(|tool| *tool == now).unwrap_or(0);
    let space = cx.entity();
    let pick = move |ix: usize, _: &mut Window, cx: &mut App| {
        space.update(cx, |s, cx| {
            s.dev.tool = tools[ix];
            s.look_at_tool(cx);
            cx.notify();
        })
    };
    // Each space has tools of its own, so the row has the name of the one that they show.
    let side = div()
        .flex()
        .items_center()
        .gap_2()
        .when(now == Tool::Stats, |this| {
            this.child(icon_button(
                "stats-copy",
                IconName::Copy,
                "Copy the numbers as JSON",
                false,
                cx.listener(|this, _, _, cx| {
                    let text = this.metrics.read(cx).json();
                    this.copy(text, cx);
                }),
            ))
        })
        .child(
            s.icon()
                .with_size(theme::icon_sm())
                .text_color(theme::text_faint()),
        )
        .child(
            div()
                .max_w(px(theme::scaled(200.)))
                .truncate()
                .text_size(meta())
                .text_color(theme::text_muted())
                .child(s.name()),
        );
    let body = match now {
        Tool::Console => console(s, window, cx),
        Tool::Inspector => inspector(s, cx),
        Tool::Messages => messages(s, cx),
        // It draws again with each reading. The space does not have to.
        Tool::Stats => s.metrics.clone().into_any_element(),
        Tool::Checks => div().size_full().children(checks).into_any_element(),
    };
    let side = Some(side.into_any_element());
    let strip = tab_strip("space-tools", tabs, active, pick, None, side);
    div()
        .size_full()
        .flex()
        .flex_col()
        .child(strip)
        .child(div().flex_1().min_h(px(0.)).flex().flex_col().child(body))
        .into_any_element()
}

fn shows(filter: Filter, line: &ConsoleLine) -> bool {
    match filter {
        Filter::All => true,
        Filter::Errors => line.level == Level::Error,
        Filter::Warnings => line.level == Level::Warn,
        Filter::Info => matches!(line.level, Level::Info | Level::Debug | Level::Eval),
        Filter::System => line.level == Level::System,
    }
}

fn ink_of(level: Level) -> Rgba {
    match level {
        Level::Error => theme::danger(),
        Level::Warn => theme::warning(),
        Level::Info => theme::text(),
        Level::Debug | Level::System => theme::text_muted(),
        Level::Eval => theme::accent(),
    }
}

fn clock(ms: u64) -> String {
    format!("{:>3}.{:03}", ms / 1000, ms % 1000)
}

fn console(s: &SpaceView, window: &mut Window, cx: &mut Context<SpaceView>) -> AnyElement {
    let wanted = s.dev.search.read(cx).value().to_lowercase();
    let lines: Vec<&ConsoleLine> = s
        .console
        .iter()
        .filter(|l| shows(s.dev.filter, l))
        .filter(|l| wanted.is_empty() || l.text.to_lowercase().contains(&wanted))
        .collect();
    let hidden = lines.len().saturating_sub(ROWS);
    let whole = lines
        .iter()
        .map(|l| {
            let origin = l.origin.as_deref().unwrap_or_default();
            format!("{} {:?} {} {origin}", clock(l.at), l.level, l.text)
        })
        .collect::<Vec<_>>()
        .join("\n");
    let rows: Vec<AnyElement> = lines[hidden..]
        .iter()
        .enumerate()
        .map(|(ix, l)| line(ix, l, s, cx))
        .collect();
    let options: Vec<(&str, Option<&str>)> =
        FILTERS.iter().map(|(_, name)| (*name, None)).collect();
    let selected = FILTERS
        .iter()
        .position(|(f, _)| *f == s.dev.filter)
        .unwrap_or(0);
    let picked = cx.entity();
    div()
        .size_full()
        .flex()
        .flex_col()
        .child(
            div()
                .flex_none()
                .px_3()
                .py_1p5()
                .flex()
                .items_center()
                .gap_2()
                .child(kit::choice_group(
                    "console-filter",
                    &options,
                    selected,
                    true,
                    move |ix, _, cx| {
                        picked.update(cx, |s, cx| {
                            s.dev.filter = FILTERS[ix].0;
                            cx.notify();
                        })
                    },
                ))
                .child(kit::text_field(
                    "console-search",
                    &s.dev.search,
                    Width::Grow,
                    window,
                    cx,
                ))
                .child(icon_button(
                    "console-copy",
                    IconName::Copy,
                    "Copy these lines",
                    false,
                    cx.listener(move |this, _, _, cx| this.copy(whole.clone(), cx)),
                ))
                .child(icon_button(
                    "console-clear",
                    IconName::Delete,
                    "Clear the console",
                    false,
                    cx.listener(|this, _, _, cx| {
                        this.console.clear();
                        this.errors = 0;
                        cx.notify();
                    }),
                )),
        )
        .child(crate::ui::kit::scroll_area_with(
            &s.dev.scroll,
            div()
                .id("console-lines")
                .flex_1()
                .min_h(px(0.))
                .overflow_y_scroll()
                .border_t_1()
                .border_color(theme::border())
                .when(hidden > 0, |this| {
                    this.child(quiet(&format!(
                        "{hidden} earlier lines. Search to find them."
                    )))
                })
                .when(rows.is_empty(), |this| this.child(quiet("No lines.")))
                .children(rows),
        ))
        .child(
            div()
                .flex_none()
                .px_3()
                .py_1p5()
                .flex()
                .items_center()
                .gap_2()
                .border_t_1()
                .border_color(theme::border())
                .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                    match e.keystroke.key.as_str() {
                        "up" => recall(this, true, window, cx),
                        "down" => recall(this, false, window, cx),
                        _ => return,
                    }
                    cx.stop_propagation();
                }))
                .child(mono(">", theme::accent()).flex_none().text_size(meta()))
                .child(kit::text_field(
                    "console-prompt",
                    &s.dev.prompt,
                    Width::Grow,
                    window,
                    cx,
                )),
        )
        .into_any_element()
}

fn quiet(text: &str) -> gpui::Div {
    div()
        .px_3()
        .py_1p5()
        .text_size(meta())
        .text_color(theme::text_faint())
        .child(text.to_string())
}

fn line(ix: usize, l: &ConsoleLine, s: &SpaceView, cx: &mut Context<SpaceView>) -> AnyElement {
    let key = (l.at, l.text.clone());
    let open = s.dev.unfolded.contains(&key);
    let ink = ink_of(l.level);
    let edge = match l.level {
        Level::Error => theme::danger(),
        Level::Warn => theme::warning(),
        _ => theme::transparent(),
    };
    let has_stack = l.stack.is_some();
    let origin = l.origin.clone();
    div()
        .id(("console-line", ix))
        .px_3()
        .py(px(2.))
        .border_l(px(theme::accent_edge()))
        .border_color(edge)
        .when(l.level == Level::Error, |this| {
            this.bg(theme::danger_soft())
        })
        .hover(|this| this.bg(theme::hover()))
        .child(
            div()
                .flex()
                .items_start()
                .gap_3()
                .child(
                    mono(clock(l.at), theme::text_faint())
                        .flex_none()
                        .text_size(meta()),
                )
                .child(
                    mono(l.text.clone(), ink)
                        .flex_1()
                        .min_w(px(0.))
                        .text_size(meta()),
                )
                .children(origin.map(|origin| {
                    let copied = origin.clone();
                    mono(origin, theme::text_faint())
                        .id(("console-origin", ix))
                        .flex_none()
                        .text_size(micro())
                        .cursor_pointer()
                        .hover(|this| this.text_color(theme::accent()).underline())
                        .tooltip(|window, cx| {
                            gpui_component::tooltip::Tooltip::new("Copy the place")
                                .build(window, cx)
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.copy(copied.clone(), cx)
                        }))
                })),
        )
        .when(has_stack, |this| {
            this.cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !this.dev.unfolded.remove(&key) {
                        this.dev.unfolded.insert(key.clone());
                    }
                    cx.notify();
                }))
        })
        .children(l.stack.clone().filter(|_| open).map(|stack| {
            mono(stack, theme::text_muted())
                .pl(px(64.))
                .py_1()
                .text_size(micro())
        }))
        .into_any_element()
}

/// The surfaces on the left, and the one that is picked as a tree beside its live data.
fn inspector(s: &SpaceView, cx: &mut Context<SpaceView>) -> AnyElement {
    let picked = s
        .dev
        .surface
        .clone()
        .filter(|p| s.order.contains(p))
        .or_else(|| s.order.first().cloned());
    let list: Vec<AnyElement> = s
        .order
        .iter()
        .map(|id| {
            let kind = match () {
                _ if s.canvases.contains_key(id) => "canvas",
                _ if s.pages.contains_key(id) => "html",
                _ if s.views.contains_key(id) => "nsh",
                _ => "a2ui",
            };
            let (on, pick) = (Some(id) == picked.as_ref(), id.clone());
            div()
                .id(SharedString::from(format!("inspect-{id}")))
                .px_3()
                .h(px(26.))
                .flex()
                .items_center()
                .gap_2()
                .cursor_pointer()
                .border_l(px(theme::accent_edge()))
                .border_color(if on {
                    theme::accent()
                } else {
                    theme::transparent()
                })
                .when(on, |this| this.bg(theme::selected()))
                .hover(|this| this.bg(theme::hover()))
                .child(
                    mono(id.clone(), theme::text())
                        .flex_1()
                        .min_w(px(0.))
                        .truncate()
                        .text_size(meta()),
                )
                .child(
                    mono(kind, theme::text_faint())
                        .flex_none()
                        .text_size(micro()),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.dev.surface = Some(pick.clone());
                    cx.notify();
                }))
                .into_any_element()
        })
        .collect();
    let column = |id: &'static str, title: &str, body: Vec<AnyElement>| {
        div()
            .flex_1()
            .min_w(px(0.))
            .h_full()
            .flex()
            .flex_col()
            .border_l_1()
            .border_color(theme::border())
            .child(
                div()
                    .flex_none()
                    .px_3()
                    .py_1()
                    .text_size(micro())
                    .text_color(theme::text_faint())
                    .child(title.to_string()),
            )
            .child(crate::ui::kit::scroll_area(
                div()
                    .id(id)
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_y_scroll()
                    .pb_2()
                    .children(body),
            ))
    };
    let mut detail = Vec::new();
    if let Some(id) = &picked {
        if let Some(live) = s.forms.get(id) {
            let mut tree = Vec::new();
            if let (Some(surface), Some(raw)) = (&live.surface, s.raw.get(id)) {
                components(raw, &surface.root, 0, &mut tree);
            }
            detail.push(column("inspect-tree", "Components", tree));
            detail.push(column(
                "inspect-model",
                "Data model",
                json(s, "model", &live.model, cx),
            ));
        } else if let Some(c) = s.canvases.get(id) {
            let doc = told(&c.doc);
            detail.push(column("inspect-doc", "Document", json(s, "doc", &doc, cx)));
            let view = serde_json::json!({ "view": c.view, "selection": &*c.selection });
            detail.push(column("inspect-view", "View", json(s, "view", &view, cx)));
        } else if let Some(p) = s.pages.get(id) {
            let page = serde_json::json!({ "url": p.url, "size": p.size });
            detail.push(column("inspect-page", "Page", json(s, "page", &page, cx)));
        }
    }
    if let Some(value) = &s.inspected {
        detail.push(column(
            "inspect-host",
            "Instance",
            json(s, "host", value, cx),
        ));
    }
    div()
        .size_full()
        .flex()
        .child(crate::ui::kit::scroll_area(
            div()
                .id("inspect-list")
                .w(px(220.))
                .h_full()
                .flex_none()
                .overflow_y_scroll()
                .when(list.is_empty(), |this| this.child(quiet("No surfaces.")))
                .children(list),
        ))
        .children(detail)
        .into_any_element()
}

/// A canvas document with only what the script set. A node has some twenty properties, and most
/// are at their usual value.
fn told(doc: &Doc) -> Value {
    fn lean(value: impl serde::Serialize, usual: impl serde::Serialize) -> Value {
        let (mut value, usual) = (
            serde_json::to_value(value).unwrap_or_default(),
            serde_json::to_value(usual).unwrap_or_default(),
        );
        if let Value::Object(map) = &mut value {
            map.retain(|key, held| key == "id" || usual.get(key) != Some(held));
        }
        value
    }
    // By id, because that is how the script names them.
    let by_id = |items: Vec<Value>| {
        let id = |v: &Value| v["id"].as_str().unwrap_or_default().to_string();
        Value::Object(items.into_iter().map(|v| (id(&v), v)).collect())
    };
    serde_json::json!({
        "nodes": by_id(doc.nodes.iter().map(|n| lean(n, Node::default())).collect()),
        "edges": by_id(doc.edges.iter().map(|e| lean(e, Edge::default())).collect()),
        "groups": by_id(doc.groups.iter().map(|g| lean(g, Group::default())).collect()),
        "options": doc.options,
    })
}

fn components(raw: &HashMap<String, Value>, id: &str, depth: usize, out: &mut Vec<AnyElement>) {
    if out.len() >= ROWS || depth > 24 {
        return;
    }
    let Some(c) = raw.get(id) else {
        out.push(row(depth, id, "missing", theme::danger()));
        return;
    };
    let kind = c.get("component").and_then(Value::as_str).unwrap_or("?");
    out.push(row(depth, id, kind, theme::accent()));
    let mut inner = Vec::new();
    references(c, &mut inner);
    for child in inner.into_iter().filter(|i| raw.contains_key(i)) {
        components(raw, &child, depth + 1, out);
    }
}

/// The components that a component names in the places where the catalog puts children.
fn references(props: &Value, out: &mut Vec<String>) {
    match props {
        Value::Object(map) => {
            for (key, value) in map {
                match (key.as_str(), value) {
                    ("child" | "trigger" | "content" | "componentId", Value::String(id)) => {
                        out.push(id.clone())
                    }
                    ("children" | "actions", Value::Array(ids))
                        if ids.iter().all(Value::is_string) =>
                    {
                        out.extend(ids.iter().filter_map(Value::as_str).map(String::from))
                    }
                    _ => references(value, out),
                }
            }
        }
        Value::Array(items) => items.iter().for_each(|i| references(i, out)),
        _ => {}
    }
}

fn row(depth: usize, name: &str, value: &str, ink: Rgba) -> AnyElement {
    div()
        .pl(px(12.0 + depth as f32 * 14.0))
        .pr_2()
        .h(px(20.))
        .flex()
        .items_center()
        .gap_2()
        .child(
            mono(name.to_string(), theme::text_muted())
                .flex_none()
                .text_size(meta()),
        )
        .child(
            mono(value.to_string(), ink)
                .min_w(px(0.))
                .truncate()
                .text_size(meta()),
        )
        .into_any_element()
}

/// A value as rows that fold. The first two levels stand open, when they are short.
fn json(s: &SpaceView, root: &str, value: &Value, cx: &mut Context<SpaceView>) -> Vec<AnyElement> {
    let mut out = Vec::new();
    walk(s, root, "", value, 0, &mut out, cx);
    out
}

fn walk(
    s: &SpaceView,
    path: &str,
    name: &str,
    value: &Value,
    depth: usize,
    out: &mut Vec<AnyElement>,
    cx: &mut Context<SpaceView>,
) {
    if out.len() >= ROWS {
        return;
    }
    let children: Vec<(String, &Value)> = match value {
        Value::Object(map) => map.iter().map(|(k, v)| (k.clone(), v)).collect(),
        Value::Array(items) => items
            .iter()
            .enumerate()
            .map(|(i, v)| (i.to_string(), v))
            .collect(),
        other => {
            let ink = match other {
                Value::String(_) => theme::success(),
                Value::Number(_) => theme::info(),
                Value::Bool(_) => theme::warning(),
                _ => theme::text_faint(),
            };
            let text = match other.as_f64().filter(|_| other.is_f64()) {
                // A coordinate is a 32-bit number, and its full tail says nothing.
                Some(n) => ((n * 100.0).round() / 100.0).to_string(),
                None => other.to_string().chars().take(200).collect(),
            };
            out.push(row(depth, name, &text, ink));
            return;
        }
    };
    let flipped = s.dev.folded.contains(path);
    let open = (depth < 2 && children.len() < 40) != flipped;
    if !name.is_empty() {
        let sum = match value {
            Value::Array(_) => format!("[{}]", children.len()),
            _ => format!("{{{}}}", children.len()),
        };
        let key = path.to_string();
        out.push(
            div()
                .id(SharedString::from(format!("json-{path}")))
                .cursor_pointer()
                .hover(|this| this.bg(theme::hover()))
                .child(row(
                    depth,
                    &format!("{} {name}", if open { "\u{2212}" } else { "+" }),
                    &sum,
                    theme::text_faint(),
                ))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !this.dev.folded.remove(&key) {
                        this.dev.folded.insert(key.clone());
                    }
                    cx.notify();
                }))
                .into_any_element(),
        );
    }
    if open || name.is_empty() {
        let depth = if name.is_empty() { depth } else { depth + 1 };
        for (key, child) in children {
            walk(s, &format!("{path}/{key}"), &key, child, depth, out, cx);
        }
    }
}

fn messages(s: &SpaceView, cx: &mut Context<SpaceView>) -> AnyElement {
    let picked = s.dev.message.and_then(|ix| s.dev.messages.get(ix));
    // Newest first: what just happened is what one looks for.
    let rows: Vec<AnyElement> = s
        .dev
        .messages
        .iter()
        .enumerate()
        .rev()
        .map(|(ix, m)| {
            let (arrow, ink) = match m.out {
                true => ("\u{2192} script", theme::accent()),
                false => ("\u{2190} script", theme::success()),
            };
            div()
                .id(("message", ix))
                .px_3()
                .h(px(22.))
                .flex()
                .items_center()
                .gap_3()
                .cursor_pointer()
                .when(s.dev.message == Some(ix), |this| this.bg(theme::selected()))
                .hover(|this| this.bg(theme::hover()))
                .child(
                    mono(clock((m.at * 1000.0) as u64), theme::text_faint())
                        .flex_none()
                        .text_size(meta()),
                )
                .child(mono(arrow, ink).w(px(64.)).flex_none().text_size(meta()))
                .child(
                    mono(m.kind.clone(), theme::text())
                        .w(px(90.))
                        .flex_none()
                        .text_size(meta()),
                )
                .child(
                    mono(m.subject.clone(), theme::text_muted())
                        .flex_1()
                        .min_w(px(0.))
                        .truncate()
                        .text_size(meta()),
                )
                .child(
                    mono(bytes(m.size as u64), theme::text_faint())
                        .flex_none()
                        .text_size(micro()),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.dev.message = Some(ix);
                    // A held picture of the list, or the row would move away under the reader.
                    this.dev.paused = true;
                    cx.notify();
                }))
                .into_any_element()
        })
        .collect();
    let paused = s.dev.paused;
    div()
        .size_full()
        .flex()
        .flex_col()
        .child(
            div()
                .flex_none()
                .px_3()
                .py_1p5()
                .flex()
                .items_center()
                .gap_2()
                .child(kit::choice_pill(
                    "messages-pause",
                    if paused { "Paused" } else { "Recording" },
                    !paused,
                    cx.listener(|this, _, _, cx| {
                        this.dev.paused = !this.dev.paused;
                        this.dev.message = None;
                        cx.notify();
                    }),
                ))
                .child(
                    div()
                        .text_size(meta())
                        .text_color(theme::text_faint())
                        .child(format!("{} messages", s.dev.messages.len())),
                )
                .child(div().flex_1())
                .child(icon_button(
                    "messages-clear",
                    IconName::Delete,
                    "Clear the messages",
                    false,
                    cx.listener(|this, _, _, cx| {
                        this.dev.messages.clear();
                        this.dev.message = None;
                        cx.notify();
                    }),
                )),
        )
        .child(
            div()
                .flex_1()
                .min_h(px(0.))
                .flex()
                .border_t_1()
                .border_color(theme::border())
                .child(crate::ui::kit::scroll_area(
                    div()
                        .id("messages")
                        .flex_1()
                        .min_w(px(0.))
                        .h_full()
                        .overflow_y_scroll()
                        .children(rows),
                ))
                .children(picked.map(|m| {
                    let pretty = serde_json::from_str::<Value>(&m.body)
                        .and_then(|v| serde_json::to_string_pretty(&v))
                        .unwrap_or_else(|_| m.body.clone());
                    crate::ui::kit::scroll_area(
                        div()
                            .id("message-body")
                            .flex_1()
                            .min_w(px(0.))
                            .h_full()
                            .overflow_y_scroll()
                            .p_3()
                            .border_l_1()
                            .border_color(theme::border())
                            .child(mono(pretty, theme::text_muted()).text_size(meta())),
                    )
                })),
        )
        .into_any_element()
}
