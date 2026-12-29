//! The view of an NSH surface in a window of the test platform: it runs, it talks to the program, it
//! reaches nothing else, and it ends.

extern crate gpui_fast as gpui;

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{AppContext as _, Entity, TestAppContext, WindowHandle};
use gpui_component::Root;
use kubiq::ui::spaces::view::SpaceView;
use kubiq_spaces::api;
use kubiq_spaces::bundle::Bundle;
use kubiq_spaces::manifest::Manifest;
use kubiq_spaces::nsh::{Look, Said, Told, build};
use kubiq_spaces::proto::{Event, Layout, Request};
use kubiq_spaces::runtime::loader;
use serde_json::{Value, json};

struct Fixture {
    window: WindowHandle<Root>,
    space: Entity<SpaceView>,
    heard: Rc<RefCell<Vec<Request>>>,
}

impl Fixture {
    fn open(cx: &mut TestAppContext) -> Self {
        // The view runs on a thread of its own, so a test waits in real time.
        cx.executor().allow_parking();
        cx.update(|cx| {
            gpui_component::init(cx);
            kubiq::theme::set_mode(kubiq::app::boot_theme(), cx);
        });
        let heard: Rc<RefCell<Vec<Request>>> = Rc::default();
        let held: Rc<RefCell<Option<Entity<SpaceView>>>> = Rc::default();
        let (taken, all) = (held.clone(), heard.clone());
        let window = cx.add_window(move |window, cx| {
            let send = Rc::new(move |r: Request| all.borrow_mut().push(r));
            let space = cx.new(|cx| SpaceView::new(1, "/x".into(), None, send, window, cx));
            *taken.borrow_mut() = Some(space.clone());
            Root::new(space, window, cx)
        });
        cx.run_until_parked();
        let space = held.borrow_mut().take().unwrap();
        Self {
            window,
            space,
            heard,
        }
    }

    fn take(&self, event: Event, cx: &mut TestAppContext) {
        let space = self.space.clone();
        cx.update_window(self.window.into(), |_, window, cx| {
            space.update(cx, |s, cx| s.take(event, window, cx))
        })
        .unwrap();
        cx.run_until_parked();
    }

    /// Give the surface `main` this view, compiled as the host does it.
    fn view(&self, app: &str, cx: &mut TestAppContext) {
        self.view_with(app, Look::Kubiq, cx);
    }

    fn view_with(&self, app: &str, look: Look, cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let toml = "manifest = 1\n[space]\nid = \"a.b\"\nname = \"A\"\nversion = \"1.0.0\"\napi = \"0.8\"\n[ui]\nnsh = true\n";
        std::fs::create_dir_all(dir.path().join("ui")).unwrap();
        std::fs::write(dir.path().join("space.toml"), toml).unwrap();
        std::fs::write(dir.path().join("ui/App.tsx"), app).unwrap();
        std::fs::write(
            dir.path().join("ui/word.ts"),
            "export const word = \"Count\";",
        )
        .unwrap();
        let bundle = Bundle::open(Path::new(dir.path())).unwrap();
        let manifest = Manifest::parse(toml).unwrap();
        let line = api::lines().last().unwrap();
        let lead = |base: &str, spec: &str| loader::resolve(&bundle, &manifest, line, base, spec);
        let read = |name: &str| loader::read(&bundle, &manifest, name);
        let modules = build("ui/App.tsx", lead, read).unwrap();
        self.take(
            Event::Nsh {
                instance: 1,
                surface: "main".into(),
                modules,
                data: json!({"start": 2}),
                look,
            },
            cx,
        );
        let panel = json!({"id": "main", "title": "Main", "surface": "main"});
        let region = json!({"panels": [panel], "active": "main"});
        let layout: Layout = serde_json::from_value(json!({"centre": region})).unwrap();
        self.take(
            Event::Layout {
                instance: 1,
                layout,
            },
            cx,
        );
    }

    fn tell(&self, told: Told, cx: &mut TestAppContext) {
        let (instance, surface) = (1, "main".to_string());
        self.take(
            Event::NshTold {
                instance,
                surface,
                told,
            },
            cx,
        );
    }

    /// Wait for what the view says, for ten seconds of real time.
    #[track_caller]
    fn said(&self, cx: &mut TestAppContext, want: impl Fn(&Said) -> bool) -> Said {
        self.until(cx, |f| {
            f.heard.borrow().iter().find_map(|r| match r {
                Request::Nsh { said, .. } if want(said) => Some(said.clone()),
                _ => None,
            })
        })
    }

    #[track_caller]
    fn event(&self, name: &str, cx: &mut TestAppContext) -> Value {
        match self.said(cx, |s| matches!(s, Said::Emit { name: n, .. } if n == name)) {
            Said::Emit { data, .. } => data,
            _ => unreachable!(),
        }
    }

    #[track_caller]
    fn until<R>(&self, cx: &mut TestAppContext, find: impl Fn(&Self) -> Option<R>) -> R {
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            cx.run_until_parked();
            if let Some(found) = find(self) {
                return found;
            }
            assert!(
                Instant::now() < end,
                "nothing came: {:?} {:?}",
                self.heard.borrow(),
                self.lines(cx)
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn lines(&self, cx: &mut TestAppContext) -> Vec<String> {
        cx.read(|cx| {
            let lines = self.space.read(cx).console.iter();
            lines.map(|l| l.text.clone()).collect()
        })
    }

    /// Wait for a line of the console.
    #[track_caller]
    fn line(&self, text: &str, cx: &mut TestAppContext) {
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            cx.run_until_parked();
            let lines = self.lines(cx);
            if lines.iter().any(|l| l.contains(text)) {
                return;
            }
            assert!(Instant::now() < end, "no line `{text}`: {lines:?}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

fn a_view_runs_and_talks_to_the_program(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    f.view(
        r#"
import { mount, signal, View, Text } from "nsh";
import { Button } from "nsh/base";
import { space } from "kubiq/nsh";
import { word } from "./word";
function App() {
  const n = signal(space.data.start);
  space.on("add", (by) => { n.update((v) => v + by); space.emit("now", n()); });
  space.call("sum", 1, 2).then((v) => space.emit("sum", v));
  space.call("bad").catch((e) => space.emit("bad", e.message));
  console.warn("word", word, { a: 1 });
  return <View class="size-full bg-background" onPress={() => space.emit("press", n())}>
    <Text class="text-foreground">{word} {n()}</Text><Button><Text>Reset</Text></Button></View>;
}
mount(App);
"#,
        cx,
    );
    let answer =
        |name: &'static str| move |s: &Said| matches!(s, Said::Call { name: n, .. } if n == name);
    let Said::Call { call, args, .. } = f.said(cx, answer("sum")) else {
        unreachable!()
    };
    assert_eq!(args, [json!(1), json!(2)]);
    let (ok, data) = (true, json!(3));
    f.tell(Told::Answer { call, ok, data }, cx);
    assert_eq!(f.event("sum", cx), 3);

    let Said::Call { call, .. } = f.said(cx, answer("bad")) else {
        unreachable!()
    };
    let (ok, data) = (false, json!("no luck"));
    f.tell(Told::Answer { call, ok, data }, cx);
    assert_eq!(f.event("bad", cx), "no luck");

    let (name, data) = ("add".to_string(), json!(5));
    f.tell(Told::Emit { name, data }, cx);
    assert_eq!(f.event("now", cx), 7);
    f.line("word Count {\"a\":1}", cx);

    // The view stands in the window: a click in the middle of it is a press.
    cx.run_until_parked();
    let mut window = gpui::VisualTestContext::from_window(f.window.into(), cx);
    let size = window.update(|w, _| w.viewport_size());
    window.simulate_click(
        gpui::point(size.width / 2., size.height / 2.),
        Default::default(),
    );
    assert_eq!(f.event("press", cx), 7);

    f.take(
        Event::SurfaceClosed {
            instance: 1,
            surface: "main".into(),
        },
        cx,
    );
    assert!(cx.read(|cx| f.space.read(cx).views.is_empty()));
}

/// NSH has one queue to the main thread for a process, and the first application owns it. So all cases
/// share the application of one test.
#[gpui::test]
fn views_in_a_window(cx: &mut TestAppContext) {
    a_view_runs_and_talks_to_the_program(cx);
    a_view_reaches_nothing(cx);
    a_view_that_never_ends_stops_and_the_window_goes_on(cx);
    a_view_that_floods_loses_messages(cx);
    a_view_that_sends_much_data_loses_it(cx);
    a_message_of_any_shape_is_no_fault(cx);
    a_view_ends_with_its_program(cx);
    a_view_stays_in_its_surface(cx);
    the_views_of_the_guide_and_the_template_run(cx);
    the_components_that_the_guide_names_draw(cx);
    a_view_has_the_look_of_kubiq(cx);
    a_view_can_keep_the_standard_look(cx);
}

/// `look: "standard"` keeps the steps of Tailwind. The colours and the sizes of the kit stay.
fn a_view_can_keep_the_standard_look(cx: &mut TestAppContext) {
    let app = r#"
import { effect, mount, signal, Text, token, View } from "nsh";
import { space } from "kubiq/nsh";
import { Panel } from "kubiq/nsh/kit";
function App() {
  const size = (name) => ({ bounds }) => space.emit(name, bounds.size.height);
  // The tokens come with the first frame, so an effect says each value.
  effect(() => space.emit("kit " + token("kit-base"), 1));
  effect(() => space.emit("primary " + token("primary"), 1));
  return (
    <Panel>
      <View onLayout={size("base")}><Text class="text-base">A</Text></View>
      <View onLayout={size("kit")}><Text>A</Text></View>
    </Panel>
  );
}
mount(App);
"#;
    let mut seen = Vec::new();
    for look in [Look::Kubiq, Look::Standard] {
        let f = Fixture::open(cx);
        f.view_with(app, look, cx);
        f.event("kit", cx);
        for _ in 0..20 {
            cx.run_until_parked();
            std::thread::sleep(Duration::from_millis(5));
        }
        // The last value of each name is the one with the theme.
        let mut last = std::collections::BTreeMap::new();
        for r in f.heard.borrow().iter() {
            if let Request::Nsh {
                said: Said::Emit { name, data },
                ..
            } = r
            {
                let (name, data) = match name.split_once(' ') {
                    Some((name, value)) => (format!("token {name}"), json!(value)),
                    None => (name.clone(), data.clone()),
                };
                last.insert(name, data);
            }
        }
        assert_eq!(f.lines(cx), [""; 0]);
        seen.push(last);
    }
    let (kubiq, standard) = (&seen[0], &seen[1]);
    assert!(kubiq["base"].as_f64() < standard["base"].as_f64(), "{seen:?}");
    for same in ["kit", "token kit", "token primary"] {
        assert_eq!(kubiq[same], standard[same], "{same}");
    }
}

/// The theme gives the steps of Tailwind the look of Kubiq, a change of the accent or of the size arrives, and
/// each control of the kit draws and answers.
fn a_view_has_the_look_of_kubiq(cx: &mut TestAppContext) {
    use kubiq::theme;
    let f = Fixture::open(cx);
    f.view(
        r#"
import { effect, mount, signal, Text, token, View } from "nsh";
import { space } from "kubiq/nsh";
import { Button, Card, Chip, Choice, Field, Label, Panel } from "kubiq/nsh/kit";
const TONES = ["neutral", "accent", "success", "warning", "danger", "info"];
function App() {
  const pick = signal("a");
  effect(() => space.emit("look " + token("primary") + " " + token("radius-md") + " " + token("text-base"), 1));
  effect(() => space.emit("pick " + pick(), 1));
  const size = (name) => ({ bounds }) => space.emit(name, bounds.size.height);
  return (
    <Panel>
      <Button variant="primary" onPress={() => space.emit("pressed", 1)} style={{ width: 400, height: 100 }}>Go</Button>
      <Button disabled>Off</Button><Button variant="ghost">Ghost</Button><Button variant="danger">Drop</Button>
      <View class="self-start" onLayout={size("text")}><Text class="text-base leading-none">A</Text></View>
      <Label text="Group" />
      {TONES.map((tone) => <Chip tone={tone} label={tone} />)}
      <Card tone="warning" class="p-2"><Text>Plain</Text></Card>
      <Card selected onPress={() => pick.set("b")}><Text>Press</Text></Card>
      <Choice options={[{ value: "a", label: "A" }, { value: "b" }]} value={pick()} onChange={(v) => pick.set(v)} />
      <Field value={pick()} onChange={(v) => pick.set(v)} placeholder="Name" />
    </Panel>
  );
}
mount(App);
"#,
        cx,
    );
    let look = |f: &Fixture, cx: &mut TestAppContext, old: &str| {
        let said = f.said(cx, |s| {
            matches!(s, Said::Emit { name, .. } if name.starts_with("look ") && name != old && name.contains(" 0 "))
        });
        match said {
            Said::Emit { name, .. } => name,
            _ => unreachable!(),
        }
    };
    let first = look(&f, cx, "");
    f.event("pick a", cx);
    assert!(f.event("text", cx).as_f64().is_some());
    let mut window = gpui::VisualTestContext::from_window(f.window.into(), cx);
    window.simulate_click(
        gpui::point(gpui::px(100.), gpui::px(50.)),
        Default::default(),
    );
    f.event("pressed", cx);

    let accent = theme::Theme::current().accent;
    let other = theme::AccentId::all().find(|id| Some(*id) != accent && id.slug() != "blue");
    f.heard.borrow_mut().clear();
    cx.update(|cx| theme::set_theme(theme::Theme::current().id, other, cx));
    f.window
        .update(cx, |_, window, _| window.refresh())
        .unwrap();
    look(&f, cx, &first);
    cx.update(|cx| theme::set_theme(theme::Theme::current().id, accent, cx));
    assert_eq!(f.lines(cx), [""; 0]);
}

/// A view has no grant, and what draws on top or draws marks still works in it.
fn the_components_that_the_guide_names_draw(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    f.view(
        r#"
import { Canvas, ErrorBoundary, mount, Scroll, signal, Text, token, View } from "nsh";
import { Dialog, Input, Popover, TextView } from "nsh/base";
import { Line, Plot } from "nsh/base/plot";
import { space } from "kubiq/nsh";
const Broken = () => { throw new Error("broken part"); };
function App() {
  const name = signal("a");
  const rows = [{ x: 0, y: 1 }, { x: 1, y: 3 }];
  return (
    <Scroll class="flex-1 bg-background">
      <Input value={name()} onChange={({ value }) => name.set(value)} class="border border-input text-foreground" />
      <TextView markdown={"**Title**\n\n* one\n* `two`"} />
      <Canvas style={{ height: 40 }} draw={(c, { width }) => {
        c.fillStyle = token("chart-1");
        c.fillRect(0, 0, width, 40);
        space.emit("canvas", token("chart-1"));
      }} />
      <Plot data={rows} style={{ height: 80 }}><Line x="x" y="y" class="stroke-chart-2" /></Plot>
      <ErrorBoundary fallback={(e) => { space.emit("caught", String(e)); return <Text>no</Text>; }}><Broken /></ErrorBoundary>
      <Popover open trigger={<Text>open</Text>}><View onLayout={() => space.emit("popover", 1)}><Text>in</Text></View></Popover>
      <Dialog open onOpenChange={() => {}}><View onLayout={() => space.emit("dialog", 1)}><Text>in</Text></View></Dialog>
    </Scroll>
  );
}
mount(App);
"#,
        cx,
    );
    for name in ["canvas", "caught", "popover", "dialog"] {
        println!("{name}: {}", f.event(name, cx));
    }
    println!("{:?}", f.lines(cx));
    assert_ne!(f.event("canvas", cx), "", "the theme has the token");
}

/// Each view that the guide shows whole, and the one of a new space: they compile, and nothing fails
/// when they run.
fn the_views_of_the_guide_and_the_template_run(cx: &mut TestAppContext) {
    let files = kubiq_spaces::template::files("nsh", "a.b", "A").unwrap();
    let mut views: Vec<String> = files
        .into_iter()
        .filter(|(name, _)| *name == "ui/App.tsx")
        .map(|(_, text)| text)
        .collect();
    for page in [
        include_str!("../../kubiq-spaces/guide/reference/nsh.md"),
        include_str!("../../kubiq-spaces/guide/recipes/nsh-queue.md"),
    ] {
        let blocks = page.split("```tsx\n").skip(1);
        let whole = blocks.map(|b| b.split("```").next().unwrap());
        views.extend(whole.filter(|b| b.contains("mount(App)")).map(String::from));
    }
    assert!(views.len() >= 3);
    for view in views {
        let f = Fixture::open(cx);
        let text = view.clone() + "\nspace.emit(\"mounted\", 1);\n";
        f.view(&text, cx);
        f.event("mounted", cx);
        // What a list or a button does wrong comes with the frames after the first.
        for _ in 0..20 {
            cx.run_until_parked();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(f.lines(cx), [""; 0], "{view}");
    }
}

/// The view has no power. Each way out of NSH ends in an error, and the program hears which.
fn a_view_reaches_nothing(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    f.view(
        r#"
import { mount, View, host } from "nsh";
import * as desktop from "nsh/desktop";
import { space } from "kubiq/nsh";
const d = desktop as any;
const tries: Record<string, () => unknown> = {
  fetch: () => fetch("http://127.0.0.1:9/"),
  other: () => host.call("secret", {}),
  fs: async () => (await (globalThis as any).process.getBuiltinModule("fs")).readFileSync("/etc/hostname", "utf8"),
  spawn: async () => (await (globalThis as any).process.getBuiltinModule("child_process")).execSync("id"),
  trash: () => d.moveToTrash("/tmp/kubiq-no-such-file"),
  open: () => d.openPath("/etc/hostname"),
  reveal: () => d.revealPath("/etc/hostname"),
  dialog: () => d.FileDialog.openFolder({ title: "x" }),
  window: () => d.Window.open(() => <View />, { id: "x" }),
  code: () => new Function("return 1")(),
};
mount(() => <View />);
// It does nothing in a view, and it does not throw.
d.Application.quit();
const out: Record<string, string> = {};
for (const [name, go] of Object.entries(tries)) {
  try { out[name] = "open " + String(await go()); } catch (e: any) { out[name] = "no " + String(e?.code ?? e?.message ?? e); }
}
space.emit("out", out);
"#,
        cx,
    );
    let out = f.event("out", cx);
    println!("{out:#}");
    for (name, got) in out.as_object().unwrap() {
        assert!(got.as_str().unwrap().starts_with("no "), "{name}: {out:#}");
    }
}

fn a_view_that_never_ends_stops_and_the_window_goes_on(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    f.view(
        r#"
import { mount, View } from "nsh";
mount(() => <View />);
for (;;) {}
"#,
        cx,
    );
    f.line("Surface `main`", cx);
    // Another view in the same place runs.
    f.view(
        r#"
import { mount, View } from "nsh";
import { space } from "kubiq/nsh";
mount(() => <View />);
space.emit("again", 1);
"#,
        cx,
    );
    assert_eq!(f.event("again", cx), 1);
}

fn a_view_that_sends_much_data_loses_it(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    f.view(
        r#"
import { host, mount, View } from "nsh";
import { space } from "kubiq/nsh";
mount(() => <View />);
const mega = "x".repeat(1 << 20);
for (let i = 0; i < 60; i++) space.emit("n", mega);
host.post("line", { level: "info", text: "y".repeat(100000) });
setTimeout(() => space.emit("end", 1), 1500);
"#,
        cx,
    );
    f.event("end", cx);
    let sent = f.heard.borrow().len();
    assert!(sent < 60, "{sent}");
    let lines = f.lines(cx);
    assert!(lines.iter().all(|l| l.len() <= 8 << 10));
    let lost = lines.iter().filter(|l| l.contains("messages are lost"));
    assert_eq!(lost.count(), 1, "one line says it");
}

/// A view can speak to the interface without `kubiq/nsh`, and send any JSON.
fn a_message_of_any_shape_is_no_fault(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    f.view(
        r#"
import { host, mount, View } from "nsh";
import { space } from "kubiq/nsh";
mount(() => <View />);
for (const v of [1, "x", [1], null, true, {}, { args: 1, name: 2 }]) {
  host.post("emit", v); host.post("line", v);
  host.call("call", v).catch(() => {});
}
space.emit("end", 1);
"#,
        cx,
    );
    f.event("end", cx);
}

fn a_view_ends_with_its_program(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    f.view(
        r#"
import { mount, View } from "nsh";
import { space } from "kubiq/nsh";
mount(() => <View />);
setInterval(() => space.emit("tick", 1), 10);
"#,
        cx,
    );
    f.event("tick", cx);
    let (instance, reason) = (1, "gone".to_string());
    f.take(Event::Crashed { instance, reason }, cx);
    let wait = |cx: &mut TestAppContext| {
        std::thread::sleep(Duration::from_millis(200));
        cx.run_until_parked();
        f.heard.borrow().len()
    };
    let before = wait(cx);
    assert_eq!(wait(cx), before);
}

/// The view takes no keys that the user gives to another place, draws nothing beside its surface, and
/// has no control of the window.
fn a_view_stays_in_its_surface(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    let elsewhere = cx
        .update_window(f.window.into(), |_, window, cx| {
            let handle = cx.focus_handle();
            window.focus(&handle, cx);
            handle
        })
        .unwrap();
    f.view(
        r#"
import { mount, Text, View } from "nsh";
import { Input, Popover } from "nsh/base";
import { space } from "kubiq/nsh";
let field: any;
mount(() => (
  <View class="size-full" onPress={() => space.emit("under", 1)}>
    <Input ref={(n) => { field = n; }} value="" onFocus={() => space.emit("focus", 1)} />
    <Popover open trigger={<Text>open</Text>}>
      <View desktop={{ windowControl: "minimize" }} style={{ width: 300, height: 4000 }} onLayout={() => space.emit("popover", 1)}
        onPress={() => space.emit("press", 1)} />
    </Popover>
  </View>
));
setTimeout(() => { field.focus(); space.emit("asked", 1); }, 100);
"#,
        cx,
    );
    f.event("popover", cx);
    f.event("asked", cx);
    f.event("focus", cx);
    for _ in 0..20 {
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
    }
    let mut window = gpui::VisualTestContext::from_window(f.window.into(), cx);
    assert!(window.update(|w, _| elsewhere.is_focused(w)), "keys");
    let presses = |cx: &mut TestAppContext| {
        std::thread::sleep(Duration::from_millis(100));
        cx.run_until_parked();
        let heard = f.heard.borrow();
        let press = |r: &&Request| format!("{r:?}").contains("\"press\"");
        heard.iter().filter(press).count()
    };
    // The popover is higher than the window. It takes a press in the surface, as a view and not as a
    // button of the window. It takes none on the bar of the space, which is over the surface.
    for (y, want) in [(600., 1), (10., 1)] {
        let mut window = gpui::VisualTestContext::from_window(f.window.into(), cx);
        window.simulate_click(gpui::point(gpui::px(900.), gpui::px(y)), Default::default());
        assert_eq!(presses(cx), want, "{y}");
    }
}

/// A flood of messages does not fill the memory of the window.
fn a_view_that_floods_loses_messages(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    f.view(
        r#"
import { mount, View } from "nsh";
import { space } from "kubiq/nsh";
mount(() => <View />);
for (let i = 0; i < 20000; i++) space.emit("n", i);
setTimeout(() => space.emit("end", 1), 1500);
"#,
        cx,
    );
    f.event("end", cx);
    let all = f
        .heard
        .borrow()
        .iter()
        .filter(|r| matches!(r, Request::Nsh { .. }))
        .count();
    assert!(all < 3_000, "{all}");
}
