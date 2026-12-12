//! The screenshot tour: a dev aid that walks one window through its screens and writes a PNG of
//! each.
//!
//! `KUBIQ_TOUR=<dir>` turns it on. The first window waits for its project, then runs every step in
//! turn: it closes whatever the previous step left open, opens one screen, waits for it to paint and
//! photographs it through [`AppState::shoot_window`] — the window-capture route, so webviews are in
//! the picture too. The files are `<dir>/<nn>-<name>.png`. `KUBIQ_TOUR_QUIT=1` quits when the tour
//! ends. Run it against a throwaway `--config-root`: the tour switches tiers on and the switch is
//! remembered.
//!
//! Two more variables narrow a run, for UX review (`_tools/ux-shots.py`). `KUBIQ_TOUR_ONLY` is a
//! comma-separated list of substrings: only the steps whose name contains one of them run, and they
//! keep their full-tour number. `KUBIQ_TOUR_SIZE=<w>x<h>` resizes the window, in logical pixels,
//! before the first step, to check a screen at a smaller resolution.
//!
//! The steps are generated from the registries where one exists — every rail mode, every app
//! settings section and every project settings section, contributed ones included — so an edition's
//! additions are in the tour with no change here.

use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use super::*;
use crate::state::about::AboutTab;
use crate::state::new_agent::NewAgentOpen;
use crate::state::settings::SettingsSection;
use crate::state::sink::ProjectNav;

/// The file the capture in flight writes to. A static, because [`AppState::shoot_window`] takes a
/// plain function pointer.
static TARGET: Mutex<Option<PathBuf>> = Mutex::new(None);
/// Set when the capture in flight has written its file, or failed to.
static SHOT: AtomicBool = AtomicBool::new(false);

/// How long a screen gets to load and paint before its picture is taken.
const SETTLE: Duration = Duration::from_millis(1200);
/// How long the window waits for its project before the tour starts anyway.
const PROJECT_WAIT: Duration = Duration::from_secs(30);

type Open = Box<dyn Fn(&mut AppState, &mut Window, &mut Context<AppState>)>;

struct Step {
    name: String,
    open: Open,
}

fn step(
    name: impl Into<String>,
    open: impl Fn(&mut AppState, &mut Window, &mut Context<AppState>) + 'static,
) -> Step {
    Step {
        name: name.into(),
        open: Box::new(open),
    }
}

/// The directory the tour writes to, when one was asked for.
fn dir() -> Option<PathBuf> {
    std::env::var_os("KUBIQ_TOUR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// The step-name substrings `KUBIQ_TOUR_ONLY` names. Empty means every step.
fn only() -> Vec<String> {
    std::env::var("KUBIQ_TOUR_ONLY")
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect()
}

/// The window size `KUBIQ_TOUR_SIZE` asks for, as `<w>x<h>` in logical pixels.
fn tour_size() -> Option<(f32, f32)> {
    let v = std::env::var("KUBIQ_TOUR_SIZE").ok()?;
    let (w, h) = v.split_once('x')?;
    Some((w.trim().parse().ok()?, h.trim().parse().ok()?))
}

/// Start the tour on this window, when `KUBIQ_TOUR` asks for one. Called once per window from
/// [`open_window`]; only the first window takes it.
pub(super) fn start(view: WeakEntity<AppState>, window: &mut Window, cx: &mut App) {
    static STARTED: AtomicBool = AtomicBool::new(false);
    let Some(dir) = dir() else { return };
    if STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    if let Err(error) = std::fs::create_dir_all(&dir) {
        tracing::error!("tour: cannot create {}: {error}", dir.display());
        return;
    }
    if let Some((w, h)) = tour_size() {
        window.resize(size(px(w), px(h)));
    }
    window
        .spawn(cx, async move |cx| {
            let started = Instant::now();
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                let ready = view
                    // Not `restored`: a project with nothing stored never sets it. `SETTLE`
                    // absorbs the rest of the load.
                    .update(cx, |s, cx| {
                        s.workbench.prefs_loaded && s.open_project(cx).is_some()
                    })
                    .unwrap_or(false);
                if ready || started.elapsed() > PROJECT_WAIT {
                    break;
                }
            }
            if view.update(cx, |s, cx| prepare(s, cx)).is_err() {
                return;
            }
            let steps = steps();
            let total = steps.len();
            let only = only();
            for (n, Step { name, open }) in steps.into_iter().enumerate() {
                if !only.is_empty() && !only.iter().any(|o| name.contains(o.as_str())) {
                    continue;
                }
                let file = dir.join(format!("{n:02}-{name}.png"));
                let opened = view.update_in(cx, |s, window, cx| {
                    reset(s, window, cx);
                    open(s, window, cx);
                    cx.notify();
                });
                if opened.is_err() {
                    return;
                }
                cx.background_executor().timer(SETTLE).await;
                *TARGET.lock().unwrap() = Some(file);
                SHOT.store(false, Ordering::SeqCst);
                if view
                    .update_in(cx, |s, window, cx| s.shoot_window(window, cx, save))
                    .is_err()
                {
                    return;
                }
                // A capture always answers (`shoot_window` calls `then` exactly once), so the next
                // step never sets `TARGET` while this one is in flight. The deadline only ends a
                // tour that went wrong, rather than mixing up its files.
                let deadline = Instant::now() + Duration::from_secs(60);
                while !SHOT.load(Ordering::SeqCst) {
                    if Instant::now() >= deadline {
                        tracing::error!("tour: no answer for {name}, stopping");
                        return;
                    }
                    cx.background_executor()
                        .timer(Duration::from_millis(50))
                        .await;
                }
                tracing::info!("tour: {}/{total} {name}", n + 1);
            }
            let _ = view.update_in(cx, |s, window, cx| reset(s, window, cx));
            tracing::info!("tour: {total} screens in {}", dir.display());
            if std::env::var_os("KUBIQ_TOUR_QUIT").is_some() {
                let _ = cx.update(|_, cx| cx.quit());
            }
        })
        .detach();
}

/// The capture's answer: the PNG to the step's file.
fn save(_: &mut AppState, png: Option<Vec<u8>>, _: &mut Context<AppState>) {
    let target = TARGET.lock().unwrap().take();
    match (target, png) {
        (Some(path), Some(png)) => {
            if let Err(error) = std::fs::write(&path, png) {
                tracing::error!("tour: cannot write {}: {error}", path.display());
            }
        }
        (Some(path), None) => tracing::warn!("tour: no picture for {}", path.display()),
        _ => {}
    }
    SHOT.store(true, Ordering::SeqCst);
}

/// Every tier on, so every gated screen is offered, and the capture control on.
fn prepare(s: &mut AppState, cx: &mut Context<AppState>) {
    s.workbench.settings.ui.capture_enabled = true;
    if !s.workbench.settings.ui.experimental {
        s.toggle_experimental(cx);
    }
    if !s.workbench.settings.ui.dev_settings {
        s.toggle_dev_settings(cx);
    }
}

/// Back to the plain workbench: no menu, no overlay, no dialog, no tour panel, the IDE mode.
fn reset(s: &mut AppState, window: &mut Window, cx: &mut Context<AppState>) {
    s.close_menu(cx);
    s.close_help_target(cx);
    for _ in 0..12 {
        if s.top_layer().is_none() {
            break;
        }
        s.cancel_dialog(&DialogCancel, window, cx);
    }
    if s.workbench.settings.open {
        s.close_settings(cx);
    }
    if s.workbench.project_settings.is_some() {
        s.close_project_settings(cx);
    }
    s.close_navigator(cx);
    s.close_notifications(cx);
    s.close_all_projects(cx);
    for kind in [
        PanelKind::Search,
        PanelKind::References,
        PanelKind::Logs,
        PanelKind::Help,
        PanelKind::Outline,
    ] {
        s.pending_panels.push(PanelEdit::Close(kind));
    }
    if s.workbench.theme_id != ThemeId::DARK {
        s.set_palette(ThemeId::DARK, cx);
    }
    s.set_rail_mode(RailMode::IDE, cx);
    // After the mode: entering one checks onboarding and can raise a flow.
    s.workbench.onboarding = None;
}

/// A slot id as a file-name part: `kubiq.settings.remote` is `settings-remote`.
fn slug(id: &str) -> String {
    id.trim_start_matches("kubiq.")
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// The tour, in order.
fn steps() -> Vec<Step> {
    let mut steps = vec![
        step("workbench", |_, _, _| {}),
        step("workbench-readme", |s, _, cx| {
            s.select_file("README.md".into(), cx)
        }),
        step("workbench-light", |s, _, cx| {
            s.select_file("README.md".into(), cx);
            s.set_palette(ThemeId::LIGHT, cx);
        }),
    ];

    for spec in crate::ext::rail::modes() {
        let mode = RailMode(spec.id);
        if mode == RailMode::IDE {
            continue;
        }
        steps.push(step(format!("rail-{}", spec.slug), move |s, _, cx| {
            s.show_mode(mode, cx);
            s.set_rail_mode(mode, cx);
        }));
    }
    steps.push(step("rail-control-ai", |s, _, cx| {
        s.set_rail_mode(RailMode::CONTROL, cx);
        s.set_stats_tab(StatsTab::Ai, cx);
    }));

    for spec in crate::ext::settings::app_sections() {
        let id = spec.id;
        steps.push(step(slug(id.0), move |s, _, cx| {
            s.toggle_settings(cx);
            s.set_settings_nav(SettingsSection(id), cx);
        }));
    }

    // The sink's own fixtures are not sections of the live dialog.
    for spec in crate::ext::settings::project_sections()
        .iter()
        .filter(|spec| spec.gate != crate::ext::settings::SectionGate::SinkOnly)
    {
        let id = spec.id;
        steps.push(step(slug(id.0), move |s, _, cx| {
            s.open_edit_project(cx);
            s.set_sink_project_nav(ProjectNav(id), cx);
        }));
    }

    steps.extend([
        step("about", |s, _, cx| s.open_about(cx)),
        step("about-releases", |s, _, cx| {
            s.open_about(cx);
            s.set_about_tab(AboutTab::Releases, cx);
        }),
        step("about-licences", |s, _, cx| {
            s.open_about(cx);
            s.set_about_tab(AboutTab::Licences, cx);
        }),
        step("onboarding-welcome", |s, _, cx| {
            s.open_onboarding(crate::state::onboarding::WELCOME, cx)
        }),
        step("navigator", |s, window, cx| {
            s.open_navigator(&OpenNavigator, window, cx)
        }),
        step("all-projects", |s, window, cx| {
            s.open_all_projects(window, cx)
        }),
        step("notifications", |s, _, _| s.notifications.open = true),
        step("new-agent", |s, window, cx| {
            s.open_new_agent(NewAgentOpen::default(), window, cx)
        }),
        step("new-mission", |s, window, cx| {
            s.open_new_mission(window, cx)
        }),
        step("clone", |s, window, cx| s.open_clone(None, window, cx)),
        step("remote-connect", |s, window, cx| {
            s.open_remote_connect(window, cx)
        }),
        step("remote-hosts", |s, _, cx| s.open_remote_manager(cx)),
        step("drone-modes", |s, _, cx| s.open_drone_modes(cx)),
        step("devtools", |s, window, cx| s.open_devtools(window, cx)),
        step("feedback", |s, window, cx| s.open_feedback(window, cx)),
        step("theme-new", |s, window, cx| s.ask_new_theme(window, cx)),
        step("panel-search", |s, window, cx| s.reveal_search(window, cx)),
        step("panel-logs", |s, window, cx| s.reveal_console(window, cx)),
        step("panel-help", |s, window, cx| s.reveal_help(window, cx)),
        step("panel-outline", |s, window, cx| {
            s.select_file("README.md".into(), cx);
            s.reveal_outline(window, cx);
        }),
        step("menu-project", |s, _, cx| s.open_menu(MenuId::Project, cx)),
        step("menu-overflow", |s, _, cx| {
            s.open_overflow_menu((1200., 40.), cx)
        }),
        step("menu-new-project", |s, _, cx| {
            s.open_new_project_menu((300., 40.), cx)
        }),
        step("menu-new-pane", |s, _, cx| {
            s.open_new_pane_menu((600., 300.), cx)
        }),
        step("menu-run-tool", |s, window, cx| {
            s.open_run_tool_menu((600., 300.), window, cx)
        }),
        step("menu-size", |s, window, cx| s.open_size_menu(window, cx)),
        // Last: nothing in `reset` closes the tab, and a webview in every later picture would be
        // pasted over whatever GPUI drew there.
        step("browser", |s, _, cx| {
            s.open_browser("", false, cx);
        }),
    ]);
    steps
}
