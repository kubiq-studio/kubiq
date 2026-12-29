//! The Agent definitions section: one renderer for the application settings and for a project's.
//!
//! The list is a section page: the bar carries the count and "Add agent definition", and a row's
//! Edit drills into the editor page, which draws in place of the list. The editor is the New agent
//! form ([`crate::ui::new_agent::body`]) with a name field above it. Delete is in its footer.
//!
//! At the project level the list is the project's own definitions, then the application's under
//! "From the application" with a check box each (whether this project inherits it), then the
//! project's options in a `form_group`.

use gpui::{
    AnyElement, Context, ElementId, IntoElement, ParentElement, Rgba, StatefulInteractiveElement,
    Styled, Window, div,
};
use gpui_component::IconName;
use kubiq_proto::ids::ProjectId;
use kubiq_proto::messages::{
    AgentDefinition, KUBIQ_DEFINITION, TAG_COORDINATOR, TAG_DOC, TAG_WORKER,
};

use crate::app::AppState;
use crate::ext::ids;
use crate::state::settings::SettingsSection;
use crate::theme;
use crate::theme::{Family, Role};
use crate::ui::kit::{
    ListHeader, RowAction, Width, check_box, check_box_if, delete_control, detail_banners,
    detail_footer, detail_page, form_group, ghost_button, icon_button, inline_confirm, label_hint,
    list_row, primary_button_if, record_list, row_action, row_verb, section_bar, section_page,
    setting_row, state_chip, text_field, type_tag,
};

/// Where the section is drawn.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Level {
    /// The application settings: the global definitions.
    App,
    /// The page of the Kubiq agent (`D345`): the editor of one global definition, with no list.
    Kubiq,
    /// A project the catalogue holds: its own definitions and the globals it inherits.
    Project(ProjectId),
    /// A project dialog with no record yet (create mode, or the kitchen sink's fixture).
    NoRecord,
}

impl Level {
    fn project(self) -> Option<ProjectId> {
        match self {
            Level::Project(project) => Some(project),
            _ => None,
        }
    }

    fn prefix(self) -> &'static str {
        match self {
            Level::App => "app-agent-definitions",
            Level::Kubiq => "app-kubiq-agent",
            _ => "project-agent-definitions",
        }
    }

    fn section(self) -> SettingsSection {
        match self {
            Level::App => SettingsSection(ids::AGENT_DEFINITIONS),
            Level::Kubiq => SettingsSection(ids::KUBIQ_AGENT),
            _ => SettingsSection(ids::PROJECT_AGENT_DEFINITIONS),
        }
    }
}

/// The badge ink of a definition tag: one theme token per role, a neutral one for any other tag.
pub fn role_colour(tag: &str) -> Rgba {
    match tag {
        TAG_COORDINATOR => theme::role_coordinator(),
        TAG_WORKER => theme::role_worker(),
        TAG_DOC => theme::role_doc(),
        _ => theme::role_other(),
    }
}

/// The section at `level`. `use_global` is the project's "Use the global agents" answer, as the
/// dialog holds it; the application level ignores it.
pub fn panel(
    app: &AppState,
    window: &Window,
    cx: &mut Context<AppState>,
    level: Level,
    use_global: bool,
) -> AnyElement {
    let prefix = level.prefix();
    if level != Level::NoRecord
        && let Some(form) = &app.workbench.settings.definition_form
        && form.project == level.project()
        // The form of the Kubiq agent is for its own page, and that page draws no other.
        && (level == Level::Kubiq)
            == (form.project.is_none() && form.original_id.as_deref() == Some(KUBIQ_DEFINITION))
    {
        return editor(app, window, cx, level, form.original_id.clone());
    }
    if level == Level::Kubiq {
        return kubiq_wait(app, cx);
    }

    let own: Vec<AgentDefinition> = match level {
        Level::App => app.workbench.settings.definitions.clone(),
        Level::Project(project) => app
            .workbench
            .settings
            .project_definitions
            .iter()
            .filter(|it| it.project == Some(project))
            .cloned()
            .collect(),
        Level::Kubiq | Level::NoRecord => Vec::new(),
    };

    let add = (level != Level::NoRecord).then(|| {
        let project = level.project();
        primary_button_if(
            ElementId::Name(format!("{prefix}-add").into()),
            Some(IconName::Plus),
            "Add agent definition",
            app.can_write_definition(),
            app.no_harness_reason(),
            cx.listener(move |this, _, window, cx| {
                this.open_definition_form(None, project, window, cx)
            }),
        )
        .into_any_element()
    });
    let bar = section_bar(
        prefix,
        "Agent definitions",
        // The application page has one list (its count here). A project page has two groups,
        // each with its own sub-heading and count.
        (level == Level::App).then_some(own.len()),
        None,
        None,
        add,
    );

    let mut body = Vec::new();
    body.extend(notice(app, level, cx));

    match level {
        Level::Kubiq => {}
        Level::NoRecord => {
            body.push(faint("Create the project first."));
        }
        Level::App => {
            if own.is_empty() {
                body.push(faint(
                    "No agent definitions. Add one to offer it at every start.",
                ));
            } else {
                body.push(rows(app, prefix, &own, cx));
            }
        }
        Level::Project(project) => {
            body.push(crate::ui::kit::section_note(
                "Offered only in this project. Forgetting the project deletes them.",
            ));
            let own_rows = own
                .iter()
                .map(|definition| own_row(app, prefix, definition, cx))
                .collect();
            body.push(record_list(
                &format!("{prefix}-own"),
                ListHeader {
                    title: "Project definitions".into(),
                    count: own.len(),
                    filter: None,
                    add: None,
                },
                own_rows,
                faint("No agent definitions of this project's own."),
            ));
            // The options sit above the inherited list: they decide what that list offers.
            body.push(options(app, prefix, level.project(), use_global, cx));
            body.push(inherited_list(app, prefix, project, &own, cx));
        }
    }
    if level == Level::NoRecord {
        body.push(options(app, prefix, level.project(), use_global, cx));
    }

    section_page(prefix, bar, body)
}

/// The page of the Kubiq agent before its definition arrived.
fn kubiq_wait(app: &AppState, cx: &mut Context<AppState>) -> AnyElement {
    let prefix = Level::Kubiq.prefix();
    let mut body: Vec<AnyElement> = notice(app, Level::Kubiq, cx).into_iter().collect();
    body.push(faint(if app.can_write_definition() {
        "Loading\u{2026}"
    } else {
        app.no_harness_reason()
    }));
    section_page(
        prefix,
        section_bar(prefix, "Kubiq agent", None, None, None, None),
        body,
    )
}

/// The host's last refusal for the level's section, as its banner: over the list, and over the
/// editor page that replaces it.
fn notice(app: &AppState, level: Level, cx: &mut Context<AppState>) -> Option<AnyElement> {
    crate::ui::settings::section_banner(
        app,
        &format!("{}-error", level.prefix()),
        level.section(),
        cx,
    )
}

fn faint(text: &'static str) -> AnyElement {
    div()
        .text_size(theme::font(Family::Chrome, Role::Label))
        .text_color(theme::text_faint())
        .child(text)
        .into_any_element()
}

fn rows(
    app: &AppState,
    prefix: &str,
    definitions: &[AgentDefinition],
    cx: &mut Context<AppState>,
) -> AnyElement {
    let rows: Vec<AnyElement> = definitions
        .iter()
        .map(|definition| own_row(app, prefix, definition, cx))
        .collect();
    div().flex().flex_col().children(rows).into_any_element()
}

/// What a row's detail line says: `Codex · gpt-5 · plan · 2 MCPs`, then the description.
fn summary(app: &AppState, definition: &AgentDefinition) -> String {
    let mut parts = vec![harness_label(app, &definition.agent_type).to_string()];
    parts.extend(definition.account.clone().filter(|it| !it.is_empty()));
    parts.extend(definition.model.clone().filter(|it| !it.is_empty()));
    parts.extend(
        definition
            .mode
            .as_deref()
            .filter(|it| !it.is_empty())
            .map(|mode| mode_label(app, &definition.agent_type, mode).to_string()),
    );
    match definition.mcps.len() {
        0 => {}
        1 => parts.push("1 MCP".to_string()),
        n => parts.push(format!("{n} MCPs")),
    }
    match definition.skills.len() {
        0 => {}
        1 => parts.push("1 skill".to_string()),
        n => parts.push(format!("{n} skills")),
    }
    if let Some(local) = &definition.local
        && !local.folders.is_empty()
    {
        parts.push(local.folders.join(", "));
    }
    parts.extend(definition.description.clone().filter(|it| !it.is_empty()));
    parts.join(" \u{b7} ")
}

/// The type tags a row wears: its tags, and "Local" for a harness agent.
fn marks(definition: &AgentDefinition) -> Vec<AnyElement> {
    let mut marks: Vec<AnyElement> = definition.tags.iter().map(|tag| type_tag(tag)).collect();
    if definition.local.is_some() {
        marks.push(type_tag("Local"));
    }
    marks
}

/// A check box column beside a list row.
fn with_check(check: AnyElement, row: AnyElement) -> AnyElement {
    div()
        .w_full()
        .flex()
        .items_center()
        .gap_2()
        .child(check)
        .child(div().flex_1().min_w(gpui::px(0.)).child(row))
        .into_any_element()
}

/// One definition of this level's own: the on/off check box, the name, the summary, Edit, Clone.
fn own_row(
    app: &AppState,
    prefix: &str,
    definition: &AgentDefinition,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let key = format!("{prefix}-{}", definition.id);
    let toggle = definition.clone();
    let edit = definition.clone();
    let clone_id = definition.id.clone();
    let scope = definition.project;
    let disabled = definition.disabled;
    let check = check_box(
        ElementId::Name(format!("{key}-on").into()),
        !definition.disabled,
        cx.listener(move |this, _, _, cx| this.toggle_definition_disabled(toggle.clone(), cx)),
    )
    .tooltip(move |window, cx| {
        gpui_component::tooltip::Tooltip::new(if disabled {
            "Off: not offered at a start"
        } else {
            "On: offered at a start"
        })
        .build(window, cx)
    })
    .into_any_element();
    // The one quick verb (Clone) and Edit. Delete is in the editor's footer.
    let actions = vec![
        row_verb(
            ElementId::Name(format!("{key}-clone").into()),
            "Clone",
            true,
            "",
            cx.listener(move |this, _, _, cx| this.clone_definition(clone_id.clone(), scope, cx)),
        ),
        row_action(
            ElementId::Name(format!("{key}-edit").into()),
            RowAction::Edit,
            cx.listener(move |this, _, window, cx| {
                // The Kubiq agent has a page of its own.
                if edit.id == KUBIQ_DEFINITION && edit.project.is_none() {
                    this.open_kubiq_settings(cx);
                } else {
                    this.open_definition_form(Some(edit.clone()), None, window, cx);
                }
            }),
        )
        .into_any_element(),
    ];
    with_check(
        check,
        list_row(
            ElementId::Name(key.into()),
            &definition.id,
            &summary(app, definition),
            marks(definition),
            actions,
        ),
    )
}

/// The application's definitions, as a project lists them, each with the project's tick.
fn inherited_list(
    app: &AppState,
    prefix: &str,
    project: ProjectId,
    own: &[AgentDefinition],
    cx: &mut Context<AppState>,
) -> AnyElement {
    let globals = app.workbench.settings.definitions.clone();
    let scope = app.workbench.settings.definition_scope(project);
    let rows: Vec<AnyElement> = globals
        .iter()
        .map(|definition| {
            let shadowed = own.iter().any(|it| it.id == definition.id);
            let inherited = scope.use_global || scope.allowed.iter().any(|it| it == &definition.id);
            let state = Inherited {
                project,
                shadowed,
                inherited,
                use_global: scope.use_global,
            };
            inherited_row(app, prefix, definition, state, cx)
        })
        .collect();
    record_list(
        &format!("{prefix}-inherited"),
        ListHeader {
            title: "From the application".into(),
            count: globals.len(),
            filter: None,
            add: None,
        },
        rows,
        faint("No application agent definitions."),
    )
}

/// What a project says about one global: which project, whether its own definition shadows the
/// global, whether the global is offered, and whether the project uses every global.
#[derive(Clone, Copy)]
struct Inherited {
    project: ProjectId,
    shadowed: bool,
    inherited: bool,
    use_global: bool,
}

/// One global, as a project lists it. **The tick is the project's answer**, not the global's
/// state: it writes the id into, or out of, the project's allow-list. It is disabled, with the
/// reason, while the project uses every global, when the project shadows the global with its own
/// of the same name, and when the global is off. A global is edited where it was written: the
/// only verb here is Clone to project.
fn inherited_row(
    app: &AppState,
    prefix: &str,
    definition: &AgentDefinition,
    state: Inherited,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let Inherited {
        project,
        shadowed,
        inherited,
        use_global,
    } = state;
    let key = format!("{prefix}-global-{}", definition.id);
    let reason = if shadowed {
        Some("Replaced by this project's own definition of the same name")
    } else if definition.disabled {
        Some("Off in the application settings")
    } else if use_global {
        Some("\u{201c}Use the global agents\u{201d} is on")
    } else {
        None
    };
    let toggle_id = definition.id.clone();
    let check = check_box_if(
        ElementId::Name(format!("{key}-on").into()),
        inherited && !(shadowed || definition.disabled),
        reason.is_none(),
        reason.unwrap_or_default(),
        cx.listener(move |this, _, _, cx| {
            this.set_project_definition_inherited(project, toggle_id.clone(), !inherited, cx);
        }),
    )
    .into_any_element();
    let mut chips = marks(definition);
    if shadowed {
        chips.push(type_tag("Replaced"));
    } else if definition.disabled {
        chips.push(state_chip("Off", theme::warning(), 1.0).into_any_element());
    }
    let actions = if shadowed {
        Vec::new()
    } else {
        let clone_id = definition.id.clone();
        vec![row_verb(
            ElementId::Name(format!("{key}-clone").into()),
            "Clone to project",
            true,
            "",
            cx.listener(move |this, _, _, cx| {
                this.clone_definition(clone_id.clone(), Some(project), cx)
            }),
        )]
    };
    with_check(
        check,
        list_row(
            ElementId::Name(key.into()),
            &definition.id,
            &summary(app, definition),
            chips,
            actions,
        ),
    )
}

/// A project's options, under the lists: whether it uses every global, and its harness agents.
fn options(
    app: &AppState,
    prefix: &str,
    project: Option<ProjectId>,
    use_global: bool,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let mut rows = vec![setting_row(
        "Use the global agents",
        "Offer every application agent definition. Untick to choose them one by one.",
        check_box(
            ElementId::Name(format!("{prefix}-use-global").into()),
            use_global,
            cx.listener(|this, _, _, cx| this.toggle_definitions_use_global(cx)),
        )
        .into_any_element(),
    )];
    if let Some(project) = project {
        let current = app
            .workbench
            .settings
            .definition_scope(project)
            .harness_agents;
        rows.push(setting_row(
            "Use harness agents",
            "Also list agent definitions from this project's harness folders, marked Local.",
            check_box(
                ElementId::Name(format!("{prefix}-harness-agents-show").into()),
                current.show,
                cx.listener(move |this, _, _, cx| {
                    let mut next = current;
                    next.show = !next.show;
                    this.set_project_harness_agents(project, next, cx);
                }),
            )
            .into_any_element(),
        ));
        let sync = div()
            .flex()
            .items_center()
            .gap_1()
            .children(current.sync.then(|| {
                icon_button(
                    ElementId::Name(format!("{prefix}-harness-agents-sync-now").into()),
                    IconName::RotateCw,
                    "Sync now",
                    false,
                    cx.listener(move |this, _, _, cx| {
                        this.sync_project_harness_agents(project, cx)
                    }),
                )
            }))
            .child(check_box(
                ElementId::Name(format!("{prefix}-harness-agents-sync").into()),
                current.sync,
                cx.listener(move |this, _, _, cx| {
                    let mut next = current;
                    next.sync = !next.sync;
                    this.set_project_harness_agents(project, next, cx);
                }),
            ))
            .into_any_element();
        rows.push(setting_row(
            "Sync agents between harnesses",
            "Copy agent definitions between this project's harness folders. The newest copy wins.",
            sync,
        ));
    }
    form_group("Options", rows)
}

/// The add-or-edit page: the name, the New agent form's questions, what the agent starts with,
/// then the pinned footer. `original` is the id being edited, `None` for a new definition.
fn editor(
    app: &AppState,
    window: &Window,
    cx: &mut Context<AppState>,
    level: Level,
    original: Option<String>,
) -> AnyElement {
    let prefix = level.prefix();
    let name = app.definition_id_input.read(cx).value().trim().to_string();
    let ready = !name.is_empty()
        && app
            .workbench
            .settings
            .definition_form
            .as_ref()
            .is_some_and(|form| !form.agent_type.is_empty());
    let crumb = match (&original, name.is_empty()) {
        (Some(_), false) => name.clone(),
        _ => "New agent definition".to_string(),
    };
    let detail = &app.workbench.settings.detail;
    let view = cx.entity();

    let confirm = detail.confirm_back.then(|| {
        inline_confirm(
            &format!("{prefix}-discard"),
            "Discard unsaved changes?",
            "Discard",
            "Keep editing",
            false,
            cx.listener(|this, _, _, cx| this.close_definition_form(cx)),
            cx.listener(|this, _, _, cx| this.detail_keep(cx)),
        )
    });
    let banner = detail_banners([confirm, notice(app, level, cx)]);
    let project = level.project();
    let kubiq = level == Level::Kubiq;
    let delete = original.filter(|_| !kubiq).map(|id| {
        delete_control(
            prefix,
            "this agent definition",
            detail.confirm_delete,
            cx.listener(|this, _, _, cx| this.detail_ask_delete(cx)),
            cx.listener(move |this, _, _, cx| this.delete_definition(id.clone(), project, cx)),
            cx.listener(|this, _, _, cx| this.detail_keep(cx)),
        )
    });
    // The Kubiq agent always has a definition, so its page has a reset in the place of Delete.
    let reset = kubiq.then(|| reset_control(prefix, detail.confirm_delete, cx));
    let footer = detail_footer(
        prefix,
        ready,
        "Name and harness are required.",
        delete.or(reset),
        cx.listener(|this, _, _, cx| this.close_definition_form(cx)),
        cx.listener(|this, _, _, cx| this.save_new_agent_definition(cx)),
    );

    let name_row = div()
        .flex()
        .flex_col()
        .gap_2()
        .child(label_hint(
            format!("{prefix}-name-hint"),
            "Name",
            "What to call this agent definition. Saving over an existing name replaces it.",
        ))
        .child(text_field(
            format!("{prefix}-name"),
            &app.definition_id_input,
            Width::Fill,
            window,
            cx,
        ))
        .into_any_element();
    let launch = form_group(
        "Starts with",
        vec![crate::ui::new_agent::footer_row(
            app,
            div().into_any_element(),
            cx,
        )],
    );
    let first = match kubiq {
        true => crate::ui::kit::section_note(
            "The agent over every open project. A change applies to its next conversation. Close \
             the one that runs and start the agent again to use it.",
        ),
        false => name_row,
    };
    let crumb = if kubiq { "Kubiq agent" } else { &crumb };
    let page = detail_page(
        prefix,
        &["Agent definitions", crumb],
        move |_, _, cx| {
            view.update(cx, |this, cx| {
                let values = this.definition_form_values(cx);
                if this.detail_may_leave(values, cx) {
                    this.close_definition_form(cx);
                }
            })
        },
        banner,
        vec![first, crate::ui::new_agent::body(app, window, cx), launch],
        footer,
    );
    // Enter and ⌘⏎ save, the way they do on the New agent modal. The extra-folders dialog is
    // painted at the window root (`ui::shell`).
    crate::ui::new_agent::confirmable(div().size_full().child(page), cx).into_any_element()
}

/// The footer's reset of the Kubiq agent, or its question once pressed.
fn reset_control(prefix: &str, confirming: bool, cx: &mut Context<AppState>) -> AnyElement {
    if confirming {
        return inline_confirm(
            &format!("{prefix}-reset"),
            "Replace all these settings with the defaults?",
            "Reset",
            "Keep",
            true,
            cx.listener(|this, _, _, cx| this.reset_kubiq_definition(cx)),
            cx.listener(|this, _, _, cx| this.detail_keep(cx)),
        );
    }
    ghost_button(
        ElementId::Name(format!("{prefix}-reset").into()),
        Some(IconName::Undo),
        "Reset to defaults",
        cx.listener(|this, _, _, cx| this.detail_ask_delete(cx)),
    )
    .into_any_element()
}

/// A mode's display name, through the harness's own list — the raw value when the harness is gone
/// or no longer offers it.
fn mode_label<'a>(app: &'a AppState, agent_type: &str, mode: &'a str) -> &'a str {
    app.workbench
        .agent_types
        .iter()
        .find(|info| info.id == agent_type)
        .and_then(|info| info.modes.iter().find(|choice| choice.value == mode))
        .map(|choice| choice.name.as_str())
        .unwrap_or(mode)
}

/// The harness's display name — the raw id when the host does not list that harness.
fn harness_label<'a>(app: &'a AppState, agent_type: &'a str) -> &'a str {
    app.workbench
        .agent_types
        .iter()
        .find(|info| info.id == agent_type)
        .map(|info| info.label.as_str())
        .unwrap_or(agent_type)
}
