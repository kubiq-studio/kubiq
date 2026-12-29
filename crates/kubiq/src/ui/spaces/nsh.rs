//! The view of an NSH surface: TSX of a space that NSH draws, on GPUI Fast (`D341`).
//!
//! The view is code of the space, and it runs on a thread of this process. So it gets no power: no
//! file, no network, no window, no clipboard. It has one way out, the messages to the program of its
//! space, and `tests/spaces_nsh.rs` checks that. A build without the feature `nsh` shows a note.

#[cfg(feature = "nsh")]
pub use with::View;
#[cfg(not(feature = "nsh"))]
pub use without::View;

#[cfg(not(feature = "nsh"))]
mod without {
    use gpui::{AnyElement, App, Context, Window};
    use gpui_component::IconName;
    use kubiq_spaces::nsh::{Look, Module, NEEDS, Told};
    use serde_json::Value;

    use crate::ui::spaces::surface::{Chain, note};
    use crate::ui::spaces::view::SpaceView;

    /// The host has no compiler in such a build, so this stands here only for a host of another one.
    pub struct View;

    impl View {
        pub fn open(
            _: String,
            _: Vec<Module>,
            _: Value,
            _: Look,
            _: &mut Window,
            _: &mut Context<SpaceView>,
        ) -> Self {
            View
        }
        pub fn told(&mut self, _: Told, _: &App) {}
        pub fn end(&mut self, _: &str, _: &mut App) {}
        pub fn close(self, _: &mut App) {}
        pub fn draw(&mut self, _: &Chain, _: &mut App) -> AnyElement {
            note(NEEDS, IconName::Frame)
        }
    }
}

#[cfg(feature = "nsh")]
mod with {
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex, Once};
    use std::time::{Duration, Instant};

    use gpui::{
        AnyElement, App, AppContext as _, Context, Entity, IntoElement, ParentElement, Rgba,
        Styled, Task, Window, div,
    };
    use gpui_component::IconName;
    use kubiq_spaces::nsh::{BRIDGE, BRIDGE_CODE, Look, Module, Said, Told};
    use kubiq_spaces::proto::{Level, Request};
    use nsh_core::access::Capabilities;
    use nsh_engine::{Chunk, HostCall};
    use nsh_platform_gpui::{App as Runs, AppOptions, AppView, Appearance, Bundle, Limits};
    use serde_json::{Value, json};

    use crate::theme::{self, Family, Role};
    use crate::ui::spaces::surface::{Chain, note};
    use crate::ui::spaces::view::SpaceView;

    /// The messages of one view that wait for the interface.
    const WAITING: usize = 1_024;
    /// The calls of one view that wait for the program, as for a page.
    const CALLS: usize = 256;
    const MESSAGE: usize = 4 << 20;
    /// What a view may send in a second, and at one time. The same as for a page.
    const MESSAGES: (f64, f64) = (400., 800.);
    const BYTES: (f64, f64) = ((8 << 20) as f64, (16 << 20) as f64);
    const LINES: (f64, f64) = (100., 200.);
    const LINE: usize = 8 << 10;

    /// A view has less than NSH gives an application. A call over its time ends, and the view goes on.
    /// When a view closes, NSH interrupts its script.
    fn limits() -> Limits {
        Limits {
            memory_bytes: 128 << 20,
            load_budget: Duration::from_secs(5),
            call_budget: Duration::from_secs(1),
            max_op_values: 2_000_000,
            max_canvas_ops: 200_000,
            max_nodes: 20_000,
            ..Limits::default()
        }
    }

    /// What comes out of the view, on its way to the thread of the interface.
    enum Heard {
        Emit(Value),
        Call(HostCall),
        Line(Value),
        Failed { text: String, over: bool },
    }

    /// How much of one kind the view may still send.
    struct Bucket {
        left: f64,
        at: Instant,
        rate: (f64, f64),
    }

    impl Bucket {
        fn new(rate: (f64, f64)) -> Self {
            let (left, at) = (rate.1, Instant::now());
            Self { left, at, rate }
        }

        fn take(&mut self, amount: f64) -> bool {
            let now = Instant::now();
            let new = now.duration_since(self.at).as_secs_f64() * self.rate.0;
            self.left = (self.left + new).min(self.rate.1);
            self.at = now;
            let has = self.left >= amount;
            if has {
                self.left -= amount;
            }
            has
        }
    }

    /// The limits of all that one view sends.
    struct Meter {
        messages: Bucket,
        bytes: Bucket,
        lines: Bucket,
        /// The console has the line about lost messages.
        told: bool,
    }

    impl Meter {
        /// Why this message does not go to the program.
        fn refuses(&mut self, line: bool, data: &Value) -> Option<&'static str> {
            let count = match line {
                true => &mut self.lines,
                false => &mut self.messages,
            };
            if !count.take(1.) {
                return Some("The view sends too many messages.");
            }
            let size = data.to_string().len();
            if size > MESSAGE {
                return Some("A message of a view holds 4 MiB.");
            }
            (!self.bytes.take(size as f64)).then_some("The view sends too much data.")
        }
    }

    /// A line for the console, cut.
    fn line(mut text: String) -> String {
        let mut end = text.len().min(LINE);
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        text
    }

    pub struct View {
        view: Entity<AppView>,
        /// The calls that wait for the program, by their number.
        calls: HashMap<u64, HostCall>,
        /// Why the view does not run.
        over: Option<String>,
        look: Look,
        /// The tokens that the view has, and whether they are dark.
        theme: Option<(String, bool)>,
        scale: f32,
        _hear: Task<()>,
    }

    impl View {
        /// Start the view. The first module is the one that calls `mount`.
        pub fn open(
            surface: String,
            modules: Vec<Module>,
            data: Value,
            look: Look,
            window: &mut Window,
            cx: &mut Context<SpaceView>,
        ) -> Self {
            static SETS: Once = Once::new();
            SETS.call_once(|| nsh_platform_gpui::set_ui_sets(vec![nsh_base::registry()]));

            let (tx, rx) = flume::bounded::<Heard>(WAITING);
            let options = AppOptions {
                inline_root: true,
                limits: limits(),
                ..AppOptions::default()
            };
            let view = cx.new(|cx| AppView::new(options, window, cx));
            view.update(cx, |view, _| {
                let host = view.host();
                host.set_params(serde_json::Map::from_iter([("data".to_string(), data)]));
                let meter = Arc::new(Mutex::new(Meter {
                    messages: Bucket::new(MESSAGES),
                    bytes: Bucket::new(BYTES),
                    lines: Bucket::new(LINES),
                    told: false,
                }));
                for name in ["emit", "call", "line"] {
                    let (tx, meter) = (tx.clone(), meter.clone());
                    host.handle(name, move |mut call| {
                        let mut meter = meter.lock().unwrap_or_else(|e| e.into_inner());
                        if let Some(why) = meter.refuses(name == "line", call.data()) {
                            // Only a call has an answer, so the console says it for the others.
                            if name != "call" && !meter.told {
                                meter.told = true;
                                let text = format!("{why} Some messages are lost.");
                                let _ = tx.try_send(Heard::Failed { text, over: false });
                            }
                            return call.reject(why);
                        }
                        let heard = match name {
                            "emit" => Heard::Emit(call.take_data()),
                            "line" => Heard::Line(call.take_data()),
                            _ => Heard::Call(call),
                        };
                        // A full queue drops the message, and with it a call, which then fails.
                        let _ = tx.try_send(heard);
                    });
                }
                view.on_app_error(move |error| {
                    let over = error.is_fatal();
                    let mut meter = meter.lock().unwrap_or_else(|e| e.into_inner());
                    if over || meter.lines.take(1.) {
                        let text = line(error.to_string());
                        let _ = tx.try_send(Heard::Failed { text, over });
                    }
                });
                view.load(Runs::Js(bundle(modules)));
            });
            let hear = cx.spawn(async move |space, cx| {
                while let Ok(heard) = rx.recv_async().await {
                    let done = space.update(cx, |space, cx| {
                        space.hear(&surface, heard, cx);
                    });
                    if done.is_err() {
                        break;
                    }
                }
            });
            View {
                view,
                calls: HashMap::new(),
                over: None,
                look,
                theme: None,
                scale: 1.,
                _hear: hear,
            }
        }

        /// A message of the program.
        pub fn told(&mut self, told: Told, cx: &App) {
            match told {
                Told::Emit { name, data } => {
                    let host = self.view.read(cx).host();
                    let _ = host.send("event", json!({"name": name, "data": data}));
                }
                Told::Answer { call, ok, data } => {
                    let Some(call) = self.calls.remove(&call) else {
                        return;
                    };
                    match ok {
                        true => call.resolve(data),
                        false => call.reject(match data {
                            Value::String(text) => text,
                            other => other.to_string(),
                        }),
                    }
                }
            }
        }

        /// Stop the script. The surface says why.
        pub fn end(&mut self, why: &str, cx: &mut App) {
            self.calls.clear();
            self.over = Some(why.into());
            self.view.read(cx).stop();
        }

        pub fn close(self, cx: &mut App) {
            self.view.read(cx).stop();
        }

        pub fn draw(&mut self, chain: &Chain, cx: &mut App) -> AnyElement {
            if let Some(why) = &self.over {
                return note(why, IconName::TriangleAlert);
            }
            // The user can change the accent, a colour or a size with no other theme.
            let theme = (tokens(self.look), theme::Theme::current().is_dark());
            if self.theme.as_ref() != Some(&theme) {
                self.view.update(cx, |view, cx| {
                    let set = view.set_theme_overrides(Some(&theme.0), cx);
                    debug_assert!(set.is_ok(), "the tokens are ours, so they parse: {set:?}");
                    view.set_appearance(
                        match theme.1 {
                            true => Appearance::Dark,
                            false => Appearance::Light,
                        },
                        cx,
                    );
                });
                self.theme = Some(theme);
            }
            // The view follows the size of the interface and the zoom of a board, as text does.
            let scale = chain.scale * theme::ui_scale();
            if (self.scale - scale).abs() > 0.001 {
                self.scale = scale;
                self.view
                    .update(cx, |view, cx| view.set_ui_scale(scale, cx));
            }
            div()
                .size_full()
                .overflow_hidden()
                .bg(theme::pane_bg())
                .child(self.view.clone())
                .into_any_element()
        }
    }

    impl SpaceView {
        /// A message of the view of `surface`.
        fn hear(&mut self, surface: &str, heard: Heard, cx: &mut Context<Self>) {
            let Some(view) = self.views.get_mut(surface) else {
                return;
            };
            // The view can send any JSON, also with no `kubiq/nsh` between.
            let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
            let take = |v: &mut Value, key: &str| v.get_mut(key).map(Value::take);
            let said = match heard {
                Heard::Emit(mut data) => Said::Emit {
                    name: text(&data["name"]),
                    data: take(&mut data, "data").unwrap_or_default(),
                },
                Heard::Call(mut call) => {
                    if view.calls.len() >= CALLS {
                        return call.reject("Too many calls of the view wait.");
                    }
                    // A number is never used again, so an answer for the view before it is lost.
                    static NEXT: AtomicU64 = AtomicU64::new(1);
                    let number = NEXT.fetch_add(1, Ordering::Relaxed);
                    let mut data = call.take_data();
                    view.calls.insert(number, call);
                    let args = match take(&mut data, "args") {
                        Some(Value::Array(args)) => args,
                        _ => Vec::new(),
                    };
                    Said::Call {
                        call: number,
                        name: text(&data["name"]),
                        args,
                    }
                }
                Heard::Line(data) => {
                    let level = match data["level"].as_str() {
                        Some("error") => Level::Error,
                        Some("warn") => Level::Warn,
                        _ => Level::Info,
                    };
                    return self.log(level, line(text(&data["text"])), cx);
                }
                Heard::Failed { text, over } => {
                    if over {
                        view.over = Some("The view stopped. The console has the reason.".into());
                        view.calls.clear();
                    }
                    let text = format!("Surface `{surface}`: {text}");
                    self.log(Level::Error, text, cx);
                    return cx.notify();
                }
            };
            let (instance, surface) = (self.instance, surface.to_string());
            self.request(
                Request::Nsh {
                    instance,
                    surface,
                    said,
                },
                cx,
            );
        }
    }

    /// The modules of the view, as NSH loads them. Each keeps the path of its file as its name, so a
    /// stack names it.
    fn bundle(modules: Vec<Module>) -> Bundle {
        let first = modules.first().map(|m| m.name.as_str()).unwrap_or_default();
        let entry = format!("import {};\nimport {};\n", json!(BRIDGE), json!(first));
        let mut bundle = Bundle::source(entry).with_chunks(
            modules
                .into_iter()
                .map(|m| Chunk::source(m.name, m.code))
                .chain([Chunk::source(BRIDGE, BRIDGE_CODE.to_string())]),
        );
        // `None` in either place is every power, so both are set. The default is no power at all.
        let mut caps = Capabilities::default();
        caps.host = vec!["emit".into(), "call".into(), "line".into()];
        bundle.policy.declared = Some(caps.clone());
        bundle.policy.granted = Some(caps);
        bundle
    }

    /// The palette as the tokens of shadcn/ui, which the classes of a view name: `bg-primary`,
    /// `text-muted-foreground`. The view has the palette of the window in light and in dark. With
    /// [`Look::Kubiq`] the steps of Tailwind get the look of Kubiq too: `rounded-*` is square, but not
    /// `rounded-full`, and `text-xs` to `text-lg` are the type sizes of the chrome.
    fn tokens(look: Look) -> String {
        let css = |c: Rgba| {
            let byte = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;
            format!(
                "#{:02x}{:02x}{:02x}{:02x}",
                byte(c.r),
                byte(c.g),
                byte(c.b),
                byte(c.a)
            )
        };
        let all: serde_json::Map<String, Value> = [
            ("background", theme::pane_bg()),
            ("foreground", theme::text()),
            ("card", theme::surface()),
            ("card-foreground", theme::text()),
            ("popover", theme::surface_raised()),
            ("popover-foreground", theme::text()),
            ("primary", theme::accent()),
            ("primary-foreground", theme::on_accent()),
            ("primary-muted", theme::accent_muted()),
            ("primary-soft", theme::accent_soft()),
            ("secondary", theme::surface_raised()),
            ("secondary-foreground", theme::text()),
            ("muted", theme::surface()),
            ("muted-foreground", theme::text_muted()),
            ("faint-foreground", theme::text_faint()),
            ("disabled", theme::disabled_fill()),
            ("disabled-foreground", theme::disabled_text()),
            ("accent", theme::hover()),
            ("accent-foreground", theme::text()),
            ("destructive", theme::danger()),
            ("destructive-soft", theme::danger_soft()),
            ("border", theme::border()),
            ("input", theme::border()),
            ("ring", theme::border_focus()),
            ("success", theme::success()),
            ("warning", theme::warning()),
            ("info", theme::info()),
            ("chart-1", theme::db_chart(1)),
            ("chart-2", theme::db_chart(2)),
            ("chart-3", theme::db_chart(3)),
            ("chart-4", theme::db_chart(4)),
        ]
        .into_iter()
        .map(|(name, colour)| (name.to_string(), css(colour).into()))
        .collect();
        let mut steps = serde_json::Map::new();
        let kubiq = look == Look::Kubiq;
        if kubiq {
            steps.insert("radius".into(), "0px".into());
            for step in ["xs", "sm", "md", "lg", "xl", "2xl", "3xl", "4xl"] {
                steps.insert(format!("radius-{step}"), "0px".into());
            }
            let mono = format!("\"{}\", monospace", theme::MONO_FONT);
            steps.insert("font-mono".into(), mono.into());
        }
        // The scale of the interface goes to the whole view, so it is not in a size here.
        for (step, role) in [
            ("xs", Role::Meta),
            ("sm", Role::Label),
            ("base", Role::Body),
            ("lg", Role::Title),
        ] {
            let size = f32::from(theme::font(Family::Chrome, role)) / theme::ui_scale();
            // The kit reads `kit-*`, so that it looks the same with each `Look`.
            steps.insert(format!("kit-{step}"), format!("{size}px").into());
            if kubiq {
                steps.insert(format!("text-{step}"), format!("{size}px").into());
            }
        }
        json!({"cssVars": {"theme": steps, "light": all, "dark": all}}).to_string()
    }
}
