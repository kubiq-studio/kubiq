//! Workspaces on screen (D254): the workspace menu, its triggers, the New and
//! Remove dialogs, and the Git screen's hand-off row.
//!
//! **One menu.** The explorer header's dropdown, the status bar's branch item and the titlebar's
//! project menu all open the same list, drawn here at the window root: the main workspace first,
//! then the linked ones, then git's unopened worktrees under *Not opened*, then New workspace… and
//! Prune. Picking a row points the window at that workspace. Merge-back is a hand-off row, never a
//! tool.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    Anchor, AnyElement, ClickEvent, Context, Focusable, InteractiveElement, IntoElement,
    MouseButton, ParentElement, StatefulInteractiveElement, Styled, Window, anchored, deferred,
    div, point, px,
};
use gpui_component::input::Input;
use gpui_component::{Icon, IconName, Sizable as _, Size};
use kubiq_proto::ids::ProjectId;
use kubiq_proto::workspace::{WorkspaceBinding, WorkspaceOrigin, WorkspaceRefusal, WorkspaceRow};

use crate::app::AppState;
use crate::state::workspace::{BranchMode, branch_label, handoff_line};
use crate::state::{Layer, MenuId};
use crate::theme::{self, Family, Role};
use crate::ui::kit::menu::MENU_LAYER;
use crate::ui::kit::{
    KubiqIcon, Picker, PickerStyle, RowAction, check_label, choice_pill, field, ghost_button,
    label_block, loading, modal, modal_note, mono, primary_button, row_action, section_label,
};
use crate::ui::{eid, handler, indexed};

/// The narrowest the menu draws.
const MENU_WIDTH: f32 = 280.0;
/// One menu row's height, the dropdown's own.
const ROW_HEIGHT: f32 = 28.0;

/// The workspace mark every workspace control wears: a box holding the branch mark.
pub fn branch_mark(colour: gpui::Rgba) -> Icon {
    Icon::new(KubiqIcon::Workspace)
        .with_size(Size::XSmall)
        .text_color(colour)
}

/// The branch the root on screen has checked out, as git last said. `None` outside a repository.
pub fn shown_branch(app: &AppState, cx: &gpui::App) -> Option<String> {
    let open = app.open_project(cx)?;
    open.git
        .as_ref()
        .map(|git| crate::state::git::head_label(&git.head))
}

// ── triggers ────────────────────────────────────────────────────────

/// The explorer header's label, as the workspace dropdown: the branch mark, the branch, and a
/// chevron. `None` for a folder that is not a git repository, which keeps the `EXPLORER` label.
pub fn explorer_trigger(app: &AppState, cx: &mut Context<AppState>) -> Option<AnyElement> {
    let project = app.project(cx)?;
    let branch = shown_branch(app, cx)?;
    let open = app.workbench.open_menu == Some(MenuId::Workspace);
    Some(
        div()
            .id("explorer-workspace")
            .h(px(26.))
            .px_1()
            .ml(px(-4.))
            .flex()
            .min_w(px(0.))
            .items_center()
            .gap_1()
            .cursor_pointer()
            .when(open, |this| this.bg(theme::hover()))
            .hover(|this| this.bg(theme::hover()))
            .child(branch_mark(theme::text_muted()))
            .child(
                div()
                    .min_w(px(0.))
                    .truncate()
                    .text_size(theme::font(Family::Chrome, Role::Label))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme::text_muted())
                    .child(branch.clone()),
            )
            .child(
                Icon::new(IconName::ChevronDown)
                    .with_size(Size::XSmall)
                    .text_color(theme::text_faint()),
            )
            .tooltip(move |window, cx| {
                gpui_component::tooltip::Tooltip::new(format!("Workspace: {branch}"))
                    .build(window, cx)
            })
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                let at = event.position();
                this.open_workspace_menu(
                    project,
                    (f32::from(at.x) - 12., f32::from(at.y) + 20.),
                    false,
                    cx,
                );
            }))
            .into_any_element(),
    )
}

/// The refresh beside the explorer's workspace selector. `None` where the selector is `None`.
/// It reads the busy state from the Git screen's own `Refreshing` word.
pub fn explorer_refresh(app: &AppState, cx: &mut Context<AppState>) -> Option<AnyElement> {
    shown_branch(app, cx)?;
    let busy = app
        .open_project(cx)
        .is_some_and(|open| open.git_view.pending == Some(crate::state::git::GitPending::Refresh));
    Some(
        crate::ui::kit::icon_button(
            "explorer-workspace-refresh",
            IconName::RefreshCw,
            "Refresh workspaces and git status",
            busy,
            cx.listener(|this, _, _, cx| this.refresh_workspaces(cx)),
        )
        .into_any_element(),
    )
}

/// The status bar's branch item made a trigger: a click opens the workspace menu upward. On a
/// linked workspace it wears the branch mark.
pub fn status_trigger(
    app: &AppState,
    readout: AnyElement,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let Some(project) = app.project(cx) else {
        return readout;
    };
    let linked = app.is_workspace(project, cx);
    div()
        .id("status-workspace")
        .flex()
        .items_center()
        .gap_1()
        .cursor_pointer()
        .children(linked.then(|| branch_mark(theme::accent())))
        .child(readout)
        .tooltip(|window, cx| {
            gpui_component::tooltip::Tooltip::new("Switch workspace").build(window, cx)
        })
        .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
            let at = event.position();
            this.open_workspace_menu(project, (f32::from(at.x), f32::from(at.y) - 10.), true, cx);
        }))
        .into_any_element()
}

// ── the menu ────────────────────────────────────────────────────────

/// What a bound workspace was made for, read from the project's work: the task's title.
fn binding_text(
    app: &AppState,
    binding: Option<WorkspaceBinding>,
    cx: &gpui::App,
) -> Option<String> {
    let (kind, task) = match binding? {
        WorkspaceBinding::Mission(task) => ("mission", task),
        WorkspaceBinding::Task(task) => ("task", task),
    };
    Some(
        app.work(cx)
            .and_then(|work| work.task(task))
            .map(|record| record.title.clone())
            .unwrap_or_else(|| kind.to_string()),
    )
}

/// One row of the menu: a mark, a label, a faint detail, and trailing actions.
#[allow(clippy::too_many_arguments)]
fn menu_row(
    id: gpui::ElementId,
    current: bool,
    mark: Option<Icon>,
    label: String,
    detail: Option<String>,
    trailing: Vec<AnyElement>,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let mut row = div()
        .id(id)
        .h(px(ROW_HEIGHT))
        .px_2()
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .text_size(theme::font(Family::Chrome, Role::Body))
        .text_color(if !enabled {
            theme::text_faint()
        } else if current {
            theme::text()
        } else {
            theme::text_muted()
        })
        .child(
            div()
                .w(px(12.))
                .flex()
                .flex_none()
                .justify_center()
                .child(if current {
                    Icon::new(IconName::Check)
                        .with_size(Size::XSmall)
                        .text_color(theme::accent())
                        .into_any_element()
                } else {
                    div().into_any_element()
                }),
        )
        .children(mark)
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .flex()
                .gap_2()
                .overflow_hidden()
                .child(div().flex_none().whitespace_nowrap().child(label))
                .children(detail.map(|detail| {
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .truncate()
                        .text_color(theme::text_faint())
                        .child(detail)
                })),
        )
        .children(trailing);
    if enabled {
        row = row
            .cursor_pointer()
            .hover(|this| this.bg(theme::hover()).text_color(theme::text()))
            .on_click(on_click);
    }
    row.into_any_element()
}

fn separator(id: &'static str) -> AnyElement {
    div()
        .id(id)
        .my_1()
        .h(px(1.))
        .flex_none()
        .bg(theme::border())
        .into_any_element()
}

/// The rows of the menu for one project, in D254's order.
fn menu_rows(
    app: &AppState,
    project: ProjectId,
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> Vec<AnyElement> {
    let _ = window;
    let view = cx.entity();
    let shown = app.project(cx);
    let Some(rows) = app
        .workspace_rows(project, cx)
        .map(<[WorkspaceRow]>::to_vec)
    else {
        return vec![
            loading("workspace-menu-loading", Some("Loading workspaces\u{2026}"))
                .h(px(ROW_HEIGHT))
                .px_2()
                .into_any_element(),
        ];
    };

    let mut out = Vec::new();
    for row in rows.iter().filter(|row| row.main) {
        let root = row.id.unwrap_or(project);
        out.push(menu_row(
            eid("workspace-row", root),
            shown == Some(root),
            Some(branch_mark(theme::text_muted())),
            branch_label(row),
            Some("main workspace".to_string()),
            Vec::new(),
            true,
            cx.listener(move |this, _, _, cx| this.switch_workspace(root, cx)),
        ));
    }
    for row in rows.iter().filter(|row| !row.main && row.id.is_some()) {
        let Some(root) = row.id else { continue };
        let detail = binding_text(app, row.binding, cx)
            .or_else(|| (row.origin == WorkspaceOrigin::Adopted).then(|| "adopted".to_string()));
        let detail = match (row.missing, detail) {
            (true, _) => Some("folder missing".to_string()),
            (false, detail) => detail,
        };
        let trailing = vec![
            row_action(
                eid("workspace-forget", root),
                RowAction::Forget,
                cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.forget_workspace(project, root, cx)
                }),
            )
            .tip("Forget: drop the record, keep the folder and the branch")
            .into_any_element(),
            row_action(
                eid("workspace-remove", root),
                RowAction::Delete,
                cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.open_remove_workspace(project, root, cx)
                }),
            )
            .tip("Remove\u{2026}")
            .into_any_element(),
        ];
        out.push(menu_row(
            eid("workspace-row", root),
            shown == Some(root),
            Some(branch_mark(if row.missing {
                theme::warning()
            } else {
                theme::text_muted()
            })),
            branch_label(row),
            detail,
            trailing,
            !row.missing,
            cx.listener(move |this, _, _, cx| this.switch_workspace(root, cx)),
        ));
    }

    let unopened: Vec<&WorkspaceRow> = rows
        .iter()
        .filter(|row| !row.main && row.id.is_none())
        .collect();
    if !unopened.is_empty() {
        out.push(
            div()
                .px_2()
                .pt_2()
                .pb_1()
                .child(section_label("Not opened"))
                .into_any_element(),
        );
        for (index, row) in unopened.into_iter().enumerate() {
            let path = row.path.clone();
            out.push(menu_row(
                eid("workspace-unopened", index),
                false,
                Some(branch_mark(theme::text_faint())),
                branch_label(row),
                Some(crate::ui::project_menu::path_tail(&row.path)),
                Vec::new(),
                !row.prunable,
                cx.listener(move |this, _, _, cx| this.adopt_workspace(project, path.clone(), cx)),
            ));
        }
    }

    out.push(separator("workspace-menu-sep"));
    out.push(menu_row(
        "workspace-new".into(),
        false,
        Some(
            Icon::new(IconName::Plus)
                .with_size(Size::XSmall)
                .text_color(theme::text_muted()),
        ),
        "New workspace\u{2026}".to_string(),
        None,
        Vec::new(),
        true,
        {
            let view = view.clone();
            move |_, window, cx| {
                view.update(cx, |this, cx| this.open_new_workspace(project, window, cx));
            }
        },
    ));
    let prunable = rows.iter().any(|row| row.prunable);
    out.push(menu_row(
        "workspace-prune".into(),
        false,
        Some(
            Icon::new(IconName::Delete)
                .with_size(Size::XSmall)
                .text_color(theme::text_faint()),
        ),
        "Prune".to_string(),
        Some(match prunable {
            true => "worktrees whose folders are gone".to_string(),
            false => "nothing to prune".to_string(),
        }),
        Vec::new(),
        prunable,
        cx.listener(move |this, _, _, cx| this.prune_workspaces(project, cx)),
    ));
    out
}

/// The workspace menu, painted at the window root while it is open.
pub fn menu_overlay(app: &AppState, window: &mut Window, cx: &mut Context<AppState>) -> AnyElement {
    let Some(menu) = app.workbench.workspace_menu else {
        return div().into_any_element();
    };
    if app.workbench.open_menu != Some(MenuId::Workspace) {
        return div().into_any_element();
    }
    let rows = menu_rows(app, menu.project, window, cx);
    let panel = div()
        .id("workspace-menu")
        .min_w(px(MENU_WIDTH))
        .max_w(px(MENU_WIDTH * 1.5))
        .p_1()
        .flex()
        .flex_col()
        .bg(theme::surface_raised())
        .border_l(px(theme::accent_edge()))
        .border_color(theme::accent())
        .shadow_lg()
        .occlude()
        .debug_selector(|| "workspace-menu".into())
        .children(rows)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_menu(cx)));
    deferred(
        anchored()
            .position(point(px(menu.at.0), px(menu.at.1)))
            .anchor(match menu.up {
                true => Anchor::BottomLeft,
                false => Anchor::TopLeft,
            })
            .snap_to_window_with_margin(px(8.))
            .child(panel),
    )
    .priority(MENU_LAYER)
    .into_any_element()
}

/// The titlebar project menu's rows for one project: its workspaces, under the project's row.
/// Empty while the project has no linked workspace.
pub fn project_menu_rows(
    app: &AppState,
    project: ProjectId,
    cx: &mut Context<AppState>,
) -> Vec<AnyElement> {
    let Some(rows) = app.workspace_rows(project, cx) else {
        return Vec::new();
    };
    if !rows.iter().any(|row| !row.main && row.id.is_some()) {
        return Vec::new();
    }
    let owner = app.project_of(project, cx);
    let shown = app.project(cx);
    rows.iter()
        .filter(|row| row.main || row.id.is_some())
        .map(|row| {
            let root = row.id.unwrap_or(owner);
            let current = shown == Some(root);
            div()
                .id(eid("project-workspace", root))
                .h(px(26.))
                .pl(px(26.))
                .pr_2()
                .flex()
                .flex_none()
                .items_center()
                .gap_2()
                .cursor_pointer()
                .hover(|this| this.bg(theme::hover()))
                .child(branch_mark(if current {
                    theme::accent()
                } else {
                    theme::text_faint()
                }))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .truncate()
                        .text_size(theme::font(Family::Chrome, Role::Label))
                        .text_color(if current {
                            theme::text()
                        } else {
                            theme::text_muted()
                        })
                        .child(branch_label(row)),
                )
                .on_click(cx.listener(move |this, _, _, cx| this.switch_workspace(root, cx)))
                .into_any_element()
        })
        .collect()
}

// ── the hand-off row ────────────────────────────────────────────────

/// The Git screen's hand-off row on a linked workspace: where the branch stands against its base,
/// with **Copy branch name** and **Open in main**. Merge-back is surfaced, never performed.
pub fn handoff_row(app: &AppState, cx: &mut Context<AppState>) -> Option<AnyElement> {
    let row = app.shown_workspace_row(cx)?.clone();
    let pr = app.workspace_pr_url(&row, cx);
    Some(handoff("workspace", &row, pr, false, cx))
}

/// The hand-off row for one workspace (§3), shared by the Git screen, the mission panel and the
/// task detail. `id` prefixes the element ids. `pr` is the page that opens a pull request for the
/// branch, from [`AppState::workspace_pr_url`]. `stacked` puts the actions on a line of their own
/// under the branch line, for a narrow panel.
pub fn handoff(
    id: &str,
    row: &WorkspaceRow,
    pr: Option<String>,
    stacked: bool,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let warn = row.kubiq_changed;
    let element = |part: &str| gpui::ElementId::Name(format!("{id}-{part}").into());
    let (inline, below) = match stacked {
        false => (Some(handoff_actions(id, row, pr, cx)), None),
        true => (None, Some(handoff_actions(id, row, pr, cx))),
    };
    let line = div()
        .flex_1()
        .min_w(px(0.))
        .truncate()
        .child(mono(handoff_line(row), theme::text()));
    div()
        .id(element("handoff"))
        .flex()
        .flex_col()
        .flex_none()
        .bg(theme::surface())
        .border_b_1()
        .border_color(theme::border())
        .child(
            div()
                .flex()
                .flex_col()
                .border_l(px(theme::accent_edge()))
                .border_color(theme::accent())
                .child(
                    div()
                        .h(px(34.))
                        .pr_2()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().w(px(8.)).flex_none())
                        .child(branch_mark(theme::accent()))
                        .child(line)
                        .children(inline),
                )
                .children(below.map(|actions| div().pl(px(12.)).pb_1().child(actions))),
        )
        .children(warn.then(|| {
            div()
                .min_h(px(26.))
                .py_1()
                .pl_3()
                .pr_2()
                .flex()
                .items_center()
                .gap_2()
                .bg(theme::warning_soft())
                .border_l(px(theme::accent_edge()))
                .border_color(theme::warning())
                .text_size(theme::font(Family::Chrome, Role::Label))
                .text_color(theme::text())
                .child(
                    Icon::new(IconName::TriangleAlert)
                        .with_size(Size::XSmall)
                        .text_color(theme::warning()),
                )
                .child(div().flex_1().min_w(px(0.)).child(
                    "This branch changed files under .kubiq/. A merge changes the project's \
                         tasks, definitions or sources.",
                ))
        }))
        .into_any_element()
}

/// The hand-off row's actions: **Push** and **Copy branch name** (a branch only), **Open pull
/// request** (a remote with a page only) and **Open in main**.
fn handoff_actions(
    id: &str,
    row: &WorkspaceRow,
    pr: Option<String>,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let element = |part: &str| gpui::ElementId::Name(format!("{id}-{part}").into());
    let branch = row.branch.clone();
    let push = row.id.filter(|_| branch.is_some() && !row.main);
    div()
        .flex()
        .flex_wrap()
        .flex_none()
        .items_center()
        .gap_1()
        .children(push.map(|root| {
            ghost_button(
                element("push"),
                Some(IconName::ArrowUp),
                "Push",
                cx.listener(move |this, _, _, cx| this.push_workspace(root, cx)),
            )
        }))
        .children(pr.map(|url| {
            ghost_button(
                element("open-pr"),
                Some(IconName::ExternalLink),
                "Open pull request",
                move |_, _, cx| cx.open_url(&url),
            )
        }))
        .children(branch.map(|branch| {
            ghost_button(
                element("copy-branch"),
                Some(IconName::Copy),
                "Copy branch name",
                cx.listener(move |this, _, _, cx| this.copy_branch_name(branch.clone(), cx)),
            )
        }))
        .child(ghost_button(
            element("open-main"),
            Some(IconName::ArrowLeft),
            "Open in main",
            cx.listener(|this, _, _, cx| this.open_main_workspace_git(cx)),
        ))
        .into_any_element()
}

// ── the dialogs ─────────────────────────────────────────────────────

/// An inline refusal: the host's sentence on the danger edge.
fn refusal_banner(error: &WorkspaceRefusal) -> gpui::Div {
    div()
        .px_2()
        .py_2()
        .flex()
        .flex_col()
        .flex_none()
        .gap_2()
        .bg(theme::danger_soft())
        .border_l(px(theme::accent_edge()))
        .border_color(theme::danger())
        .text_size(theme::font(Family::Chrome, Role::Label))
        .text_color(theme::text())
        .child(error.to_string())
}

/// A one-line text field in the modal's form shape.
fn text_field(
    input: &gpui::Entity<gpui_component::input::InputState>,
    window: &Window,
    cx: &gpui::App,
) -> AnyElement {
    let focused = input.read(cx).focus_handle(cx).is_focused(window);
    field(theme::border(), focused)
        .h(px(28.))
        .px_2()
        .child(Input::new(input).appearance(false))
        .into_any_element()
}

fn form_part(label: &str, note: &str, control: AnyElement) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .flex_none()
        .gap_2()
        .child(label_block(label, note))
        .child(control)
        .into_any_element()
}

/// The New workspace dialog (D251).
pub fn new_dialog(app: &AppState, window: &mut Window, cx: &mut Context<AppState>) -> AnyElement {
    let Some(form) = app.workbench.new_workspace.clone() else {
        return div().into_any_element();
    };
    let view = cx.entity();
    let repo = crate::state::WindowRegistry::read(cx)
        .project(form.project)
        .and_then(|p| {
            p.record
                .path
                .trim_end_matches(['/', '\\'])
                .rsplit(['/', '\\'])
                .next()
                .map(str::to_string)
        })
        .unwrap_or_default();

    let modes = div()
        .flex()
        .flex_none()
        .gap_2()
        .children(BranchMode::all().into_iter().map(|mode| {
            choice_pill(
                eid("workspace-mode", mode.label()),
                mode.label(),
                form.mode == mode,
                cx.listener(move |this, _, _, cx| this.set_new_workspace_mode(mode, cx)),
            )
            .into_any_element()
        }));

    let branches = app.local_branches(cx);
    let fields: Vec<AnyElement> = match form.mode {
        BranchMode::New => vec![
            form_part(
                "Name",
                "The new branch. The folder takes its name.",
                text_field(&app.workspace_name_input, window, cx),
            ),
            form_part(
                "Base",
                "The branch or commit the new branch starts at.",
                text_field(&app.workspace_base_input, window, cx),
            ),
        ],
        BranchMode::Existing if !branches.is_empty() => {
            let picked = branches.clone();
            let at = form
                .existing
                .as_ref()
                .and_then(|name| branches.iter().position(|b| b == name));
            let mut picker = Picker::new(
                "workspace-branch",
                form.existing
                    .clone()
                    .unwrap_or_else(|| "Choose a branch".to_string()),
            )
            .above_modal()
            .style(PickerStyle::Field)
            .items(branches.clone())
            .open(app.workbench.open_menu == Some(MenuId::WorkspaceBranch))
            .on_toggle(handler(&view, |this, _, cx| {
                this.open_menu(MenuId::WorkspaceBranch, cx)
            }))
            .on_pick(indexed(&view, move |this, index, _, cx| {
                if let Some(name) = picked.get(index).cloned() {
                    this.pick_new_workspace_branch(name, cx);
                }
            }))
            .on_dismiss(handler(&view, |this, _, cx| this.close_menu(cx)));
            if let Some(at) = at {
                picker = picker.selected(at);
            }
            vec![form_part(
                "Branch",
                "A local branch that no other workspace has checked out.",
                picker.into_any_element(),
            )]
        }
        BranchMode::Existing => vec![form_part(
            "Branch",
            "A local branch that no other workspace has checked out.",
            text_field(&app.workspace_name_input, window, cx),
        )],
        BranchMode::Detached => vec![form_part(
            "At",
            "A branch or a commit. The workspace has no branch of its own.",
            text_field(&app.workspace_name_input, window, cx),
        )],
    };

    let error = form.error.as_ref().map(|error| {
        let mut banner = refusal_banner(error);
        if let WorkspaceRefusal::CheckedOutIn { id, .. } = error {
            banner = banner.child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(primary_button(
                        "workspace-fix-new",
                        None,
                        "New branch from its tip",
                        cx.listener(|this, _, window, cx| this.new_workspace_from_tip(window, cx)),
                    ))
                    .child(ghost_button(
                        "workspace-fix-detached",
                        None,
                        "Detached at its tip",
                        cx.listener(|this, _, window, cx| {
                            this.new_workspace_detached_at_tip(window, cx)
                        }),
                    ))
                    .children(id.map(|_| {
                        ghost_button(
                            "workspace-fix-switch",
                            None,
                            "Switch to it",
                            cx.listener(|this, _, _, cx| this.new_workspace_switch_to_holder(cx)),
                        )
                    })),
            );
        }
        banner
    });

    let body = div()
        .flex()
        .flex_col()
        .gap_3()
        .pt_3()
        .children(error)
        .child(form_part(
            "Checkout",
            "What the workspace checks out.",
            modes.into_any_element(),
        ))
        .children(fields)
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(modal_note(&format!(
                    "Location: beside the repository, in {repo}.worktrees/."
                )))
                .child(
                    div()
                        .text_size(theme::font(Family::Chrome, Role::Label))
                        .text_color(theme::text_faint())
                        .child("Git checkout hooks and submodules are not run."),
                ),
        )
        .into_any_element();

    let ready = app.new_workspace_spec(cx).is_some() && !form.busy;
    let create = primary_button(
        "workspace-create",
        None,
        if form.busy {
            "Creating\u{2026}"
        } else {
            "Create"
        },
        cx.listener(|this, _, _, cx| this.create_workspace(cx)),
    );
    let footer = div()
        .flex()
        .items_center()
        .gap_2()
        .children((!app.trackers().is_empty()).then(|| {
            ghost_button(
                "workspace-from-item",
                Some(IconName::Search),
                "From a work item\u{2026}",
                cx.listener(|this, _, window, cx| {
                    this.browse_items(
                        crate::state::items_dialogs::BrowseFor::Work(
                            kubiq_proto::providers::Way::Live,
                        ),
                        window,
                        cx,
                    )
                }),
            )
        }))
        .child(ghost_button(
            "workspace-create-cancel",
            None,
            "Cancel",
            cx.listener(|this, _, _, cx| this.close_new_workspace(cx)),
        ))
        .child(match ready {
            true => create,
            false => create.opacity(0.5),
        })
        .into_any_element();

    modal(
        "workspace-new-modal",
        theme::accent(),
        "New workspace",
        body,
        footer,
        crate::ui::dismiss(&view, Layer::Workspace, |this, _, cx| {
            this.close_new_workspace(cx)
        }),
        window,
    )
}

/// The Remove workspace dialog (D251).
pub fn remove_dialog(
    app: &AppState,
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let Some(form) = app.workbench.remove_workspace.clone() else {
        return div().into_any_element();
    };
    let view = cx.entity();
    let row = app
        .workspace_rows(form.project, cx)
        .and_then(|rows| rows.iter().find(|row| row.id == Some(form.workspace)))
        .cloned()
        .unwrap_or_default();
    let base = row.base.clone().unwrap_or_else(|| "its base".to_string());
    let line = |text: String, colour| {
        div()
            .text_size(theme::font(Family::Chrome, Role::Body))
            .text_color(colour)
            .child(text)
            .into_any_element()
    };

    let mut facts = vec![
        line(format!("Branch: {}", branch_label(&row)), theme::text()),
        line(
            match row.changes {
                Some(0) => "No uncommitted changes.".to_string(),
                Some(1) => "1 uncommitted change.".to_string(),
                Some(n) => format!("{n} uncommitted changes."),
                None => "Uncommitted changes: not counted.".to_string(),
            },
            match row.changes {
                Some(0) => theme::text_muted(),
                _ => theme::warning(),
            },
        ),
    ];
    if let Some((ahead, behind)) = row.ahead_behind {
        facts.push(line(
            format!("{ahead} ahead, {behind} behind {base}."),
            theme::text_muted(),
        ));
    }
    if row.origin == WorkspaceOrigin::Adopted {
        facts.push(line(
            "Kubiq did not create this worktree. It was adopted from git.".to_string(),
            theme::warning(),
        ));
    }

    let branch_known = row.branch.is_some();
    let checks = div()
        .flex()
        .flex_col()
        .gap_2()
        .child(check_label(
            "workspace-remove-branch",
            format!("Delete branch if merged into {base}"),
            form.delete_branch,
            branch_known,
            cx.listener(|this, _, _, cx| this.toggle_remove_delete_branch(cx)),
        ))
        .children((branch_known && !row.merged).then(|| {
            check_label(
                "workspace-remove-force",
                "Delete even if not merged",
                form.force,
                form.delete_branch,
                cx.listener(|this, _, _, cx| this.toggle_remove_force(cx)),
            )
        }));

    let error = form.error.as_ref().map(|error| {
        let mut banner = refusal_banner(error);
        if let WorkspaceRefusal::Uncommitted(_) = error {
            banner = banner.child(div().flex().child(ghost_button(
                "workspace-remove-discard",
                Some(IconName::Delete),
                "Discard changes and remove",
                cx.listener(|this, _, _, cx| this.remove_workspace(true, cx)),
            )));
        }
        banner
    });

    let body = div()
        .flex()
        .flex_col()
        .gap_3()
        .pt_3()
        .children(error)
        .child(modal_note(
            "Remove deletes the worktree folder and the record. The main workspace is not touched.",
        ))
        .child(div().flex().flex_col().gap_1().children(facts))
        .child(checks)
        .into_any_element();

    let remove = primary_button(
        "workspace-remove-confirm",
        None,
        if form.busy {
            "Removing\u{2026}"
        } else {
            "Remove"
        },
        cx.listener(|this, _, _, cx| this.remove_workspace(false, cx)),
    );
    let footer = div()
        .flex()
        .items_center()
        .gap_2()
        .child(ghost_button(
            "workspace-remove-cancel",
            None,
            "Cancel",
            cx.listener(|this, _, _, cx| this.close_remove_workspace(cx)),
        ))
        .child(match form.busy {
            true => remove.opacity(0.5),
            false => remove,
        })
        .into_any_element();

    modal(
        "workspace-remove-modal",
        theme::danger(),
        "Remove workspace",
        body,
        footer,
        crate::ui::dismiss(&view, Layer::Workspace, |this, _, cx| {
            this.close_remove_workspace(cx)
        }),
        window,
    )
}
