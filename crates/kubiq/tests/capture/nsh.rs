//! One NSH view of a space with each look (`ui.nsh`, `look`), in both palettes. The left half of a picture is
//! `standard` and the right half is `kubiq`. The view has controls of its own, in classes, and the kit.
//!
//! NSH draws on GPUI Fast only, so this runs with
//! `cargo test -p kubiq --no-default-features --features html-figures,nsh-test --test capture nsh_capture -- --ignored`.

use std::time::{Duration, Instant};

use kubiq::theme;
use kubiq::ui::spaces::view::SpaceView;
use kubiq_spaces::nsh::{KIT, Look, Module, Said, build};
use kubiq_spaces::proto::{Event, Layout, Request};
use serde_json::json;

use super::*;

const VIEW: &str = r#"
import { mount, Text, View } from "nsh";
import { Button as Press, Input } from "nsh/base";
import { space } from "kubiq/nsh";
import { Button, Card, Chip, Choice, Field, Label } from "kubiq/nsh/kit";

const JOBS = [["Build web", "failed", "danger"], ["Test api", "done", "success"], ["Deploy docs", "queued", "neutral"]];

function Own() {
  return (
    <View class="gap-3">
      <Text class="text-lg font-semibold">Controls in classes</Text>
      <Text class="text-sm text-muted-foreground">text-sm, and <Text class="font-mono">font-mono</Text></Text>
      <View class="flex-row gap-2">
        <Press class="rounded-md bg-primary px-3 py-1.5"><Text class="text-sm text-primary-foreground">Primary</Text></Press>
        <Press class="rounded-md border border-border bg-card px-3 py-1.5"><Text class="text-sm">Secondary</Text></Press>
        <View class="rounded-full bg-success px-3 py-1.5"><Text class="text-sm text-primary-foreground">rounded-full</Text></View>
      </View>
      <Input value="An input" class="rounded-md border border-input bg-card px-3 py-1.5 text-sm text-foreground" />
      <View class="gap-1 rounded-xl border border-border bg-card p-4">
        <Text class="text-base">A card with rounded-xl</Text>
        <Text class="text-sm text-muted-foreground">The colours are the ones of the theme.</Text>
      </View>
    </View>
  );
}

function Kit() {
  return (
    <View class="gap-3">
      <Text class="text-lg font-semibold">Controls of kubiq/nsh/kit</Text>
      <Label text="Jobs" />
      <Choice options={[{ value: "all", label: "All" }, { value: "failed", label: "Failed" }]} value="all" />
      {JOBS.map(([title, state, tone], i) => (
        <Card tone={tone} selected={i === 1} class="flex-row items-center justify-between px-3 py-2">
          <Text>{title}</Text>
          <Chip tone={tone} label={state} />
        </Card>
      ))}
      <Field value="" placeholder="Name of the job" />
      <View class="flex-row gap-2">
        <Button variant="primary">Retry</Button><Button>Open</Button>
        <Button variant="ghost">Skip</Button><Button variant="danger">Delete</Button><Button disabled>Off</Button>
      </View>
    </View>
  );
}

function App() {
  return (
    <View class="flex-1 gap-6 bg-background p-5 text-foreground" onLayout={() => space.emit("drawn", 1)}>
      <Text class="font-mono text-sm text-muted-foreground">look: "{space.data.look}"</Text>
      <Own />
      <Kit />
    </View>
  );
}
mount(App);
"#;

fn modules() -> Vec<Module> {
    let lead = |_: &str, spec: &str| match spec {
        "ui/App.tsx" | KIT => Ok(spec.to_string()),
        other => Err(format!("no module {other}")),
    };
    build("ui/App.tsx", lead, |_| Ok(VIEW.to_string())).unwrap()
}

/// The picture of the view with one look.
fn draw(cx: &mut HeadlessAppContext, look: Look, name: &str) -> image::RgbaImage {
    let heard: std::rc::Rc<std::cell::RefCell<Vec<Request>>> = Default::default();
    let held: std::rc::Rc<std::cell::RefCell<Option<Entity<SpaceView>>>> = Default::default();
    let (taken, all) = (held.clone(), heard.clone());
    let window: AnyWindowHandle = cx
        .open_window(size(px(520.), px(720.)), move |window, cx| {
            let send = std::rc::Rc::new(move |r: Request| all.borrow_mut().push(r));
            let space = cx.new(|cx| SpaceView::new(1, "/x".into(), None, send, window, cx));
            *taken.borrow_mut() = Some(space.clone());
            cx.new(|cx| Root::new(space, window, cx))
        })
        .expect("window")
        .into();
    let space = held.borrow_mut().take().unwrap();
    let panel = json!({"id": "main", "title": name, "surface": "main"});
    let region = json!({"centre": {"panels": [panel], "active": "main"}});
    let layout: Layout = serde_json::from_value(region).unwrap();
    let nsh = Event::Nsh {
        instance: 1,
        surface: "main".into(),
        modules: modules(),
        data: json!({"look": name}),
        look,
    };
    for event in [
        nsh,
        Event::Layout {
            instance: 1,
            layout,
        },
    ] {
        cx.update_window(window, |_, window, cx| {
            space.update(cx, |s, cx| s.take(event, window, cx))
        })
        .unwrap();
    }
    // The view runs on a thread of its own. After its first layout it gets time for the theme.
    let end = Instant::now() + Duration::from_secs(10);
    let mut after = 0;
    while after < 20 {
        assert!(Instant::now() < end, "the view did not draw");
        cx.update_window(window, |_, window, cx| window.draw(cx).clear(cx))
            .unwrap();
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(20));
        let drawn = |r: &Request| matches!(r, Request::Nsh { said: Said::Emit { name, .. }, .. } if name == "drawn");
        after += heard.borrow().iter().any(drawn) as u32;
    }
    cx.capture_screenshot(window).expect("capture")
}

#[test]
#[ignore = "needs a Vulkan driver"]
fn nsh_capture() {
    let text = Arc::new(gpui_wgpu::CosmicTextSystem::new("Inter"));
    let mut cx = HeadlessAppContext::with_platform(text, Arc::new(Assets), || {
        gpui_wgpu::WgpuHeadlessRenderer::new()
            .map(|r| Some(Box::new(r) as Box<dyn gpui::PlatformHeadlessRenderer>))
    });
    cx.update(gpui_component::init);
    for (theme, name) in [(ThemeId::DARK, "dark"), (ThemeId::LIGHT, "light")] {
        cx.update(|cx| theme::set_mode(theme, cx));
        let left = draw(&mut cx, Look::Standard, "standard");
        let right = draw(&mut cx, Look::Kubiq, "kubiq");
        let mut both = image::RgbaImage::new(left.width() + right.width(), left.height());
        image::imageops::replace(&mut both, &left, 0, 0);
        image::imageops::replace(&mut both, &right, left.width() as i64, 0);
        let path = out_dir().join(format!("nsh-look-{name}.png"));
        both.save(&path).unwrap();
        println!("wrote {}", path.display());
    }
}
