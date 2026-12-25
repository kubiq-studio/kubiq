//! The A2UI surfaces on their own, wide and in a narrow panel, in both palettes.
//!
//! The view here is not the workbench. It is the smallest one that can host a surface through
//! `state::a2ui::live::Host`, so these pictures also hold that seam to its promise: a view of any
//! type draws, writes and answers.

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, Modifiers, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement as _, PlatformInput, Point, Render,
    StatefulInteractiveElement as _, Styled as _, Window, div, point, prelude::FluentBuilder as _,
};
use kubiq::state::a2ui::live::{Host, Live};
use kubiq::state::a2ui::{EXAMPLES, action::Fired};
use kubiq::theme;
use kubiq::ui::a2ui::{self, Ctx};

use super::*;

#[derive(Default)]
struct Stage {
    live: Live,
    sent: Vec<String>,
    /// A question of the window over the surface, and whether it is a danger.
    asks: Option<bool>,
}

fn host() -> Host<Stage> {
    Host::new(
        |stage: &mut Stage| Some(&mut stage.live),
        |stage, fired, _, _| {
            if let Fired::Event(sent) = fired {
                stage.sent.push(sent.name);
            }
        },
    )
}

impl Render for Stage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let embed = |id: &str, _: &str| -> AnyElement {
            div()
                .flex_1()
                .p_3()
                .text_color(theme::text_muted())
                .child(format!("A foreign surface, `{id}`, drawn by the host."))
                .into_any_element()
        };
        let drawn = Ctx::new(&self.live, a2ui::hooks(&host(), &cx.entity())).map(|ctx| {
            let ctx = ctx.embed(&embed);
            (ctx.fills(), a2ui::render(&ctx))
        });
        div()
            .id("stage")
            .size_full()
            .flex()
            .flex_col()
            .bg(theme::app_bg())
            .text_color(theme::text())
            .children(self.asks.map(|danger| {
                kubiq::ui::kit::confirm_modal(
                    "ask",
                    "Delete the \u{201c}payments-API\u{201d} project",
                    "Its panes close, and its files stay on the disk.",
                    if danger { "Delete" } else { "Continue" },
                    danger,
                    |_, _| {},
                    |_, _| {},
                    window,
                )
            }))
            .children(drawn.map(|(fills, drawn)| {
                div()
                    .id("stage-scroll")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(px(0.))
                    .when(!fills, |this| this.p_4().overflow_y_scroll())
                    .child(drawn)
            }))
    }
}

struct Set {
    cx: HeadlessAppContext,
    window: AnyWindowHandle,
    stage: Entity<Stage>,
}

impl Set {
    fn open(w: f32, h: f32) -> Self {
        let text = Arc::new(gpui_wgpu::CosmicTextSystem::new("Inter"));
        let mut cx = HeadlessAppContext::with_platform(text, Arc::new(Assets), || {
            gpui_wgpu::WgpuHeadlessRenderer::new()
                .map(|r| Some(Box::new(r) as Box<dyn gpui::PlatformHeadlessRenderer>))
        });
        cx.update(|cx| {
            gpui_component::init(cx);
            theme::set_mode(ThemeId::DARK, cx);
        });
        let held: std::rc::Rc<std::cell::RefCell<Option<Entity<Stage>>>> = Default::default();
        let taken = held.clone();
        let window = cx
            .open_window(size(px(w), px(h)), move |window, cx| {
                let stage = cx.new(|_| Stage::default());
                *taken.borrow_mut() = Some(stage.clone());
                cx.new(|cx| Root::new(stage, window, cx))
            })
            .expect("window");
        let stage = held.borrow_mut().take().unwrap();
        Self {
            cx,
            window: window.into(),
            stage,
        }
    }

    fn show(&mut self, example: &str) {
        let example = EXAMPLES
            .iter()
            .find(|one| one.name == example)
            .unwrap_or_else(|| panic!("no example is named {example}"));
        let message = serde_json::from_str(example.source).unwrap();
        self.apply(&message);
    }

    fn apply(&mut self, message: &serde_json::Value) {
        let stage = self.stage.clone();
        self.cx
            .update_window(self.window, |_, window, cx| {
                stage.update(cx, |stage, cx| {
                    host().apply(stage, message, window, cx).unwrap()
                })
            })
            .unwrap();
        self.cx.run_until_parked();
    }

    fn theme(&mut self, id: ThemeId) {
        self.cx.update(|cx| {
            theme::set_mode(id, cx);
            cx.refresh_windows();
        });
        self.cx.run_until_parked();
    }

    fn shot(&mut self, name: &str) {
        // A grid measures itself on the first frame, and what is in it on the second.
        for _ in 0..4 {
            self.cx
                .update_window(self.window, |_, window, cx| window.draw(cx).clear(cx))
                .unwrap();
            self.cx.run_until_parked();
        }
        let img = self.cx.capture_screenshot(self.window).expect("capture");
        let path = out_dir().join(format!("{name}.png"));
        img.save(&path).unwrap();
        println!("wrote {}", path.display());
    }

    fn event(&mut self, event: PlatformInput) {
        self.cx
            .update_window(self.window, |_, window, cx| {
                window.dispatch_event(event, cx);
            })
            .unwrap();
        self.cx.run_until_parked();
    }

    fn at(x: f32, y: f32) -> Point<gpui::Pixels> {
        point(px(x), px(y))
    }

    fn hover(&mut self, x: f32, y: f32, pressed: bool) {
        self.event(PlatformInput::MouseMove(MouseMoveEvent {
            position: Self::at(x, y),
            pressed_button: pressed.then_some(MouseButton::Left),
            modifiers: Modifiers::default(),
        }));
    }

    fn press(&mut self, x: f32, y: f32) {
        self.event(PlatformInput::MouseDown(MouseDownEvent {
            button: MouseButton::Left,
            position: Self::at(x, y),
            modifiers: Modifiers::default(),
            click_count: 1,
            first_mouse: false,
        }));
    }

    fn release(&mut self, x: f32, y: f32) {
        self.event(PlatformInput::MouseUp(MouseUpEvent {
            button: MouseButton::Left,
            position: Self::at(x, y),
            modifiers: Modifiers::default(),
            click_count: 1,
        }));
    }

    fn click(&mut self, x: f32, y: f32) {
        self.press(x, y);
        self.release(x, y);
    }

    fn sent(&self) -> Vec<String> {
        self.stage
            .read_with(&self.cx, |stage, _| stage.sent.clone())
    }
}

const SHOWN: &[(&str, &str)] = &[
    ("Workload explorer", "explorer"),
    ("Dashboard", "dashboard"),
    ("Form and controls", "controls"),
];

/// Each surface at the size of a window and at the size of a side panel.
#[test]
#[ignore]
fn a2ui_capture() {
    for (w, h, tag) in [(1440., 900., "wide"), (420., 1500., "narrow")] {
        for (example, name) in SHOWN {
            // The dashboard is longer than a window, and all of it has to be looked at.
            let h = match (*name, tag) {
                ("dashboard", "wide") => 1560.,
                ("dashboard", _) => 3400.,
                _ => h,
            };
            let mut set = Set::open(w, h);
            set.show(example);
            for (id, mode) in [(ThemeId::DARK, "dark"), (ThemeId::LIGHT, "light")] {
                set.theme(id);
                set.shot(&format!("a2ui-{name}-{tag}-{mode}"));
            }
        }
    }
}

/// The states only a pointer makes: a reading over a chart, a dragged range, an open list, the
/// buttons of a row, a sorted column.
#[test]
#[ignore]
fn a2ui_pointer_capture() {
    let mut set = Set::open(1440., 1560.);
    set.show("Dashboard");
    set.shot("a2ui-warm");
    set.hover(420., 330., false);
    set.shot("a2ui-dashboard-hover");
    set.press(300., 330.);
    set.hover(560., 330., true);
    set.shot("a2ui-dashboard-drag");
    set.release(560., 330.);
    assert_eq!(set.sent(), ["zoom"], "a drag over the chart is a range");

    let mut set = Set::open(1440., 900.);
    set.show("Workload explorer");
    set.shot("a2ui-warm");
    set.click(80., 22.);
    set.shot("a2ui-explorer-select");
    set.click(80., 88.);
    set.hover(700., 190., false);
    set.shot("a2ui-explorer-row");
    set.click(700., 190.);
    set.click(800., 56.);
    set.shot("a2ui-explorer-sorted");
    set.click(536., 536.);
    set.shot("a2ui-explorer-manifest");
    set.click(424., 536.);
    set.shot("a2ui-explorer-overview");
    println!("sent: {:?}", set.sent());
}

/// What a picture shows and a test cannot: names cut in the middle, a tail with whole lines,
/// categories that keep their labels, keys as wide as they need, and a row that wraps.
#[test]
#[ignore]
fn a2ui_fit_capture() {
    let lines: Vec<_> = (1..=60)
        .map(|n| serde_json::json!({"time": format!("12:00:{n:02}"), "level": "info", "text": format!("line {n}")}))
        .collect();
    let regions = [
        "Europe west",
        "Europe north",
        "North America east",
        "North America west",
        "South America",
        "Africa",
        "Middle East",
        "Asia south",
        "Asia north-east",
        "Oceania",
    ];
    let hours: Vec<_> = (0..24).map(|hour| format!("{hour:02}:00")).collect();
    let many: Vec<_> = (0..40).map(|n| format!("service-{n}")).collect();
    let rising = |count: usize| (0..count).map(|n| 20 + (n * 7) % 13).collect::<Vec<_>>();
    let rows: Vec<_> = ["x2x9k", "b7r4m", "zz81q"]
        .iter()
        .map(|end| serde_json::json!({"key": end, "name": format!("payments-api-worker-canary-7f9c6d5b48-{end}"), "age": "2h"}))
        .collect();
    let message = serde_json::json!({"createSurface": {"surfaceId": "fit", "components": [
        {"id": "root", "component": "Column", "children":
            ["bar", "hours", "crowd", "heat", "line", "pairs", "short", "table", "log", "tall", "tags", "form"]},
        {"id": "bar", "component": "Chart", "kind": "bar", "height": 130, "labels": regions,
         "series": [{"name": "orders", "values": rising(10)}]},
        {"id": "hours", "component": "Chart", "kind": "bar", "height": 130, "labels": hours,
         "series": [{"name": "orders", "values": rising(24)}]},
        {"id": "crowd", "component": "Chart", "kind": "bar", "height": 130, "labels": many,
         "series": [{"name": "orders", "values": rising(40)}]},
        {"id": "heat", "component": "Chart", "kind": "heatmap", "height": 90, "labels": regions,
         "series": [{"name": "orders", "values": rising(10)}, {"name": "errors", "values": rising(10)}]},
        {"id": "line", "component": "Chart", "height": 130, "labels": regions,
         "series": [{"name": "orders", "values": rising(10)}]},
        {"id": "pairs", "component": "KeyValue", "columns": 2, "items": [
            {"key": "Id", "value": "4711"}, {"key": "Owner", "value": "Ada"},
            {"key": "Last successful deployment", "value": "yesterday"}, {"key": "Port", "value": "8080", "mono": true},
            {"key": "Zone", "value": "eu-west-1"}]},
        {"id": "short", "component": "KeyValue", "items": [
            {"key": "A key that is much too long for the half of a side panel that it may take", "value": "cut"},
            {"key": "Id", "value": "1"}]},
        {"id": "table", "component": "Table", "rows": rows, "columns": [
            {"key": "name", "title": "Name", "kind": "mono", "cut": "middle", "minWidth": 120},
            {"key": "age", "title": "Age", "width": 220}]},
        {"id": "log", "component": "Log", "height": 150, "lines": lines},
        {"id": "tall", "component": "Log", "lines": lines},
        {"id": "tags", "component": "Row", "wrap": true, "children": ["t0", "t1", "t2", "t3", "t4", "w1", "w2", "w3"]},
        {"id": "t0", "component": "Badge", "text": "first of the tags"},
        {"id": "t1", "component": "Badge", "text": "second of the tags"},
        {"id": "t2", "component": "Badge", "text": "third of the tags"},
        {"id": "t3", "component": "Badge", "text": "fourth of the tags"},
        {"id": "t4", "component": "Badge", "text": "fifth of the tags"},
        {"id": "w1", "component": "Stat", "label": "One", "value": 1, "weight": 1},
        {"id": "w2", "component": "Stat", "label": "Two", "value": 2, "weight": 1},
        {"id": "w3", "component": "Stat", "label": "Three", "value": 3, "weight": 1},
        {"id": "form", "component": "Column", "children": ["long", "literal", "off"]},
        {"id": "long", "component": "TextField", "label": "Empty", "variant": "longText", "rows": 2,
         "placeholder": "A placeholder", "value": {"path": "/none"}},
        {"id": "literal", "component": "TextField", "label": "Not bound", "variant": "longText", "rows": 2, "value": "one\ntwo"},
        {"id": "off", "component": "Row", "children": ["o1", "o2", "o3", "o4", "o5"]},
        {"id": "o1", "component": "Button", "label": "Primary", "variant": "primary", "disabled": true},
        {"id": "o2", "component": "Button", "label": "Default", "icon": "box", "disabled": true},
        {"id": "o3", "component": "Button", "label": "Danger", "variant": "danger", "disabled": true},
        {"id": "o4", "component": "Button", "label": "Borderless", "variant": "borderless", "disabled": true},
        {"id": "o5", "component": "IconButton", "icon": "box", "label": "Box", "disabled": true},
    ], "dataModel": {}}});
    for (w, h, tag) in [(1000., 1850., "wide"), (420., 1950., "narrow")] {
        let mut set = Set::open(w, h);
        set.apply(&message);
        for (id, mode) in [(ThemeId::DARK, "dark"), (ThemeId::LIGHT, "light")] {
            set.theme(id);
            set.shot(&format!("a2ui-fit-{tag}-{mode}"));
        }
    }
}

/// The question of a window, for a danger and for an ordinary answer.
#[test]
#[ignore]
fn a2ui_confirm_capture() {
    let mut set = Set::open(640., 300.);
    for danger in [true, false] {
        let stage = set.stage.clone();
        set.cx.update(|cx| {
            stage.update(cx, |stage, cx| {
                stage.asks = Some(danger);
                cx.notify();
            })
        });
        for (id, mode) in [(ThemeId::DARK, "dark"), (ThemeId::LIGHT, "light")] {
            set.theme(id);
            let kind = if danger { "danger" } else { "plain" };
            set.shot(&format!("a2ui-confirm-{kind}-{mode}"));
        }
    }
}
