//! The New agent modal: every question a start answers, in one place.
//!
//! The body is drawn from [`crate::state::new_agent::NewAgentForm`] and nothing else, which is
//! why the settings page's definition form can draw the same rows — a definition is a saved answer to
//! the same questions, and two forms asking them differently is how the two drift apart.
//!
//! **Every row is one line**: the label and its hint mark on the left, the control on the right.
//! The words behind each hint are on the mark's hover rather than under the row, because a note
//! per row is what made this form taller than the window — see [`crate::ui::kit::label_hint`].
//!
//! **Everything below the first row is drawn inert until a target is chosen**, faint and taking
//! no click, rather than hidden: a form whose shape jumps as it is filled in is a form the user
//! has to re-read after every answer.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Context, ElementId, Entity, Focusable, InteractiveElement, IntoElement,
    ParentElement, StatefulInteractiveElement as _, Styled, Window, div, px,
};
use gpui_component::input::{InputState, Textarea};
use kubiq_proto::ids::ProjectId;
use kubiq_proto::mcp::{McpAuthStatus, McpInfo};
use kubiq_proto::messages::{AgentReach, AgentTypeInfo, STANDARD_AGENT_TAGS, TAG_DOC};

use crate::app::{AppState, DialogConfirm, SubmitSearch};
use crate::state::Layer;
use crate::state::navigator::subsequence;
use crate::state::new_agent::{
    NewAgentForm, NewAgentTab, OpenList, Purpose, Target, WorkspaceChoices, WorkspacePick,
};
use crate::state::work::format_tokens;
use crate::state::workbench::HarnessChoice;
use crate::state::workspace::next_branch_name;
use crate::theme;
use crate::ui::kit::menu::MENU_ANCHOR_UP;
use crate::ui::kit::{
    Checklist, ChecklistRow, Picker, PickerStyle, Status, check_box, choice_group, choice_pill,
    confirm_modal, elided, field, ghost_button, hint_row, label_hint, loading, modal, modal_note,
    primary_button, prompt_modal, removable_tag, section_label, slab, status_line, toggle_pill,
};
use crate::ui::project_face::project_face;
use crate::ui::{eid, handler};
use kubiq_proto::workspace::WorkspaceRefusal;

/// The token budgets that a definition is offered. With re-used context counted, one long run of a
/// single agent is some millions.
const TOKEN_BUDGETS: [u64; 7] = [
    1_000_000,
    2_000_000,
    5_000_000,
    10_000_000,
    25_000_000,
    50_000_000,
    100_000_000,
];

/// How wide every control in the right-hand column is drawn. One width for all of them, so the
/// column of pickers reads as a column rather than as a ragged edge.
const CONTROL_WIDTH: f32 = crate::theme::SETTINGS_CONTROL_WIDTH;

/// What the **Agents it can see** row calls a reach, and its tooltip.
fn reach_label(reach: AgentReach) -> (&'static str, Option<&'static str>) {
    match reach {
        AgentReach::Family => (
            "Family",
            Some("Itself, the agents that started it, and the agents that it started."),
        ),
        AgentReach::Project => ("Project", Some("Every agent of its project.")),
        AgentReach::Kubiq => (
            "Open projects",
            Some("Every agent of every open project, and what each one said."),
        ),
    }
}

/// The modal. Its body is [`body`]; only the title and the footer are its own.
pub fn render(app: &AppState, window: &mut Window, cx: &mut Context<AppState>) -> AnyElement {
    let Some(form) = app.workbench.new_agent.clone() else {
        return div().into_any_element();
    };
    if form.purpose == Purpose::Update {
        return render_update(app, &form, window, cx);
    }
    let view = cx.entity();
    let ready = form.target.is_some();
    // Only a bare harness is worth writing down: a start already pointed at a definition would be
    // saving that definition back over itself.
    let savable = matches!(form.target, Some(Target::Harness { .. }));
    let new_workspace = form.workspace == Some(WorkspacePick::New);

    let mut actions = div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_end()
        .gap_2();
    if savable {
        actions = actions.child(ghost_button(
            "new-agent-save-definition",
            None,
            "Save agent",
            cx.listener(|this, _, window, cx| this.open_new_agent_naming(window, cx)),
        ));
    }
    // No `Purpose` gate needed: `workbench.new_agent` holds a `Purpose::Start` form or a
    // `Purpose::Update` one, which `render_update` drew above. The settings page's definition form
    // is the same body with its own footer, drawn elsewhere. "Start in terminal" sits beside
    // Start, faded the same way while nothing is chosen yet.
    actions = actions.child(
        ghost_button(
            "new-agent-start-terminal",
            None,
            "Start in terminal",
            cx.listener(|this, _, _, cx| {
                this.start_new_agent_in_terminal(cx);
            }),
        )
        .when(!ready || new_workspace, |button| button.opacity(0.5))
        // A terminal start cannot wait for the host to make a workspace and hear a refusal.
        .when(new_workspace, |button| {
            button.tooltip(|window, cx| {
                gpui_component::tooltip::Tooltip::new(
                    "New workspace starts as a chat only: pick an existing workspace",
                )
                .build(window, cx)
            })
        }),
    );
    let footer = if form.tab == NewAgentTab::Resume {
        // Nothing here is started: a click on a row resumes it, so the start controls stay out.
        div().into_any_element()
    } else {
        footer_row(
            app,
            actions
                .child(
                    primary_button(
                        "new-agent-start",
                        None,
                        "Start",
                        cx.listener(|this, _, _, cx| {
                            this.start_new_agent(cx);
                        }),
                    )
                    .when(!ready, |button| button.opacity(0.5)),
                )
                .into_any_element(),
            cx,
        )
    };

    let modal = modal(
        "new-agent",
        theme::accent(),
        "New agent",
        body(app, window, cx),
        footer,
        // A picker's list and the name prompt are both painted above this modal but *outside* its
        // subtree, so a click inside either reads here as a click outside the form. While one is
        // up it is the layer the click belongs to, and the form under it stays: one gesture peels
        // one layer, which is what Escape does here too.
        crate::ui::dismiss(&view, Layer::NewAgent, |this, _, cx| {
            this.close_new_agent(cx)
        }),
        window,
    );

    // The name question is painted over the form rather than instead of it: what is being named
    // is on screen behind it, which is the whole reason the prompt is worth reading.
    let named = !app.definition_id_input.read(cx).value().trim().is_empty();
    confirmable(div().child(modal), cx)
        .when(form.folders_open, |this| {
            this.child(folders_modal(app, &form, window, cx))
        })
        .when(form.naming, |this| {
            this.child(prompt_modal(
                "new-agent-name",
                "Save agent",
                Some(
                    "A saved setup answers all of this at once. Saving over an existing name \
                     replaces it.",
                ),
                "Name",
                &app.definition_id_input,
                "Save",
                named,
                handler(&view, |this, _, cx| this.save_new_agent_definition(cx)),
                handler(&view, |this, _, cx| this.close_new_agent_naming(cx)),
                window,
                cx,
            ))
        })
        .into_any_element()
}

/// The same modal over a conversation that exists: *Update agent settings*. Save restarts a
/// running agent, so it asks first.
fn render_update(
    app: &AppState,
    form: &NewAgentForm,
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let Some(update) = form.update.as_ref() else {
        return div().into_any_element();
    };
    let view = cx.entity();
    let changed = form.setup_changed();
    let actions = div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_end()
        .gap_2()
        .child(ghost_button(
            "agent-settings-cancel",
            None,
            "Cancel",
            cx.listener(|this, _, _, cx| this.close_new_agent(cx)),
        ))
        .child(
            primary_button(
                "agent-settings-save",
                None,
                if update.running {
                    "Save and restart"
                } else {
                    "Save"
                },
                cx.listener(|this, _, _, cx| this.save_agent_settings(cx)),
            )
            .when(!changed, |button| button.opacity(0.5)),
        );
    let footer = footer_row(app, actions.into_any_element(), cx);
    let modal = modal(
        "agent-settings",
        theme::accent(),
        "Update agent settings",
        body(app, window, cx),
        footer,
        crate::ui::dismiss(&view, Layer::NewAgent, |this, _, cx| {
            this.close_new_agent(cx)
        }),
        window,
    );
    confirmable(div().child(modal), cx)
        .when(form.folders_open, |this| {
            this.child(folders_modal(app, form, window, cx))
        })
        .when(update.confirming, |this| {
            this.child(confirm_modal(
                "agent-settings-restart",
                "Restart the agent?",
                restart_message(update.resumes),
                "Restart",
                false,
                handler(&view, |this, _, cx| this.apply_agent_settings(cx)),
                handler(&view, |this, _, cx| this.cancel_agent_settings_restart(cx)),
                window,
            ))
        })
        .into_any_element()
}

/// What the restart confirm says. A harness that gave no session id cannot continue its session.
fn restart_message(resumes: bool) -> &'static str {
    if resumes {
        "This change requires a restart of the agent. The turn in progress stops. The agent then \
         continues in the same session, with its history."
    } else {
        "This change requires a restart of the agent. The turn in progress stops. This harness gave \
         no session to continue: the transcript stays, but the agent starts without its memory."
    }
}

/// Make Enter and ⌘⏎ mean "do the thing this form is for", wherever they are pressed inside it.
///
/// No new binding: `DialogConfirm` is already Enter at the window and `SubmitSearch` is already
/// ⌘⏎ at the window **and** inside a field, so both arrive here — and a handler on the form runs
/// before the window's own, which is what takes the keystroke rather than sharing it.
///
/// Enter is deliberately not bound inside a field, so the opening-prompt textarea keeps it as a
/// newline; ⌘⏎ is what confirms from in there. Both are the settings page's definition form as well
/// as this modal's, which is why this wraps rather than being written into either.
pub fn confirmable(element: gpui::Div, cx: &mut Context<AppState>) -> gpui::Div {
    element
        .on_action(cx.listener(|this, _: &DialogConfirm, window, cx| {
            this.confirm_new_agent_form(window, cx)
        }))
        .on_action(
            cx.listener(|this, _: &SubmitSearch, window, cx| {
                this.confirm_new_agent_form(window, cx)
            }),
        )
}

/// The action row every form of this shape carries: what the start may be given on the left, what
/// the form is for on the right. Buttons are actions and belong together, rather than trailing the
/// questions as two more rows of the body.
///
/// `Extra folders` opens the extra-folders dialog and is live only while the host isolates
/// agents; otherwise it is drawn faint with a tooltip saying why. `MCPs` beside it opens the
/// checklist of servers Kubiq can inject. Both groups wrap, so a narrow dialog stacks them instead
/// of pushing the right-hand buttons past its edge.
pub fn footer_row(app: &AppState, actions: AnyElement, cx: &mut Context<AppState>) -> AnyElement {
    div()
        .flex()
        .flex_1()
        .flex_wrap()
        .min_w(px(0.))
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child(folders_button(app, cx))
                .child(policies_button(app, cx))
                .child(mcps_button(app, cx))
                .child(skills_button(app, cx))
                .children(mcp_auth_warning(app, cx)),
        )
        .child(actions)
        .into_any_element()
}

/// One warning line when a ticked MCP server needs a sign-in the host does not hold: the agent
/// would start without that server's tools. Names the servers and says where to sign in.
fn mcp_auth_warning(app: &AppState, cx: &App) -> Option<AnyElement> {
    let form = app.new_agent_form()?;
    let settings = &app.workbench.settings;
    let auth = &settings.mcp_auth;
    let project = app.form_catalog_scope(cx);
    let needing: Vec<&str> = form
        .mcps
        .iter()
        .filter(|name| {
            // The state is kept per layer: a project server may share an id with an
            // application one.
            let scope = settings.catalog.mcp_scope(project, name);
            matches!(
                auth.get(&(scope, (*name).clone())),
                Some(McpAuthStatus::Missing | McpAuthStatus::Expired | McpAuthStatus::Failed(_))
            )
        })
        .map(String::as_str)
        .collect();
    if needing.is_empty() {
        return None;
    }
    let text = format!(
        "{} needs a sign-in. Sign in under Settings, MCP servers.",
        needing.join(", ")
    );
    Some(
        div()
            .flex_1()
            .min_w(px(0.))
            .child(elided(
                eid("new-agent-mcp-auth", needing.join(",")),
                text,
                theme::warning(),
                theme::font(theme::Family::Chrome, theme::Role::Micro),
            ))
            .into_any_element(),
    )
}

/// The `Extra folders` trigger. The folder count rides in the label, like the MCPs one.
fn folders_button(app: &AppState, cx: &mut Context<AppState>) -> AnyElement {
    let count = app.new_agent_form().map_or(0, |form| form.grants.len());
    let label = match count {
        0 => "Extra folders".to_string(),
        n => format!("Extra folders \u{b7} {n}"),
    };
    if !app.workbench.settings.host.isolate_agents {
        return div()
            .opacity(0.5)
            .child(
                ghost_button("new-agent-folders", None, label, |_, _, _| {}).tooltip(
                    |window, cx| {
                        gpui_component::tooltip::Tooltip::new(
                            "Extra folders need agent isolation, which is off",
                        )
                        .build(window, cx)
                    },
                ),
            )
            .into_any_element();
    }
    ghost_button(
        "new-agent-folders",
        None,
        label,
        cx.listener(|this, _, window, cx| this.open_new_agent_folders(window, cx)),
    )
    .into_any_element()
}

/// The folders dialog, painted over the form the way the name prompt is: one more read-write
/// folder per row of chips, a path field and Add.
pub fn folders_modal(
    app: &AppState,
    form: &NewAgentForm,
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let view = cx.entity();
    let chips: Vec<AnyElement> = form
        .grants
        .iter()
        .enumerate()
        .map(|(index, grant)| {
            removable_tag(
                eid("new-agent-grant", index),
                eid("new-agent-grant-drop", index),
                grant.path.clone(),
                format!("{} \u{2014} read-write", grant.path),
                theme::warning_soft(),
                theme::warning(),
                theme::warning(),
                false,
                |_, _, _| {},
                cx.listener(move |this, _, _, cx| this.remove_new_agent_grant(index, cx)),
            )
            .into_any_element()
        })
        .collect();
    let focused = app
        .new_agent_grant_input
        .read(cx)
        .focus_handle(cx)
        .is_focused(window);

    let body = div()
        .flex()
        .flex_col()
        .gap_3()
        .pt_3()
        .child(modal_note(
            "Folders granted read-write when isolated, on top of the host-wide ones in Settings.",
        ))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .flex_wrap()
                .children(chips),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    field(theme::border(), focused)
                        .h(px(30.))
                        .flex_1()
                        .px_2()
                        .child(
                            gpui_component::input::Input::new(&app.new_agent_grant_input)
                                .appearance(false),
                        ),
                )
                .child(ghost_button(
                    "new-agent-grant-add",
                    None,
                    "Add",
                    cx.listener(|this, _, window, cx| this.add_new_agent_grant(window, cx)),
                )),
        )
        .when(form.grant_invalid, |this| {
            this.child(
                div()
                    .text_size(theme::font(theme::Family::Chrome, theme::Role::Micro))
                    .text_color(theme::danger())
                    .child("Use an absolute path or one starting with ~"),
            )
        })
        .into_any_element();

    let footer = primary_button(
        "new-agent-folders-done",
        None,
        "Done",
        cx.listener(|this, _, window, cx| this.close_new_agent_folders(window, cx)),
    )
    .into_any_element();

    modal(
        "new-agent-folders-modal",
        theme::accent(),
        "Extra folders",
        body,
        footer,
        crate::ui::dismiss(&view, Layer::NewAgentFolders, |this, window, cx| {
            this.close_new_agent_folders(window, cx)
        }),
        window,
    )
}

/// The MCPs trigger, with the checklist hanging off it while it is down.
///
/// The count rides in the label the way the rest of the window summarises a multiple answer — a
/// control whose whole value is behind a click has to say, closed, that there is something behind
/// it. Nothing on offer means no click: an empty panel is worse than a dead button, because the
/// button at least does not claim the host answered.
fn mcps_button(app: &AppState, cx: &mut Context<AppState>) -> AnyElement {
    let view = cx.entity();
    let form = app.new_agent_form();
    // What a role implies counts: the host adds those servers on save, so a label that left them
    // out would be counting something other than what the run gets.
    let chosen = form.map(NewAgentForm::mcp_count).unwrap_or_default();
    let open = form.is_some_and(|form| form.open == Some(OpenList::Mcps));
    let offered = !app.workbench.mcps.is_empty() || !app.form_catalog_mcps(cx).is_empty();
    let label = match chosen {
        0 => "MCPs".to_string(),
        n => format!("MCPs \u{00b7} {n}"),
    };

    // Until the host answers there is nothing to tick, so the button is drawn faint and wired to
    // nothing rather than opening a panel that would say "none" — the same "inert" the rows in
    // [`body`] use, and the same shape a first answer turns live without moving anything.
    let toggle = cx.listener(move |this, _, window, cx| {
        if offered {
            this.toggle_new_agent_list(OpenList::Mcps, window, cx);
        }
    });
    let button = ghost_button("new-agent-mcps", None, label, toggle)
        // The panel is pinned to this button's own bottom-left corner, so the button has to be the
        // box that corner is measured from — the same reason `Picker`'s trigger is relative.
        .relative();

    div()
        .when(!offered, |this| this.opacity(0.5))
        .child(match offered && open {
            true => button.child(mcp_panel(app, &view, cx)),
            false => button,
        })
        .into_any_element()
}

/// The Skills trigger, beside the MCP one and on its terms: the count rides in the label, and
/// nothing on offer means no click.
fn skills_button(app: &AppState, cx: &mut Context<AppState>) -> AnyElement {
    let view = cx.entity();
    let form = app.new_agent_form();
    let chosen = form.map(|form| form.skills.len()).unwrap_or_default();
    let open = form.is_some_and(|form| form.open == Some(OpenList::Skills));
    let skills = app.form_skills(cx);
    let offered = !skills.is_empty();
    let label = match chosen {
        0 => "Skills".to_string(),
        n => format!("Skills \u{00b7} {n}"),
    };
    let toggle = cx.listener(move |this, _, window, cx| {
        if offered {
            this.toggle_new_agent_list(OpenList::Skills, window, cx);
        }
    });
    let button = ghost_button("new-agent-skills", None, label, toggle).relative();

    div()
        .when(!offered, |this| this.opacity(0.5))
        .child(match offered && open {
            true => button.child(skill_panel(app, skills, &view)),
            false => button,
        })
        .into_any_element()
}

/// The skills checklist: the application's and the target project's, one row each.
fn skill_panel(
    app: &AppState,
    skills: Vec<kubiq_proto::catalog::SkillInfo>,
    view: &Entity<AppState>,
) -> AnyElement {
    let form = app.new_agent_form();
    let rows: Vec<ChecklistRow> = skills
        .iter()
        .map(|skill| {
            let named = McpInfo {
                name: skill.id.clone(),
                title: skill.name.clone().unwrap_or_else(|| skill.id.clone()),
                description: skill.description.clone().unwrap_or_default(),
                tools: Vec::new(),
            };
            let checked = form.is_some_and(|form| form.skills.contains(&skill.id));
            check_row(
                "new-agent-skill",
                &named,
                checked,
                false,
                ROLE_NOTE,
                view,
                |this, id, cx| this.toggle_new_agent_skill(id, cx),
            )
        })
        .collect();
    checklist_panel("new-agent-skills-panel", rows, view)
}

/// The checklist itself: one row per server Kubiq can inject, ticked where this form asks for it.
///
/// **Not a [`Picker`].** A picker answers one question with one row, and this answers "which of
/// these", which is a set. It is not a `MultiPicker` either, because a row takes three lines: it is
/// the kit's [`Checklist`], which has the same mouse and keys. It opens *upward*, because the button that
/// raises it sits on the form's footer and a list dropping from there would drop off the window.
///
/// Raised above a modal: both surfaces that draw this footer are modals, so the layer
/// that clears a modal is the layer either of them needs — the settings page's definition form is a
/// modal over the page, not a page of its own.
fn mcp_panel(app: &AppState, view: &Entity<AppState>, cx: &App) -> AnyElement {
    let form = app.new_agent_form();
    let mut rows: Vec<ChecklistRow> = app
        .workbench
        .mcps
        .iter()
        .map(|server| {
            let checked = form.is_some_and(|form| form.wants_mcp(&server.name));
            // A server one of the role flags asks for is ticked *by the flag*: the host re-adds it
            // on every save, so the row says which and takes no click rather than offering a tick
            // that would come straight back.
            let implied = form.is_some_and(|form| form.implies_mcp(&server.name));
            mcp_row(server, checked, implied, view)
        })
        .collect();

    // The servers the user filed in the catalog — the application's and the target project's —
    // under a sub-heading of their own: they are the user's, and the built-ins above are Kubiq's.
    let catalog = app.form_catalog_mcps(cx);
    if !catalog.is_empty() {
        rows.push(ChecklistRow::inert(
            div()
                .id("new-agent-mcp-catalog")
                .px_2()
                .pt_2()
                .pb_1()
                .child(section_label("From the catalog")),
        ));
        rows.extend(catalog.iter().map(|mcp| {
            let named = McpInfo {
                name: mcp.id.clone(),
                title: mcp.id.clone(),
                description: mcp
                    .description
                    .clone()
                    .unwrap_or_else(|| crate::state::catalog::mcp_summary(mcp)),
                tools: Vec::new(),
            };
            let checked = form.is_some_and(|form| form.wants_mcp(&mcp.id));
            mcp_row(&named, checked, false, view)
        }));
    }
    checklist_panel("new-agent-mcps-panel", rows, view)
}

/// The panel every checklist hangs off its button. It opens upward, because the button sits on the
/// form's footer.
fn checklist_panel(
    id: &'static str,
    rows: Vec<ChecklistRow>,
    view: &Entity<AppState>,
) -> AnyElement {
    Checklist::new(
        id,
        rows,
        handler(view, |this, window, cx| {
            this.dismiss_new_agent_list(window, cx)
        }),
    )
    .anchor(MENU_ANCHOR_UP)
    .size(MCP_PANEL_WIDTH, MCP_PANEL_MAX_HEIGHT)
    .above_modal()
    .into_any_element()
}

/// One server: the tick, its title, what it is for, and what it answers.
///
/// Three lines rather than one, which is the exception the rest of the window's rows are not: a
/// server is picked on what its tools are, and a name alone — `test`, `project-info` — says
/// nothing about that. Each line is still one line, elided with the whole of itself on hover.
fn mcp_row(
    server: &McpInfo,
    checked: bool,
    implied: bool,
    view: &Entity<AppState>,
) -> ChecklistRow {
    check_row(
        "new-agent-mcp",
        server,
        checked,
        implied,
        ROLE_NOTE,
        view,
        |this, name, cx| this.toggle_new_agent_mcp(name, cx),
    )
}

/// One checklist row, for either list: `prefix` keeps the two lists' element ids apart and `toggle`
/// is what a click means.
fn check_row(
    prefix: &'static str,
    server: &McpInfo,
    checked: bool,
    implied: bool,
    implied_note: &'static str,
    view: &Entity<AppState>,
    toggle: fn(&mut AppState, String, &mut Context<AppState>),
) -> ChecklistRow {
    let name = server.name.clone();
    let tools = server
        .tools
        .iter()
        .map(|tool| tool.name.as_str())
        .collect::<Vec<_>>()
        .join(" \u{00b7} ");

    let mut lines = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w(px(0.))
        .gap_0p5()
        .child(elided(
            eid(&format!("{prefix}-title"), &server.name),
            server.title.clone(),
            theme::text(),
            theme::font(theme::Family::Chrome, theme::Role::Body),
        ))
        .child(elided(
            eid(&format!("{prefix}-note"), &server.name),
            server.description.clone(),
            theme::text_muted(),
            theme::font(theme::Family::Chrome, theme::Role::Micro),
        ));
    // A server with no tools says nothing rather than drawing an empty line under its own name.
    if !tools.is_empty() {
        lines = lines.child(elided(
            eid(&format!("{prefix}-tools"), &server.name),
            tools,
            theme::text_faint(),
            theme::font(theme::Family::Chrome, theme::Role::Micro),
        ));
    }

    // What the role asked for, said on the row it ticked: a tick nobody can undo has to say why.
    if implied {
        lines = lines.child(elided(
            eid(&format!("{prefix}-role"), &server.name),
            implied_note,
            theme::accent(),
            theme::font(theme::Family::Chrome, theme::Role::Micro),
        ));
    }

    let row = div()
        .id(eid(prefix, &server.name))
        .px_2()
        .py_1p5()
        .flex()
        .items_start()
        .gap_2()
        .child(div().pt_0p5().child(check_box(
            eid(&format!("{prefix}-box"), &server.name),
            checked,
            |_, _, _| {},
        )))
        .child(lines);
    if implied {
        return ChecklistRow::inert(row);
    }
    // **The row owns the click, not the box.** An 18px tick is a small target for a row three
    // lines tall, and wiring both would toggle twice and land back where it started.
    ChecklistRow::new(
        row,
        handler(view, move |this, _, cx| toggle(this, name.clone(), cx)),
    )
}

/// What an MCP row says when a role flag ticked it.
const ROLE_NOTE: &str = "Required by this agent's role";

/// The Policies trigger, beside the folders one: the sandbox rules an isolated run adds to the
/// defaults. Live only while the host isolates agents; the count rides in the label.
fn policies_button(app: &AppState, cx: &mut Context<AppState>) -> AnyElement {
    let view = cx.entity();
    let form = app.new_agent_form();
    let chosen = form.map(|form| form.policy_picks.len()).unwrap_or_default();
    let open = form.is_some_and(|form| form.open == Some(OpenList::Policies));
    let isolated = app.workbench.settings.host.isolate_agents;
    let offered = isolated && !app.workbench.policy.policies.is_empty();
    let label = match chosen {
        0 => "Policies".to_string(),
        n => format!("Policies \u{00b7} {n}"),
    };
    let toggle = cx.listener(move |this, _, window, cx| {
        if offered {
            this.toggle_new_agent_list(OpenList::Policies, window, cx);
        }
    });
    let button = ghost_button("new-agent-policies", None, label, toggle).relative();
    let button = match isolated {
        true => button,
        false => button.tooltip(|window, cx| {
            gpui_component::tooltip::Tooltip::new("Policies need agent isolation, which is off")
                .build(window, cx)
        }),
    };

    div()
        .when(!offered, |this| this.opacity(0.5))
        .child(match offered && open {
            true => button.child(policy_panel(app, &view)),
            false => button,
        })
        .into_any_element()
}

/// The policies checklist: the defaults first, ticked and locked, then the rest to pick from.
fn policy_panel(app: &AppState, view: &Entity<AppState>) -> AnyElement {
    let form = app.new_agent_form();
    let mut policies: Vec<&kubiq_proto::policy::PolicyInfo> =
        app.workbench.policy.policies.iter().collect();
    policies.sort_by_key(|policy| !policy.default);
    let rows: Vec<ChecklistRow> = policies
        .into_iter()
        .map(|policy| {
            let named = McpInfo {
                name: policy.name.clone(),
                title: policy.name.clone(),
                description: policy.description.clone(),
                tools: Vec::new(),
            };
            let checked =
                policy.default || form.is_some_and(|form| form.policy_picks.contains(&policy.name));
            check_row(
                "new-agent-policy",
                &named,
                checked,
                policy.default,
                "Default \u{2014} always applied",
                view,
                |this, name, cx| this.toggle_new_agent_policy(name, cx),
            )
        })
        .collect();
    checklist_panel("new-agent-policies-panel", rows, view)
}

/// The trigger of the definition form's **Agents it can start** row, with its checklist. The count
/// rides in the label. A form with no other definition to tick draws it inert.
fn delegates_button(app: &AppState, live: bool, cx: &mut Context<AppState>) -> AnyElement {
    let view = cx.entity();
    let Some(form) = app.new_agent_form() else {
        return div().into_any_element();
    };
    let rows = form.delegate_rows(app.workbench.settings.definitions_in(form.project));
    let offered = live && !rows.is_empty();
    let label = match (form.delegates.len(), rows.is_empty()) {
        (_, true) => "No other definitions".to_string(),
        (0, false) => "None".to_string(),
        (n, false) => format!("Agents \u{00b7} {n}"),
    };
    let open = form.open == Some(OpenList::Delegates);
    let toggle = cx.listener(move |this, _, window, cx| {
        if offered {
            this.toggle_new_agent_list(OpenList::Delegates, window, cx);
        }
    });
    let button = ghost_button("new-agent-delegates", None, label, toggle).relative();

    div()
        .when(!offered, |this| this.opacity(0.5))
        .child(match offered && open {
            true => button.child(delegates_panel(form, rows, &view)),
            false => button,
        })
        .into_any_element()
}

/// The checklist of the other definitions in scope. A ticked one that is not there says so, and a
/// click on it removes the tick.
fn delegates_panel(
    form: &NewAgentForm,
    offered: Vec<(String, Option<kubiq_proto::messages::AgentDefinition>)>,
    view: &Entity<AppState>,
) -> AnyElement {
    let rows = offered
        .into_iter()
        .map(|(id, definition)| {
            let description = match definition {
                Some(definition) => definition
                    .description
                    .unwrap_or_else(|| definition.agent_type.clone()),
                None => "Missing: no definition has this name here.".to_string(),
            };
            let checked = form.delegates.contains(&id);
            let named = McpInfo {
                name: id.clone(),
                title: id,
                description,
                tools: Vec::new(),
            };
            check_row(
                "new-agent-delegate",
                &named,
                checked,
                false,
                ROLE_NOTE,
                view,
                |this, id, cx| this.toggle_new_agent_delegate(id, cx),
            )
        })
        .collect();
    checklist_panel("new-agent-delegates-panel", rows, view)
}

/// How wide the MCP checklist is drawn. Wider than a dropdown, because its rows carry a sentence.
const MCP_PANEL_WIDTH: f32 = 340.;

/// How tall it grows before it scrolls.
const MCP_PANEL_MAX_HEIGHT: f32 = 320.;

/// The rows both forms share, top to bottom. Drawn from whichever form is up.
pub fn body(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    let Some(form) = app.new_agent_form().cloned() else {
        return div().into_any_element();
    };
    let view = cx.entity();
    let harness = app
        .workbench
        .agent_types
        .iter()
        .find(|it| it.id == form.agent_type);
    // Every row below the first answers a question the target has already narrowed, so none of
    // them means anything until it is answered.
    let live = form.target.is_some();
    // A target that is a harness *is* the harness and the identity, both answered at once. The two
    // rows that ask them again stay only for a definition, where overriding what the definition named is
    // the point of having them.
    let from_definition = matches!(form.target, Some(Target::AgentDefinition(_)));
    // Which half of the start dialog is in front. A definition form has no tabs — it is always
    // written against a harness — and reads as the Harness tab throughout.
    let tabbed = matches!(form.purpose, Purpose::Start);
    let on_agents = tabbed && form.tab == NewAgentTab::Agents;
    // On the Agents tab what the definition runs on is a line on its row until `Customize` is
    // pressed; everywhere else those rows are the form.
    let engine_shown = !on_agents || form.customize;

    let mut rows = div().flex().flex_col().gap_1().pt_1();

    // 00 ─ which project, where the dialog was not opened inside one (the Control screen, or a
    // window with no active project). Every tab below answers for that project, so it comes first.
    if tabbed && form.pick_project {
        rows = rows.child(project_row(app, &view, &form, window, cx));
    }

    // 0 ─ the two questions, as two tabs. *Which saved agent* and *which tool, as whom* are
    // different questions, and one list with a hairline in it made the second read as a footnote
    // to the first. A start narrowed to tags asks only the first, so it draws no tabs.
    if tabbed && form.tag_filter.is_empty() {
        rows = rows.child(tab_strip(form.tab, cx));
    }

    // The Resume tab asks nothing about a new start: it lists what is on disk.
    if tabbed && form.tab == NewAgentTab::Resume {
        return rows.child(resume_list(app, window, cx)).into_any_element();
    }

    // An agent that exists keeps its harness and its account, because its session lives under them.
    let updating = form.purpose == Purpose::Update;
    if updating {
        rows = rows.child(hint_row(
            "agent-settings-harness-hint",
            "Harness",
            "The session belongs to this harness and account, so they cannot change.",
            div()
                .flex()
                .flex_none()
                .justify_end()
                .w(px(CONTROL_WIDTH))
                .child(elided(
                    "agent-settings-harness",
                    held_harness_label(app, &form).unwrap_or_else(|| form.agent_type.clone()),
                    theme::text_muted(),
                    theme::font(theme::Family::Chrome, theme::Role::Body),
                ))
                .into_any_element(),
        ));
    }

    // 1 ─ what is being started. The one row that is always live, and the one the rest of the
    // form is downstream of — so it is drawn as a question of its own rather than as the first of
    // a column: its label above it, the control the full width of the body, and a gap under it
    // that says everything below is a consequence of this answer.
    let (target_label, target_note) = match on_agents {
        true => (
            "Agent",
            "A saved setup starts with every answer already given. Customize overrides what it \
             runs on, for this start only.",
        ),
        false => (
            "Harness",
            "A harness signed into an account starts fresh, on the answers below.",
        ),
    };
    let (offered, target_trigger) = target_control(app, &form, cx);
    let target_tips = target_tooltips(app, &form, cx);
    // Nothing to choose from says so under the dropdown rather than opening an empty list: on this
    // tab that is a machine with no agent definition written yet, and the settings screen is where
    // one is.
    let empty = offered.iter().all(|(_, value)| value.is_none());
    let target_picker = picker_of(
        app,
        &view,
        &form,
        "new-agent-target",
        &target_trigger,
        offered,
        form.target.clone(),
        OpenList::Target,
        true,
        window,
        cx,
        |this, target, window, cx| this.pick_new_agent_target(target, window, cx),
    )
    .row_tooltips(target_tips);
    // The start dialog draws the lead question at the body's full width. The definition editor
    // is a settings drill-in: there the picker sits at the right like every other row's control.
    let lead = if tabbed {
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(label_hint(
                "new-agent-target-hint",
                target_label,
                target_note,
            ))
            .child(target_picker)
            .into_any_element()
    } else {
        hint_row(
            "new-agent-target-hint",
            target_label,
            target_note,
            div()
                .flex_none()
                .w(px(CONTROL_WIDTH))
                .child(target_picker)
                .into_any_element(),
        )
    };
    let lead_row = (!updating).then(|| {
        div()
            .flex()
            .flex_col()
            .gap_1()
            .pb_2()
            .child(lead)
            // What the chosen definition runs on, and the one control that turns it into rows.
            .children(on_agents.then(|| customize_row(app, &form, cx)))
            .children(empty.then(|| {
                div()
                    .text_size(theme::font(theme::Family::Chrome, theme::Role::Micro))
                    .text_color(theme::text_faint())
                    .child(match on_agents {
                        // A start narrowed to tags says which tags found nothing.
                        true if !form.tag_filter.is_empty() => format!(
                            "No agent tagged {} \u{2014} tag one in Settings \u{203a} Agent \
                             definitions.",
                            form.tag_filter.join(" or ")
                        ),
                        true => "No agent definitions to start from. Settings \u{203a} Agent \
                                 definitions is where one is written; Harness starts one without \
                                 a setup."
                            .to_string(),
                        // The other tab, and the definition form. Which of the three things is
                        // wrong is `AppState::no_harness_reason`'s answer — the same sentence the
                        // settings screen's disabled `Add agent` shows, because it is the same
                        // question and only one of the three has a fix behind it.
                        false => app.no_harness_reason().to_string(),
                    })
            }))
    });
    rows = rows.children(lead_row);

    // 1a ─ where it runs (D252): the window's active workspace, another one, or a new one the host
    // makes first. Drawn only for a project that can have workspaces.
    if let Some(choices) = app.new_agent_workspace_choices(cx) {
        rows = rows.child(workspace_block(app, &view, &form, choices, window, cx));
    }

    // 2 ─ the harness and the identity, as one control, because they are one question: the first
    // row offers them together and a definition is overridden the same way it was chosen. Drawn only
    // for a definition — a target that is a pair has already answered this.
    if from_definition && engine_shown {
        let (pairs, pair_trigger) = pair_control(app, &form);
        rows = rows.child(picker_row(
            app,
            &view,
            &form,
            "new-agent-harness",
            "Harness",
            "Which tool this runs, as whom.",
            &pair_trigger,
            pairs,
            (!form.agent_type.is_empty()).then(|| (form.agent_type.clone(), form.account.clone())),
            OpenList::Harness,
            live,
            window,
            cx,
            |this, (agent_type, account), window, cx| {
                this.pick_new_agent_pair(agent_type, account, window, cx)
            },
        ));
    }

    // 4 ─ what it runs as: the model, how hard it thinks and what it may do without asking, in one
    // block. Three answers to one question, and a block is what says so.
    let mut engine = slab(theme::border()).px_2().py_1().gap_1();

    // A probe is slow exactly once, and while it runs the trigger says so rather than reading as a
    // harness with nothing on offer.
    let model_rows: Vec<(String, Option<String>)> = form
        .models
        .iter()
        .map(|it| (it.id.clone(), Some(it.id.clone())))
        .collect();
    engine = engine.child(picker_row(
        app,
        &view,
        &form,
        "new-agent-model",
        "Model",
        "What the harness runs on. Leave it to start on the harness's own.",
        if form.probing {
            "Asking the harness\u{2026}"
        } else {
            "The harness's own"
        },
        model_rows,
        form.model.clone(),
        OpenList::Model,
        live && !form.probing,
        window,
        cx,
        |this, model, window, cx| this.pick_new_agent_model(model, window, cx),
    ));
    if !form.probing
        && let Some(error) = app.workbench.settings.harness_errors.get(&form.agent_type)
    {
        engine = engine.child(status_line(Status::Error, error));
    }

    // The reasoning level and the permission mode are **always drawn**, even where this model has
    // no levels or this harness advertises no modes. Both are questions of the harness, answered
    // by a probe that takes a moment, and a block that grew a row when the answer landed moved
    // everything under it after the user had already started reading. A row with nothing to offer
    // is inert and says what it would have offered instead.
    let levels = form.model_levels();
    let mut level_rows: Vec<(String, Option<Option<String>>)> =
        vec![("The model's own".to_string(), Some(None))];
    level_rows.extend(
        levels
            .iter()
            .map(|it| (it.name.clone(), Some(Some(it.value.clone())))),
    );
    engine = engine.child(picker_row(
        app,
        &view,
        &form,
        "new-agent-thinking",
        "Thinking effort",
        "How hard the model is asked to think. Not every model has the knob.",
        if form.probing {
            "Asking the harness\u{2026}"
        } else {
            "The model's own"
        },
        level_rows,
        Some(form.thinking.clone()),
        OpenList::Thinking,
        live && !form.probing && !levels.is_empty(),
        window,
        cx,
        |this, thinking, window, cx| this.pick_new_agent_thinking(thinking, window, cx),
    ));

    let modes = harness.map(|it| it.modes.as_slice()).unwrap_or_default();
    let mut mode_rows: Vec<(String, Option<Option<String>>)> =
        vec![("The harness's own".to_string(), Some(None))];
    mode_rows.extend(
        modes
            .iter()
            .map(|it| (it.name.clone(), Some(Some(it.value.clone())))),
    );
    engine = engine.child(picker_row(
        app,
        &view,
        &form,
        "new-agent-mode",
        "Mode",
        if updating {
            "What it may do without asking."
        } else {
            "What it may do without asking. A new agent starts on the harness's unattended mode."
        },
        "The harness's own",
        mode_rows,
        Some(form.mode.clone()),
        OpenList::Mode,
        live && !modes.is_empty(),
        window,
        cx,
        |this, mode, window, cx| this.pick_new_agent_mode(mode, window, cx),
    ));
    if engine_shown {
        rows = rows.child(engine);
    }

    // The rows below are about a new start or about a definition.
    if updating {
        return rows.into_any_element();
    }

    // 5 ─ whether the conversation outlives a restart: the three-dots *Make persistent*, asked up
    // front. Live only for a start (a definition has nowhere to keep the answer) and only on a
    // harness that keeps its sessions where Kubiq can keep them — the same `keeps_sessions` that
    // draws that menu row dead.
    let can_persist = live
        && matches!(form.purpose, Purpose::Start)
        && harness.is_some_and(|info| info.keeps_sessions);
    rows = rows.child(
        div().when(!can_persist, |this| this.opacity(0.5)).child(hint_row(
            "new-agent-persistent-hint",
            "Persistent",
            if harness.is_some_and(|info| !info.keeps_sessions) {
                "This harness keeps its sessions outside Kubiq, so a restart cannot bring it back."
            } else {
                "Kept across Kubiq restarts, and resumed where it left off."
            },
            div()
                .flex()
                .flex_none()
                .justify_end()
                .w(px(CONTROL_WIDTH))
                .child(check_box(
                    "new-agent-persistent",
                    can_persist && form.persistent,
                    cx.listener(move |this, _, _, cx| {
                        if can_persist {
                            this.toggle_new_agent_persistent(cx);
                        }
                    }),
                ))
                .into_any_element(),
        )),
    );

    // 5a' ─ run against an attached remote: shown only for a start while a drone that serves
    // remote tools is attached. The host picks the working folder.
    let tool_remotes = app.tool_remotes();
    if live && matches!(form.purpose, Purpose::Start) && !tool_remotes.is_empty() {
        let mut remote_rows: Vec<(String, Option<Option<String>>)> =
            vec![("Local".to_string(), Some(None))];
        remote_rows.extend(
            tool_remotes
                .into_iter()
                .map(|(id, label)| (label, Some(Some(id)))),
        );
        rows = rows.child(picker_row(
            app,
            &view,
            &form,
            "new-agent-remote",
            "Run against remote",
            "The agent's file, search and run tools act on the remote machine.",
            "Local",
            remote_rows,
            Some(form.remote.clone()),
            OpenList::Remote,
            true,
            window,
            cx,
            |this, remote, window, cx| this.pick_new_agent_remote(remote, window, cx),
        ));
    }

    // 5b ─ the one flag a saved setup can carry that a bare start cannot: whether this is fit to
    // run as a planning assistant. Only the definition form asks — a start form has nothing to save
    // the answer onto — and the new-mission dialog's picker is what reads it back.
    if matches!(form.purpose, Purpose::AgentDefinition) {
        // 5a ─ what this setup is for, in prose. The one field here written for another agent to
        // read rather than for the host to act on: `list_agent_kinds` hands it back so a
        // coordinator can tell two definitions with the same harness apart before spawning either.
        let description_focused = app
            .new_agent_description
            .read(cx)
            .focus_handle(cx)
            .is_focused(window);
        rows = rows.child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .when(!live, |this| this.opacity(0.5))
                .child(label_hint(
                    "new-agent-description-hint",
                    "Description",
                    "What this is for and which MCP servers it carries. Read by another agent \
                     choosing between saved setups, through the mission tools — not by the host.",
                ))
                .child(
                    field(theme::border(), description_focused)
                        .flex_col()
                        .items_stretch()
                        .child(
                            div().px_2().py_1p5().cursor_text().child(
                                Textarea::new(&app.new_agent_description)
                                    .appearance(false)
                                    .bordered(false)
                                    .w_full()
                                    .text_size(theme::font(
                                        theme::Family::Chrome,
                                        theme::Role::Body,
                                    )),
                            ),
                        ),
                ),
        );

        rows = rows.child(
            div().when(!live, |this| this.opacity(0.5)).child(hint_row(
                "new-agent-mission-assistant-hint",
                "Mission assistant",
                "Offered in the new-mission dialog's assistant picker.",
                div()
                    .flex()
                    .flex_none()
                    .justify_end()
                    .w(px(CONTROL_WIDTH))
                    .child(check_box(
                        "new-agent-mission-assistant",
                        form.mission_assistant,
                        cx.listener(move |this, _, _, cx| {
                            if live {
                                this.toggle_new_agent_mission_assistant(cx);
                            }
                        }),
                    ))
                    .into_any_element(),
            )),
        );
        rows = rows.child(
            div().when(!live, |this| this.opacity(0.5)).child(hint_row(
                "new-agent-may-create-workspace-hint",
                "May create workspaces",
                "Its runs may create a linked workspace through the project-info MCP server.",
                div()
                    .flex()
                    .flex_none()
                    .justify_end()
                    .w(px(CONTROL_WIDTH))
                    .child(check_box(
                        "new-agent-may-create-workspace",
                        form.may_create_workspace,
                        cx.listener(move |this, _, _, cx| {
                            if live {
                                this.toggle_new_agent_may_create_workspace(cx);
                            }
                        }),
                    ))
                    .into_any_element(),
            )),
        );

        // A project definition can come from a cloned repository, so the host caps it at its project,
        // and the row does not offer more.
        let offered = match form.project {
            Some(_) => &AgentReach::ALL[..2],
            None => &AgentReach::ALL[..],
        };
        let labels: Vec<(&str, Option<&str>)> = offered.iter().map(|it| reach_label(*it)).collect();
        let at = offered.iter().position(|it| *it == form.reach);
        let view = cx.entity();
        rows = rows.child(
            div().when(!live, |this| this.opacity(0.5)).child(hint_row(
                "new-agent-reach-hint",
                "Agents it can see",
                "What its runs read through the kubiq-agents MCP server: state, process, context \
                 and tasks. Tick that server below to use it. Open projects also lets its runs use \
                 their servers in each open project. You approve each write there.",
                div()
                    .flex()
                    .flex_none()
                    .justify_end()
                    .w(px(CONTROL_WIDTH))
                    .child(choice_group(
                        "new-agent-reach",
                        &labels,
                        at.unwrap_or(offered.len() - 1),
                        true,
                        move |ix, _, cx| {
                            if live {
                                view.update(cx, |this, cx| {
                                    this.set_new_agent_reach(AgentReach::ALL[ix], cx)
                                });
                            }
                        },
                    ))
                    .into_any_element(),
            )),
        );

        rows = rows.child(
            div().when(!live, |this| this.opacity(0.5)).child(hint_row(
                "new-agent-delegates-hint",
                "Agents it can start",
                "The definitions its runs may ask to start through the kubiq-agents MCP server. You \
                 approve each start. Tick that server below to use it.",
                div()
                    .flex()
                    .flex_none()
                    .justify_end()
                    .w(px(CONTROL_WIDTH))
                    .child(delegates_button(app, live, cx))
                    .into_any_element(),
            )),
        );

        let mut budgets = TOKEN_BUDGETS.to_vec();
        // A definition file can hold any number.
        budgets.extend(form.token_budget.filter(|it| !TOKEN_BUDGETS.contains(it)));
        budgets.sort_unstable();
        let mut budget_rows: Vec<(String, Option<Option<u64>>)> =
            vec![("No limit".to_string(), Some(None))];
        budget_rows.extend(
            budgets
                .into_iter()
                .map(|it| (format_tokens(it), Some(Some(it)))),
        );
        let view = cx.entity();
        rows = rows.child(picker_row(
            app,
            &view,
            &form,
            "new-agent-token-budget",
            "Token budget",
            "What a run and the agents it starts may spend together, counted as the chat counts it. \
             At the limit, no more of them start and their messages wait until you decide.",
            "No limit",
            budget_rows,
            Some(form.token_budget),
            OpenList::TokenBudget,
            live,
            window,
            cx,
            |this, budget, window, cx| this.pick_new_agent_token_budget(budget, window, cx),
        ));

        // 5c ─ the tags, then the off switch. Two tags are not only labels: `coordinator` and
        // `worker` each imply MCP servers the host re-adds on every save, so the checklist below
        // draws them ticked and takes no click on them — see `NewAgentForm::implies_mcp`.
        rows = rows.child(tags_block(app, &form, live, window, cx));
        // A harness agent is a file in a project's folders, so only a project-scoped form offers
        // it, and only while that project lists them (`D233`). An agent already local can always
        // be unticked, which moves it back into Kubiq's store.
        if let Some(project) = form.project {
            let shows = app
                .workbench
                .settings
                .definition_scope(project)
                .harness_agents
                .show;
            let takes = live && (shows || form.local);
            rows = rows.child(flag_row(
                "new-agent-local",
                "Local agent",
                if shows {
                    "Saved as a file in the project's harness agent folders instead of Kubiq's \
                     settings: every folder while the project syncs its agents, else the \
                     harness's own folder."
                } else {
                    "Turn on Use harness agents in this project's Agent definitions to save one."
                },
                form.local,
                takes,
                cx.listener(move |this, _, _, cx| {
                    if takes {
                        this.toggle_new_agent_local(cx);
                    }
                }),
            ));
        }
        rows = rows.child(flag_row(
            "new-agent-disabled",
            "Disabled",
            "Kept and still editable, and offered nowhere a run is started from. Nothing already \
             running changes.",
            form.disabled,
            live,
            cx.listener(move |this, _, _, cx| {
                if live {
                    this.toggle_new_agent_disabled(cx);
                }
            }),
        ));
    }

    // 6 ─ the subagent ceiling. Never a launch flag: it is written into the preamble the first
    // turn carries, which is the only place a harness would read it.
    let mut subagent_rows: Vec<(String, Option<Option<u8>>)> =
        vec![("Say nothing about it".to_string(), Some(None))];
    subagent_rows.extend((0..=10u8).map(|n| (n.to_string(), Some(Some(n)))));
    rows = rows.child(picker_row(
        app,
        &view,
        &form,
        "new-agent-subagents",
        "Max subagents",
        "Said to the agent as a directive \u{2014} no harness has a flag for it.",
        "Say nothing about it",
        subagent_rows,
        Some(form.max_subagents),
        OpenList::Subagents,
        live,
        window,
        cx,
        |this, max, window, cx| this.pick_new_agent_subagents(max, window, cx),
    ));

    // 6b ─ the two checkboxes the board's "Assign to an agent" button asks — drawn only there
    // ([`NewAgentForm::for_task`]): an ordinary start has no task to be assigned to, so nothing
    // here answers for it. Both recompose the initial prompt below on every flip — see
    // `AppState::toggle_new_agent_ask_feedback` / `toggle_new_agent_plan_mode`.
    if form.for_task.is_some() {
        rows = rows.child(
            div().when(!live, |this| this.opacity(0.5)).child(hint_row(
                "new-agent-ask-feedback-hint",
                "Ask for feedback",
                "Ticked, the initial prompt tells the agent to ask when it needs to. Unticked, it \
                 is told to assume as much as it reasonably can instead.",
                div()
                    .flex()
                    .flex_none()
                    .justify_end()
                    .w(px(CONTROL_WIDTH))
                    .child(check_box(
                        "new-agent-ask-feedback",
                        form.ask_for_feedback,
                        cx.listener(move |this, _, window, cx| {
                            if live {
                                this.toggle_new_agent_ask_feedback(window, cx);
                            }
                        }),
                    ))
                    .into_any_element(),
            )),
        );
        rows = rows.child(
            div().when(!live, |this| this.opacity(0.5)).child(hint_row(
                "new-agent-plan-mode-hint",
                "Plan mode",
                "Tells the agent to plan before it acts. A prompt instruction only, for now — no \
                 plan tool is attached here yet.",
                div()
                    .flex()
                    .flex_none()
                    .justify_end()
                    .w(px(CONTROL_WIDTH))
                    .child(check_box(
                        "new-agent-plan-mode",
                        form.plan_mode,
                        cx.listener(move |this, _, window, cx| {
                            if live {
                                this.toggle_new_agent_plan_mode(window, cx);
                            }
                        }),
                    ))
                    .into_any_element(),
            )),
        );
    }

    // 7 ─ the words. The one control too tall to sit beside its label, so its label sits above
    // it. A definition carries its **agent prompt** — standing instructions folded, unseen, in
    // front of every run's first turn. A start never edits that (it uses the definition's own);
    // it asks instead for an optional **initial prompt**, the first user turn, sent the moment the
    // conversation exists so the agent starts working on it.
    let (prompt_input, prompt_id, prompt_label, prompt_hint) = match form.purpose {
        Purpose::AgentDefinition => (
            &app.new_agent_prompt,
            "new-agent-prompt-hint",
            "Agent prompt",
            "Standing instructions for every run started from this agent, after the subagent \
             directive. Sent as the harness system prompt where the harness supports it, else \
             folded in front of the first turn. Neither is shown in the transcript.",
        ),
        Purpose::Start | Purpose::Update => (
            &app.new_agent_initial_prompt,
            "new-agent-initial-prompt-hint",
            "Initial prompt",
            "Optional. Sent as the first message as soon as the agent starts, so it begins \
             working on it at once. The agent's own prompt is folded in front of it, unseen.",
        ),
    };
    let prompt_focused = prompt_input.read(cx).focus_handle(cx).is_focused(window);
    rows = rows.child(
        div()
            .flex()
            .flex_col()
            .gap_1()
            .pt_1()
            .when(!live, |this| this.opacity(0.5))
            .child(label_hint(prompt_id, prompt_label, prompt_hint))
            .child(
                field(theme::border(), prompt_focused)
                    .flex_col()
                    .items_stretch()
                    .child(
                        div().px_2().py_1p5().cursor_text().child(
                            Textarea::new(prompt_input)
                                .appearance(false)
                                .bordered(false)
                                .w_full()
                                .text_size(theme::font(theme::Family::Chrome, theme::Role::Body)),
                        ),
                    ),
            ),
    );

    // 8 ─ how the agent prompt joins the harness system prompt. Definition only: a start carries
    // the definition's own answer.
    if matches!(form.purpose, Purpose::AgentDefinition) {
        rows = rows.child(
            div().when(!live, |this| this.opacity(0.5)).child(hint_row(
                "new-agent-override-system-prompt-hint",
                "Override system prompt",
                "Replaces the harness system prompt, or is appended to it, if the harness \
                 supports it.",
                div()
                    .flex()
                    .flex_none()
                    .justify_end()
                    .w(px(CONTROL_WIDTH))
                    .child(check_box(
                        "new-agent-override-system-prompt",
                        form.override_system_prompt,
                        cx.listener(move |this, _, _, cx| {
                            if live {
                                this.toggle_new_agent_override_system_prompt(cx);
                            }
                        }),
                    ))
                    .into_any_element(),
            )),
        );
    }

    rows.into_any_element()
}

/// The two tabs, as the row of choice pills every other set-of-one in the window is drawn as.
/// Not a new primitive: a tab strip here is a choice between two answers, and `kit::choice_pill`
/// is what that reads as.
/// The Workspace row (D252) and, for **New workspace…**, the line under it: the branch, the base,
/// and the host's refusal with its fix. The two fields are the New workspace dialog's own: the two
/// are never up at once, and they ask the same two questions.
fn workspace_block(
    app: &AppState,
    view: &Entity<AppState>,
    form: &NewAgentForm,
    choices: WorkspaceChoices,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let mut offered: Vec<(String, Option<WorkspacePick>)> = choices
        .roots
        .iter()
        .map(|(label, id)| (label.clone(), Some(WorkspacePick::Root(*id))))
        .collect();
    offered.push((String::new(), None));
    offered.push((
        "New workspace\u{2026}".to_string(),
        Some(WorkspacePick::New),
    ));
    let chosen = form
        .workspace
        .unwrap_or(WorkspacePick::Root(choices.active));
    let waiting = form.workspace_waiting();
    let row = picker_row(
        app,
        view,
        form,
        "new-agent-workspace",
        "Workspace",
        "Where the agent runs. A new workspace is a git worktree on a branch of its own, made \
         before the agent starts.",
        "Active workspace",
        offered,
        Some(chosen),
        OpenList::Workspace,
        !waiting,
        window,
        cx,
        |this, pick, window, cx| this.pick_new_agent_workspace(pick, window, cx),
    );
    if chosen != WorkspacePick::New {
        return row;
    }

    let branch = workspace_field("Branch", &app.workspace_name_input, window, cx);
    let base = workspace_field("Base", &app.workspace_base_input, window, cx);
    // The fix each refusal has: a branch name nothing takes, and, for a branch checked out in a
    // Kubiq workspace, that workspace.
    let mut fixes: Vec<AnyElement> = Vec::new();
    if let Some(
        WorkspaceRefusal::CheckedOutIn { branch: taken, .. }
        | WorkspaceRefusal::BranchExists(taken),
    ) = &form.workspace_error
    {
        let held: Vec<String> = app
            .workspace_rows(choices.owner, cx)
            .unwrap_or_default()
            .iter()
            .filter_map(|row| row.branch.clone())
            .collect();
        let next = next_branch_name(taken, |name| held.iter().any(|it| it == name));
        let label = format!("Use {next}");
        fixes.push(
            ghost_button(
                "new-agent-workspace-rename",
                None,
                label,
                cx.listener(move |this, _, window, cx| {
                    this.rename_new_agent_workspace_branch(next.clone(), window, cx)
                }),
            )
            .into_any_element(),
        );
    }
    if let Some(WorkspaceRefusal::CheckedOutIn {
        workspace,
        id: Some(id),
        ..
    }) = &form.workspace_error
    {
        let id = *id;
        fixes.push(
            ghost_button(
                "new-agent-workspace-use",
                None,
                format!("Start in {workspace}"),
                cx.listener(move |this, _, window, cx| {
                    this.pick_new_agent_workspace(WorkspacePick::Root(id), window, cx)
                }),
            )
            .into_any_element(),
        );
    }

    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(row)
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .pl_2()
                .when(waiting, |this| this.opacity(0.5))
                .child(branch)
                .child(base),
        )
        .children(waiting.then(|| {
            loading(
                "new-agent-workspace-wait",
                Some("Creating the workspace\u{2026}"),
            )
            .into_any_element()
        }))
        .children(form.workspace_error.as_ref().map(|error| {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .pl_2()
                        .text_size(theme::font(theme::Family::Chrome, theme::Role::Micro))
                        .text_color(theme::danger())
                        .child(error.to_string()),
                )
                .child(div().flex().items_center().gap_2().children(fixes))
                .into_any_element()
        }))
        .into_any_element()
}

/// One labelled field of the New workspace line.
fn workspace_field(
    label: &'static str,
    input: &Entity<gpui_component::input::InputState>,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let focused = input.read(cx).focus_handle(cx).is_focused(window);
    div()
        .flex()
        .flex_1()
        .min_w(px(0.))
        .items_center()
        .gap_1p5()
        .child(
            div()
                .text_size(theme::font(theme::Family::Chrome, theme::Role::Micro))
                .text_color(theme::text_muted())
                .child(label),
        )
        .child(
            field(theme::border(), focused)
                .h(px(26.))
                .flex_1()
                .min_w(px(0.))
                .px_2()
                .child(gpui_component::input::Input::new(input).appearance(false)),
        )
        .into_any_element()
}

fn tab_strip(current: NewAgentTab, cx: &mut Context<AppState>) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap_1()
        .pb_1()
        .children(NewAgentTab::all().into_iter().map(|tab| {
            choice_pill(
                ElementId::Name(format!("new-agent-tab-{}", tab.label()).into()),
                tab.label(),
                tab == current,
                cx.listener(move |this, _, window, cx| this.set_new_agent_tab(tab, window, cx)),
            )
            .into_any_element()
        }))
        .into_any_element()
}

/// The Resume tab: a filter field, then one row per harness conversation kept on disk. Rows and
/// clicks read one list, `AppState::harness_history_shown`, so a click means the row under it.
fn resume_list(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    let focused = app
        .picker_search
        .read(cx)
        .focus_handle(cx)
        .is_focused(window);
    let small = theme::font(theme::Family::Chrome, theme::Role::Micro);
    let note = |text: &str| {
        div()
            .py_2()
            .text_size(small)
            .text_color(theme::text_faint())
            .child(text.to_string())
            .into_any_element()
    };

    let body: AnyElement = match app.harness_history_shown(cx) {
        None => div()
            .py_2()
            .child(loading(
                "new-agent-resume-loading",
                Some("Loading conversations\u{2026}"),
            ))
            .into_any_element(),
        Some(entries) if entries.is_empty() => note("No conversations to resume."),
        Some(entries) => {
            let now = chrono::Utc::now();
            crate::ui::kit::scroll_area(
                div()
                    .id("new-agent-resume-rows")
                    .flex()
                    .flex_col()
                    .max_h(px(360.))
                    .overflow_y_scroll()
                    .children(
                        entries
                            .iter()
                            .enumerate()
                            .map(|(index, entry)| resume_row(app, entry, index, now, cx)),
                    ),
            )
            .into_any_element()
        }
    };

    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    field(theme::border(), focused)
                        .h(px(30.))
                        .flex_1()
                        .px_2()
                        .child(
                            gpui_component::input::Input::new(&app.picker_search).appearance(false),
                        ),
                )
                .child(ghost_button(
                    "new-agent-resume-refresh",
                    None,
                    "Refresh",
                    cx.listener(|this, _, _, cx| this.request_harness_history(cx)),
                )),
        )
        .child(harness_pills(app, cx))
        .child(body)
        .into_any_element()
}

/// The harness filter: `All`, then one pill for each harness the conversations on disk belong to.
/// Drawn only when there is more than one harness to choose between.
fn harness_pills(app: &AppState, cx: &mut Context<AppState>) -> AnyElement {
    let types = app.harness_history_types(cx);
    if types.len() < 2 {
        return div().into_any_element();
    }
    let current = app
        .workbench
        .new_agent
        .as_ref()
        .and_then(|form| form.history_harness.clone());
    let all = choice_pill(
        "new-agent-resume-harness-all",
        "All",
        current.is_none(),
        cx.listener(|this, _, _, cx| this.set_history_harness(None, cx)),
    )
    .into_any_element();
    let pills = types.into_iter().map(|id| {
        let label = harness_label(app, &id).to_string();
        let active = current.as_deref() == Some(id.as_str());
        choice_pill(
            ElementId::Name(format!("new-agent-resume-harness-{id}").into()),
            label,
            active,
            cx.listener(move |this, _, _, cx| this.set_history_harness(Some(id.clone()), cx)),
        )
        .into_any_element()
    });
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_1()
        .child(all)
        .children(pills)
        .into_any_element()
}

/// What Kubiq kept of a conversation's options, on one line: the definition name, then a count of
/// each of MCP servers, skills and policies that is not empty. `None` when Kubiq did not run it.
fn preserved_options(track: &kubiq_proto::history::HistoryTrack) -> Option<String> {
    let count = |n: usize, one: &str, many: &str| match n {
        0 => None,
        1 => Some(format!("1 {one}")),
        n => Some(format!("{n} {many}")),
    };
    let mut parts: Vec<String> = track
        .definition
        .clone()
        .filter(|it| !it.is_empty())
        .into_iter()
        .collect();
    parts.extend(count(track.mcps.len(), "MCP", "MCPs"));
    parts.extend(count(track.skills.len(), "skill", "skills"));
    parts.extend(count(track.policies.len(), "policy", "policies"));
    (!parts.is_empty()).then(|| parts.join(" \u{b7} "))
}

/// One conversation: title, then harness, model, age, context and account on a second line, the
/// options Kubiq kept on a third and Kubiq's summary on a fourth when Kubiq ran it.
fn resume_row(
    app: &AppState,
    entry: &kubiq_proto::history::HistoryEntry,
    index: usize,
    now: chrono::DateTime<chrono::Utc>,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let title = entry
        .title
        .clone()
        .filter(|it| !it.trim().is_empty())
        .unwrap_or_else(|| {
            let id = &entry.harness_session_id;
            id.chars().take(8).collect::<String>()
        });
    let tokens = |n: u64| match n {
        1000.. => format!("{}k", n / 1000),
        n => n.to_string(),
    };
    let context = match (entry.context_tokens, entry.context_window) {
        (Some(used), Some(window)) => Some(format!("{} / {}", tokens(used), tokens(window))),
        (Some(used), None) => Some(tokens(used)),
        _ => None,
    };
    let mut parts = vec![harness_label(app, &entry.agent_type).to_string()];
    parts.extend(entry.model.clone().filter(|it| !it.is_empty()));
    parts.push(crate::state::when::relative(entry.updated_at, now));
    parts.extend(context);
    parts.extend(entry.account.clone().filter(|it| !it.is_empty()));
    let small = theme::font(theme::Family::Chrome, theme::Role::Micro);

    let mut head = div().flex().items_center().gap_2().child(elided(
        eid("new-agent-resume-title", index),
        title,
        theme::text(),
        theme::font(theme::Family::Chrome, theme::Role::Body),
    ));
    if entry.kubiq.is_some() {
        head = head.child(
            div()
                .flex_none()
                .text_size(small)
                .text_color(theme::accent())
                .child("Kubiq"),
        );
    }
    let mut lines = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w(px(0.))
        .gap_0p5()
        .child(head)
        .child(elided(
            eid("new-agent-resume-meta", index),
            parts.join(" \u{b7} "),
            theme::text_muted(),
            small,
        ));
    if let Some(options) = entry.kubiq.as_ref().and_then(preserved_options) {
        lines = lines.child(elided(
            eid("new-agent-resume-options", index),
            options,
            theme::text_muted(),
            small,
        ));
    }
    if let Some(summary) = entry
        .kubiq
        .as_ref()
        .and_then(|it| it.summary.clone())
        .filter(|it| !it.is_empty())
    {
        lines = lines.child(elided(
            eid("new-agent-resume-summary", index),
            summary,
            theme::text_faint(),
            small,
        ));
    }

    div()
        .id(eid("new-agent-resume", index))
        .px_2()
        .py_1p5()
        .flex()
        .cursor_pointer()
        .hover(|this| this.bg(theme::hover()))
        .on_click(cx.listener(move |this, _, _, cx| {
            this.resume_harness_at(index, cx);
        }))
        .child(lines)
        .into_any_element()
}

/// What the chosen definition runs on, and `Customize` beside it.
///
/// The Agents tab answers "which saved agent", and a saved agent already names its harness, its
/// model and its effort — so they are *reported* here rather than asked for, and the button is
/// what turns them back into the rows the Harness tab draws. Nothing chosen yet reports nothing:
/// there is no definition to read a harness off.
fn customize_row(app: &AppState, form: &NewAgentForm, cx: &mut Context<AppState>) -> AnyElement {
    if form.target.is_none() {
        return div().into_any_element();
    }
    let mut parts = vec![harness_label(app, &form.agent_type).to_string()];
    parts.extend(form.account.clone().filter(|it| !it.is_empty()));
    parts.extend(form.model.clone().filter(|it| !it.is_empty()));
    parts.extend(form.thinking.clone().filter(|it| !it.is_empty()));

    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .child(elided(
            "new-agent-definition-summary",
            parts.join(" \u{b7} "),
            theme::text_muted(),
            theme::font(theme::Family::Chrome, theme::Role::Meta),
        ))
        .child(ghost_button(
            "new-agent-customize",
            None,
            match form.customize {
                true => "Done",
                false => "Customize",
            },
            cx.listener(|this, _, _, cx| this.toggle_new_agent_customize(cx)),
        ))
        .into_any_element()
}

/// The harness's display name through what the host offers, falling back to the raw id — the
/// same reading `ui::settings` does of a definition's row.
fn harness_label<'a>(app: &'a AppState, agent_type: &'a str) -> &'a str {
    app.workbench
        .agent_types
        .iter()
        .find(|info| info.id == agent_type)
        .map(|info| info.label.as_str())
        .unwrap_or(agent_type)
}

/// One labelled row holding one tick box — the shape every yes/no answer on this form takes.
/// The definition form's tags: the standard ones as switches, every other tag the definition
/// carries as a removable chip, and a field to type a new one into.
fn tags_block(
    app: &AppState,
    form: &NewAgentForm,
    live: bool,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let mut chips: Vec<AnyElement> = STANDARD_AGENT_TAGS
        .iter()
        .map(|tag| {
            let colour = crate::ui::agent_definitions::role_colour(tag);
            let name = tag.to_string();
            toggle_pill(
                ElementId::Name(format!("new-agent-tag-{tag}").into()),
                *tag,
                colour,
                form.has_tag(tag),
                cx.listener(move |this, _, _, cx| {
                    if live {
                        this.toggle_new_agent_tag(name.clone(), cx);
                    }
                }),
            )
            .into_any_element()
        })
        .collect();
    chips.extend(
        form.tags
            .iter()
            .enumerate()
            .filter(|(_, tag)| !STANDARD_AGENT_TAGS.contains(&tag.as_str()))
            .map(|(index, tag)| {
                let name = tag.clone();
                removable_tag(
                    eid("new-agent-custom-tag", index),
                    eid("new-agent-custom-tag-drop", index),
                    tag.clone(),
                    tag.clone(),
                    theme::surface(),
                    theme::border(),
                    theme::text(),
                    false,
                    |_, _, _| {},
                    cx.listener(move |this, _, _, cx| {
                        if live {
                            this.toggle_new_agent_tag(name.clone(), cx);
                        }
                    }),
                )
                .into_any_element()
            }),
    );
    let focused = app
        .new_agent_tag_input
        .read(cx)
        .focus_handle(cx)
        .is_focused(window);

    div()
        .flex()
        .flex_col()
        .gap_1()
        .when(!live, |this| this.opacity(0.5))
        .child(label_hint(
            "new-agent-tags-hint",
            "Tags",
            "What this agent is for. A surface may offer only agents carrying a tag. \
             coordinator and worker are roles too: each adds the MCP servers the role needs, \
             and they cannot be unticked while the tag is on.",
        ))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .flex_wrap()
                .children(chips),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    field(theme::border(), focused)
                        .h(px(30.))
                        .flex_1()
                        .px_2()
                        .child(
                            gpui_component::input::Input::new(&app.new_agent_tag_input)
                                .appearance(false),
                        ),
                )
                .child(ghost_button(
                    "new-agent-tag-add",
                    None,
                    "Add",
                    cx.listener(move |this, _, window, cx| {
                        if live {
                            this.add_new_agent_tag(window, cx);
                        }
                    }),
                )),
        )
        .into_any_element()
}

fn flag_row(
    id: &'static str,
    label: &str,
    note: &str,
    checked: bool,
    live: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    div()
        .when(!live, |this| this.opacity(0.5))
        .child(hint_row(
            ElementId::Name(format!("{id}-hint").into()),
            label,
            note,
            div()
                .flex()
                .flex_none()
                .justify_end()
                .w(px(CONTROL_WIDTH))
                .child(check_box(id, checked, on_click))
                .into_any_element(),
        ))
        .into_any_element()
}

/// The first row's list: on the Agents tab the setups already written down, else the harness
/// entries on offer, default and named.
///
/// [`crate::state::WorkbenchState::harness_choices`] is what lists the entries, so this list and
/// every other harness list in the window read the same rows in the same order. An entry whose
/// harness is not installed here is drawn disabled rather than dropped: "not installed" is worth
/// saying, and installing it is the fix.
pub fn target_rows(app: &AppState, form: &NewAgentForm, cx: &App) -> Vec<(String, Option<Target>)> {
    // Which project this start is aimed at — the Teams toolbar's override, else the window's
    // active project — because that is what decides which definitions exist for it. A project's own
    // setups are offered here and in no other project, and a global one of the same name is the
    // one they shadow, exactly as the host will resolve the launch.
    let project = app
        .new_agent_project
        .filter(|id| app.window_projects(cx).contains(id))
        .or_else(|| app.project(cx));
    // A switched-off definition is listed on the settings screens and offered nowhere a run
    // begins, which is here.
    let definitions = app.workbench.settings.startable_definitions_in(project);
    // The Agents tab lists definitions and nothing else — a harness with no setup behind it is the
    // other tab's answer — so it builds its own rows rather than asking `harness_choices` for a
    // grouped list with one group in it. Each row says what the setup runs on, which is the
    // question the tab does not ask again.
    //
    // The project's own setups come first, then a hairline, then the global ones, each under its
    // heading — but only when there are both: a single group needs no heading to say which it is.
    // A start narrowed to tags offers only the definitions carrying one.
    if on_agents_tab(form) {
        let (mut own, mut global): (Vec<_>, Vec<_>) = definitions
            .into_iter()
            .filter(|it| form.offers(it))
            .partition(|it| it.project.is_some());
        // Raised from annotation mode: the definitions made for documents come first in each
        // group (a stable sort, so everything else keeps its order).
        if app.new_agent_for_doc.is_some() {
            for group in [&mut own, &mut global] {
                group.sort_by_key(|it| !it.has_tag(TAG_DOC));
            }
        }
        let headed = !own.is_empty() && !global.is_empty();
        let mut rows = Vec::new();
        if headed {
            rows.push(("This project".to_string(), None));
        }
        rows.extend(own.iter().map(|it| definition_row(app, it)));
        if headed {
            rows.push((String::new(), None));
            rows.push(("Global".to_string(), None));
        }
        rows.extend(global.iter().map(|it| definition_row(app, it)));
        return rows;
    }

    // Everything else — the Harness tab and the definition form — asks which tool, as whom. No
    // definition is on offer: on one it is the other tab's answer, on the other it is what the
    // form is being written as.
    //
    // The harness this form already holds is pinned on where the grouped list does not carry it —
    // a definition written against a gated ACP wire, most of all — so the trigger shows what the
    // form holds instead of falling back to "Choose a harness…".
    let held = match &form.target {
        Some(Target::Harness {
            agent_type,
            account,
        }) => Some((agent_type.as_str(), account.as_deref())),
        _ => None,
    };
    app.workbench
        .harness_choices(&app.workbench.settings.accounts, &[], held)
        .into_iter()
        .filter_map(|choice| match choice {
            HarnessChoice::Label(label) => Some((label.to_string(), None)),
            HarnessChoice::Separator => Some((String::new(), None)),
            HarnessChoice::Pair { harness, account } => {
                let harness = app.workbench.agent_types.get(harness)?;
                let target = harness.available.then(|| Target::Harness {
                    agent_type: harness.id.clone(),
                    account: Some(account.clone()),
                });
                Some((pair_label(harness, Some(&account)), target))
            }
            // The default entry: the harness on the user's own configuration, with no account.
            HarnessChoice::Harness(harness) => {
                let harness = app.workbench.agent_types.get(harness)?;
                let target = harness.available.then(|| Target::Harness {
                    agent_type: harness.id.clone(),
                    account: None,
                });
                Some((pair_label(harness, None), target))
            }
            HarnessChoice::AgentDefinition(_) => None,
        })
        .collect()
}

/// One definition on the Agents tab: its name, then what it runs on — the question the tab does
/// not ask again.
fn definition_row(
    app: &AppState,
    it: &kubiq_proto::messages::AgentDefinition,
) -> (String, Option<Target>) {
    let mut parts = vec![harness_label(app, &it.agent_type).to_string()];
    parts.extend(it.model.clone().filter(|model| !model.is_empty()));
    parts.extend(it.thinking.clone().filter(|level| !level.is_empty()));
    // A project's own setup says so in the row: the same name may mean a different definition in
    // the next project, and "visible only in the project it was created in" is only readable if
    // the row admits which one it is.
    // A harness agent (`D233`) says so, and where its copies are — as the settings list does.
    match &it.local {
        Some(local) if local.folders.is_empty() => parts.push("local".to_string()),
        Some(local) => parts.push(format!("local {}", local.folders.join(", "))),
        None if it.project.is_some() => parts.push("this project".to_string()),
        None => {}
    }
    // One with no harness to run on is drawn, not picked; [`target_tooltips`] says why.
    let target = app
        .workbench
        .local_agent_unstartable(it)
        .is_none()
        .then(|| Target::AgentDefinition(it.id.clone()));
    (
        format!("{} \u{2014} {}", it.id, parts.join(" \u{b7} ")),
        target,
    )
}

/// Why each Agents-tab row that cannot be picked is drawn that way, keyed by its label — the
/// hover on a harness agent with no usable harness.
pub fn target_tooltips(app: &AppState, form: &NewAgentForm, cx: &App) -> Vec<(String, String)> {
    if !on_agents_tab(form) {
        return Vec::new();
    }
    let project = app
        .new_agent_project
        .filter(|id| app.window_projects(cx).contains(id))
        .or_else(|| app.project(cx));
    app.workbench
        .settings
        .startable_definitions_in(project)
        .iter()
        .filter_map(|it| {
            let why = app.workbench.local_agent_unstartable(it)?;
            Some((definition_row(app, it).0, why))
        })
        .collect()
}

/// A harness and the identity it runs as — the pair the first row offers, and the one thing the
/// harness override picks. Named because it rides in a row list, and a row list of them is a type
/// nobody should have to read twice.
type Pair = (String, Option<String>);

/// One labelled row holding one dropdown.
///
/// A row with `enabled: false` is drawn faint and wired to nothing, which is what "inert" means
/// here — the list cannot open, so it cannot be picked from either. The caller narrows the rows
/// itself, because [`Picker`] does not filter, and the values ride alongside the labels so a pick
/// resolves by position in the list that was actually drawn.
#[allow(clippy::too_many_arguments)]
fn picker_row<T: Clone + PartialEq + 'static>(
    app: &AppState,
    view: &Entity<AppState>,
    form: &NewAgentForm,
    id: &'static str,
    label: &str,
    note: &str,
    placeholder: &str,
    rows: Vec<(String, Option<T>)>,
    chosen: Option<T>,
    list: OpenList,
    enabled: bool,
    window: &Window,
    cx: &App,
    pick: impl Fn(&mut AppState, T, &mut Window, &mut Context<AppState>) + 'static,
) -> AnyElement {
    let picker = picker_of(
        app,
        view,
        form,
        id,
        placeholder,
        rows,
        chosen,
        list,
        enabled,
        window,
        cx,
        pick,
    );
    control_row(id, label, note, enabled, picker)
}

/// A label with its hint on the left and a control of [`CONTROL_WIDTH`] on the right.
pub fn control_row(
    id: &str,
    label: &str,
    note: &str,
    enabled: bool,
    control: impl IntoElement,
) -> AnyElement {
    div()
        .when(!enabled, |this| this.opacity(0.5))
        .child(hint_row(
            ElementId::Name(format!("{id}-hint").into()),
            label,
            note,
            div()
                .flex_none()
                .w(px(CONTROL_WIDTH))
                .child(control)
                .into_any_element(),
        ))
        .into_any_element()
}

/// The dropdown itself, without the row around it — what the lead question draws at the body's
/// full width and what [`picker_row`] draws in the right-hand column.
///
/// `placeholder` is what the trigger reads when **no drawn row carries `chosen`** — an unanswered
/// control, for every picker here but one. The harness controls pass the held answer's own label
/// instead ([`target_control`], [`pair_control`]): a row the list draws but will not let you pick
/// carries no value, so the answer is real and unfindable at once, and a placeholder there says
/// the form is empty when it is not.
#[allow(clippy::too_many_arguments)]
fn picker_of<T: Clone + PartialEq + 'static>(
    app: &AppState,
    view: &Entity<AppState>,
    form: &NewAgentForm,
    id: &'static str,
    placeholder: &str,
    rows: Vec<(String, Option<T>)>,
    chosen: Option<T>,
    list: OpenList,
    enabled: bool,
    window: &Window,
    cx: &App,
    pick: impl Fn(&mut AppState, T, &mut Window, &mut Context<AppState>) + 'static,
) -> Picker {
    picker_in(
        view,
        &app.picker_search,
        id,
        placeholder,
        rows,
        chosen,
        form.open == Some(list),
        enabled,
        window,
        cx,
        move |this, window, cx| this.toggle_new_agent_list(list, window, cx),
        pick,
        |this, window, cx| this.dismiss_new_agent_list(window, cx),
    )
}

/// [`picker_of`] for a form of any view: the dialog of a space draws the same lists.
#[allow(clippy::too_many_arguments)]
pub fn picker_in<V: 'static, T: Clone + PartialEq + 'static>(
    view: &Entity<V>,
    search: &Entity<InputState>,
    id: &'static str,
    placeholder: &str,
    rows: Vec<(String, Option<T>)>,
    chosen: Option<T>,
    open: bool,
    enabled: bool,
    window: &Window,
    cx: &App,
    toggle: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
    pick: impl Fn(&mut V, T, &mut Window, &mut Context<V>) + 'static,
    dismiss: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
) -> Picker {
    let open = enabled && open;
    let trigger = trigger_label(&rows, &chosen, placeholder);

    let needle = search.read(cx).value().trim().to_lowercase();
    let shown: Vec<(String, Option<T>)> = if open && !needle.is_empty() {
        filtered_rows(rows, &needle)
    } else {
        rows
    };

    let disabled: Vec<usize> = shown
        .iter()
        .enumerate()
        .filter(|(_, (_, value))| value.is_none())
        .map(|(ix, _)| ix)
        .collect();
    // A heading with no words is the hairline between two groups.
    let separators: Vec<usize> = shown
        .iter()
        .enumerate()
        .filter(|(_, (label, value))| value.is_none() && label.is_empty())
        .map(|(ix, _)| ix)
        .collect();
    let selected = shown
        .iter()
        .position(|(_, value)| value.is_some() && *value == chosen);
    let values: Vec<Option<T>> = shown.iter().map(|(_, value)| value.clone()).collect();
    let labels: Vec<String> = shown.into_iter().map(|(label, _)| label).collect();

    let mut picker = Picker::new(ElementId::Name(id.into()), trigger)
        .items(labels)
        .disabled(disabled)
        .separators(separators)
        .open(open)
        .style(PickerStyle::Field)
        .above_modal();
    if let Some(selected) = selected {
        picker = picker.selected(selected);
    }
    if enabled {
        let focused = search.read(cx).focus_handle(cx).is_focused(window);
        let (on, of, off) = (view.clone(), view.clone(), view.clone());
        picker = picker
            .search(search, focused)
            .on_toggle(move |window, cx| on.update(cx, |this, cx| toggle(this, window, cx)))
            .on_pick(move |index, window, cx| {
                if let Some(Some(value)) = values.get(index).cloned() {
                    of.update(cx, |this, cx| pick(this, value, window, cx));
                }
            })
            .on_dismiss(move |window, cx| off.update(cx, |this, cx| dismiss(this, window, cx)));
    }
    picker
}

/// What a picker's trigger reads: the label of the row carrying its answer, or `unmatched` where
/// no drawn row carries it.
///
/// Its own function because the form is not the only thing that has to know — a test standing
/// where the form stands asserts what the control says, not what the list contains, and the two
/// are exactly what finding 3 pulled apart.
pub fn trigger_label<T: PartialEq>(
    rows: &[(String, Option<T>)],
    chosen: &Option<T>,
    unmatched: &str,
) -> String {
    rows.iter()
        .find(|(_, value)| value.is_some() && value == chosen)
        .map(|(label, _)| label.clone())
        .unwrap_or_else(|| unmatched.to_string())
}

/// The rows left after the search box, with each surviving group's heading still on it.
///
/// Filtering on the values alone dropped every heading and every hairline, which on this list is
/// not a cosmetic loss: `Already chosen` is the only thing saying the pinned row is what the form
/// holds rather than one more offer, and a search that removed it turned it back into an offer.
///
/// So a group keeps its heading exactly while it still has a row, and the hairlines are dropped
/// and put back **between** whichever groups survive — never leading, never trailing, never two in
/// a row.
fn filtered_rows<T>(rows: Vec<(String, Option<T>)>, needle: &str) -> Vec<(String, Option<T>)> {
    let mut groups: Vec<Vec<(String, Option<T>)>> = vec![Vec::new()];
    for row in rows {
        // A heading with no words is the hairline, and it is the group boundary rather than a row
        // of any group.
        if row.1.is_none() && row.0.is_empty() {
            groups.push(Vec::new());
        } else {
            groups.last_mut().expect("a group is always open").push(row);
        }
    }

    let mut out: Vec<(String, Option<T>)> = Vec::new();
    for group in groups {
        let (headings, offers): (Vec<_>, Vec<_>) =
            group.into_iter().partition(|(_, value)| value.is_none());
        let offers: Vec<_> = offers
            .into_iter()
            .filter(|(label, _)| subsequence(needle, label))
            .collect();
        if offers.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push((String::new(), None));
        }
        out.extend(headings);
        out.extend(offers);
    }
    out
}

/// The window's projects as picker rows, in rail order: the name, and the id a pick answers. The
/// New agent and New mission dialogs both offer this list.
pub fn project_rows(app: &AppState, cx: &App) -> Vec<(String, Option<ProjectId>)> {
    app.window_projects(cx)
        .into_iter()
        .map(|id| {
            let name = project_face(id, cx)
                .map(|face| face.name.to_string())
                .unwrap_or_else(|| "Unnamed project".to_string());
            (name, Some(id))
        })
        .collect()
}

/// The project colour of each row, for the picker's dots.
pub fn project_dots(rows: &[(String, Option<ProjectId>)], cx: &App) -> Vec<Option<gpui::Rgba>> {
    rows.iter()
        .map(|(_, id)| id.and_then(|id| project_face(id, cx)).map(|face| face.tint))
        .collect()
}

/// What a row of the **Project** list starts: the Kubiq agent, or an agent in a project.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StartIn {
    Kubiq,
    Project(ProjectId),
}

/// The **Project** row of the start dialog. A pick opens the form again for that project — see
/// [`AppState::pick_new_agent_project`].
fn project_row(
    app: &AppState,
    view: &Entity<AppState>,
    form: &NewAgentForm,
    window: &Window,
    cx: &App,
) -> AnyElement {
    // The Kubiq agent is first, because it belongs to no project (`D342`). A start that needs a tag
    // cannot be it.
    let mut rows: Vec<(String, Option<StartIn>)> = Vec::new();
    if form.tag_filter.is_empty() {
        rows.push(("Kubiq agent".to_string(), Some(StartIn::Kubiq)));
    }
    let projects = project_rows(app, cx);
    if !rows.is_empty() && !projects.is_empty() {
        rows.push((String::new(), None));
    }
    rows.extend(
        projects
            .into_iter()
            .map(|(name, id)| (name, id.map(StartIn::Project))),
    );
    // The dots go with the rows the picker draws, which the filter field narrows.
    let needle = app.picker_search.read(cx).value().trim().to_lowercase();
    let shown = match form.open == Some(OpenList::Project) && !needle.is_empty() {
        true => filtered_rows(rows.clone(), &needle),
        false => rows.clone(),
    };
    let marks: Vec<_> = shown
        .iter()
        .map(|(_, at)| (*at == Some(StartIn::Kubiq)).then_some(crate::ui::kit::KUBIQ_AGENT_ICON))
        .collect();
    let shown: Vec<(String, Option<ProjectId>)> = shown
        .into_iter()
        .map(|(name, at)| match at {
            Some(StartIn::Project(id)) => (name, Some(id)),
            _ => (name, None),
        })
        .collect();
    let dots = project_dots(&shown, cx);
    let picker = picker_of(
        app,
        view,
        form,
        "new-agent-project",
        "choose a project",
        rows,
        app.new_agent_project.map(StartIn::Project),
        OpenList::Project,
        true,
        window,
        cx,
        |this, at, window, cx| match at {
            StartIn::Kubiq => this.pick_new_agent_kubiq(cx),
            StartIn::Project(project) => this.pick_new_agent_project(project, window, cx),
        },
    )
    .dots(dots)
    .marks(marks);
    hint_row(
        "new-agent-project-hint",
        "Project",
        "The project the agent starts in. The Kubiq agent is over every open project, and it opens \
         in a side panel. The saved agents of a project and its last start fill the rest of \
         the form.",
        div()
            .flex_none()
            .w(px(CONTROL_WIDTH))
            .child(picker)
            .into_any_element(),
    )
}

/// How a harness entry reads in a row, and on the trigger above it. One function because a
/// trigger that labelled the pair differently from the row it names would read as a second answer.
fn pair_label(harness: &AgentTypeInfo, account: Option<&str>) -> String {
    match account {
        Some(account) => format!("{} \u{00b7} {account}", harness.label),
        None => harness.label.clone(),
    }
}

/// The label for the harness entry the form holds, whether or not any row will let you pick
/// it. `None` where the harness is not one this build was told about — an answer nothing can name.
fn held_harness_label(app: &AppState, form: &NewAgentForm) -> Option<String> {
    let harness = app.workbench.agent_type(&form.agent_type)?;
    Some(pair_label(harness, form.account.as_deref()))
}

/// The first control, as the form draws it: the rows, and what its trigger reads above them.
///
/// The two come back together because they are one answer to one question, and splitting them is
/// how the trigger came to say "Choose a harness…" over a list whose last row was the very thing
/// the form held. A test that stands where the form stands calls this, not [`target_rows`].
pub fn target_control(
    app: &AppState,
    form: &NewAgentForm,
    cx: &App,
) -> (Vec<(String, Option<Target>)>, String) {
    let rows = target_rows(app, form, cx);
    let trigger = match on_agents_tab(form) {
        true => trigger_label(&rows, &form.target, "Choose an agent\u{2026}"),
        // A harness the list draws unpickable — uninstalled, or a gated ACP wire — is still what
        // the form holds, so the trigger names it rather than falling back.
        false => {
            let held = matches!(form.target, Some(Target::Harness { .. }))
                .then(|| held_harness_label(app, form))
                .flatten();
            trigger_label(
                &rows,
                &form.target,
                held.as_deref().unwrap_or("Choose a harness\u{2026}"),
            )
        }
    };
    (rows, trigger)
}

/// The harness override on a definition form, the same way: its rows and its trigger.
pub fn pair_control(app: &AppState, form: &NewAgentForm) -> (Vec<(String, Option<Pair>)>, String) {
    let rows = pair_rows(app, form);
    let chosen =
        (!form.agent_type.is_empty()).then(|| (form.agent_type.clone(), form.account.clone()));
    let held = held_harness_label(app, form);
    let trigger = trigger_label(&rows, &chosen, held.as_deref().unwrap_or("Choose\u{2026}"));
    (rows, trigger)
}

/// Whether the form is asking *which saved agent* rather than *which tool, as whom* — the Agents
/// tab of a start, and nothing else: a definition form has no tabs and always asks the second.
fn on_agents_tab(form: &NewAgentForm) -> bool {
    matches!(
        (form.purpose, form.tab),
        (Purpose::Start, NewAgentTab::Agents)
    )
}

/// Every harness entry on offer, default and named, labelled as the first row labels them.
///
/// The same rows, read the same way, so overriding a definition's harness is the same gesture as
/// choosing one: a definition written against a bare harness is exactly what starting one is.
///
/// The pair the form holds is pinned on where the list does not otherwise offer it, so this
/// control never reads as unanswered while the form is answered.
pub fn pair_rows(app: &AppState, form: &NewAgentForm) -> Vec<(String, Option<Pair>)> {
    let held = (!form.agent_type.is_empty())
        .then_some((form.agent_type.as_str(), form.account.as_deref()));
    app.workbench
        .harness_choices(&app.workbench.settings.accounts, &[], held)
        .into_iter()
        .filter_map(|choice| match choice {
            HarnessChoice::Label(label) => Some((label.to_string(), None)),
            HarnessChoice::Separator => Some((String::new(), None)),
            HarnessChoice::Pair { harness, account } => {
                let harness = app.workbench.agent_types.get(harness)?;
                let value = harness
                    .available
                    .then(|| (harness.id.clone(), Some(account.clone())));
                Some((pair_label(harness, Some(&account)), value))
            }
            HarnessChoice::Harness(harness) => {
                let harness = app.workbench.agent_types.get(harness)?;
                let value = harness.available.then(|| (harness.id.clone(), None));
                Some((pair_label(harness, None), value))
            }
            HarnessChoice::AgentDefinition(_) => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows() -> Vec<(String, Option<&'static str>)> {
        vec![
            ("Configured".to_string(), None),
            ("Claude Code \u{b7} mdn".to_string(), Some("cc")),
            (String::new(), None),
            ("Default".to_string(), None),
            ("Codex".to_string(), Some("codex")),
            (String::new(), None),
            ("Already chosen".to_string(), None),
            ("Claude Code (ACP)".to_string(), Some("acp")),
        ]
    }

    fn labels<'a>(rows: &'a [(String, Option<&'static str>)]) -> Vec<&'a str> {
        rows.iter().map(|(label, _)| label.as_str()).collect()
    }

    /// A search keeps each surviving group's heading, because the heading is what the row means:
    /// `Already chosen` is the only thing saying the pinned row is the form's own answer rather
    /// than one more offer, and filtering it away turned it back into an offer.
    #[test]
    fn a_search_keeps_the_heading_over_the_rows_it_left() {
        let shown = filtered_rows(rows(), "acp");
        assert_eq!(
            labels(&shown),
            vec!["Already chosen", "Claude Code (ACP)"],
            "the one group with a row left, heading and all"
        );
    }

    /// The hairlines are dropped and put back between whichever groups survive: never leading,
    /// never trailing, never two in a row.
    #[test]
    fn a_search_leaves_no_orphaned_hairline() {
        let shown = filtered_rows(rows(), "codex");
        assert_eq!(labels(&shown), vec!["Default", "Codex"]);

        let shown = filtered_rows(rows(), "c");
        assert_eq!(
            labels(&shown),
            vec![
                "Configured",
                "Claude Code \u{b7} mdn",
                "",
                "Default",
                "Codex",
                "",
                "Already chosen",
                "Claude Code (ACP)",
            ],
            "three groups left, two hairlines between them"
        );

        assert!(
            filtered_rows(rows(), "zzz").is_empty(),
            "nothing left is nothing drawn \u{2014} not a list of headings"
        );
    }
}
