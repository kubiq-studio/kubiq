//! The test explorer and the test results panel (`state::tests`, `app::tests`).
//!
//! **The explorer** is the project's suites as a tree — suite, module, file, test, case — with a
//! status icon on each node, a filter, "only failed", a run on each node and a toolbar for run all,
//! rerun failed, run the ticked nodes and cancel. With no configuration it offers a discovery.
//!
//! **The results panel** draws the selected test: its message, expected against actual, the stack
//! (a frame that names a project file opens it at its line) and the captured output. With no test
//! selected it draws the last run's output.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Context, ElementId, Focusable as _, InteractiveElement, IntoElement,
    ParentElement, Rgba, SharedString, StatefulInteractiveElement, Styled, Window, div, px,
    uniform_list,
};
use gpui_component::input::Input;
use gpui_component::{Icon, IconName, Sizable as _, Size};
use kubiq_proto::tests::{RunTarget, Selector, TestResult};

use crate::app::AppState;
use crate::state::settings::Status;
use crate::state::tests::{Mark, ProjectTests, Row};
use crate::theme::{self, Family, Role};
use crate::ui::eid;
use crate::ui::empty::empty_panel;
use crate::ui::kit::{
    KubiqIcon, StripItem, ToolStrip, banner, check_box, filter_bar, ghost_button, icon_button,
    mono, panel, primary_button, row_height, row_indent, twisty,
};

/// A mark's icon and colour.
pub fn mark_icon(mark: Mark) -> (IconName, Rgba) {
    match mark {
        Mark::Unknown => (IconName::Dash, theme::text_faint()),
        Mark::Skipped => (IconName::Minus, theme::test_skip()),
        Mark::Passed => (IconName::CircleCheck, theme::test_pass()),
        Mark::Running => (IconName::LoaderCircle, theme::test_running()),
        Mark::Failed => (IconName::CircleX, theme::test_fail()),
        Mark::Errored => (IconName::TriangleAlert, theme::test_fail()),
    }
}

/// The explorer tab's dot: a failure, else a run in progress.
pub fn tab_dot(app: &AppState, cx: &App) -> Option<Rgba> {
    let (_, tests) = app.tests_here(cx)?;
    if tests.active().next().is_some() {
        return Some(theme::test_running());
    }
    tests.any_failed().then(theme::test_fail)
}

/// The status bar's counts for the project on screen: passed and failed, when a run reported any.
/// A press opens the explorer.
pub fn status_item(app: &AppState, cx: &mut Context<AppState>) -> Option<AnyElement> {
    let (_, tests) = app.tests_here(cx)?;
    let counts = tests.counts();
    if counts.total() == 0 && tests.active().next().is_none() {
        return None;
    }
    let failed = counts.failed + counts.errored;
    let running = tests.active().next().is_some();
    Some(
        div()
            .id("status-tests")
            .h_full()
            .px_2()
            .flex()
            .items_center()
            .gap_1p5()
            .cursor_pointer()
            .hover(|this| this.bg(theme::hover()))
            .when(running, |this| {
                this.child(
                    Icon::new(IconName::LoaderCircle)
                        .with_size(Size::XSmall)
                        .text_color(theme::test_running()),
                )
            })
            .child(mono(
                format!("\u{2713} {}", counts.passed),
                theme::test_pass(),
            ))
            .child(mono(
                format!("\u{2717} {failed}"),
                if failed == 0 {
                    theme::text_faint()
                } else {
                    theme::test_fail()
                },
            ))
            .when(counts.skipped > 0, |this| {
                this.child(mono(
                    format!("\u{2212} {}", counts.skipped),
                    theme::test_skip(),
                ))
            })
            .tooltip(|window, cx| {
                gpui_component::tooltip::Tooltip::new("Tests: passed, failed, skipped")
                    .build(window, cx)
            })
            .on_click(cx.listener(|this, _, window, cx| this.reveal_tests(window, cx)))
            .into_any_element(),
    )
}

/// The test explorer panel.
pub fn explorer(app: &AppState, window: &mut Window, cx: &mut Context<AppState>) -> AnyElement {
    let Some(project) = app.project(cx) else {
        return panel()
            .child(empty_panel("No project open."))
            .into_any_element();
    };
    app.tests_load(project, false);
    let empty = ProjectTests::default();
    let tests = app.tests.projects.get(&project).unwrap_or(&empty);
    let view = cx.entity();

    let mut root = panel().child(toolbar(tests, cx));

    // The notices, most pressing first.
    if let Some(notice) = &tests.notice {
        root = root.child(banner(
            "tests-notice",
            Status::Error,
            notice,
            Some(Box::new(cx.listener(|this, _, _, cx| {
                if let Some((_, tests)) = this.tests_mut_here(cx) {
                    tests.notice = None;
                }
                cx.notify();
            }))),
        ));
    }
    let config = tests.config.as_ref();
    if let Some(error) = config.and_then(|c| c.error.as_ref()) {
        root = root.child(banner(
            "tests-config-error",
            Status::Error,
            &format!("Test configuration not read: {error}"),
            None,
        ));
    }
    if let Some(view_cfg) = config
        && view_cfg.config.is_some()
        && !view_cfg.trusted
    {
        root = root.child(notice_with_action(
            "tests-untrusted",
            Status::Warning,
            "This machine does not trust the test configuration. A run is refused until you approve it.",
            primary_button(
                "tests-approve",
                Some(IconName::Check),
                "Approve",
                cx.listener(|this, _, _, cx| this.tests_approve(cx)),
            )
            .into_any_element(),
        ));
    }
    if let Some((run, name)) = tests.agent_run() {
        root = root.child(banner(
            "tests-agent-run",
            Status::Pending,
            &format!("{name} runs {}: {}", run.suite, run.command),
            None,
        ));
    }
    if let Some(view_cfg) = config {
        for (suite, reason) in &view_cfg.stale {
            root = root.child(notice_with_action(
                &format!("tests-stale-{suite}"),
                Status::Warning,
                &format!("Suite {suite} is stale: {reason}"),
                ghost_button(
                    ElementId::Name(format!("tests-reconfigure-{suite}").into()),
                    Some(IconName::Bot),
                    "Reconfigure with an agent",
                    cx.listener(|this, _, _, cx| this.open_discovery_form(Some("tests"), cx)),
                )
                .into_any_element(),
            ));
        }
    }

    let suites = tests.suites();
    if suites.is_empty() {
        let loaded = tests.config.is_some();
        let note = match config.map(|c| c.detections.len()) {
            None => "Loading tests\u{2026}".to_string(),
            Some(0) => "No test configuration.".to_string(),
            Some(n) => format!("No test configuration. Detection found {n} suites."),
        };
        return root
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(px(0.))
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .px_3()
                    .child(
                        div()
                            .text_center()
                            .text_size(theme::font(Family::Chrome, Role::Body))
                            .text_color(theme::text_faint())
                            .child(note),
                    )
                    .when(loaded, |this| {
                        this.child(primary_button(
                            "tests-discover",
                            Some(IconName::Bot),
                            "Discover with an agent",
                            cx.listener(|this, _, _, cx| this.open_discovery_form(None, cx)),
                        ))
                    }),
            )
            .into_any_element();
    }

    let focused = app
        .tests_filter
        .read(cx)
        .focus_handle(cx)
        .is_focused(window);
    let only_failed = app.tests.only_failed;
    root = root.child(filter_bar(
        Input::new(&app.tests_filter).appearance(false),
        icon_button(
            "tests-only-failed",
            IconName::TriangleAlert,
            "Show only failed tests",
            only_failed,
            cx.listener(|this, _, _, cx| this.tests_toggle_only_failed(cx)),
        ),
        focused,
    ));

    let needle = app.tests_filter.read(cx).value().trim().to_lowercase();
    let rows = tests.rows(&needle, only_failed);
    if rows.is_empty() {
        return root
            .child(empty_panel(if only_failed {
                "No failed tests."
            } else {
                "No matching tests."
            }))
            .into_any_element();
    }
    let selected = tests.selected.clone();
    let checked = tests.checked.clone();
    let font = f32::from(theme::font(Family::Content, Role::Dense));
    let height = row_height(font);
    let indent = row_indent(font);
    let rows = std::rc::Rc::new(rows);
    let count = rows.len();
    let list = uniform_list("tests-list", count, move |range, window, _cx| {
        range
            .filter_map(|at| {
                let row = rows.get(at)?;
                Some(tree_row(
                    row,
                    at,
                    selected.as_ref() == Some(&row.key),
                    checked.contains(&row.key),
                    height,
                    indent,
                    &view,
                    window,
                ))
            })
            .collect::<Vec<AnyElement>>()
    })
    .flex_1()
    .min_h(px(0.));
    root.child(crate::ui::kit::scroll_area_with(&app.tests_scroll, list))
        .into_any_element()
}

/// The toolbar: run all, rerun failed, run the ticked nodes, cancel, discover.
fn toolbar(tests: &ProjectTests, cx: &mut Context<AppState>) -> AnyElement {
    let active = tests.active().next().is_some();
    let failed = tests.any_failed();
    let ticked = !tests.checked.is_empty();
    let has_suites = !tests.suites().is_empty();
    div()
        .flex()
        .flex_none()
        .items_center()
        .h(px(28.))
        .px_1()
        .gap_0p5()
        .border_b_1()
        .border_color(theme::border())
        // Two `kit::ToolStrip`s: the run controls at the left, discovery at the right. A narrow
        // side panel moves what does not fit into each strip's More panel.
        .child(
            ToolStrip::new("tests-run")
                .gap(2.)
                .item(
                    StripItem::button(
                        "tests-run-all",
                        IconName::Play,
                        "Run all tests",
                        false,
                        cx.listener(|this, _, _, cx| {
                            this.tests_run(None, RunTarget::Selector(Selector::All), cx)
                        }),
                    )
                    .enabled(has_suites),
                )
                .item(
                    StripItem::button(
                        "tests-rerun-failed",
                        IconName::RotateCw,
                        "Rerun failed tests",
                        false,
                        cx.listener(|this, _, _, cx| this.tests_run(None, RunTarget::Failed, cx)),
                    )
                    .enabled(failed),
                )
                .item(
                    StripItem::button(
                        "tests-run-ticked",
                        IconName::Check,
                        "Run the ticked tests",
                        false,
                        cx.listener(|this, _, _, cx| this.tests_run_checked(cx)),
                    )
                    .enabled(ticked),
                )
                .item(
                    StripItem::button(
                        "tests-cancel",
                        KubiqIcon::ActionStop,
                        "Cancel the runs",
                        false,
                        cx.listener(|this, _, _, cx| this.tests_cancel(cx)),
                    )
                    .enabled(active),
                ),
        )
        .child(div().flex_1().min_w(px(0.)))
        .child(
            ToolStrip::new("tests-discover")
                .end()
                .gap(2.)
                .item(StripItem::button(
                    "tests-refresh",
                    IconName::RefreshCw,
                    "Discover the tests again",
                    false,
                    cx.listener(|this, _, _, cx| {
                        if let Some(project) = this.project(cx) {
                            this.tests_send(
                                project,
                                kubiq_proto::tests::TestsRequest::List {
                                    suite: None,
                                    node: None,
                                    discover: true,
                                },
                            );
                        }
                    }),
                ))
                .item(StripItem::button(
                    "tests-discovery",
                    IconName::Bot,
                    "Discover with an agent",
                    false,
                    cx.listener(|this, _, _, cx| this.open_discovery_form(None, cx)),
                )),
        )
        .into_any_element()
}

/// A notice with one action beside its text.
fn notice_with_action(id: &str, kind: Status, text: &str, action: AnyElement) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .flex_none()
        .child(banner(id, kind, text, None))
        .child(div().flex().flex_none().px_3().py_1().child(action))
        .into_any_element()
}

/// One line of the tree.
#[allow(clippy::too_many_arguments)]
fn tree_row(
    row: &Row,
    at: usize,
    selected: bool,
    checked: bool,
    height: f32,
    indent: f32,
    view: &gpui::Entity<AppState>,
    window: &mut Window,
) -> AnyElement {
    let (icon, colour) = mark_icon(row.mark);
    let key = row.key.clone();
    let select = key.clone();
    let fold = key.clone();
    let check = key.clone();
    let run = key.clone();
    let tip: SharedString = format!("{}: {}", row.mark.label(), row.label).into();
    div()
        .id(eid("tests-row", at))
        .group("tests-row")
        .h(px(height))
        .w_full()
        .pr_1()
        .flex()
        .flex_none()
        .items_center()
        .gap_1()
        .cursor_pointer()
        .when(selected, |this| {
            this.bg(theme::accent_soft())
                .border_l_2()
                .border_color(theme::accent())
        })
        .hover(|this| this.bg(theme::hover()))
        .on_click(window.listener_for(view, move |this, _, _, cx| {
            this.tests_select(select.clone(), cx)
        }))
        .child(div().w(px(4.0 + row.depth as f32 * indent)).flex_none())
        .child(if row.has_children {
            twisty(
                eid("tests-fold", at),
                row.open,
                window.listener_for(view, move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.tests_toggle_fold(fold.clone(), cx)
                }),
            )
            .into_any_element()
        } else {
            div().size(px(16.)).flex_none().into_any_element()
        })
        .child(check_box(
            eid("tests-check", at),
            checked,
            window.listener_for(view, move |this, _, _, cx| {
                cx.stop_propagation();
                this.tests_toggle_check(check.clone(), cx)
            }),
        ))
        .child(
            div()
                .id(eid("tests-mark", at))
                .flex_none()
                .child(Icon::new(icon).with_size(Size::XSmall).text_color(colour))
                .tooltip(move |window, cx| {
                    gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
                }),
        )
        .child(
            mono(row.label.clone(), theme::text())
                .text_size(theme::font(Family::Content, Role::Body))
                .flex_1()
                .min_w(px(0.))
                .truncate(),
        )
        .child(
            icon_button(
                eid("tests-run", at),
                IconName::Play,
                "Run",
                false,
                window.listener_for(view, move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.tests_run_node(run.clone(), cx)
                }),
            )
            .invisible()
            .group_hover("tests-row", |this| this.visible()),
        )
        .into_any_element()
}

/// The test results panel.
pub fn results(app: &AppState, _window: &mut Window, cx: &mut Context<AppState>) -> AnyElement {
    let Some(project) = app.project(cx) else {
        return panel()
            .child(empty_panel("No project open."))
            .into_any_element();
    };
    app.tests_load(project, false);
    let Some(tests) = app.tests.projects.get(&project) else {
        return panel()
            .child(empty_panel("No test results."))
            .into_any_element();
    };
    let selected = tests
        .selected
        .as_ref()
        .filter(|(_, id)| !id.is_empty())
        .and_then(|key| tests.results.get(key));
    let body = match selected {
        Some(result) => result_body(result, cx),
        None if !tests.output.is_empty() => text_block("tests-output", &tests.output.join("\n")),
        None if tests.selected.is_some() => {
            empty_panel("No result for this test yet.").into_any_element()
        }
        None => empty_panel("Select a test to see its result.").into_any_element(),
    };
    panel()
        .child(crate::ui::kit::scroll_area(
            div()
                .id("tests-results")
                .flex()
                .flex_col()
                .flex_1()
                .min_h(px(0.))
                .overflow_y_scroll()
                .child(body),
        ))
        .into_any_element()
}

/// One result: a header, the message, expected and actual, the stack, the output.
fn result_body(result: &TestResult, cx: &mut Context<AppState>) -> AnyElement {
    let (icon, colour) = mark_icon(Mark::of(result.status));
    let mut header = div()
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .px_3()
        .py_2()
        .border_l(px(theme::accent_edge()))
        .border_color(colour)
        .child(Icon::new(icon).with_size(Size::Small).text_color(colour))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .text_size(theme::font(Family::Chrome, Role::Body))
                .text_color(theme::text())
                .truncate()
                .child(result.label.clone()),
        );
    if let Some(ms) = result.duration_ms {
        header = header.child(mono(format!("{ms} ms"), theme::text_muted()));
    }
    let mut out = div().flex().flex_col().gap_2().pb_3().child(header);
    if let Some(location) = &result.location {
        let file = location.file.clone();
        let line = location.line.unwrap_or(1);
        let label = match location.line {
            Some(line) => format!("{}:{line}", location.file),
            None => location.file.clone(),
        };
        out = out.child(
            div().px_3().child(
                div()
                    .id("tests-location")
                    .cursor_pointer()
                    .text_color(theme::accent())
                    .text_size(theme::font(Family::Content, Role::Dense))
                    .font_family(theme::MONO_FONT)
                    .hover(|this| this.underline())
                    .child(label)
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.open_test_location(&file, line, cx)),
                    ),
            ),
        );
    }
    if let Some(message) = &result.message {
        out = out.child(section("Message", text_block("tests-message", message)));
    }
    if result.expected.is_some() || result.actual.is_some() {
        let side = |id: &'static str, title: &str, text: &Option<String>| {
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w(px(0.))
                .gap_1()
                .child(caption(title))
                .child(text_block(id, text.as_deref().unwrap_or("")))
        };
        out = out.child(
            div()
                .flex()
                .gap_2()
                .px_3()
                .child(side("tests-expected", "Expected", &result.expected))
                .child(side("tests-actual", "Actual", &result.actual)),
        );
    }
    if let Some(stack) = &result.stack {
        out = out.child(section("Stack", stack_block(stack, cx)));
    }
    if let Some(output) = &result.output {
        out = out.child(section("Output", text_block("tests-captured", output)));
    }
    out.into_any_element()
}

fn caption(title: &str) -> impl IntoElement {
    div()
        .text_size(theme::font(Family::Chrome, Role::Label))
        .text_color(theme::text_muted())
        .child(SharedString::from(title.to_string()))
}

fn section(title: &str, body: AnyElement) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .px_3()
        .child(caption(title))
        .child(body)
        .into_any_element()
}

/// Monospaced text that wraps, on the raised surface.
fn text_block(id: &'static str, text: &str) -> AnyElement {
    div()
        .id(id)
        .px_2()
        .py_1()
        .bg(theme::surface_raised())
        .font_family(theme::MONO_FONT)
        .text_size(theme::font(Family::Content, Role::Dense))
        .text_color(theme::text())
        .whitespace_normal()
        .child(text.to_string())
        .into_any_element()
}

/// The stack, one line per frame. A frame that names a project file opens it at its line.
fn stack_block(stack: &str, cx: &mut Context<AppState>) -> AnyElement {
    let lines = stack.lines().enumerate().map(|(ix, line)| {
        let base = div()
            .id(eid("tests-frame", ix))
            .font_family(theme::MONO_FONT)
            .text_size(theme::font(Family::Content, Role::Dense))
            .whitespace_normal();
        match frame_target(line) {
            Some((file, number)) => base
                .text_color(theme::accent())
                .cursor_pointer()
                .hover(|this| this.underline())
                .child(line.to_string())
                .on_click(
                    cx.listener(move |this, _, _, cx| this.open_test_location(&file, number, cx)),
                )
                .into_any_element(),
            None => base
                .text_color(theme::text())
                .child(line.to_string())
                .into_any_element(),
        }
    });
    div()
        .px_2()
        .py_1()
        .bg(theme::surface_raised())
        .flex()
        .flex_col()
        .children(lines)
        .into_any_element()
}

/// The project file and line one stack frame names: the first `path:line` whose path is relative
/// and has an extension. An absolute path is the machine's, not the project's.
pub fn frame_target(line: &str) -> Option<(String, u32)> {
    line.split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | '[' | ']' | ',' | '"' | '\''))
        .find_map(|token| {
            let mut parts = token.split(':');
            let path = parts.next()?;
            let number: u32 = parts.next()?.parse().ok()?;
            let relative = !path.starts_with('/') && !path.contains('\\') && !path.is_empty();
            let has_ext = path
                .rsplit('/')
                .next()
                .is_some_and(|name| name.contains('.') && !name.starts_with('.'));
            (relative && has_ext && number > 0).then(|| (path.to_string(), number))
        })
}

impl AppState {
    fn tests_mut_here(
        &mut self,
        cx: &App,
    ) -> Option<(kubiq_proto::ids::ProjectId, &mut ProjectTests)> {
        let project = self.project(cx)?;
        Some((project, self.tests.projects.entry(project).or_default()))
    }

    /// Open a project file at a line: a test's location or a stack frame.
    pub fn open_test_location(&mut self, file: &str, line: u32, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let file = file.trim_start_matches("./");
        self.cancel_nav_pending();
        self.navigate(
            crate::state::nav::Destination {
                project,
                view: crate::state::nav::View::Ide {
                    key: crate::state::editor::tab_key(file, crate::state::editor::Subject::File),
                },
                lens: None,
                workspace: None,
                locus: Some(crate::state::nav::Locus::Line { line }),
            },
            cx,
        );
    }
}

#[cfg(test)]
#[allow(clippy::module_inception)] // The file is `tests.rs`; the inner module keeps the test paths stable.
mod tests {
    use super::frame_target;

    #[test]
    fn a_frame_names_its_file_and_line() {
        assert_eq!(
            frame_target("    at tests/a.test.ts:12:5"),
            Some(("tests/a.test.ts".into(), 12))
        );
        assert_eq!(
            frame_target("  File \"src/app.py\", line 3"),
            None,
            "a Python frame names its line apart"
        );
        assert_eq!(frame_target("/usr/lib/x.rs:4"), None);
        assert_eq!(
            frame_target("thread panicked at src/lib.rs:40:9:"),
            Some(("src/lib.rs".into(), 40))
        );
    }
}
