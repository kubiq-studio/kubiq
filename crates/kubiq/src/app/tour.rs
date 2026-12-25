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
use crate::ext::SlotId;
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
            if view.update(cx, prepare).is_err() {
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
            let _ = view.update_in(cx, reset);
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

/// Run `f` after a short wait, for a step whose state needs a frame or a host answer first:
/// `fill_project_form` overwrites the project fields on the next frame, and the host sends a
/// project's sources and connections after the dialog opens. `SETTLE` covers the wait.
fn later(
    window: &mut Window,
    cx: &mut Context<AppState>,
    f: impl FnOnce(&mut AppState, &mut Window, &mut Context<AppState>) + 'static,
) {
    cx.spawn_in(window, async move |this, cx| {
        cx.background_executor()
            .timer(Duration::from_millis(500))
            .await;
        let _ = this.update_in(cx, |s, window, cx| {
            f(s, window, cx);
            cx.notify();
        });
    })
    .detach();
}

/// Open the app settings on a section.
fn app_section(s: &mut AppState, id: SlotId, cx: &mut Context<AppState>) {
    s.toggle_settings(cx);
    s.set_settings_nav(SettingsSection(id), cx);
}

/// Open the project settings on a section.
fn project_section(s: &mut AppState, id: SlotId, cx: &mut Context<AppState>) {
    s.open_edit_project(cx);
    s.set_sink_project_nav(ProjectNav(id), cx);
}

/// Open the example space with this id, in Spaces or in the Space IDE, and then do `then` with its
/// view. A step after it finds the space running.
fn example(
    s: &mut AppState,
    id: &'static str,
    ide: bool,
    window: &mut Window,
    cx: &mut Context<AppState>,
    then: impl FnOnce(&mut AppState, u64, &mut Window, &mut Context<AppState>) + 'static,
) {
    use kubiq_spaces::work::{WorkOp, WorkReply};
    s.set_rail_mode([RailMode::SPACES, RailMode::SPACE_IDE][ide as usize], cx);
    let shell = s.spaces_shell(window, cx);
    let (hub, code) = (s.spaces_hub(window, cx), shell.read(cx).code.clone());
    let project = s.project(cx);
    let app = cx.weak_entity();
    hub.update(cx, |hub, _| {
        hub.ask(project, WorkOp::List, move |answer, window, cx| {
            let Ok(WorkReply::List { spaces }) = answer else {
                return tracing::error!("tour: no list of spaces");
            };
            let Some(space) = spaces.into_iter().find(|s| s.id == id) else {
                return tracing::error!("tour: no space {id}");
            };
            code.update(cx, |code, cx| code.open(space.path, ide, window, cx));
            let front = code.read(cx).hub.read(cx).active;
            let _ = app.update(cx, |s, cx| {
                if let Some(instance) = front {
                    then(s, instance, window, cx);
                }
            });
        })
    });
}

/// The spaces: the card, a space that runs, and the Space IDE around it. In order, because each one
/// uses what the last one started.
fn spaces() -> Vec<Step> {
    use crate::ui::spaces::editor::SourceEditor;
    fn editor(
        s: &AppState,
        instance: u64,
        cx: &mut Context<AppState>,
        f: impl FnOnce(&mut SourceEditor, &mut Context<SourceEditor>),
    ) {
        let code = s.spaces.shell().map(|shell| shell.read(cx).code.clone());
        let editor = code.and_then(|code| code.read(cx).editor(instance).cloned());
        if let Some(editor) = editor {
            editor.update(cx, f);
        }
    }
    vec![
        step("spaces-consent", |s, window, cx| {
            example(
                s,
                "studio.kubiq.docker-live",
                false,
                window,
                cx,
                |_, _, _, _| {},
            );
        }),
        step("spaces-start", |s, window, cx| {
            example(s, "studio.kubiq.kanban", false, window, cx, |_, _, _, _| {});
        }),
        step("spaces-canvas", |s, window, cx| {
            example(s, "studio.kubiq.kanban", false, window, cx, |_, _, _, _| {});
        }),
        step("spaces-forms", |s, window, cx| {
            example(
                s,
                "studio.kubiq.release-form",
                false,
                window,
                cx,
                |_, _, _, _| {},
            );
        }),
        step("space-ide-code", |s, window, cx| {
            example(
                s,
                "studio.kubiq.release-form",
                true,
                window,
                cx,
                |s, id, _, cx| {
                    editor(s, id, cx, |editor, cx| {
                        editor.open("src/main.tsx".into(), cx)
                    });
                },
            );
        }),
        step("space-ide-files", |s, window, cx| {
            example(
                s,
                "studio.kubiq.docker-live",
                true,
                window,
                cx,
                |_, _, _, _| {},
            );
        }),
        step("space-ide-manifest", |s, window, cx| {
            example(
                s,
                "studio.kubiq.docker-live",
                true,
                window,
                cx,
                |s, id, _, cx| {
                    editor(s, id, cx, |editor, cx| {
                        editor.open("space.toml".into(), cx);
                        editor.show_form(true, cx);
                    });
                },
            );
        }),
        step("space-ide-tests-run", |s, window, cx| {
            example(
                s,
                "studio.kubiq.release-form",
                true,
                window,
                cx,
                |s, id, _, cx| {
                    editor(s, id, cx, |editor, cx| editor.run_tests(cx));
                },
            );
        }),
        step("space-ide-tests", |s, window, cx| {
            example(
                s,
                "studio.kubiq.release-form",
                true,
                window,
                cx,
                |_, _, _, _| {},
            );
        }),
    ]
}

/// The steps that open a drill-in, a tab or a prompt, not just a section's first scroll. A step
/// whose record is not in the config root opens the list and draws no page.
fn drill_ins() -> Vec<Step> {
    use crate::ext::ids;
    use crate::state::settings::{ConnectorTab, HarnessTab, ToolEditScope};
    vec![
        step("settings-tools-edit", |s, window, cx| {
            app_section(s, ids::TOOLS, cx);
            later(window, cx, |s, window, cx| {
                let scope = ToolEditScope::System;
                if let Some(tool) = s.tool_list(&scope, cx).first().map(|t| t.id) {
                    s.begin_edit_tool(scope, tool, window, cx);
                }
            });
        }),
        step("project-tools-edit", |s, window, cx| {
            project_section(s, ids::PROJECT_TOOLS, cx);
            later(window, cx, |s, window, cx| {
                let Some(project) = s.project(cx) else { return };
                let scope = ToolEditScope::Project(project);
                if let Some(tool) = s.tool_list(&scope, cx).first().map(|t| t.id) {
                    s.begin_edit_tool(scope, tool, window, cx);
                }
            });
        }),
        step("settings-agent-definitions-edit", |s, window, cx| {
            app_section(s, ids::AGENT_DEFINITIONS, cx);
            later(window, cx, |s, window, cx| {
                let first = s.workbench.settings.definitions.first().cloned();
                s.open_definition_form(first, None, window, cx);
            });
        }),
        step("settings-mcp-servers-edit", |s, window, cx| {
            app_section(s, ids::MCP_SERVERS, cx);
            later(window, cx, |s, window, cx| {
                let first = s.workbench.settings.catalog.global.mcps.first().cloned();
                s.open_mcp_form(None, first, window, cx);
            });
        }),
        step("settings-skills-add", |s, _, cx| {
            app_section(s, ids::SKILLS, cx);
            s.open_skill_browse(None, cx);
        }),
        step("settings-policies-edit", |s, _, cx| {
            app_section(s, ids::POLICIES, cx);
            let first = s.workbench.policy.policies.first().map(|p| p.name.clone());
            if let Some(name) = first {
                s.open_policy_editor(name, cx);
            }
        }),
        step("settings-policies-import", |s, window, cx| {
            app_section(s, ids::POLICIES, cx);
            s.open_policy_import(window, cx);
        }),
        step("settings-connectors-certificates", |s, _, cx| {
            app_section(s, ids::CONNECTORS, cx);
            s.set_connector_tab(ConnectorTab::Certificates, cx);
        }),
        // The list of registrations. The page for a new one is `settings-connectors-apps-new`.
        step("settings-connectors-apps", |s, _, cx| {
            app_section(s, ids::CONNECTORS, cx);
            s.set_connector_tab(ConnectorTab::AppRegistrations, cx);
        }),
        step("settings-connectors-apps-new", |s, window, cx| {
            app_section(s, ids::CONNECTORS, cx);
            s.set_connector_tab(ConnectorTab::AppRegistrations, cx);
            s.open_app_registration(None, window, cx);
        }),
        step("settings-harnesses-registry", |s, _, cx| {
            app_section(s, ids::HARNESSES, cx);
            s.set_harness_tab(HarnessTab::Registry, cx);
        }),
        // After "Check registry": the rows the host classified. Empty where the host has no network.
        step("settings-harnesses-registry-checked", |s, _, cx| {
            app_section(s, ids::HARNESSES, cx);
            s.set_harness_tab(HarnessTab::Registry, cx);
            s.check_acp_registry(cx);
        }),
        step("settings-harnesses-add", |s, window, cx| {
            app_section(s, ids::HARNESSES, cx);
            s.open_harness_add(window, cx);
        }),
        step("settings-harnesses-edit", |s, window, cx| {
            app_section(s, ids::HARNESSES, cx);
            if let Some((index, account)) = s.workbench.harness_entries().into_iter().next() {
                let agent_type = s.workbench.agent_types[index].id.clone();
                s.open_harness_entry(agent_type, account, window, cx);
            }
        }),
        step("settings-assist-provider", |s, window, cx| {
            app_section(s, ids::ASSIST, cx);
            let first = s
                .workbench
                .settings
                .ai_providers
                .first()
                .map(|p| p.provider.id);
            s.open_ai_provider(first, window, cx);
        }),
        step("settings-remote-ssh-edit", |s, window, cx| {
            app_section(s, ids::REMOTE, cx);
            let first = s.workbench.settings.host.ssh_profiles.first().map(|p| p.id);
            s.open_ssh_form(first, window, cx);
        }),
        step("settings-nav-bottom", |s, _, cx| {
            if let Some(spec) = crate::ext::settings::app_sections().last() {
                app_section(s, spec.id, cx);
            }
        }),
        step("settings-delete-confirm", |s, _, cx| {
            app_section(s, ids::ISOLATION, cx);
            let first = s.workbench.settings.host.extra_grants.first();
            if let Some(path) = first.map(|grant| grant.path.clone()) {
                s.ask_row_delete(format!("app-settings-grant-drop:{path}"), cx);
            }
        }),
        step("project-general-dirty", |s, window, cx| {
            project_section(s, ids::PROJECT_GENERAL, cx);
            later(window, cx, |s, window, cx| {
                s.rename_input.update(cx, |input, cx| {
                    input.set_value("Renamed project", window, cx)
                });
                s.leave_project_settings(ProjectLeave::Close, window, cx);
            });
        }),
        step("project-kb-edit", |s, window, cx| {
            project_section(s, ids::PROJECT_KB, cx);
            later(window, cx, |s, window, cx| {
                let first = s
                    .kb(cx)
                    .and_then(|kb| kb.sources.first())
                    .map(|view| view.status.source.id);
                if let Some(source) = first {
                    s.open_kb_source_edit(source, window, cx);
                }
            });
        }),
        step("project-db-edit", |s, window, cx| {
            project_section(s, ids::PROJECT_DB, cx);
            later(window, cx, |s, window, cx| {
                let first = s
                    .db(cx)
                    .and_then(|db| db.connections.first())
                    .map(|conn| conn.id);
                s.open_db_conn_form(first, window, cx);
            });
        }),
        step("project-providers-page", |s, _, cx| {
            project_section(s, ids::PROJECT_PROVIDERS, cx);
            if let Some(id) = s.providers.rows.first().map(|row| row.binding.id) {
                s.open_provider(id, cx);
            }
        }),
        step("project-create-tools", |s, _, cx| {
            let path = std::env::temp_dir().to_string_lossy().into_owned();
            s.open_create_project(path, cx);
            s.set_sink_project_nav(ProjectNav(ids::PROJECT_TOOLS), cx);
        }),
    ]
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
    steps.push(step("rail-control-tokens", |s, _, cx| {
        s.set_rail_mode(RailMode::CONTROL, cx);
        s.set_stats_tab(StatsTab::Tokens, cx);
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

    steps.extend(drill_ins());
    steps.extend(spaces());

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
