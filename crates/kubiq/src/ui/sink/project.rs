//! Project settings: the sink's fixture page, and the dialog a real project raises.
//!
//! **The kit's modal is one question at `MODAL_WIDTH`; this layout is a form with a nav.** The
//! shape is the same shape: square, `surface_raised`, a coloured left edge. On the sink it is
//! drawn on the page so the whole of it can be looked at. Over the workbench it is the same
//! dialog, raised after a folder is chosen or from the titlebar's 3-dot, with only General
//! enabled and the path immutable.

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, Context, ElementId, Entity, Focusable as _, FontWeight, InteractiveElement,
    IntoElement, ParentElement, Rgba, SharedString, Stateful, StatefulInteractiveElement, Styled,
    Window, anchored, deferred, div, point, px,
};
use gpui_component::input::InputState;
use gpui_component::{Icon, IconName};

use kubiq_proto::ids::ProjectId;
use kubiq_proto::kb::KbSourceState;
use kubiq_proto::projects::{IndexChange, IndexLevel, MissionTermChange, StorageMode};
use kubiq_proto::settings::DronePreset;
use kubiq_proto::work::Status;

use crate::app::AppState;
use crate::ext::settings::{
    self as ext_settings, SectionCtx, SectionGate, SettingsContainer, SettingsSectionSpec, Tier,
    register,
};
use crate::ext::{Registry, SlotId, ids};
use crate::state::git::head_label;
use crate::state::navigator::subsequence;
use crate::state::node::RootKind;
use crate::state::settings::ToolEditScope;
use crate::state::sink::DroneField;
use crate::state::sink::{
    ColourField, PROJECT_BRANCH, PROJECT_MARK, PROJECT_PATH, ProjectNav, hex_string,
};
use crate::state::workbench::{ProjectLeave, ProjectSettingsMode};
use crate::state::{Layer, MenuId, RailMode, WindowRegistry};
use crate::theme;
use crate::theme::{Family, Role};
use crate::ui::board::status_colour;
use crate::ui::hsv;
use crate::ui::kit::{
    DialogSpec, KubiqIcon, ListHeader, NavGroup, Picker, PickerStyle, RowAction,
    Status as NoticeKind, Width, banner, check_box, choice_group, elided, form_group, ghost_button,
    heading, icon_button, label_block, list_row_with, mono, nav_item, pill_row, primary_button,
    record_list, removable_tag, row_action, section_bar, section_page, setting_row,
    setting_row_status, settings_split, state_chip, status_line, text_field, toggle_pill,
    toggle_pill_if,
};
use crate::ui::sink::style::input_on;
use crate::ui::{handler, indexed};

/// Which copy of the dialog is being drawn. The sink is a fixture; Live is create or edit.
///
/// Public because it is half of [`SectionCtx`]: a section is drawn against one of the two copies,
/// and a contributed section has to be able to tell which.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Form {
    Sink,
    Live,
}

impl Form {
    fn prefix(self) -> &'static str {
        match self {
            Form::Sink => "sink-project",
            Form::Live => "project-settings",
        }
    }
}

fn colour_of(app: &AppState, form: Form) -> ColourField {
    match form {
        Form::Sink => app.sink.project.colour,
        Form::Live => app
            .workbench
            .project_settings
            .as_ref()
            .map(|settings| settings.colour)
            .unwrap_or(ColourField::NONE),
    }
}

fn form_name(app: &AppState, form: Form) -> &Entity<InputState> {
    match form {
        Form::Sink => &app.sink_project_name,
        Form::Live => &app.rename_input,
    }
}

fn form_hex(app: &AppState, form: Form) -> &Entity<InputState> {
    match form {
        Form::Sink => &app.sink_project_hex,
        Form::Live => &app.project_form_hex,
    }
}

fn form_path(app: &AppState, form: Form, cx: &gpui::App) -> String {
    match form {
        Form::Sink => PROJECT_PATH.to_string(),
        Form::Live => match app.workbench.project_settings.as_ref().map(|s| &s.mode) {
            Some(ProjectSettingsMode::Create { path }) => path.clone(),
            Some(ProjectSettingsMode::Edit { project }) => WindowRegistry::read(cx)
                .project(*project)
                .map(|entry| entry.record.path.clone())
                .unwrap_or_default(),
            None => String::new(),
        },
    }
}

/// Abbreviate a path under the user's home directory to `~`, the way a shell prompt does.
/// Only the home directory itself, or a path under it, is rewritten — `/Users/mdnother` is not
/// mistaken for a child of `/Users/mdn` by a naive prefix check. Display-only: nothing stored or
/// sent is ever the abbreviated form.
pub fn home_abbreviated(path: &str) -> String {
    let Ok(home) = std::env::var("HOME") else {
        return path.to_string();
    };
    let home = home.trim_end_matches('/');
    if home.is_empty() {
        return path.to_string();
    }
    if path == home {
        return "~".to_string();
    }
    match path.strip_prefix(home) {
        Some(rest) if rest.starts_with('/') => format!("~{rest}"),
        _ => path.to_string(),
    }
}

fn form_mark(app: &AppState, form: Form, cx: &gpui::App) -> String {
    // An override typed into the Initials field wins outright, the same rule the rail's own
    // badge follows for a saved record — see `ui/rail.rs`'s `project_badges`.
    let override_text = app.project_initials_input.read(cx).value().to_string();
    if !override_text.is_empty() {
        return override_text;
    }
    match form {
        Form::Sink => PROJECT_MARK.to_string(),
        Form::Live => {
            let name = form_name(app, form).read(cx).value();
            let mut chars = name.chars().filter(|c| c.is_alphanumeric());
            match (chars.next(), chars.next()) {
                (Some(a), Some(b)) => format!("{a}{b}").to_lowercase(),
                (Some(a), None) => a.to_lowercase().to_string(),
                _ => "?".to_string(),
            }
        }
    }
}

pub fn render(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    div()
        .id("sink-project")
        .flex()
        .flex_1()
        .min_w(px(0.))
        .min_h(px(0.))
        .items_center()
        .justify_center()
        .bg(theme::app_bg())
        .p_6()
        .child(dialog(app, window, cx, Form::Sink))
        .into_any_element()
}

/// The same dialog, over the window, after a folder is chosen or from the titlebar's 3-dot.
pub fn overlay(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    // A drill-in page drawn below re-registers its Back for Escape; none drawn leaves none.
    crate::ui::kit::clear_detail_back(window);
    let viewport = window.viewport_size();
    // The bottom rung of the window's overlay stack: everything this page raises is painted over
    // it, and a click inside any of them is outside *this* panel's bounds. `AppState::covered`
    // answers for all of them at once — dropping the page from under a question takes the project
    // that question is about with it.
    let panel = dialog(app, window, cx, Form::Live).on_mouse_down_out(cx.listener(
        |this, _, window, cx| {
            if this.covered(Layer::ProjectSettings) {
                return;
            }
            this.leave_project_settings(ProjectLeave::Close, window, cx)
        },
    ));

    deferred(
        anchored().position(point(px(0.), px(0.))).child(
            div()
                .id("project-settings")
                .w(viewport.width)
                .h(viewport.height)
                .flex()
                .items_center()
                .justify_center()
                .bg(theme::scrim())
                .occlude()
                .on_mouse_move(
                    cx.listener(|this, event: &gpui::MouseMoveEvent, window, cx| {
                        this.drag_settings_resize(event, window, cx)
                    }),
                )
                .on_mouse_up(
                    gpui::MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.end_settings_resize(cx)),
                )
                .child(panel),
        ),
    )
    .priority(2)
    .into_any_element()
}

fn dialog(
    app: &AppState,
    window: &Window,
    cx: &mut Context<AppState>,
    form: Form,
) -> Stateful<gpui::Div> {
    let colour = current_rgba(app, form);
    let prefix = form.prefix();
    let spec = DialogSpec {
        id: prefix.into(),
        edge: colour,
        mark: Some(header_mark(app, form, colour, cx)),
        title: form_title(app, form, cx).into(),
        subtitle: Some(path_line(app, form, cx)),
        on_close: match form {
            Form::Sink => Box::new(|_, _, _| {}),
            Form::Live => Box::new(cx.listener(|this, _, window, cx| {
                this.leave_project_settings(ProjectLeave::Close, window, cx)
            })),
        },
        size: (form == Form::Live)
            .then_some(app.workbench.settings.ui.settings_size)
            .flatten(),
        grip: (form == Form::Live).then(|| {
            crate::ui::kit::resize_grip(
                prefix,
                cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| {
                    this.start_settings_resize(event, window, cx)
                }),
            )
        }),
    };
    crate::ui::kit::dialog(spec, window, || {
        settings_split(
            prefix,
            // The live dialog has a search box; the sink's fixture answers to everything.
            (form == Form::Live)
                .then(|| crate::ui::kit::settings_search(&app.project_settings_search, window, cx)),
            nav(app, form, cx),
            body(app, window, cx, form),
            window,
        )
    })
}

/// The project's name as the header shows it: the record's, or the draft's while creating.
fn form_title(app: &AppState, form: Form, cx: &gpui::App) -> String {
    let name = match (
        form,
        app.workbench.project_settings.as_ref().map(|s| &s.mode),
    ) {
        (Form::Live, Some(ProjectSettingsMode::Edit { project })) => WindowRegistry::read(cx)
            .project(*project)
            .map(|entry| entry.record.name.clone())
            .unwrap_or_default(),
        _ => form_name(app, form).read(cx).value().trim().to_string(),
    };
    if name.is_empty() {
        "New project".to_string()
    } else {
        name
    }
}

/// The header's colour mark: the project's colour with its rail initials on it.
fn header_mark(app: &AppState, form: Form, colour: Rgba, cx: &gpui::App) -> AnyElement {
    div()
        .size(px(28.))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .bg(colour)
        .child(
            mono(form_mark(app, form, cx), theme::on_accent())
                .text_size(theme::font(Family::Chrome, Role::Meta))
                .font_weight(FontWeight::SEMIBOLD),
        )
        .into_any_element()
}

/// The header's second line: the project's path, elided, and the fixture's branch.
fn path_line(app: &AppState, form: Form, cx: &gpui::App) -> AnyElement {
    let prefix = form.prefix();
    let path = home_abbreviated(&form_path(app, form, cx));
    div()
        .flex()
        .min_w(px(0.))
        .items_center()
        .gap_1()
        .child(
            elided(
                ElementId::Name(format!("{prefix}-path").into()),
                path,
                theme::text_faint(),
                theme::font(Family::Chrome, Role::Meta),
            )
            .min_w(px(0.)),
        )
        .when(form == Form::Sink, |this| {
            this.child(
                mono("·", theme::text_faint()).text_size(theme::font(Family::Chrome, Role::Meta)),
            )
            .child(
                mono(PROJECT_BRANCH, theme::text_faint())
                    .flex_none()
                    .text_size(theme::font(Family::Chrome, Role::Meta)),
            )
        })
        .into_any_element()
}

/// The dialog's nav rows, one [`NavGroup`] per registry group under its label. The column and its
/// scroll are [`settings_split`]'s, shared with the application overlay.
fn nav(app: &AppState, form: Form, cx: &mut Context<AppState>) -> Vec<NavGroup> {
    let current = match form {
        Form::Sink => app.sink.project.nav,
        Form::Live => app
            .workbench
            .project_settings
            .as_ref()
            .map(|settings| settings.nav)
            .unwrap_or_default(),
    };
    let prefix = form.prefix();
    // The live dialog follows the Experimental switches; the sink's fixture answers to everything.
    let settings = &app.workbench.settings;
    let mut groups = Vec::new();
    for &group in SettingsContainer::Project.groups() {
        let mut selected = None;
        let rows: Vec<AnyElement> = ext_settings::project_sections()
            .iter()
            .filter(|spec| spec.group == group)
            // A fixture-only section is not a row the live dialog greys out — it is a row the
            // live dialog does not have (`T-231`).
            .filter(|spec| form == Form::Sink || spec.gate != SectionGate::SinkOnly)
            .filter(|spec| {
                form == Form::Sink || spec.listed(&settings.ui, &settings.project_filter)
            })
            .enumerate()
            .map(|(ix, spec)| {
                let item = ProjectNav(spec.id);
                if item == current {
                    selected = Some(ix);
                }
                // The gate is the one answer `AppState::set_sink_project_nav` also asks. A section
                // that needs a record is still a row: without one it draws `requires_record`.
                let enabled = spec.gate.enabled(form);
                nav_item(
                    ElementId::Name(format!("{prefix}-nav-{}", spec.label).into()),
                    (spec.icon)(),
                    spec.label,
                    item == current,
                    enabled,
                    cx.listener(move |this, _, window, cx| match form {
                        Form::Live => {
                            this.leave_project_settings(ProjectLeave::Nav(item), window, cx)
                        }
                        Form::Sink => this.set_sink_project_nav(item, cx),
                    }),
                )
                .disabled_reason("Not available in this dialog.")
                .into_any_element()
            })
            .collect();
        if rows.is_empty() {
            continue;
        }
        let mut nav_group = NavGroup::new(rows).selected(selected);
        if let Some(label) = SettingsContainer::group_label(group) {
            nav_group = nav_group.label(label);
        }
        groups.push(nav_group);
    }
    if groups.is_empty() {
        groups.push(NavGroup::new(vec![crate::ui::settings::no_match()]));
    }
    groups
}

/// The dialog's own eight sections, registered into the settings container (`D180`).
///
/// The base's side of `X4`, the same as `ui::settings::sections` is for the overlay: one spec
/// type, two container instances, and the base is the first contributor to both.
pub fn sections(reg: &mut Registry<SettingsSectionSpec>) {
    // The group is written once, here at the call, and stamped onto the spec — see the twin
    // comment in `ui::settings::sections`.
    let mut add = |group: SlotId, mut spec: SettingsSectionSpec| {
        spec.group = group;
        register(reg, spec);
    };

    add(
        ids::SETTINGS_PROJECT_CORE,
        section(
            ids::PROJECT_GENERAL,
            "General",
            &[
                "name",
                "about",
                "colour",
                "color",
                "project path",
                "folder",
                "rail initials",
                "storage",
                "project data",
                "repositories",
                "git",
                "modes",
            ],
            || Icon::new(IconName::Settings),
            |ctx, window, cx| general(ctx.app, window, cx, ctx.form),
        ),
    );
    add(
        ids::SETTINGS_PROJECT_CORE,
        SettingsSectionSpec {
            gate: SectionGate::WithRecord,
            on_show: Some(AppState::on_show_project_tools),
            ..section(
                ids::PROJECT_TOOLS,
                "Tools",
                &["runners", "commands", "scripts", "run"],
                || Icon::new(IconName::Play),
                |ctx, window, cx| project_tools(ctx.app, window, cx, ctx.form),
            )
        },
    );
    add(
        ids::SETTINGS_PROJECT_CORE,
        SettingsSectionSpec {
            gate: SectionGate::WithRecord,
            ..section(
                ids::PROJECT_AGENT_DEFINITIONS,
                "Agent definitions",
                &["agents", "setups", "use the global agents", "inherited"],
                // The rail's own Agents mark, the same one the app-wide section wears.
                || Icon::new(KubiqIcon::ModeAgents),
                |ctx, window, cx| agent_definitions(ctx.app, ctx.form, window, cx),
            )
        },
    );
    add(
        ids::SETTINGS_PROJECT_CORE,
        SettingsSectionSpec {
            gate: SectionGate::WithRecord,
            on_show: Some(AppState::on_show_project_catalog),
            ..section(
                ids::PROJECT_SKILLS,
                "Skills",
                &["catalog", "catalogue", "agent skills"],
                || Icon::new(IconName::BookOpen),
                |ctx, window, cx| project_catalog(ctx, CatalogPage::Skills, window, cx),
            )
        },
    );
    add(
        ids::SETTINGS_PROJECT_CORE,
        SettingsSectionSpec {
            gate: SectionGate::WithRecord,
            on_show: Some(AppState::on_show_project_catalog),
            ..section(
                ids::PROJECT_MCP_SERVERS,
                "MCP servers",
                &["mcp", "tools", "servers", "catalog", "catalogue"],
                || Icon::new(KubiqIcon::SettingsMcp),
                |ctx, window, cx| project_catalog(ctx, CatalogPage::Mcp, window, cx),
            )
        },
    );
    add(
        ids::SETTINGS_PROJECT_CORE,
        SettingsSectionSpec {
            gate: SectionGate::WithRecord,
            ..section(
                ids::PROJECT_TASKS,
                "Tasks",
                &[
                    "board",
                    "boards",
                    "tasks",
                    "kanban",
                    "mission term",
                    "index",
                ],
                // The rail's own Tasks mark, so the row that configures the board and the rail
                // that opens it read as the same thing — `Databases` below takes its icon for the
                // same reason.
                || Icon::new(KubiqIcon::ModeTasks),
                |ctx, window, cx| tasks(ctx.app, window, cx, ctx.form),
            )
        },
    );
    // A project on another machine is one that the interface dials, and a page cannot.
    if !crate::IN_PAGE {
        add(
            ids::SETTINGS_PROJECT_CORE,
            SettingsSectionSpec {
                gate: SectionGate::WithRecord,
                // Which machine the folder is on: a drone origin, so experimental with the drones.
                tier: Tier::Experimental,
                ..section(
                    ids::PROJECT_REMOTE,
                    "Remote",
                    &[
                        "remote",
                        "drone",
                        "where this folder is",
                        "reached through",
                        "machine",
                        "lifetime",
                        "ssh",
                    ],
                    // The application's Remote mark: the question this panel asks is *which machine*.
                    || Icon::new(KubiqIcon::HostRemote),
                    |ctx, window, cx| remote(ctx.app, window, cx, ctx.form),
                )
            },
        );
    }

    add(
        ids::SETTINGS_PROJECT_CONTENT,
        SettingsSectionSpec {
            gate: SectionGate::WithRecord,
            ..section(
                ids::PROJECT_KB,
                "Knowledge base",
                &["knowledge base", "kb", "documents", "sources", "notes"],
                // Not the rail's KB mark: that is the open book Skills already wears in this nav.
                || Icon::new(KubiqIcon::SettingsKb),
                |ctx, window, cx| kb(ctx.app, ctx.form, window, cx),
            )
        },
    );
    add(
        ids::SETTINGS_PROJECT_CONTENT,
        SettingsSectionSpec {
            gate: SectionGate::WithRecord,
            // The connections come from the host, so arriving at the page is when they are asked
            // for — a project that has not opted into the DB mode has not asked before.
            on_show: Some(AppState::on_show_project_db),
            ..section(
                ids::PROJECT_DB,
                "Databases",
                &[
                    "database",
                    "databases",
                    "sql",
                    "connections",
                    "postgres",
                    "sqlite",
                ],
                // The rail's own DB mark, for `Tasks`' reason.
                || Icon::new(KubiqIcon::ModeDb),
                |ctx, window, cx| crate::ui::db::settings::render(ctx.app, ctx.form, window, cx),
            )
        },
    );
    add(
        ids::SETTINGS_PROJECT_CONTENT,
        SettingsSectionSpec {
            gate: SectionGate::WithRecord,
            // Asked on arrival, for the Databases section's reason.
            on_show: Some(AppState::on_show_project_storage),
            ..section(
                ids::PROJECT_STORAGE,
                "Storage",
                &[
                    "storage", "s3", "bucket", "azure", "blob", "sftp", "objects", "files",
                ],
                // The rail's own Storage mark.
                || Icon::new(KubiqIcon::ModeStorage),
                |ctx, window, cx| crate::ui::store::settings::render(ctx.app, ctx.form, window, cx),
            )
        },
    );
    add(
        ids::SETTINGS_PROJECT_CONTENT,
        SettingsSectionSpec {
            gate: SectionGate::WithRecord,
            // Asked on arrival, for the Databases section's reason.
            on_show: Some(AppState::on_show_project_apis),
            ..section(
                ids::PROJECT_API,
                "APIs",
                &["api", "http", "rest", "request", "collection", "openapi"],
                // The rail's own API mark.
                || Icon::new(KubiqIcon::ModeApi),
                |ctx, window, cx| crate::ui::api::settings::render(ctx.app, ctx.form, window, cx),
            )
        },
    );
    add(
        ids::SETTINGS_PROJECT_CONTENT,
        SettingsSectionSpec {
            gate: SectionGate::SinkOnly,
            ..section(
                ids::PROJECT_DOCUMENTATION,
                "Documentation",
                &["docs", "documentation", "pages"],
                || Icon::new(IconName::BookOpen),
                |_, _, _| documentation(),
            )
        },
    );
    add(
        ids::SETTINGS_PROJECT_CONTENT,
        SettingsSectionSpec {
            gate: SectionGate::SinkOnly,
            ..section(
                ids::PROJECT_INTEGRATIONS,
                "Integrations",
                &["integrations", "services", "network"],
                || Icon::new(IconName::Network),
                |_, _, _| integrations(),
            )
        },
    );
}

/// One dialog section, with the fields most of them do not vary already filled in. `group` is a
/// placeholder that `sections`' own `add` stamps over.
fn section(
    id: SlotId,
    label: &'static str,
    keywords: &'static [&'static str],
    icon: fn() -> Icon,
    render: fn(&SectionCtx<'_>, &Window, &mut Context<AppState>) -> AnyElement,
) -> SettingsSectionSpec {
    SettingsSectionSpec {
        id,
        container: SettingsContainer::Project,
        group: ids::SETTINGS_PROJECT_CORE,
        label,
        icon,
        gate: SectionGate::Always,
        tier: Tier::Stable,
        keywords,
        on_show: None,
        render,
    }
}

/// The project the live dialog is editing, when it is editing one.
fn project_of(app: &AppState) -> Option<ProjectId> {
    match app.workbench.project_settings.as_ref().map(|s| &s.mode) {
        Some(ProjectSettingsMode::Edit { project }) => Some(*project),
        _ => None,
    }
}

fn body(app: &AppState, window: &Window, cx: &mut Context<AppState>, form: Form) -> AnyElement {
    let nav = match form {
        Form::Sink => app.sink.project.nav,
        Form::Live => app
            .workbench
            .project_settings
            .as_ref()
            .map(|settings| settings.nav)
            .unwrap_or_default(),
    };
    let ctx = SectionCtx {
        app,
        form,
        project: project_of(app),
    };
    match nav.spec() {
        // A section that needs a record says so while the project is being created, with a way
        // back to General, where it is created.
        Some(spec) if spec.gate.wants_record(form, ctx.project.is_some()) => {
            let id = format!("{}-needs-record", form.prefix());
            crate::ui::kit::section_page(
                &id,
                section_bar(&id, spec.label, None, None, None, None),
                vec![crate::ui::kit::requires_record(cx.listener(
                    |this, _, window, cx| {
                        this.leave_project_settings(
                            ProjectLeave::Nav(ProjectNav(ids::PROJECT_GENERAL)),
                            window,
                            cx,
                        )
                    },
                ))],
            )
        }
        // The live dialog draws no section whose tier is switched off; the fixture draws all.
        Some(spec) if form == Form::Sink || app.workbench.settings.ui.offers(spec.tier) => {
            (spec.render)(&ctx, window, cx)
        }
        // Nothing is registered under the nav's id — a second edition removed the section the
        // dialog was left on. Draws nothing rather than falling back to another page.
        _ => div().into_any_element(),
    }
}

/// A label and its note over a control that needs the row's whole width: a tag list, a swatch
/// strip, the repository list. [`setting_row`] is the one for a control that sits beside its label.
fn stacked(label: &str, note: &str, control: AnyElement) -> AnyElement {
    div()
        .w_full()
        .py_3()
        .flex()
        .flex_col()
        .gap_2()
        .border_b_1()
        .border_color(theme::border())
        .child(label_block(label, note))
        .child(control)
        .into_any_element()
}

/// The git repositories inside this project: the project's own root, always managed and never a
/// switchable row, then one row per [`kubiq_proto::git::GitNested`] the last working-tree walk
/// found. Ticking one sends the whole list at once, the same rule `search_excludes_row`'s controls
/// follow — see `AppState::set_project_managed_repos`.
///
/// Reads the window's own data for the project the *form* names, not for the one on screen — this
/// dialog is raised from the projects list as well, for a project the window holds without showing
/// — because which repositories exist is what a walk found and not what the shared record says. A
/// project this window does not hold has had no walk, and the list says so rather than claiming
/// the project holds nothing.
fn repos_row(app: &AppState, project: ProjectId, cx: &mut Context<AppState>) -> Option<AnyElement> {
    const NOTE: &str = "Git repositories in this project. Tick one to show it in the explorer and on the Git \
         screen.";
    let Some(open) = app.held_project(project) else {
        return Some(stacked(
            "Repositories",
            NOTE,
            div()
                .text_size(theme::font(Family::Chrome, Role::Label))
                .text_color(theme::text_faint())
                .child("Open this project to list the repositories inside it.")
                .into_any_element(),
        ));
    };
    let own_head = open.git.as_ref().map(|overview| head_label(&overview.head));
    let repos = open.git_repos.clone();

    let mut rows: Vec<AnyElement> = Vec::new();
    if let Some(head) = own_head {
        rows.push(
            div()
                .flex()
                .items_center()
                .gap_2()
                .py_1()
                .child(
                    mono(".".to_string(), theme::text())
                        .flex_none()
                        .text_size(theme::font(Family::Chrome, Role::Body)),
                )
                .child(elided(
                    "project-repo-own-head",
                    head,
                    theme::text_faint(),
                    theme::font(Family::Chrome, Role::Meta),
                ))
                .child(
                    div()
                        .flex_none()
                        .text_size(theme::font(Family::Chrome, Role::Meta))
                        .text_color(theme::text_faint())
                        .child("this project's own repository"),
                )
                .into_any_element(),
        );
    }

    if repos.is_empty() {
        rows.push(
            div()
                .text_size(theme::font(Family::Chrome, Role::Label))
                .text_color(theme::text_faint())
                .child("No other repositories found inside the project.")
                .into_any_element(),
        );
    } else {
        for repo in &repos {
            let rel_path = repo.rel_path.clone();
            let managed = repo.managed;
            let toggled = rel_path.clone();
            let id = ElementId::Name(format!("project-repo-{rel_path}").into());
            rows.push(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .py_1()
                    .child(elided(
                        ElementId::Name(format!("project-repo-path-{rel_path}").into()),
                        rel_path.clone(),
                        theme::text(),
                        theme::font(Family::Chrome, Role::Body),
                    ))
                    .when(repo.submodule, |this| {
                        this.child(
                            div()
                                .flex_none()
                                .text_size(theme::font(Family::Chrome, Role::Meta))
                                .text_color(theme::text_faint())
                                .child("submodule"),
                        )
                    })
                    .child(check_box(
                        id,
                        managed,
                        cx.listener(move |this, _, _, cx| {
                            this.toggle_project_managed_repo(project, toggled.clone(), cx)
                        }),
                    ))
                    .into_any_element(),
            );
        }
    }

    Some(stacked(
        "Repositories",
        NOTE,
        div().flex().flex_col().children(rows).into_any_element(),
    ))
}

/// The project this form is editing, where there is one.
///
/// Only a project that already exists can carry an override: the Sink form and the Create mode are
/// both about a project with no record yet, and there is nothing to override until there is.
fn form_project(app: &AppState, form: Form, _cx: &gpui::App) -> Option<ProjectId> {
    match form {
        Form::Sink => None,
        Form::Live => match app.workbench.project_settings.as_ref().map(|s| &s.mode) {
            Some(ProjectSettingsMode::Edit { project }) => Some(*project),
            _ => None,
        },
    }
}

/// Where this project keeps its own data: Kubiq's config folder, or a `.kubiq/` inside the project.
///
/// **Chosen at creation, and moved from here afterwards.** Creating picks a mode that rides on the
/// `AddProject`; an existing project's pills send `SetProjectStorage`, which is a migration rather
/// than a setting — the host copies the tree across two unrelated roots, rewrites the pointer as
/// its commit point, and **refuses outright while a pane or a conversation is running in the
/// project**. So the row never swaps optimistically: the pills keep drawing the record's own mode,
/// the mode asked for is named as pending underneath, and what comes back is either the new
/// directory or the refusal in full. See `StorageMode`, `D173`, and
/// `AppState::set_project_storage`.
fn storage_row(app: &AppState, form: Form, cx: &mut Context<AppState>) -> Option<AnyElement> {
    // Only the live panel asks this; the kitchen sink's copy has no folder behind it to make.
    if form != Form::Live {
        return None;
    }
    let settings = app.workbench.project_settings.as_ref()?;
    let mode = match &settings.mode {
        ProjectSettingsMode::Create { .. } => None,
        ProjectSettingsMode::Edit { project } => Some((
            *project,
            WindowRegistry::read(cx).project(*project)?.record.storage,
        )),
    };
    let creating = mode.is_none();
    // What is true right now — the record's mode, never the pending one.
    let current = mode.map_or(app.create_storage, |(_, storage)| storage);
    let pending = settings.storage_pending;
    // One ask at a time: a move in flight leaves both pills inert until it is answered.
    let waiting = pending.is_some();

    let note = if creating {
        "Config folder: outside the project. In the project: in .kubiq/, which you can commit."
    } else {
        "Where this project's tasks and settings are kept. Stop all agents and terminals in the \
         project before you switch."
    };

    let wants = [StorageMode::KubiqManaged, StorageMode::ProjectManaged];
    let mut control = div().flex().flex_col().gap_1p5().child(choice_group(
        "project-storage",
        &[
            ("Kubiq's config folder", None),
            ("In the project (.kubiq/)", None),
        ],
        wants.iter().position(|want| *want == current).unwrap_or(0),
        true,
        indexed(&cx.entity(), move |this, ix, _, cx| {
            // One ask at a time: a move in flight takes no second click.
            let Some(want) = wants.get(ix).copied() else {
                return;
            };
            if waiting {
                return;
            }
            match mode {
                None => this.set_create_storage(want, cx),
                // Asking for the mode it is already in is a no-op here rather than a message:
                // the host answers it as a success that touches no disk, and a row that
                // flickered "moving…" for a click that changes nothing is noise.
                Some((project, storage)) if storage != want => {
                    this.set_project_storage(project, want, cx)
                }
                Some(_) => {}
            }
        }),
    ));

    // The pending line, the refusal and the directory are one slot: the move is either in flight,
    // or it failed, or it is done, and only the last two can be drawn together with the mode.
    if let Some(want) = pending {
        control = control.child(status_line(
            NoticeKind::Pending,
            &format!("Moving this project's data to {}\u{2026}", label_of(want)),
        ));
    } else if let Some(error) = settings.storage_error.as_ref() {
        control = control.child(status_line(
            NoticeKind::Error,
            &format!("Move failed: {error}. Your data did not move."),
        ));
    } else if let Some(dir) = settings.storage_dir.as_ref() {
        control = control.child(
            elided(
                "project-storage-dir",
                dir.clone(),
                theme::text_faint(),
                theme::font(Family::Chrome, Role::Meta),
            )
            .w_full(),
        );
    }

    Some(setting_row(
        "Project data",
        note,
        control.into_any_element(),
    ))
}

/// What a storage mode is called in the panel. The pills' own labels, so the pending and refusal
/// lines name a mode the same way the control the user clicked does.
fn label_of(storage: StorageMode) -> &'static str {
    match storage {
        StorageMode::KubiqManaged => "Kubiq's config folder",
        StorageMode::ProjectManaged => "the project's own .kubiq/",
    }
}

/// This project's own runnable tools, on top of the machine-wide rows.
///
/// Sent immediately on every save or remove, the same rule `index_row`'s choice follows — see
/// `AppState::set_project_tools`. Only a project that already exists can carry tools: the Sink
/// form is about a project with no record yet and draws nothing, and the live dialog's create
/// mode never reaches here (the shell draws `requires_record`).
fn project_tools(
    app: &AppState,
    window: &Window,
    cx: &mut Context<AppState>,
    form: Form,
) -> AnyElement {
    let Some(project) = form_project(app, form, cx) else {
        return div().into_any_element();
    };
    crate::ui::tools::panel(app, window, cx, ToolEditScope::Project(project))
}

/// This project's indexing level: four choices, because "follow the default" is one of them and is
/// not the same as happening to match it today.
fn index_row(app: &AppState, project: ProjectId, cx: &mut Context<AppState>) -> Option<AnyElement> {
    let record = WindowRegistry::read(cx).project(project)?.record.clone();
    let default = app.workbench.settings.host.index_level;

    let default_label = match default {
        IndexLevel::None => "Default (off)",
        IndexLevel::Light => "Default (full text)",
        IndexLevel::Full => "Default (full text + symbols)",
    };
    let wants = [
        None,
        Some(IndexLevel::None),
        Some(IndexLevel::Light),
        Some(IndexLevel::Full),
    ];

    Some(setting_row(
        "Keep an index",
        "Overrides the application setting. Off: every search reads all files.",
        choice_group(
            "project-index",
            &[
                (default_label, None),
                ("Off", None),
                ("Full text", None),
                ("Full text + symbols", None),
            ],
            wants
                .iter()
                .position(|want| *want == record.index)
                .unwrap_or(0),
            true,
            indexed(&cx.entity(), move |this, ix, _, cx| {
                let Some(want) = wants.get(ix) else {
                    return;
                };
                let change = match want {
                    None => IndexChange::Inherit,
                    Some(level) => IndexChange::Set(*level),
                };
                this.set_project_index(project, change, cx)
            }),
        )
        .into_any_element(),
    ))
}

/// This project's own word for a mission: the application-wide default, or a word of its own —
/// [`MissionTermChange`]'s shape, the same pair of answers [`index_row`] draws for the indexing
/// level. "Default" sends `Inherit` at once, the way every choice here does; "Custom" seeds the
/// field with what is held today and reveals it, and typing into the field commits on Enter and
/// on blur through `AppState::set_project_mission_term_from_field`, which reports "Saved".
fn mission_term_row(
    app: &AppState,
    project: ProjectId,
    window: &Window,
    cx: &mut Context<AppState>,
) -> Option<AnyElement> {
    let record = WindowRegistry::read(cx).project(project)?.record.clone();
    let default = app.workbench.settings.host.mission_term.clone();
    let overriding = record.mission_term.is_some();
    let default_label = format!("Default ({default})");

    let mut column = div().flex().flex_col().gap_1p5().child(choice_group(
        "project-mission-term",
        &[(default_label.as_str(), None), ("Custom", None)],
        usize::from(overriding),
        true,
        crate::ui::indexed(&cx.entity(), move |this, ix, window, cx| match ix {
            0 => this.set_project_mission_term(project, MissionTermChange::Inherit, cx),
            _ if !overriding => this.begin_project_mission_term_override(project, window, cx),
            _ => {}
        }),
    ));
    if overriding {
        column = column.child(text_field(
            "project-mission-term-field",
            &app.project_mission_term_input,
            Width::Fill,
            window,
            cx,
        ));
    }
    let status = app
        .workbench
        .settings
        .field_notices
        .get(crate::state::settings::FIELD_PROJECT_MISSION_TERM)
        .filter(|notice| notice.shown())
        .map(|notice| (notice.kind, notice.text.as_str()));

    Some(setting_row_status(
        "Mission term",
        "This project's word for mission.",
        column.into_any_element(),
        status,
    ))
}

/// A list of patterns as tags, in a wrapping row. Taking one off asks in place first
/// (`row_confirm`, keyed `<key>:<pattern>`), because a pattern typed once is gone for good. The
/// key names the pattern rather than its index, so a list that changes under the question never
/// moves it onto another pattern.
fn pattern_tags(
    app: &AppState,
    project: ProjectId,
    key: &str,
    patterns: &[String],
    empty: &str,
    remove: fn(&mut AppState, ProjectId, String, &mut Context<AppState>),
    cx: &mut Context<AppState>,
) -> AnyElement {
    if patterns.is_empty() {
        return div()
            .text_size(theme::font(Family::Chrome, Role::Label))
            .text_color(theme::text_faint())
            .child(SharedString::from(empty.to_string()))
            .into_any_element();
    }
    let pending = app.workbench.settings.row_confirm.as_deref();
    let tags = patterns.iter().enumerate().map(|(index, pattern)| {
        let ask = format!("{key}:{pattern}");
        removable_tag(
            ElementId::Name(format!("{key}-tag-{index}").into()),
            ElementId::Name(format!("{key}-remove-{index}").into()),
            pattern.clone(),
            pattern.clone(),
            theme::surface(),
            theme::border(),
            theme::text(),
            false,
            |_, _, _| {},
            cx.listener(move |this, _, _, cx| this.ask_row_delete(ask.clone(), cx)),
        )
        .into_any_element()
    });
    let confirm = patterns
        .iter()
        .find(|pattern| pending == Some(format!("{key}:{pattern}").as_str()))
        .map(|pattern| {
            let removed = pattern.clone();
            crate::ui::kit::row_delete_confirm(
                &format!("{key}:{pattern}"),
                "this pattern",
                cx.listener(move |this, _, _, cx| {
                    this.keep_row(cx);
                    remove(this, project, removed.clone(), cx)
                }),
                cx.listener(|this, _, _, cx| this.keep_row(cx)),
            )
        });
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(pill_row(tags))
        .children(confirm)
        .into_any_element()
}

/// This project's search excludes: gitignore-style patterns and folders, on top of the
/// application's own list and the ignore rules the project already carries. Each removes with a
/// click, confirmed in place; a folder picker and a field for the wildcards a picker cannot
/// express both add one.
///
/// Sent immediately on every add or remove, the same rule `index_row`'s choice follows — see
/// `AppState::set_project_search_excludes`.
fn search_excludes_row(
    app: &AppState,
    project: ProjectId,
    window: &Window,
    cx: &mut Context<AppState>,
) -> Option<AnyElement> {
    let excludes = WindowRegistry::read(cx)
        .project(project)?
        .record
        .search_excludes
        .clone();

    Some(stacked(
        "Search excludes",
        "Folders and gitignore-style patterns this project's own searches skip. \
         Both *.log and **/build work.",
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(pattern_tags(
                app,
                project,
                "project-exclude",
                &excludes,
                "Nothing excluded beyond the application's own list.",
                AppState::remove_project_search_exclude,
                cx,
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(text_field(
                        "project-exclude-field",
                        &app.project_exclude_input,
                        Width::Fixed(px(220.)),
                        window,
                        cx,
                    ))
                    .child(ghost_button(
                        "project-exclude-add",
                        Some(IconName::Plus),
                        "Add",
                        cx.listener(|this, _, window, cx| {
                            this.add_project_search_exclude_from_field(window, cx)
                        }),
                    ))
                    .children((!crate::IN_PAGE).then(|| {
                        ghost_button(
                            "project-exclude-add-folder",
                            Some(IconName::FolderOpen),
                            // Opens the system folder dialog, a step outside the page.
                            "Add folder\u{2026}", // settings-lint: allow
                            cx.listener(|this, _, _, cx| this.choose_project_search_exclude(cx)),
                        )
                    })),
            )
            .into_any_element(),
    ))
}

/// This project's hidden entries: names and gitignore-style patterns the explorer does not draw.
/// Each removes with a click, confirmed in place; a field adds one. Sent immediately on every add
/// or remove, the same rule `search_excludes_row` follows — see `AppState::set_project_hidden`.
fn hidden_row(
    app: &AppState,
    project: ProjectId,
    window: &Window,
    cx: &mut Context<AppState>,
) -> Option<AnyElement> {
    let hidden = WindowRegistry::read(cx)
        .project(project)?
        .record
        .hidden
        .clone();

    Some(stacked(
        "Hidden entries",
        "Names and gitignore-style patterns the explorer does not draw. \
         Both __pycache__ and *.pyc work.",
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(pattern_tags(
                app,
                project,
                "project-hidden",
                &hidden,
                "Nothing hidden.",
                AppState::remove_project_hidden,
                cx,
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(text_field(
                        "project-hidden-field",
                        &app.project_hidden_input,
                        Width::Fixed(px(220.)),
                        window,
                        cx,
                    ))
                    .child(ghost_button(
                        "project-hidden-add",
                        Some(IconName::Plus),
                        "Add",
                        cx.listener(|this, _, window, cx| {
                            this.add_project_hidden_from_field(window, cx)
                        }),
                    )),
            )
            .into_any_element(),
    ))
}

/// The project's knowledge base: one row per configured source, and the one way to add another.
///
/// A record list with drill-ins: Add opens the "New source" page and a row's Edit opens that
/// source's page (`ui::kb::source_form`), each drawn in place of the list.
///
/// **A knowledge base hangs off a record**, so the sink's fixture page draws the bar alone: there
/// is no project for a source to belong to. The live dialog's create mode never reaches here (the
/// shell draws `requires_record`).
///
/// Every edit is sent as it is made, the same rule `search_excludes_row` follows — the whole list
/// rides one message, so a removal and a filter edit are each one fact rather than three.
fn kb(app: &AppState, form: Form, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    let live_record = form == Form::Live
        && matches!(
            app.workbench
                .project_settings
                .as_ref()
                .map(|settings| &settings.mode),
            Some(ProjectSettingsMode::Edit { .. })
        );
    if live_record {
        if app.workbench.kb_source.is_some() {
            return crate::ui::kb::source_form::page(app, window, cx);
        }
        if let Some(source) = app.workbench.kb_edit {
            return crate::ui::kb::source_form::edit_page(app, source, window, cx);
        }
    }

    // One list: its count is on the bar, and the list has no sub-heading.
    let count = live_record
        .then(|| app.kb(cx).map(|kb| kb.sources.len()))
        .flatten();
    let bar = section_bar(
        "project-kb",
        "Knowledge base",
        count,
        None,
        None,
        live_record.then(|| {
            primary_button(
                "project-kb-add-source",
                Some(IconName::Plus),
                "Add source",
                cx.listener(|this, _, window, cx| this.open_kb_source_form(window, cx)),
            )
            .into_any_element()
        }),
    );
    if !live_record {
        return section_page("project-kb", bar, Vec::new());
    }

    let sources = app.kb(cx).map(|kb| &kb.sources);
    let root = crate::ui::explorer::kb_root(app, cx);
    let count = count.unwrap_or(0);
    let rows: Vec<AnyElement> = sources
        .map(|sources| {
            sources
                .iter()
                .map(|view| {
                    let id = view.id();
                    // The state is a chip; the error is long text, so it wraps under the row.
                    let chips: Vec<AnyElement> = state_line(&view.status.state)
                        .0
                        .map(|word| {
                            state_chip(word, state_colour(&view.status.state), 1.0)
                                .into_any_element()
                        })
                        .into_iter()
                        .collect();
                    let failure = match &view.status.state {
                        KbSourceState::Failed { error } => {
                            Some(crate::ui::kit::status_line(NoticeKind::Error, error))
                        }
                        _ => None,
                    };
                    list_row_with(
                        crate::ui::eid("project-kb-row", id),
                        view.name(),
                        &view.origin_in(root.as_deref()),
                        chips,
                        vec![
                            row_action(
                                crate::ui::eid("project-kb-edit", id),
                                RowAction::Edit,
                                cx.listener(move |this, _, window, cx| {
                                    this.open_kb_source_edit(id, window, cx)
                                }),
                            )
                            .into_any_element(),
                        ],
                        failure,
                    )
                })
                .collect()
        })
        .unwrap_or_default();

    section_page(
        "project-kb",
        bar,
        vec![
            div()
                .text_size(theme::font(Family::Chrome, Role::Meta))
                .text_color(theme::text_muted())
                .child(
                    "Where this project's documents come from: a folder, a git repository or a \
                     Kubiq wiki.",
                )
                .into_any_element(),
            record_list(
                "project-kb",
                ListHeader::untitled(count, None),
                rows,
                div()
                    .text_size(theme::font(Family::Chrome, Role::Label))
                    .text_color(theme::text_faint())
                    .child("No sources configured. Add one to read its documents here.")
                    .into_any_element(),
            ),
        ],
    )
}

/// A source's state as the settings row says it: the word the chip carries. `Ready` says nothing
/// — every row would carry it.
fn state_line(state: &KbSourceState) -> (Option<String>, Rgba) {
    (
        match state {
            KbSourceState::Ready => None,
            KbSourceState::Pending => Some("pending".into()),
            KbSourceState::Syncing { detail } => Some(detail.clone()),
            KbSourceState::Failed { .. } => Some("failed".into()),
            KbSourceState::Locked { .. } => Some("locked".into()),
        },
        state_colour(state),
    )
}

/// The colour from the status group a state earns.
fn state_colour(state: &KbSourceState) -> Rgba {
    match state {
        KbSourceState::Ready | KbSourceState::Pending => theme::text_faint(),
        KbSourceState::Syncing { .. } | KbSourceState::Locked { .. } => theme::warning(),
        KbSourceState::Failed { .. } => theme::danger(),
    }
}

fn general(app: &AppState, window: &Window, cx: &mut Context<AppState>, form: Form) -> AnyElement {
    let picked = colour_of(app, form);
    let colour = picked.swatch;
    let custom = picked.custom;
    let current = current_rgba(app, form);
    let prefix = form.prefix();
    let name_input = form_name(app, form);

    let swatches: Vec<AnyElement> = (0..theme::project_colour_count())
        .map(|index| {
            let mut swatch = div()
                .id(ElementId::Name(format!("{prefix}-swatch-{index}").into()))
                .size(px(22.))
                .flex_none()
                .cursor_pointer()
                .bg(theme::project_colour(index));
            if custom.is_none() && index == colour {
                swatch = swatch.border_2().border_color(theme::text());
            }
            swatch
                .tooltip(move |window, cx| {
                    gpui_component::tooltip::Tooltip::new(colour_name(index)).build(window, cx)
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.set_sink_project_colour(index, window, cx)
                }))
                .into_any_element()
        })
        .collect();

    let label = match custom {
        Some(rgb) => hex_string(rgb),
        None => colour_name(colour).to_string(),
    };

    let mut colour_control = div().flex().flex_col().gap_2().child(
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .children(swatches)
            .child(icon_button(
                ElementId::Name(format!("{prefix}-custom-colour").into()),
                IconName::Palette,
                "Custom colour",
                picked.picker_open || custom.is_some(),
                cx.listener(|this, _, window, cx| this.toggle_sink_colour_picker(window, cx)),
            ))
            .child(
                div()
                    .size(px(22.))
                    .flex_none()
                    .bg(current)
                    .border_1()
                    .border_color(theme::border()),
            )
            .child(
                mono(label, theme::text_muted()).text_size(theme::font(Family::Chrome, Role::Meta)),
            )
            // The rail initials sit beside the colour: both say how the project looks.
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .ml_4()
                    .child(
                        div()
                            .text_size(theme::font(Family::Chrome, Role::Meta))
                            .text_color(theme::text_muted())
                            .child("Rail initials"),
                    )
                    .child(
                        text_field(
                            ElementId::Name(format!("{prefix}-initials").into()),
                            &app.project_initials_input,
                            Width::Fixed(px(64.)),
                            window,
                            cx,
                        )
                        .tooltip(|window, cx| {
                            gpui_component::tooltip::Tooltip::new(
                                "Up to 3 letters for the rail badge. Empty: taken from the name.",
                            )
                            .build(window, cx)
                        }),
                    ),
            ),
    );
    if picked.picker_open {
        colour_control = colour_control.child(colour_picker(app, window, cx, form));
    }

    // The path is not a row: the dialog header shows it.
    let identity = form_group(
        "Identity",
        vec![
            setting_row(
                "Project name",
                "Shown in the title chip, the project switcher and every agent prompt.",
                text_field(
                    ElementId::Name(format!("{prefix}-name").into()),
                    name_input,
                    Width::Fill,
                    window,
                    cx,
                )
                .into_any_element(),
            ),
            stacked(
                "Color",
                "Tints the title chip, the active rails and this project's icon, so windows \
                 stay distinguishable when several projects are open.",
                colour_control.into_any_element(),
            ),
        ],
    );

    let storage_rows: Vec<AnyElement> = [
        storage_row(app, form, cx),
        form_project(app, form, cx).and_then(|project| index_row(app, project, cx)),
        form_project(app, form, cx)
            .and_then(|project| search_excludes_row(app, project, window, cx)),
        form_project(app, form, cx).and_then(|project| hidden_row(app, project, window, cx)),
        form_project(app, form, cx).and_then(|project| repos_row(app, project, cx)),
    ]
    .into_iter()
    .flatten()
    .collect();

    let mut content = div().flex().flex_col().gap_4().pt_3().child(identity);
    if !storage_rows.is_empty() {
        content = content.child(form_group("Storage and search", storage_rows));
    }
    content = content.children(
        (form == Form::Live)
            .then(|| modes_block(app, false, cx))
            .flatten(),
    );
    content = content.children(
        (form == Form::Live)
            .then(|| sections_block(app, cx))
            .flatten(),
    );

    let id = format!("{prefix}-general");
    crate::ui::kit::form_page(
        &id,
        Some(section_bar(&id, "General", None, None, None, None)),
        vec![content.into_any_element()],
        general_footer(app, form, cx),
    )
}

/// General's pinned footer: Cancel and Save for the name, the colour and the initials — the only
/// draft on the page; everything else applies on change. While creating, Save is "Create project".
fn general_footer(app: &AppState, form: Form, cx: &mut Context<AppState>) -> AnyElement {
    let id = format!("{}-general", form.prefix());
    if form == Form::Sink {
        return crate::ui::kit::draft_footer(
            &id,
            "Save",
            true,
            "",
            cx.listener(|this, _, window, cx| this.reset_sink_project(window, cx)),
            |_, _, _| {},
        );
    }
    if let Some(footer) = discard_footer(app, &id, cx) {
        return footer;
    }
    let mode = app.workbench.project_settings.as_ref().map(|s| &s.mode);
    // Editing a temporary project is its first real save: the dialog is the same "Edit" mode, but
    // the button still says what is about to happen.
    let creating = match mode {
        Some(ProjectSettingsMode::Create { .. }) => true,
        Some(ProjectSettingsMode::Edit { project }) => WindowRegistry::read(cx)
            .project(*project)
            .is_some_and(|entry| entry.record.temporary),
        None => false,
    };
    let unnamed = app.rename_input.read(cx).value().trim().is_empty();
    crate::ui::kit::draft_footer(
        &id,
        if creating { "Create project" } else { "Save" },
        !unnamed,
        "Give the project a name first.",
        cx.listener(|this, _, window, cx| this.cancel_project_draft(window, cx)),
        cx.listener(|this, _, _, cx| this.commit_project_settings(cx)),
    )
}

/// The leave guard's question, in place of a draft footer while it is up.
fn discard_footer(app: &AppState, id: &str, cx: &mut Context<AppState>) -> Option<AnyElement> {
    let asking = app
        .workbench
        .project_settings
        .as_ref()
        .is_some_and(|settings| settings.confirm_discard.is_some());
    asking.then(|| {
        crate::ui::kit::discard_confirm(
            id,
            cx.listener(|this, _, window, cx| this.discard_project_drafts(window, cx)),
            cx.listener(|this, _, _, cx| this.keep_editing_project(cx)),
        )
    })
}

/// Which rail modes one scope switches: every mode as a toggle pill, lit when it is on screen.
/// The last one lit is drawn disabled, so the rail is never empty.
///
/// Two callers split the modes by rail group (`RailMode::is_app`): `app` is the application's modes, which the
/// Appearance page offers and which are stored app-wide (`UiSettings::hidden_modes`); the rest
/// are project settings', stored in the open project's own view blob.
/// `None` when this half has no modes to show.
pub(crate) fn modes_block(
    app: &AppState,
    app_scope: bool,
    cx: &mut Context<AppState>,
) -> Option<AnyElement> {
    // The creation dialog edits a draft that lands on the new project; the open project's own
    // modes are not its to change.
    let creating = !app_scope
        && matches!(
            app.workbench.project_settings.as_ref().map(|s| &s.mode),
            Some(ProjectSettingsMode::Create { .. })
        );
    let modes: Vec<(RailMode, bool)> = RailMode::every()
        // A tab of another mode has no switch of its own (`D342`).
        .filter(|mode| mode.entry() == *mode && mode.is_app() == app_scope)
        .map(|mode| {
            let on = if creating {
                app.create_mode_enabled(mode, cx)
            } else {
                app.mode_enabled(mode, cx)
            };
            (mode, on)
        })
        .collect();
    if modes.is_empty() {
        return None;
    }
    let lit = modes.iter().filter(|(_, on)| *on).count();
    let tiles: Vec<AnyElement> = modes
        .into_iter()
        .map(|(mode, on)| {
            let id =
                ElementId::Name(format!("project-mode-{}", mode.label().to_lowercase()).into());
            // The last one on is drawn disabled, with the reason as its tooltip.
            toggle_pill_if(
                id,
                mode.label(),
                theme::accent(),
                on,
                !(on && lit == 1),
                "One mode stays on.",
                cx.listener(move |this, _, _, cx| {
                    if creating {
                        this.toggle_create_mode(mode, cx)
                    } else {
                        this.toggle_mode(mode, cx)
                    }
                }),
            )
            .into_any_element()
        })
        .collect();

    Some(stacked(
        "Modes",
        if app_scope {
            "Which of the application's destinations the rail shows, in every project and \
             window. The last one on cannot be turned off."
        } else {
            "Which destinations the rail shows for this project. Kept per project; \
             while creating one it is the new project's, and the last one on cannot be \
             turned off."
        },
        pill_row(tiles).into_any_element(),
    ))
}

/// Which sections the Explorer lens shows for this project, one toggle pill for each. A section can
/// show while its own mode is off. `None` with no project on screen, and while one is created.
fn sections_block(app: &AppState, cx: &mut Context<AppState>) -> Option<AnyElement> {
    let creating = matches!(
        app.workbench.project_settings.as_ref().map(|s| &s.mode),
        Some(ProjectSettingsMode::Create { .. })
    );
    if creating || app.project(cx).is_none() {
        return None;
    }
    let sections = RootKind::ALL.map(|root| (root, app.section_on(root, cx)));
    let lit = sections.iter().filter(|(_, on)| *on).count();
    let tiles = sections.map(|(root, on)| {
        toggle_pill_if(
            ElementId::Name(format!("project-section-{}", root.label().to_lowercase()).into()),
            root.label(),
            theme::accent(),
            on,
            !(on && lit == 1),
            "One section stays on.",
            cx.listener(move |this, _, _, cx| this.toggle_section(root, cx)),
        )
        .into_any_element()
    });
    Some(stacked(
        "Explorer sections",
        "Which sections the Explorer mode shows for this project. A section can show while its own \
         mode is off. A section you do not change follows its mode. The last one on cannot be \
         turned off.",
        pill_row(tiles).into_any_element(),
    ))
}

/// The kit's HSV surface, wired to whichever copy of the form is being drawn.
///
/// The control itself is `kit::colour_picker` — project settings is its first caller and the theme
/// editor is the second, which is why it is no longer written here.
fn colour_picker(
    app: &AppState,
    window: &Window,
    cx: &mut Context<AppState>,
    form: Form,
) -> AnyElement {
    let picked = colour_of(app, form);
    let hex_input = form_hex(app, form);
    let view = cx.entity();
    crate::ui::kit::colour_picker(
        form.prefix(),
        picked.hue,
        picked.sat,
        picked.val,
        current_rgba(app, form),
        hex_input,
        input_on(hex_input, window, cx),
        hsv(&view, |this, hue, sat, val, window, cx| {
            this.set_sink_project_hsv(hue, sat, val, window, cx)
        }),
    )
}

fn current_rgba(app: &AppState, form: Form) -> Rgba {
    let picked = colour_of(app, form);
    match picked.custom {
        Some(rgb) => theme::rgba_of(rgb),
        None => theme::project_colour(picked.swatch),
    }
}

/// Where this project's folder actually is: on this machine, or behind a drone on another one.
///
/// **Nothing here dials.** Saving writes `runs_on` and stops; the drone is launched or adopted
/// when the project is next opened — `AppState::ensure_drone` — which is the moment there is
/// something for one to serve. That also means a machine that is asleep when this is saved costs
/// nothing: the row stays local until an open asks for it.
///
/// The record's three states are the three the form has: runs here, on a drone, and — when the
/// pill says drone but no profile is picked yet — nothing said at all.
fn remote(app: &AppState, window: &Window, cx: &mut Context<AppState>, form: Form) -> AnyElement {
    let prefix = form.prefix();
    let id = format!("{prefix}-remote");
    let bar = section_bar(&id, "Remote", None, None, None, None);
    // The live dialog's create mode never reaches here (the shell draws `requires_record`); the
    // sink's fixture has no record to move.
    let Some(_) = form_project(app, form, cx) else {
        return section_page(&id, bar, Vec::new());
    };
    let field = match form {
        Form::Sink => app.sink.project.drone.clone(),
        Form::Live => app
            .workbench
            .project_settings
            .as_ref()
            .map(|settings| settings.drone.clone())
            .unwrap_or_default(),
    };
    let view = cx.entity();

    let where_row = setting_row(
        "Where this folder is",
        "Run this project's folder and terminals on another machine through a drone.",
        choice_group(
            ElementId::Name(format!("{prefix}-runs").into()),
            &[("Runs here", None), ("On a drone", None)],
            usize::from(field.on_drone),
            true,
            indexed(&view, |this, ix, _, cx| {
                this.set_project_on_drone(ix == 1, cx)
            }),
        )
        .into_any_element(),
    );

    let mut rows = div().flex().flex_col().child(where_row);

    if field.on_drone {
        rows = rows.child(setting_row(
            "Reached through",
            "One of the saved SSH profiles, or a target another carrier offers. Either says \
             where and how to connect; the secret stays the host's and never reaches this dialog.",
            drone_carrier(app, &field, prefix, window, cx),
        ));

        rows = rows.child(setting_row(
            "Folder on that machine",
            "Absolute path on the remote machine.",
            text_field(
                ElementId::Name(format!("{prefix}-remote-root").into()),
                &app.project_remote_root_input,
                Width::Fill,
                window,
                cx,
            )
            .into_any_element(),
        ));

        let presets = [
            DronePreset::Attached,
            DronePreset::Session,
            DronePreset::Managed,
        ];
        rows = rows.child(setting_row(
            "Lifetime",
            "Attached dies with this window's connection. Session survives a dropped link for ten \
             minutes. Managed keeps running until it is stopped, which is what a long build or a \
             harness left thinking wants.",
            choice_group(
                ElementId::Name(format!("{prefix}-drone-lifetime").into()),
                &[("Attached", None), ("Session", None), ("Managed", None)],
                presets
                    .iter()
                    .position(|preset| *preset == field.preset)
                    .unwrap_or(0),
                true,
                indexed(&view, move |this, ix, _, cx| {
                    if let Some(preset) = presets.get(ix) {
                        this.set_project_drone_preset(*preset, cx)
                    }
                }),
            )
            .into_any_element(),
        ));
    }

    let mut body: Vec<AnyElement> = vec![rows.into_any_element()];
    // The result of the last Save, for as long as it is news.
    body.extend(
        app.workbench
            .settings
            .field_notices
            .get(crate::state::settings::FIELD_PROJECT_REMOTE)
            .filter(|notice| notice.shown())
            .map(|notice| crate::ui::kit::status_line(notice.kind, &notice.text)),
    );

    // Save is off, with the reason, while the draft has nothing to send.
    let blocker = app.project_remote_blocker(cx);
    let footer = match discard_footer(app, &id, cx) {
        Some(footer) => footer,
        None => crate::ui::kit::draft_footer(
            &id,
            "Save",
            blocker.is_none(),
            blocker.unwrap_or(""),
            cx.listener(|this, _, window, cx| this.cancel_project_draft(window, cx)),
            cx.listener(|this, _, window, cx| this.save_project_remote(window, cx)),
        ),
    };
    crate::ui::kit::form_page(&id, Some(bar), body, footer)
}

/// What a drone can be reached through: a saved SSH profile, or a target a carrier offers.
#[derive(Clone)]
enum DroneCarrier {
    Profile(kubiq_proto::ids::SshProfileId),
    Via(kubiq_proto::projects::OriginVia),
}

/// The "Reached through" picker: one searchable list, the SSH profiles first and then each
/// carrier's targets, every row naming its group. With nothing to pick, a pointer to the
/// application's Remote section instead.
fn drone_carrier(
    app: &AppState,
    field: &DroneField,
    prefix: &str,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    // (label, group, what picking it means)
    let mut choices: Vec<(String, String, DroneCarrier)> = app
        .workbench
        .settings
        .host
        .ssh_profiles
        .iter()
        .map(|profile| {
            (
                profile.name.clone(),
                "SSH profile".to_string(),
                DroneCarrier::Profile(profile.id),
            )
        })
        .collect();
    // Every contributed carrier's targets, beside the profiles (`ext::origin`).
    for spec in crate::ext::origin::carriers() {
        for target in (spec.targets)(app, cx) {
            choices.push((
                target.label,
                spec.kind.to_string(),
                DroneCarrier::Via(kubiq_proto::projects::OriginVia {
                    kind: spec.kind.to_string(),
                    target: target.target,
                }),
            ));
        }
    }
    if choices.is_empty() {
        return div()
            .flex()
            .flex_col()
            .items_start()
            .gap_1()
            .child(
                div()
                    .text_size(theme::font(Family::Chrome, Role::Label))
                    .text_color(theme::text_faint())
                    .child("No SSH profiles yet."),
            )
            .child(ghost_button(
                ElementId::Name(format!("{prefix}-open-remote").into()),
                Some(IconName::ArrowRight),
                "Open Remote",
                cx.listener(|this, _, _, cx| this.open_remote_settings(cx)),
            ))
            .into_any_element();
    }

    let is_picked = |carrier: &DroneCarrier| match carrier {
        DroneCarrier::Profile(id) => field.profile == Some(*id),
        DroneCarrier::Via(via) => field.via.as_ref() == Some(via),
    };
    let trigger = choices
        .iter()
        .find(|(_, _, carrier)| is_picked(carrier))
        .map_or_else(
            || "Choose\u{2026}".to_string(),
            |(label, _, _)| label.clone(),
        );

    let open = app.workbench.open_menu == Some(MenuId::ProjectDrone);
    let needle = app.picker_search.read(cx).value().trim().to_lowercase();
    if open && !needle.is_empty() {
        choices.retain(|(label, _, _)| subsequence(&needle, label));
    }
    let selected = choices
        .iter()
        .position(|(_, _, carrier)| is_picked(carrier));
    let labels: Vec<String> = choices.iter().map(|(label, _, _)| label.clone()).collect();
    let groups: Vec<Option<String>> = choices
        .iter()
        .map(|(_, group, _)| Some(group.clone()))
        .collect();
    let picks: Vec<DroneCarrier> = choices.into_iter().map(|(_, _, carrier)| carrier).collect();

    let view = cx.entity();
    let focused = app
        .picker_search
        .read(cx)
        .focus_handle(cx)
        .is_focused(window);
    let mut picker = Picker::new(
        ElementId::Name(format!("{prefix}-drone-carrier").into()),
        trigger,
    )
    .style(PickerStyle::Field)
    .above_modal()
    .items(labels)
    .details(groups)
    .open(open)
    .search(&app.picker_search, focused)
    .on_toggle(handler(&view, |this, window, cx| {
        this.open_picker_menu(MenuId::ProjectDrone, window, cx)
    }))
    .on_pick(indexed(&view, move |this, index, _, cx| {
        this.close_menu(cx);
        match picks.get(index).cloned() {
            Some(DroneCarrier::Profile(id)) => this.set_project_drone_profile(id, cx),
            Some(DroneCarrier::Via(via)) => this.set_project_drone_via(via, cx),
            None => {}
        }
    }))
    .on_dismiss(handler(&view, |this, _, cx| this.close_menu(cx)));
    if let Some(selected) = selected {
        picker = picker.selected(selected);
    }
    div()
        .w(px(260.))
        .flex_none()
        .child(picker)
        .into_any_element()
}

/// The task board's lanes: every one of them, with what this project has said about it.
///
/// Every lane is listed, hidden ones included — a page that dropped the lanes it had hidden would
/// be a page with no way back. The two switches are independent facets rather than a mode: a lane
/// can be hidden, can shut itself when it is empty, or both.
///
/// Sent on the click, the same rule `index_row`'s pills follow — see `AppState::set_project_lanes`.
/// A lane preference hangs off a record, so the Sink form draws the bar alone: there is no
/// project for a lane to belong to, and the live dialog's create mode never reaches this
/// function (the shell draws `requires_record`).
fn tasks(app: &AppState, window: &Window, cx: &mut Context<AppState>, form: Form) -> AnyElement {
    let bar = section_bar("project-tasks", "Tasks", None, None, None, None);
    let Some(project) = form_project(app, form, cx) else {
        return section_page("project-tasks", bar, Vec::new());
    };
    let Some(record) = WindowRegistry::read(cx)
        .project(project)
        .map(|snapshot| snapshot.record.clone())
    else {
        return section_page("project-tasks", bar, Vec::new());
    };

    let mut lanes: Vec<AnyElement> = vec![
        div()
            .text_size(theme::font(Family::Chrome, Role::Meta))
            .text_color(theme::text_muted())
            .child(
                "Which lanes this project's board draws, and which hide when empty. A hidden \
                 lane keeps its tasks.",
            )
            .into_any_element(),
    ];
    lanes.extend(Status::all().into_iter().map(|status| {
        let pref = record.lane(status);
        let key = status as u32;
        let mut title: String = status.label().to_string();
        if let Some(first) = title.get_mut(0..1) {
            first.make_ascii_uppercase();
        }

        div()
            .flex()
            .items_center()
            .justify_between()
            .gap_6()
            .py_2p5()
            .border_b_1()
            .border_color(theme::border())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .flex_1()
                    .min_w(px(0.))
                    .child(
                        div()
                            .size(px(7.))
                            .flex_none()
                            .rounded_full()
                            .bg(status_colour(status)),
                    )
                    .child(
                        div()
                            .text_size(theme::font(Family::Chrome, Role::Body))
                            .text_color(if pref.hidden {
                                theme::text_faint()
                            } else {
                                theme::text()
                            })
                            .child(SharedString::from(title)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_4()
                    .child(crate::ui::kit::check_label(
                        ("project-lane-shown", key),
                        "Shown",
                        !pref.hidden,
                        true,
                        cx.listener(move |this, _, _, cx| {
                            this.toggle_lane_hidden(project, status, cx)
                        }),
                    ))
                    .child(crate::ui::kit::check_label(
                        ("project-lane-collapse", key),
                        "Hide when empty",
                        pref.collapse_when_empty,
                        true,
                        cx.listener(move |this, _, _, cx| {
                            this.toggle_lane_collapse(project, status, cx)
                        }),
                    )),
            )
            .into_any_element()
    }));

    let mut body: Vec<AnyElement> = Vec::new();
    // A refusal — a delete of a board whose archive still holds tasks, a name taken.
    body.extend(app.workbench.work_error.as_deref().map(|error| {
        banner(
            "project-boards-refusal",
            crate::ui::kit::Status::Error,
            error,
            None,
        )
    }));
    body.push(form_group("Lanes", lanes));
    body.extend(mission_term_row(app, project, window, cx));
    body.push(boards_section(app, project, window, cx));
    section_page("project-tasks", bar, body)
}

/// The project's boards (`T-360`): the default one, which is always there, then every named board
/// with its task count, a switch that shows or hides its tab, and a delete that is offered only
/// while the board holds no task and confirms in place. Under them, a field and a button that
/// add one.
fn boards_section(
    app: &AppState,
    project: ProjectId,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let Some(boards) = app.project_boards(project) else {
        return form_group(
            "Boards",
            vec![
                div()
                    .text_size(theme::font(Family::Chrome, Role::Label))
                    .text_color(theme::text_faint())
                    .child("Open the project to manage its boards.")
                    .into_any_element(),
            ],
        );
    };
    let pending = app.workbench.settings.row_confirm.as_deref();

    let rows: Vec<AnyElement> = boards
        .list
        .iter()
        .enumerate()
        .map(|(ix, info)| {
            let named = !info.id.is_default();
            // The projection is fresher than the list: a task added since the list was sent counts.
            let count = boards
                .named
                .get(&info.id)
                .filter(|work| work.loaded)
                .map_or(info.task_count, |work| work.tasks.len());
            let id = info.id.clone();
            let toggle_id = info.id.clone();
            let enabled = info.enabled;
            // Keyed on the board's id, not its row: a list that changes under the question must
            // not move it onto another board.
            let key = format!("project-board-{}", info.id);
            let mut actions: Vec<AnyElement> = Vec::new();
            if named {
                actions.push(
                    toggle_pill(
                        ("project-board-shown", ix),
                        "Shown",
                        theme::accent(),
                        enabled,
                        cx.listener(move |this, _, _, cx| {
                            this.set_board_enabled(project, toggle_id.clone(), !enabled, cx)
                        }),
                    )
                    .into_any_element(),
                );
                actions.push(
                    row_action(
                        ("project-board-delete", ix),
                        RowAction::Delete,
                        cx.listener({
                            let key = key.clone();
                            move |this, _, _, cx| this.ask_row_delete(key.clone(), cx)
                        }),
                    )
                    .enabled(count == 0)
                    .tip(match count {
                        0 => "Delete",
                        _ => "A board that holds tasks cannot be deleted",
                    })
                    .into_any_element(),
                );
            }
            let confirm = (named && pending == Some(key.as_str())).then(|| {
                crate::ui::kit::row_delete_confirm(
                    &key,
                    "this board",
                    cx.listener(move |this, _, _, cx| {
                        this.keep_row(cx);
                        this.delete_board(project, id.clone(), cx)
                    }),
                    cx.listener(|this, _, _, cx| this.keep_row(cx)),
                )
            });
            list_row_with(
                ElementId::Name(key.clone().into()),
                &info.name,
                &if named {
                    format!("{count} tasks")
                } else {
                    "always shown".to_string()
                },
                Vec::new(),
                actions,
                confirm,
            )
        })
        .collect();

    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(record_list(
            "project-boards",
            ListHeader {
                title: "Boards".into(),
                count: boards.list.len(),
                filter: None,
                add: None,
            },
            rows,
            div().into_any_element(),
        ))
        .child(
            div()
                .text_size(theme::font(Family::Chrome, Role::Meta))
                .text_color(theme::text_muted())
                .child(
                    "A named board is a simple kanban with its own tab. Missions, agents and sync \
                     use the default board.",
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(text_field(
                    "project-board-name",
                    &app.board_name_input,
                    Width::Fixed(px(220.)),
                    window,
                    cx,
                ))
                .child(primary_button(
                    "project-board-create",
                    Some(IconName::Plus),
                    "Add board",
                    cx.listener(move |this, _, window, cx| this.create_board(project, window, cx)),
                )),
        )
        .into_any_element()
}

fn documentation() -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap_3()
        .child(heading(
            "Documentation",
            "The files a new agent is handed as the project's own briefing.",
        ))
        .child(
            div()
                .text_size(theme::font(Family::Chrome, Role::Body))
                .text_color(theme::text_muted())
                .child("Four documents in the fixture. A real project lists what it indexed."),
        )
        .into_any_element()
}

fn integrations() -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap_3()
        .child(heading(
            "Integrations",
            "MCP servers and accounts this project adds on top of the application defaults.",
        ))
        .child(
            div()
                .text_size(theme::font(Family::Chrome, Role::Body))
                .text_color(theme::text_muted())
                .child("One integration in the fixture. Wiring it is the host's."),
        )
        .into_any_element()
}

/// The Agent definitions section: the shared renderer (`ui::agent_definitions`), at the project
/// level. A folder with no record yet has no list: the page asks for the project first.
fn agent_definitions(
    app: &AppState,
    form: Form,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    use crate::ui::agent_definitions::{Level, panel};
    let use_global = match form {
        Form::Sink => app.sink.project.definitions_use_global,
        Form::Live => app
            .workbench
            .project_settings
            .as_ref()
            .is_none_or(|settings| settings.definitions_use_global),
    };
    let level = match form_project(app, form, cx) {
        Some(project) => Level::Project(project),
        None => Level::NoRecord,
    };
    panel(app, window, cx, level, use_global)
}

/// Which of the two catalog pages a project section is.
#[derive(Clone, Copy)]
enum CatalogPage {
    Skills,
    Mcp,
}

/// A project's own Skills or MCP servers layer, with the application's below it.
///
/// A folder that is not yet a project in the catalogue has no layer to write to — the layer is
/// filed under the project id, like a definition — so the fixture page says so instead.
fn project_catalog(
    ctx: &SectionCtx<'_>,
    page: CatalogPage,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let project = form_project(ctx.app, ctx.form, cx);
    match (project, page) {
        (Some(project), CatalogPage::Skills) => {
            crate::ui::catalog::skills_page(ctx.app, Some(project), "project-skills", window, cx)
        }
        (Some(project), CatalogPage::Mcp) => {
            crate::ui::catalog::mcp_page(ctx.app, Some(project), "project-mcp", window, cx)
        }
        // The sink's fixture has no record to hold either; the live dialog's create mode never
        // reaches here (the shell draws `requires_record`).
        (None, page) => {
            let (id, title) = match page {
                CatalogPage::Skills => ("project-skills", "Skills"),
                CatalogPage::Mcp => ("project-mcp", "MCP servers"),
            };
            section_page(
                id,
                section_bar(id, title, None, None, None, None),
                Vec::new(),
            )
        }
    }
}

fn colour_name(index: usize) -> &'static str {
    match index {
        0 => "blue",
        1 => "violet",
        2 => "teal",
        3 => "gold",
        4 => "pink",
        5 => "green",
        6 => "red",
        7 => "orange",
        8 => "lime",
        9 => "cyan",
        10 => "indigo",
        11 => "magenta",
        12 => "brown",
        13 => "slate",
        14 => "olive",
        15 => "rose",
        _ => "custom",
    }
}
