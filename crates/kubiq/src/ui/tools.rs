//! The runnable-tools panels: the machine-wide list in application settings, and one project's
//! own list in its settings. One panel twice, because the rows and the editor are the same and
//! only the list behind them differs — which list is the [`ToolEditScope`] the editor carries.
//!
//! The list is a section page: the bar carries the count and Add, and a row's Edit drills into
//! the editor page, which draws in place of the list.
//!
//! [`ToolEditScope`]: crate::state::settings::ToolEditScope

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Context, ElementId, Focusable as _, IntoElement, ParentElement, Styled, Window,
    div, px,
};
use gpui_component::IconName;
use gpui_component::input::Textarea;

use kubiq_proto::tools::{TOOL_PLATFORMS, ToolDef, parse_env};

use crate::app::AppState;
use crate::state::settings::{ToolEditScope, ToolEditor};
use crate::state::{MenuId, WindowRegistry};
use crate::ui::kit::menu::{Picker, PickerStyle};
use crate::ui::kit::setting_row;
use crate::ui::{handler, indexed};
use crate::theme;
use crate::theme::{Family, Role};
use crate::ui::kit::{
    ListHeader, RowAction, Status, TEXT_FIELD_MAX, Width, check_box, choice_group, delete_control,
    detail_footer, detail_page, elided, field, form_group, icon_button, inline_confirm,
    label_block, list_row, primary_button, record_list, row_action, section_bar, section_page,
    status_line, text_field, toggle_pill,
};

/// The platform multiple choice: the value a row stores, and what its pill says.
const PLATFORM_LABELS: [(&str, &str); 3] = [
    ("macos", "macOS"),
    ("windows", "Windows"),
    ("linux", "Linux"),
];

/// One tools list and its editor, for the machine-wide rows or one project's own.
///
/// While an editor is open on this list, the editor page is all that draws. The editor commits
/// on Save rather than on blur, and a changed form asks before Back drops it.
pub fn panel(
    app: &AppState,
    window: &Window,
    cx: &mut Context<AppState>,
    scope: ToolEditScope,
) -> AnyElement {
    let prefix = prefix(&scope);
    if let Some(editor) = app.workbench.settings.tool_editor.clone()
        && editor.scope == scope
    {
        return detail(app, window, cx, prefix, &scope, &editor);
    }

    let tools = app.tool_list(&scope, cx);
    // A project page with application tools has two groups, each with its own sub-heading and
    // count. Otherwise the one list's count is on the bar.
    let inherited: &[ToolDef] = match scope {
        ToolEditScope::Project(_) => app.workbench.settings.host.tools.as_slice(),
        ToolEditScope::System => &[],
    };
    let grouped = !inherited.is_empty();
    let scope_add = scope.clone();
    let bar = section_bar(
        prefix,
        "Tools",
        (!grouped).then_some(tools.len()),
        None,
        None,
        Some(
            primary_button(
                ElementId::Name(format!("{prefix}-add").into()),
                Some(IconName::Plus),
                "Add tool",
                cx.listener(move |this, _, window, cx| {
                    this.begin_add_tool(scope_add.clone(), window, cx);
                }),
            )
            .into_any_element(),
        ),
    );

    let mut rows = Vec::new();
    for tool in &tools {
        rows.push(tool_row(prefix, Some((&scope, &mut *cx)), tool));
    }
    let header = if grouped {
        ListHeader {
            title: "Project tools".into(),
            count: tools.len(),
            filter: None,
            add: None,
        }
    } else {
        ListHeader::untitled(tools.len(), None)
    };
    let mut body = Vec::new();
    if let ToolEditScope::Project(project) = &scope {
        body.extend(shell_group(app, cx, *project));
    }
    body.push(record_list(
        &format!("{prefix}-list"),
        header,
        rows,
        empty_note("No tools. Add one to run it from the + menu."),
    ));

    // A project page shows the machine-wide rows too, read-only: they edit in application settings.
    if grouped {
        let rows = inherited
            .iter()
            .map(|tool| tool_row(prefix, None, tool))
            .collect::<Vec<_>>();
        body.push(record_list(
            &format!("{prefix}-inherited"),
            ListHeader {
                title: "From the application".into(),
                count: inherited.len(),
                filter: None,
                add: None,
            },
            rows,
            empty_note("No application tools."),
        ));
    }

    section_page(prefix, bar, body)
}

/// The project's "how a tool starts" group: the terminal-environment toggle and the shell it
/// starts through. The shell list is the host's own answer to `ListShells`, the one the new-pane
/// menu draws from.
fn shell_group(
    app: &AppState,
    cx: &mut Context<AppState>,
    project: kubiq_proto::ids::ProjectId,
) -> Option<AnyElement> {
    let record = WindowRegistry::read(cx).project(project)?.record.clone();
    let on = record.tools_terminal_env;
    let view = cx.entity();

    // Row 0 is the user's default shell, named by the host's own default row. The rest are the
    // other shells the host offers, plus a saved one the host no longer lists.
    let shells = &app.workbench.shells;
    let default_label = shells
        .iter()
        .find(|shell| shell.is_default)
        .map(|shell| shell.label.clone());
    let mut programs: Vec<Option<String>> = vec![None];
    let mut labels = vec![match default_label {
        Some(label) => format!("Default shell ({label})"),
        None => "Default shell".to_string(),
    }];
    for shell in shells.iter().filter(|shell| !shell.is_default) {
        programs.push(Some(shell.program.clone()));
        labels.push(shell.label.clone());
    }
    if let Some(saved) = &record.tools_shell
        && !programs.contains(&Some(saved.clone()))
    {
        programs.push(Some(saved.clone()));
        labels.push(saved.clone());
    }
    let selected = programs
        .iter()
        .position(|program| *program == record.tools_shell)
        .unwrap_or(0);

    let toggle_shell = record.tools_shell.clone();
    let toggle = toggle_pill(
        "project-tools-terminal-env",
        "Run tools in the terminal environment",
        theme::accent(),
        on,
        cx.listener(move |this, _, _, cx| {
            this.set_project_tools_shell(project, !on, toggle_shell.clone(), cx);
        }),
    );

    let mut picker = Picker::new("project-tools-shell", labels[selected].clone())
        .style(PickerStyle::Field)
        .above_modal()
        .items(labels)
        .selected(selected);
    if on {
        let pick_programs = programs;
        picker = picker
            .open(app.workbench.open_menu == Some(MenuId::ProjectToolsShell))
            .on_toggle(handler(&view, |this, _, cx| {
                this.open_menu(MenuId::ProjectToolsShell, cx)
            }))
            .on_dismiss(handler(&view, |this, _, cx| this.close_menu(cx)))
            .on_pick(indexed(&view, move |this, index, _, cx| {
                this.close_menu(cx);
                if let Some(shell) = pick_programs.get(index) {
                    this.set_project_tools_shell(project, true, shell.clone(), cx);
                }
            }));
    }
    let picker = div()
        .w(px(TEXT_FIELD_MAX))
        .when(!on, |this| this.opacity(0.5))
        .child(picker);

    Some(form_group(
        "Starting a tool",
        vec![
            setting_row(
                "Terminal environment",
                "Starts a tool through a login, interactive shell, so it sees what a terminal sees.",
                toggle.into_any_element(),
            ),
            setting_row(
                "Shell",
                "The shell that starts the tool. Off while the terminal environment is off.",
                picker.into_any_element(),
            ),
        ],
    ))
}

fn prefix(scope: &ToolEditScope) -> &'static str {
    match scope {
        ToolEditScope::System => "system-tools",
        ToolEditScope::Project(_) => "project-tools",
    }
}

fn empty_note(text: &'static str) -> AnyElement {
    div()
        .text_size(theme::font(Family::Chrome, Role::Label))
        .text_color(theme::text_faint())
        .child(text)
        .into_any_element()
}

/// One row: the name the tab will say, what it runs, the platforms it is limited to, and Edit.
/// `editable` is `None` for an inherited row, which has no verbs.
fn tool_row(
    prefix: &str,
    editable: Option<(&ToolEditScope, &mut Context<AppState>)>,
    tool: &ToolDef,
) -> AnyElement {
    let id = tool.id;
    let mut command = tool.command.clone();
    if !tool.args.trim().is_empty() {
        command.push(' ');
        command.push_str(tool.args.trim());
    }
    // What the pane does when the command ends, and whether a second run is refused.
    command.push_str(if tool.wait_on_exit {
        " \u{b7} keeps open"
    } else if tool.wait_on_error {
        " \u{b7} keeps open on error"
    } else {
        " \u{b7} closes on exit"
    });
    if tool.single_instance {
        command.push_str(" \u{b7} one at a time");
    }
    let chips = if tool.platforms.is_empty() {
        Vec::new()
    } else {
        vec![crate::ui::kit::type_tag(&tool.platforms.join(", "))]
    };
    let actions = match editable {
        Some((scope, cx)) => {
            let scope = scope.clone();
            vec![
                row_action(
                    ElementId::Name(format!("{prefix}-edit-{id}").into()),
                    RowAction::Edit,
                    cx.listener(move |this, _, window, cx| {
                        this.begin_edit_tool(scope.clone(), id, window, cx);
                    }),
                )
                .into_any_element(),
            ]
        }
        None => Vec::new(),
    };
    list_row(
        ElementId::Name(format!("{prefix}-row-{id}").into()),
        &tool.name,
        &command,
        chips,
        actions,
    )
}

/// The add-or-edit page: the command group and the run group, then the pinned footer.
fn detail(
    app: &AppState,
    window: &Window,
    cx: &mut Context<AppState>,
    prefix: &str,
    scope: &ToolEditScope,
    editor: &ToolEditor,
) -> AnyElement {
    let name = app.tool_name_input.read(cx).value().trim().to_string();
    let ready = !name.is_empty() && !app.tool_command_input.read(cx).value().trim().is_empty();
    let crumb = match editor.id {
        Some(_) => name.clone(),
        None => "New tool".to_string(),
    };
    let crumb = if crumb.is_empty() {
        "New tool".to_string()
    } else {
        crumb
    };
    let detail = &app.workbench.settings.detail;
    let view = cx.entity();

    let banner = detail.confirm_back.then(|| {
        inline_confirm(
            &format!("{prefix}-discard"),
            "Discard unsaved changes?",
            "Discard",
            "Keep editing",
            false,
            cx.listener(|this, _, _, cx| this.cancel_tool_editor(cx)),
            cx.listener(|this, _, _, cx| this.detail_keep(cx)),
        )
    });
    let delete = editor.id.map(|id| {
        let scope = scope.clone();
        delete_control(
            prefix,
            "this tool",
            detail.confirm_delete,
            cx.listener(|this, _, _, cx| this.detail_ask_delete(cx)),
            cx.listener(move |this, _, _, cx| this.remove_tool(scope.clone(), id, cx)),
            cx.listener(|this, _, _, cx| this.detail_keep(cx)),
        )
    });
    let footer = detail_footer(
        prefix,
        ready,
        "Name and command are required.",
        delete,
        cx.listener(|this, _, _, cx| this.cancel_tool_editor(cx)),
        cx.listener(|this, _, _, cx| this.save_tool_editor(cx)),
    );

    detail_page(
        prefix,
        &["Tools", &crumb],
        move |_, _, cx| {
            view.update(cx, |this, cx| {
                let values = this.tool_editor_values(cx);
                if this.detail_may_leave(values, cx) {
                    this.cancel_tool_editor(cx);
                }
            })
        },
        banner,
        vec![
            command_group(app, window, cx, prefix),
            run_group(cx, prefix, editor),
        ],
        footer,
    )
}

/// A label and its note over one control.
fn labelled(label: &str, note: &str, control: AnyElement) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(label_block(label, note))
        .child(control)
        .into_any_element()
}

/// What runs: name, command, parameters and environment.
fn command_group(
    app: &AppState,
    window: &Window,
    cx: &mut Context<AppState>,
    prefix: &str,
) -> AnyElement {
    let env_focused = app
        .tool_env_input
        .read(cx)
        .focus_handle(cx)
        .is_focused(window);
    let (_, ignored) = parse_env(&app.tool_env_input.read(cx).value());
    let mut env = vec![
        field(theme::border(), env_focused)
            .p_2()
            .w_full()
            .max_w(px(TEXT_FIELD_MAX))
            .child(
                Textarea::new(&app.tool_env_input)
                    .appearance(false)
                    .bordered(false)
                    .w_full()
                    .text_size(theme::font(Family::Chrome, Role::Body)),
            )
            .into_any_element(),
    ];
    if !ignored.is_empty() {
        env.push(status_line(
            Status::Warning,
            &format!(
                "{} {} ignored. Use KEY=VALUE.",
                ignored.len(),
                if ignored.len() == 1 { "line" } else { "lines" }
            ),
        ));
    }
    form_group(
        "Command",
        vec![
            labelled(
                "Name",
                "What the tab says. A number joins it when two panes run the same tool.",
                text_field(
                    format!("{prefix}-name"),
                    &app.tool_name_input,
                    Width::Fill,
                    window,
                    cx,
                )
                .into_any_element(),
            ),
            labelled(
                "Command",
                "The program: a bare name, a path, or a program with its first arguments.",
                text_field(
                    format!("{prefix}-command"),
                    &app.tool_command_input,
                    Width::Fill,
                    window,
                    cx,
                )
                .into_any_element(),
            ),
            labelled(
                "Parameters",
                "Split the way a shell splits them: quotes group words, backslashes stay.",
                text_field(
                    format!("{prefix}-args"),
                    &app.tool_args_input,
                    Width::Fill,
                    window,
                    cx,
                )
                .into_any_element(),
            ),
            labelled(
                "Environment",
                "Extra variables for the run, one KEY=VALUE per line.",
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .children(env)
                    .into_any_element(),
            ),
        ],
    )
}

/// Where and how it runs: platforms, starting folder, what happens at exit, one at a time.
fn run_group(cx: &mut Context<AppState>, prefix: &str, editor: &ToolEditor) -> AnyElement {
    let platforms: Vec<_> = TOOL_PLATFORMS
        .iter()
        .map(|platform| {
            let label = PLATFORM_LABELS
                .iter()
                .find(|(value, _)| *value == *platform)
                .map(|(_, label)| *label)
                .unwrap_or(*platform);
            let active = editor
                .platforms
                .iter()
                .any(|picked| picked.as_str() == *platform);
            let platform = platform.to_string();
            toggle_pill(
                ElementId::Name(format!("{prefix}-platform-{platform}").into()),
                label,
                theme::accent(),
                active,
                cx.listener(move |this, _, _, cx| {
                    this.toggle_tool_platform(&platform, cx);
                }),
            )
        })
        .collect();
    let platforms = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .children(platforms)
        .into_any_element();

    let folder = div()
        .flex()
        .flex_none()
        .items_center()
        .gap_1()
        .w_full()
        .max_w(px(TEXT_FIELD_MAX))
        .child(
            div()
                .flex()
                .flex_1()
                .min_w(px(0.))
                .h(px(30.))
                .px_2()
                .items_center()
                .bg(theme::surface())
                .border_l(px(theme::accent_edge()))
                .border_color(theme::border())
                .child(match &editor.starting_folder {
                    Some(folder) => elided(
                        format!("{prefix}-starting-folder-path"),
                        folder.clone(),
                        theme::text(),
                        theme::font(Family::Chrome, Role::Label),
                    )
                    .into_any_element(),
                    None => div()
                        .text_size(theme::font(Family::Chrome, Role::Label))
                        .text_color(theme::text_faint())
                        .child("The project's own folder")
                        .into_any_element(),
                }),
        )
        .child(icon_button(
            ElementId::Name(format!("{prefix}-starting-folder-browse").into()),
            IconName::FolderOpen,
            "Choose folder",
            false,
            cx.listener(|this, _, window, cx| {
                this.browse_tool_starting_folder(window, cx);
            }),
        ))
        .when_some(editor.starting_folder.as_ref(), |row, _| {
            row.child(icon_button(
                ElementId::Name(format!("{prefix}-starting-folder-clear").into()),
                IconName::Close,
                "Clear folder",
                false,
                cx.listener(|this, _, _, cx| {
                    this.clear_tool_starting_folder(cx);
                }),
            ))
        })
        .into_any_element();

    let after_exit = if editor.wait_on_exit {
        2
    } else if editor.wait_on_error {
        1
    } else {
        0
    };
    let view = cx.entity();
    let after = choice_group(
        format!("{prefix}-after-exit"),
        &[
            ("Close", Some("Close the pane when the command ends.")),
            (
                "Keep on error",
                Some("Keep the pane open if the command fails."),
            ),
            (
                "Keep open",
                Some("Keep the pane open after the command ends, so its output stays readable."),
            ),
        ],
        after_exit,
        true,
        move |choice, _, cx| {
            view.update(cx, |this, cx| this.set_tool_after_exit(choice, cx));
        },
    )
    .into_any_element();

    let single = editor.single_instance;
    let single = div()
        .flex()
        .items_center()
        .gap_2()
        .child(check_box(
            ElementId::Name(format!("{prefix}-single").into()),
            single,
            cx.listener(|this, _, _, cx| {
                this.toggle_tool_single_instance(cx);
            }),
        ))
        .child(label_block(
            "Single instance",
            "Allow one run at a time. A second is refused while the first pane is still open.",
        ))
        .into_any_element();

    form_group(
        "Run",
        vec![
            labelled(
                "Platforms",
                "Where this runs. Nothing picked runs everywhere.",
                platforms,
            ),
            labelled(
                "Starting folder",
                "Folder to run in. Default: the project folder. The path is on the host machine.",
                folder,
            ),
            labelled(
                "After exit",
                "What the pane does when the command ends.",
                after,
            ),
            single,
        ],
    )
}
