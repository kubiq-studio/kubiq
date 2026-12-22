//! Application settings, over the window: a nav, a column of rows, a fixed-size panel.
//!
//! **Not the kit's one-question modal.** A settings page is worked in rather than answered, so it
//! follows the project-settings overlay: scrim, coloured left edge, left nav, scrolling body.
//! The size is fixed — switching sections must not resize the panel.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, ClipboardItem, Context, ElementId, Focusable, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, anchored, deferred,
    div, point, px,
};
use gpui_component::input::Input;
use gpui_component::{Icon, IconName};
use kubiq_proto::assist::{AiProviderInfo, AiProviderKind, AssistProvider, ModelRole};
use kubiq_proto::connectors::{
    AuthKind, CertReason, Connection, InstanceNeed, OAUTH_REDIRECT, OauthApp, ProviderId,
    TrustedCert, origin,
};
use kubiq_proto::ids::{ConnectionId, PaneId, ProjectId};
use kubiq_proto::messages::{
    AccountInfo, AcpRegistryStatus, CliShortcutAction, LoginStatus, ShellIntegrationAction,
};
use kubiq_proto::projects::IndexLevel;
use kubiq_proto::settings::{AgentHome, RemoteCarrier, SshAuth, SshProfile};

use crate::app::ssh_connect::DroneState;
use crate::app::{AppState, HostEntry, HostId, HostRef, host_menu_rows, host_row_label};
use crate::ext::settings::{
    SectionCtx, SectionGate, SettingsContainer, SettingsSectionSpec, Tier, register,
};
use crate::ext::{Registry, SlotId, ids};
use crate::state::Layer;
use crate::state::settings::{
    AiProviderForm, AssistInfo, CliShortcut, ConnectApp, ConnectState, ConnectStep, LoginStep,
    MarkdownOpen, SettingsSection, SshMethod, TabClose, ToolEditScope, connect_error_note,
    describe_status, drone_uptime, drone_version_skew, magnitude,
};
use crate::state::settings::{ConnectorTab, FIELD_AGENT_HOME, FIELD_GRANT_PATH, HarnessTab};
use crate::theme;
use crate::theme::{Family, Role};
use crate::ui::choice_dropdown;
use crate::ui::kit::{
    DialogSpec, KubiqIcon, NavGroup, RowAction, Tab, check_box, check_label, choice_pill, column,
    delete_control, detail_banners, detail_footer, detail_page, elided, field, form_group,
    ghost_button, heading, hint_row, icon_button, inline_confirm, label_block, list_header,
    list_row, menu::Picker, meter, modal_note, mono, nav_item, pill_row, primary_button,
    quota_ring as kit_quota_ring, removable_tag, row_action, row_delete_confirm, setting_row,
    settings_search, settings_split, slab, tab_strip, toggle_pill,
};
use crate::ui::kit::{
    ListHeader, Status, Width, banner, check_box_if, choice_group, discard_confirm,
    ghost_button_if, list_row_with, loading, primary_button_if, record_list, row_verb, section_bar,
    section_page, setting_row_status, state_chip, status_line, text_field, type_tag,
};
use crate::ui::sink::project::Form;
use crate::ui::size;

/// The help page this screen claims — rung 1 of the context ladder (`_docs/wip/help.md` §5).
///
/// A screen only names a page for itself when it has no context key to be bound by, which is what
/// an overlay raised over the window is: it is not a panel, not a view and not a rail mode. Every
/// other screen binds itself by editing the page's `context:` list instead.
pub fn help_page() -> Option<&'static str> {
    Some("settings")
}

pub fn overlay(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    // A drill-in page drawn below re-registers its Back for Escape; none drawn leaves none.
    crate::ui::kit::clear_detail_back(window);
    let viewport = window.viewport_size();
    // Every modal this page raises — the login, the forms, the questions over them — is painted
    // over it, and a click inside one is outside this panel's bounds. `AppState::covered` is what
    // keeps a click in the login modal from taking the page out from under it.
    let panel = dialog(app, window, cx).on_mouse_down_out(cx.listener(|this, _, window, cx| {
        if this.covered(Layer::Settings) {
            return;
        }
        this.settings_detail_may_go(window, cx, |this, _, cx| this.close_settings(cx));
    }));

    deferred(
        anchored().position(point(px(0.), px(0.))).child(
            div()
                .id("app-settings")
                .w(viewport.width)
                .h(viewport.height)
                .flex()
                .items_center()
                .justify_center()
                .bg(theme::scrim())
                .occlude()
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
) -> gpui::Stateful<gpui::Div> {
    let spec = DialogSpec {
        id: "app-settings".into(),
        edge: theme::accent(),
        mark: None,
        title: "Settings".into(),
        subtitle: None,
        on_close: Box::new(cx.listener(|this, _, window, cx| {
            this.settings_detail_may_go(window, cx, |this, _, cx| this.close_settings(cx));
        })),
    };
    crate::ui::kit::dialog(spec, window, || {
        settings_split(
            "app-settings",
            Some(settings_search(&app.settings_search, window, cx)),
            nav(app, cx),
            body(app, window, cx),
            window,
        )
    })
}

/// The overlay's nav rows, one [`NavGroup`] per registry group under its label. The column they
/// are drawn in — the pinned search above them, and the scroll that keeps a nav longer than the
/// panel reachable — is [`settings_split`]'s, shared with the project dialog.
fn nav(app: &AppState, cx: &mut Context<AppState>) -> Vec<NavGroup> {
    let current = app.workbench.settings.nav;
    let settings = &app.workbench.settings;
    let mut groups = Vec::new();
    for &group in SettingsContainer::App.groups() {
        let mut selected = None;
        let rows: Vec<AnyElement> = crate::ext::settings::app_sections()
            .iter()
            .filter(|spec| spec.group == group && spec.listed(&settings.ui, &settings.filter))
            .enumerate()
            .map(|(ix, spec)| {
                let item = SettingsSection(spec.id);
                if item == current {
                    selected = Some(ix);
                }
                nav_item(
                    ElementId::Name(format!("app-settings-nav-{}", spec.label).into()),
                    (spec.icon)(),
                    spec.label,
                    item == current,
                    true,
                    cx.listener(move |this, _, window, cx| {
                        this.settings_detail_may_go(window, cx, move |this, window, cx| {
                            this.set_settings_nav(item, cx);
                            // The Size section draws the same two sliders the popover does, and
                            // their state is the window's; arriving at the section is what puts
                            // them back on the axes. See `AppState::sync_size_sliders`.
                            this.sync_size_sliders(window, cx);
                        });
                    }),
                )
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
        groups.push(NavGroup::new(vec![no_match()]));
    }
    groups
}

/// What the nav says when the search box matches no section.
pub(crate) fn no_match() -> AnyElement {
    div()
        .px_2()
        .py_1()
        .text_size(theme::font(Family::Chrome, Role::Meta))
        .text_color(theme::text_faint())
        .child("No section matches")
        .into_any_element()
}

/// The overlay's own sections — one more on Windows, where Shell integration joins the
/// System group — registered into the settings container (`D180`).
///
/// This is the base's side of `X4`: the container's first commit is also the commit that converts
/// the base's own use of it, so there is never a container with no contributor. The order here is
/// the order they are drawn in, within the groups they declare.
pub fn sections(reg: &mut Registry<SettingsSectionSpec>) {
    // The group is written once, here at the call, and stamped onto the spec: the registry orders
    // by it and the spec carries it, and two copies that could disagree is not a shape worth
    // having. `section` below leaves it as a placeholder for exactly this reason.
    let mut add = |group: SlotId, mut spec: SettingsSectionSpec| {
        spec.group = group;
        register(reg, spec);
    };

    add(
        ids::SETTINGS_APP_INTERFACE,
        section(
            ids::APPEARANCE,
            "Appearance",
            &[
                "theme",
                "palette",
                "dark",
                "light",
                "ground",
                "accent",
                "colour",
                "color",
                "text brightness",
                "themes",
                "open projects in the rail",
                "capture the window",
                "screenshot",
                "cache token ring",
                "teams arrangement",
                "rail modes",
            ],
            || IconName::Palette.into(),
            |ctx, window, cx| appearance(ctx.app, window, cx),
        ),
    );
    add(
        ids::SETTINGS_APP_INTERFACE,
        section(
            ids::SIZE,
            "Size",
            &[
                "font",
                "zoom",
                "scale",
                "interface size",
                "text size",
                "presets",
                "chrome text",
                "conversation text",
                "content text",
                "density",
                "reset",
            ],
            || KubiqIcon::SizeInterfaceLarge.into(),
            |ctx, window, cx| size_section(ctx.app, window, cx),
        ),
    );
    add(
        ids::SETTINGS_APP_INTERFACE,
        section(
            ids::FILE_EXPLORER,
            "File explorer",
            &[
                "files",
                "tree",
                "folders",
                "preview",
                "hidden files",
                "dotfiles",
            ],
            || IconName::Folder.into(),
            |ctx, _, cx| file_explorer(ctx.app, cx),
        ),
    );
    add(
        ids::SETTINGS_APP_INTERFACE,
        section(
            ids::EDITOR,
            "Editor",
            &[
                "code",
                "markdown",
                "vim",
                "closing a tab",
                "terminal tab",
                "agent chat tab",
                "restore conversations",
                "board",
                "mission term",
            ],
            || IconName::File.into(),
            |ctx, window, cx| editor(ctx.app, window, cx),
        ),
    );
    add(
        ids::SETTINGS_APP_INTERFACE,
        section(
            ids::SEARCH,
            "Search",
            &[
                "find",
                "grep",
                "excluded paths",
                "index",
                "fallback tools",
                "ripgrep",
            ],
            || IconName::Search.into(),
            |ctx, window, cx| search(ctx.app, window, cx),
        ),
    );
    add(
        ids::SETTINGS_APP_INTERFACE,
        section(
            ids::DATABASES,
            "Databases",
            &[
                "database",
                "postgresql",
                "pg_dump",
                "pg_restore",
                "psql",
                "backup",
                "restore",
            ],
            || KubiqIcon::ModeDb.into(),
            |ctx, window, cx| databases(ctx.app, window, cx),
        ),
    );

    add(
        ids::SETTINGS_APP_AGENTS,
        SettingsSectionSpec {
            // The asterisk is Claude's own mark — a generic "Harnesses" section wears the honest
            // fallback instead.
            icon: || KubiqIcon::HarnessAny.into(),
            on_show: Some(AppState::on_show_harnesses),
            ..section(
                ids::HARNESSES,
                "Harnesses",
                &[
                    "claude",
                    "codex",
                    "gemini",
                    "opencode",
                    "copilot",
                    "acp",
                    "registry",
                    "identities",
                    "accounts",
                    "login",
                    "quota",
                ],
                || KubiqIcon::HarnessAny.into(),
                |ctx, window, cx| harnesses(ctx.app, window, cx),
            )
        },
    );
    add(
        ids::SETTINGS_APP_AGENTS,
        section(
            ids::AGENT_DEFINITIONS,
            "Agent definitions",
            &["agents", "setups", "model", "permission mode", "profiles"],
            // The rail's own Agents mark, so the section that writes a setup and the screen that
            // runs one read as the same thing.
            || KubiqIcon::ModeAgents.into(),
            |ctx, window, cx| agent_definitions(ctx.app, window, cx),
        ),
    );
    add(
        ids::SETTINGS_APP_AGENTS,
        SettingsSectionSpec {
            on_show: Some(AppState::on_show_catalog),
            ..section(
                ids::SKILLS,
                "Skills",
                &["catalog", "catalogue", "agent skills"],
                || IconName::BookOpen.into(),
                |ctx, window, cx| {
                    crate::ui::catalog::skills_page(ctx.app, None, "app-skills", window, cx)
                },
            )
        },
    );
    add(
        ids::SETTINGS_APP_AGENTS,
        SettingsSectionSpec {
            on_show: Some(AppState::on_show_catalog),
            ..section(
                ids::MCP_SERVERS,
                "MCP servers",
                &["mcp", "tools", "servers", "catalog", "catalogue"],
                || KubiqIcon::SettingsMcp.into(),
                |ctx, window, cx| {
                    crate::ui::catalog::mcp_page(ctx.app, None, "app-mcp", window, cx)
                },
            )
        },
    );
    add(
        ids::SETTINGS_APP_AGENTS,
        section(
            ids::ISOLATION,
            "Isolation",
            &[
                "sandbox",
                "confine agents to their project",
                "agent home",
                "grants",
                "permissions",
            ],
            || KubiqIcon::Isolation.into(),
            |ctx, window, cx| isolation(ctx.app, window, cx),
        ),
    );
    add(
        ids::SETTINGS_APP_AGENTS,
        SettingsSectionSpec {
            on_show: Some(AppState::on_show_policies),
            ..section(
                ids::POLICIES,
                "Policies",
                &[
                    "policies",
                    "policy",
                    "sandbox",
                    "isolation",
                    "isol8",
                    "profiles",
                    "layers",
                    "import",
                    "default",
                ],
                || KubiqIcon::SettingsPolicies.into(),
                |ctx, window, cx| crate::ui::policy::section(ctx.app, window, cx),
            )
        },
    );
    add(
        ids::SETTINGS_APP_AGENTS,
        SettingsSectionSpec {
            on_show: Some(AppState::on_show_assist),
            ..section(
                ids::ASSIST,
                "Assistance",
                &[
                    "assistance",
                    "ai providers",
                    "api",
                    "suggestions",
                    "name conversations",
                    "models",
                    "llm",
                ],
                || IconName::Cpu.into(),
                |ctx, window, cx| assist(ctx.app, window, cx),
            )
        },
    );

    add(
        ids::SETTINGS_APP_CONNECTIVITY,
        SettingsSectionSpec {
            on_show: Some(AppState::on_show_connectors),
            tier: Tier::Experimental,
            ..section(
                ids::CONNECTORS,
                "Connectors",
                &[
                    "connections",
                    "oauth",
                    "app registrations",
                    "trusted certificates",
                    "integrations",
                    "accounts",
                ],
                || KubiqIcon::FamilyConnectors.into(),
                |ctx, window, cx| connectors(ctx.app, window, cx),
            )
        },
    );
    // Remote: the former Hosts, SSH profiles and Drones sections, as the tabs of one
    // (`ext::remote`). Their names stay keywords, so a search for any of them still lands here.
    add(
        ids::SETTINGS_APP_CONNECTIVITY,
        SettingsSectionSpec {
            on_show: Some(remote_on_show),
            ..section(
                ids::REMOTE,
                "Remote",
                &[
                    "remote",
                    "hosts",
                    "remote hosts",
                    "saved hosts",
                    "serve",
                    "connect",
                    "network",
                    "ssh",
                    "ssh profiles",
                    "keys",
                    "profiles",
                    "tunnel",
                    "drone",
                    "drones",
                    "kubiq-drone",
                    "unattended",
                    "port forward",
                    "host mode",
                    "drone mode",
                    "drone list",
                    "persistent",
                    "tmux",
                ],
                || KubiqIcon::HostRemote.into(),
                remote_section,
            )
        },
    );

    add(
        ids::SETTINGS_APP_CONNECTIVITY,
        SettingsSectionSpec {
            on_show: Some(AppState::on_show_publishes),
            ..section(
                ids::PUBLISHES,
                "HTTP publish",
                &[
                    "publish",
                    "http",
                    "serve",
                    "static",
                    "web server",
                    "port",
                    "url",
                ],
                || IconName::Globe.into(),
                |ctx, _, cx| publishes_section(ctx.app, cx),
            )
        },
    );

    add(
        ids::SETTINGS_APP_SYSTEM,
        SettingsSectionSpec {
            on_show: Some(AppState::on_show_tools),
            ..section(
                ids::TOOLS,
                "Tools",
                &["runners", "commands", "scripts", "run", "system tools"],
                || IconName::Play.into(),
                |ctx, window, cx| {
                    crate::ui::tools::panel(ctx.app, window, cx, ToolEditScope::System)
                },
            )
        },
    );
    add(
        ids::SETTINGS_APP_SYSTEM,
        SettingsSectionSpec {
            on_show: Some(AppState::on_show_command_line),
            ..section(
                ids::COMMAND_LINE,
                "Command line",
                &["cli", "path", "shortcut", "kubiq command", "terminal"],
                || IconName::SquareTerminal.into(),
                |ctx, _, cx| command_line(ctx.app, cx),
            )
        },
    );
    // Where the feedback modal posts to. Asked on arrival: another window may have changed it.
    add(
        ids::SETTINGS_APP_SYSTEM,
        SettingsSectionSpec {
            on_show: Some(AppState::on_show_feedback),
            ..section(
                ids::FEEDBACK,
                "Feedback",
                &["report", "bug", "intake url", "key"],
                || IconName::Inbox.into(),
                |ctx, window, cx| feedback(ctx.app, window, cx),
            )
        },
    );
    add(
        ids::SETTINGS_APP_SYSTEM,
        section(
            ids::UPDATES,
            "Updates",
            &[
                "version",
                "channel",
                "check for updates",
                "download",
                "upgrade",
                "release",
            ],
            || KubiqIcon::GitFetch.into(),
            |ctx, _, cx| updates(ctx.app, cx),
        ),
    );
    // Only where the window runs on Windows: Explorer's menu is the one context menu Kubiq knows
    // how to join, and a section that could only ever say "not supported" is not worth a nav row.
    // The host still answers for itself — a window on Windows attached to another platform's host
    // is told `supported: false` and says so.
    if cfg!(windows) {
        add(
            ids::SETTINGS_APP_SYSTEM,
            SettingsSectionSpec {
                on_show: Some(AppState::on_show_shell_integration),
                ..section(
                    ids::SHELL_INTEGRATION,
                    "Shell integration",
                    &[
                        "explorer",
                        "context menu",
                        "open in kubiq",
                        "windows",
                        "right-click",
                    ],
                    || IconName::FolderOpen.into(),
                    |ctx, _, cx| shell_integration(ctx.app, cx),
                )
            },
        );
    }
    // Last, so the switches that bring sections back are where a reader looks for what is
    // missing. Stable itself: hiding the way to turn things back on would be a trap.
    add(
        ids::SETTINGS_APP_SYSTEM,
        section(
            ids::EXPERIMENTAL,
            "Experimental",
            &[
                "experimental",
                "dev",
                "developer",
                "flags",
                "features",
                "preview",
                "remote",
                "drone",
                "connectors",
                "sink",
            ],
            || IconName::TriangleAlert.into(),
            |ctx, _, cx| experimental(ctx.app, cx),
        ),
    );
}

/// The two switches every [`Tier`] asks. Turning one off hides the ways in, never what is running.
fn experimental(app: &AppState, cx: &mut Context<AppState>) -> AnyElement {
    let ui = &app.workbench.settings.ui;
    section_page(
        "app-experimental",
        section_bar("app-experimental", "Experimental", None, None, None, None),
        vec![
            note(
                "Features still being shaped, and the application's own test furniture. Off \
                 hides their settings sections, rail modes and menu rows. Nothing already \
                 running stops.",
                theme::text_muted(),
            ),
            setting_row(
                "Enable experimental settings",
                "Remote hosts, drones, connectors, and any feature an edition marks experimental.",
                check_box(
                    "app-settings-experimental",
                    ui.experimental,
                    cx.listener(|this, _, _, cx| this.toggle_experimental(cx)),
                )
                .into_any_element(),
            ),
            setting_row(
                "Enable dev settings",
                "The kitchen sink rail mode, and any developer screen an edition contributes.",
                check_box(
                    "app-settings-dev",
                    ui.dev_settings,
                    cx.listener(|this, _, _, cx| this.toggle_dev_settings(cx)),
                )
                .into_any_element(),
            ),
        ],
    )
}

/// One overlay section, with the fields the overlay never varies already filled in: it is always
/// offered and stable, and it asks nothing on arrival. `group` is a placeholder
/// that `sections`' own `add` stamps over.
fn section(
    id: SlotId,
    label: &'static str,
    keywords: &'static [&'static str],
    icon: fn() -> Icon,
    render: fn(&SectionCtx<'_>, &Window, &mut Context<AppState>) -> AnyElement,
) -> SettingsSectionSpec {
    SettingsSectionSpec {
        id,
        container: SettingsContainer::App,
        group: ids::SETTINGS_APP_INTERFACE,
        label,
        icon,
        gate: SectionGate::Always,
        tier: Tier::Stable,
        keywords,
        on_show: None,
        render,
    }
}

fn body(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    let ctx = SectionCtx {
        app,
        form: Form::Live,
        project: None,
    };
    match shown_section(app) {
        Some(spec) => (spec.render)(&ctx, window, cx),
        None => div().into_any_element(),
    }
}

/// The section the body draws. A section whose tier is switched off is not drawn even when the
/// nav stands on it: the first section the nav still lists is drawn instead, so the body is never
/// blank. `None` when the nav stands on a section nothing is registered under — a second edition
/// removed it while the overlay was open — which draws nothing rather than another page.
pub fn shown_section(app: &AppState) -> Option<&'static SettingsSectionSpec> {
    let offers = |spec: &SettingsSectionSpec| app.workbench.settings.ui.offers(spec.tier);
    let spec = app.workbench.settings.nav.spec()?;
    if offers(spec) {
        return Some(spec);
    }
    crate::ext::settings::app_sections()
        .iter()
        .copied()
        .find(|spec| offers(spec))
}

/// The trims one family is offered, as ratios over what it would otherwise draw at.
///
/// A hand-picked ladder rather than a slider, which is P2's: a trim is a preference most users
/// will never touch, and three continuous controls is a worse settings page. `1.0` is on it, so a
/// family that has never been nudged shows a lit pill rather than nothing.
const TRIMS: &[(f32, &str)] = &[
    (0.85, "Smaller"),
    (0.92, "Small"),
    (1.0, "Default"),
    (1.1, "Large"),
    (1.25, "Larger"),
];

fn appearance(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    // The theme editor is a drill-in page of this section, in place of its form.
    if app.workbench.theme_editor.is_some() {
        return crate::ui::themes::detail(app, window, cx);
    }
    let palette = app.workbench.theme_id;
    let view = cx.entity();
    let algo = app.workbench.settings.ui.teams_algo;
    // The application-scoped modes: app-wide, so drawn whether or not a project is open.
    let modes = crate::ui::sink::project::modes_block(app, true, cx);

    let mut rows = vec![
        hint_row(
            "app-settings-theme-hint",
            "Theme",
            "A palette, or a theme you made. A theme is a fork of a built-in palette plus the \
             colours you changed. A build that retunes the palette moves your theme with it.",
            crate::ui::themes::theme_picker(app, cx),
        ),
        hint_row(
            "app-settings-ground-hint",
            "Ground",
            "Dark or light, within the palette family.",
            ground_choice(palette, cx),
        ),
        hint_row(
            "app-settings-accent-hint",
            "Accent",
            "The hue every accent colour derives from. The first swatch is the palette's own. \
             Project swatches are identity and do not follow this.",
            accent_choice(palette, cx),
        ),
        hint_row(
            "app-settings-brightness-hint",
            "Text brightness",
            "Every text colour in the window, brighter or dimmer together. Primary is the \
             palette as written.",
            crate::ui::size::brightness_pills("app-settings", cx),
        ),
        setting_row(
            "Open projects in the rail",
            "Open projects as coloured badges under the mode icons, most recent first.",
            check_box(
                "app-settings-rail-projects",
                app.workbench.settings.ui.rail_projects,
                cx.listener(|this, _, _, cx| this.toggle_rail_projects(cx)),
            )
            .into_any_element(),
        ),
        setting_row(
            "Capture the window",
            "Shows the capture button in the titlebar. On Windows and X11, turn it off to block \
             screenshots of Kubiq.",
            check_box(
                "app-settings-capture",
                app.workbench.settings.ui.capture_enabled,
                cx.listener(|this, _, _, cx| this.toggle_capture(cx)),
            )
            .into_any_element(),
        ),
        setting_row(
            "Cache token ring",
            "Show a second ring beside the total-token readout comparing cached tokens to the \
             total.",
            check_box(
                "app-settings-cache-ring",
                app.workbench.settings.ui.show_cache_ring,
                cx.listener(|this, _, _, cx| this.toggle_cache_ring(cx)),
            )
            .into_any_element(),
        ),
        setting_row(
            "Teams arrangement",
            "How a new Teams graph lays itself out. A canvas already open is not changed.",
            Picker::new("app-settings-teams-algo", algo.label())
                .above_modal()
                .icon(IconName::LayoutDashboard)
                .items(
                    crate::state::layout::Algo::ALL
                        .map(|a| format!("{} \u{2014} {}", a.label(), a.hint())),
                )
                .selected(
                    crate::state::layout::Algo::ALL
                        .iter()
                        .position(|&a| a == algo)
                        .unwrap_or(0),
                )
                .open(app.workbench.open_menu == Some(crate::state::MenuId::TeamsDefaultAlgo))
                .on_toggle(crate::ui::handler(&view, |this, _, cx| {
                    this.open_menu(crate::state::MenuId::TeamsDefaultAlgo, cx)
                }))
                .on_dismiss(crate::ui::handler(&view, |this, _, cx| this.close_menu(cx)))
                .on_pick(crate::ui::indexed(&view, |this, index, _, cx| {
                    this.set_teams_default_algo(index, cx)
                }))
                .into_any_element(),
        ),
    ];
    // Beside the rail's other switch, "Open projects in the rail".
    rows.extend(modes);
    section_page(
        "app-appearance",
        section_bar("app-appearance", "Appearance", None, None, None, None),
        rows,
    )
}

/// Kubiq updating itself: which channel it follows, whether it looks and downloads on its own, and
/// the one thing the updater is doing now. The host does the work; every control here is a message
/// to it. A build that cannot update says why in a banner and draws the controls disabled.
fn updates(app: &AppState, cx: &mut Context<AppState>) -> AnyElement {
    use kubiq_proto::update::{ApplyMode, UpdateChannel, UpdateStatus};

    let state = &app.workbench.updates;
    let live = state.enabled();
    let busy = matches!(
        state.status,
        UpdateStatus::Checking | UpdateStatus::Downloading { .. } | UpdateStatus::Applying { .. }
    );
    let off_reason = match &state.status {
        UpdateStatus::Disabled { reason } => reason.clone(),
        _ => String::new(),
    };
    let view = cx.entity();

    let channel_options: Vec<(&str, Option<&str>)> = UpdateChannel::ALL
        .iter()
        .map(|channel| (channel.label(), (!live).then_some(off_reason.as_str())))
        .collect();
    let channels = choice_group(
        "app-settings-update-channel",
        &channel_options,
        UpdateChannel::ALL
            .iter()
            .position(|channel| *channel == state.settings.channel)
            .unwrap_or(0),
        live,
        crate::ui::indexed(&view, |this, ix, _, cx| {
            if this.workbench.updates.enabled()
                && let Some(channel) = UpdateChannel::ALL.get(ix)
            {
                this.set_update_channel(*channel, cx);
            }
        }),
    );

    // The one action the status offers, beside the version it is about.
    let primary: Option<AnyElement> = match &state.status {
        UpdateStatus::Available {
            apply: ApplyMode::Manual,
            info,
        } => {
            let url = info.notes_url.clone();
            Some(
                primary_button(
                    "app-settings-update-page",
                    None,
                    "Open download page",
                    cx.listener(move |_, _, _, cx| cx.open_url(&url)),
                )
                .into_any_element(),
            )
        }
        UpdateStatus::Available { .. } => Some(
            primary_button(
                "app-settings-update-download",
                None,
                "Download",
                cx.listener(|this, _, _, cx| this.download_update(cx)),
            )
            .into_any_element(),
        ),
        UpdateStatus::Ready { .. } => Some(
            primary_button(
                "app-settings-update-restart",
                None,
                "Restart and install",
                cx.listener(|this, _, _, cx| this.request_restart_to_update(cx)),
            )
            .into_any_element(),
        ),
        _ => None,
    };

    // The section's own action, in the bar.
    let check_now = ghost_button_if(
        "app-settings-update-check",
        None,
        "Check now",
        live && !busy,
        if live {
            "The updater is busy."
        } else {
            off_reason.as_str()
        },
        cx.listener(|this, _, _, cx| {
            if this.workbench.updates.enabled() {
                this.check_for_updates(cx);
            }
        }),
    )
    .into_any_element();
    let mut buttons: Vec<AnyElement> = Vec::new();
    if matches!(state.status, UpdateStatus::Ready { .. }) && !state.on_quit {
        buttons.push(
            ghost_button(
                "app-settings-update-on-quit",
                None,
                "Install on quit",
                cx.listener(|this, _, _, cx| this.install_update_on_quit(cx)),
            )
            .into_any_element(),
        );
    }
    if let Some(info) = state.info().filter(|info| !info.notes_url.is_empty()) {
        let url = info.notes_url.clone();
        buttons.push(
            ghost_button(
                "app-settings-update-notes",
                None,
                "Release notes",
                cx.listener(move |_, _, _, cx| cx.open_url(&url)),
            )
            .into_any_element(),
        );
    }

    let mut body: Vec<AnyElement> = Vec::new();
    if !live {
        body.push(banner(
            "app-settings-update-disabled",
            Status::Warning,
            &state.line(),
            None,
        ));
    }
    body.push(setting_row(
        "Version",
        "The build running now.",
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_3()
            .child(mono(
                if state.current_version.is_empty() {
                    crate::version::FULL.to_string()
                } else {
                    state.current_version.clone()
                },
                theme::text_muted(),
            ))
            .children(primary)
            .into_any_element(),
    ));
    body.push(setting_row(
        "Channel",
        "Which releases to follow. Beta includes stable. Nightly includes both.",
        channels.into_any_element(),
    ));
    body.push(setting_row(
        "Check for updates automatically",
        "Shortly after start, then every few hours.",
        check_box_if(
            "app-settings-update-auto-check",
            state.settings.auto_check,
            live,
            off_reason.clone(),
            cx.listener(|this, _, _, cx| {
                if this.workbench.updates.enabled() {
                    this.toggle_update_auto_check(cx);
                }
            }),
        )
        .into_any_element(),
    ));
    body.push(setting_row(
        "Download updates automatically",
        "Fetch an available update in the background. Installing it is always your call.",
        check_box_if(
            "app-settings-update-auto-download",
            state.settings.auto_download,
            live,
            off_reason.clone(),
            cx.listener(|this, _, _, cx| {
                if this.workbench.updates.enabled() {
                    this.toggle_update_auto_download(cx);
                }
            }),
        )
        .into_any_element(),
    ));
    if live {
        let kind = match &state.status {
            UpdateStatus::Failed { .. } => Some(Status::Error),
            UpdateStatus::Checking
            | UpdateStatus::Downloading { .. }
            | UpdateStatus::Applying { .. } => Some(Status::Pending),
            UpdateStatus::UpToDate { .. }
            | UpdateStatus::Available { .. }
            | UpdateStatus::Ready { .. } => Some(Status::Ok),
            _ => None,
        };
        if let Some(kind) = kind {
            body.push(status_line(kind, &state.line()));
        }
    }
    if !buttons.is_empty() {
        body.push(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .children(buttons)
                .into_any_element(),
        );
    }
    section_page(
        "app-updates",
        section_bar("app-updates", "Updates", None, None, None, Some(check_now)),
        body,
    )
}

/// Where the feedback modal posts to: the destination compiled into this build, the user's
/// override of either half, and a check against the service. The key is never on this side — the
/// host sends whether one is set and where from. It is edited with `secret_row`, never on blur.
fn feedback(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    use crate::state::settings::{FIELD_FEEDBACK_KEY, FIELD_FEEDBACK_URL, FeedbackTest};
    use crate::ui::kit::{SecretClear, SecretState, SecretVerbs, secret_row};
    use kubiq_proto::feedback::FeedbackSource;

    let bar = section_bar("app-feedback", "Feedback", None, None, None, None);
    let intro = note(
        "Where the feedback form sends a report. An override here wins over the built-in value.",
        theme::text_muted(),
    );
    let Some(settings) = app.workbench.settings.feedback.as_ref() else {
        return section_page(
            "app-feedback",
            bar,
            vec![
                intro,
                loading("app-feedback-loading", Some("Asking the host\u{2026}")).into_any_element(),
            ],
        );
    };

    // A value that is not set already says "Not set" or "No URL", so it gets no second badge.
    let source_badge = |source: FeedbackSource| match source {
        FeedbackSource::None => None,
        source => Some(type_tag(source.label())),
    };

    let mut rows = vec![intro];
    if let Some(error) = &settings.error {
        rows.push(status_line(
            Status::Error,
            &crate::ui::kit::plain_error(error),
        ));
    }
    rows.push(setting_row(
        "Intake URL",
        "Where reports are posted, as it resolves now.",
        div()
            .flex()
            .flex_none()
            .min_w(px(0.))
            .max_w(px(320.))
            .items_center()
            .gap_2()
            .child(elided(
                "app-feedback-url-value",
                settings.url.clone().unwrap_or_else(|| "No URL".to_string()),
                theme::text_muted(),
                theme::font(Family::Chrome, Role::Body),
            ))
            .children(source_badge(settings.url_source))
            .into_any_element(),
    ));
    if settings.url.is_none() {
        rows.push(status_line(Status::Warning, "Add a URL to send reports."));
    }

    let mut url_control = div()
        .flex()
        .flex_1()
        .min_w(px(220.))
        .max_w(px(crate::ui::kit::TEXT_FIELD_MAX))
        .items_center()
        .gap_2()
        .child(div().flex_1().min_w(px(0.)).child(text_field(
            "app-settings-feedback-url",
            &app.feedback_url_input,
            Width::Fill,
            window,
            cx,
        )));
    if settings.url_source == FeedbackSource::Override {
        url_control = url_control.child(crate::ui::kit::icon_button(
            "app-settings-feedback-clear-url",
            IconName::Close,
            "Clear the URL override",
            false,
            cx.listener(|this, _, _, cx| this.clear_feedback_override(true, false, cx)),
        ));
    }
    rows.push(setting_row_status(
        "URL override",
        "Empty keeps the current URL. Saved when you press Enter or leave the field.",
        url_control.into_any_element(),
        field_status(app, FIELD_FEEDBACK_URL),
    ));

    let key_state = if app.workbench.settings.secret_edit == Some(FIELD_FEEDBACK_KEY) {
        SecretState::Edit {
            field: text_field(
                "app-settings-feedback-key",
                &app.feedback_key_input,
                Width::Fixed(px(theme::scaled(220.))),
                window,
                cx,
            )
            .into_any_element(),
            ready: !app.feedback_key_input.read(cx).value().trim().is_empty(),
        }
    } else if app.workbench.settings.row_confirm.as_deref() == Some("app-settings-feedback-key") {
        SecretState::Clearing
    } else {
        SecretState::Read {
            set: settings.key_set,
            source: source_badge(settings.key_source),
        }
    };
    let clearable = settings.key_source == FeedbackSource::Override;
    rows.push(secret_row(
        "app-settings-feedback-key",
        "Key override",
        "The intake key reports are posted with. It is kept in the system keychain and never \
         shown.",
        key_state,
        field_status(app, FIELD_FEEDBACK_KEY),
        SecretVerbs {
            on_edit: Box::new(cx.listener(|this, _, window, cx| {
                this.set_secret_edit(Some(FIELD_FEEDBACK_KEY), window, cx)
            })),
            on_save: Box::new(cx.listener(|this, _, _, cx| this.save_feedback_key(cx))),
            on_cancel: Box::new(
                cx.listener(|this, _, window, cx| this.set_secret_edit(None, window, cx)),
            ),
            clear: clearable.then(|| SecretClear {
                on_ask: Box::new(cx.listener(|this, _, _, cx| {
                    this.ask_row_delete("app-settings-feedback-key".to_string(), cx)
                })),
                on_yes: Box::new(
                    cx.listener(|this, _, _, cx| this.clear_feedback_override(false, true, cx)),
                ),
                on_no: Box::new(cx.listener(|this, _, _, cx| this.keep_row(cx))),
            }),
        },
    ));
    if !settings.key_set && app.workbench.settings.secret_edit != Some(FIELD_FEEDBACK_KEY) {
        rows.push(status_line(Status::Warning, "Add a key to send reports."));
    }
    // A typed key asks before a nav switch, Escape or close drops it.
    if app.workbench.settings.secret_edit == Some(FIELD_FEEDBACK_KEY)
        && app.workbench.settings.detail.confirm_back
    {
        rows.push(inline_confirm(
            "app-settings-feedback-key-discard",
            "Discard the typed key?",
            "Discard",
            "Keep editing",
            false,
            cx.listener(|this, _, window, cx| this.set_secret_edit(None, window, cx)),
            cx.listener(|this, _, _, cx| this.detail_keep(cx)),
        ));
    }

    let testing = matches!(
        app.workbench.settings.feedback_test,
        Some(FeedbackTest::Running)
    );
    rows.push(
        div()
            .flex()
            .child(ghost_button_if(
                "app-settings-feedback-test",
                None,
                "Test",
                !testing,
                "A test is running.",
                cx.listener(|this, _, _, cx| this.test_feedback(cx)),
            ))
            .into_any_element(),
    );
    match &app.workbench.settings.feedback_test {
        Some(FeedbackTest::Running) => rows.push(status_line(Status::Pending, "Testing\u{2026}")),
        Some(FeedbackTest::Done(result)) if result.ok => rows.push(status_line(
            Status::Ok,
            &match &result.key_name {
                Some(name) => format!("Connected, key \u{201c}{name}\u{201d}."),
                None => "Connected.".to_string(),
            },
        )),
        Some(FeedbackTest::Done(result)) => rows.push(status_line(
            Status::Error,
            &result
                .error
                .as_ref()
                .map(|reason| {
                    format!(
                        "Test failed: {}.",
                        crate::ui::kit::plain_error(reason).trim_end_matches('.')
                    )
                })
                .unwrap_or_else(|| "Test failed.".to_string()),
        )),
        None => {}
    }

    section_page("app-feedback", bar, rows)
}

/// The two grounds. Picking the one already lit is not a flip, so it does nothing.
fn ground_choice(current: theme::ThemeId, cx: &mut Context<AppState>) -> AnyElement {
    let counterpart = current.counterpart();
    let dark = current.mode() == theme::Mode::Dark;
    let view = cx.entity();
    choice_group(
        "app-settings-ground",
        &[("Dark", None), ("Light", None)],
        if dark { 0 } else { 1 },
        true,
        crate::ui::indexed(&view, move |this, ix, _, cx| {
            if (ix == 0) != dark {
                this.set_palette(counterpart, cx);
            }
        }),
    )
    .into_any_element()
}

/// The accents, as swatches: the palette's own first, then every accent the build ships.
///
/// A swatch rather than a pill because the choice *is* the colour, and the name is on its hover.
/// Not a project swatch — `D19` keeps those out of this axis.
fn accent_choice(palette: theme::ThemeId, cx: &mut Context<AppState>) -> AnyElement {
    let current = theme::accent_id();
    let own = theme::palette_for(palette).palette.accent.primary;

    let mut swatches = vec![accent_swatch(
        "app-settings-accent-default",
        "The palette's own",
        own,
        current.is_none(),
        None,
        cx,
    )];
    swatches.extend(theme::AccentId::all().map(|id| {
        accent_swatch(
            ElementId::Name(format!("app-settings-accent-{}", id.slug()).into()),
            id.name(),
            id.seed(),
            current == Some(id),
            Some(id),
            cx,
        )
    }));

    pill_row(swatches).into_any_element()
}

fn accent_swatch(
    id: impl Into<ElementId>,
    name: &'static str,
    colour: gpui::Rgba,
    active: bool,
    accent: Option<theme::AccentId>,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let label: SharedString = name.into();
    div()
        .id(id)
        .size(px(22.))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .bg(colour)
        .border_1()
        .border_color(if active {
            theme::text()
        } else {
            theme::border()
        })
        .when(active, |this| {
            this.child(div().size(px(6.)).bg(theme::text()))
        })
        .tooltip(move |window, cx| {
            gpui_component::tooltip::Tooltip::new(label.clone()).build(window, cx)
        })
        .on_click(cx.listener(move |this, _, _, cx| this.set_accent(accent, cx)))
        .into_any_element()
}

/// How near a stored value has to be to a ladder stop to light its pill. A value nudged by
/// `⌘=` or written by another build lands between stops and lights nothing, which is honest.
const PILL_EPSILON: f32 = 0.005;

/// The Size section: the two axes, the presets that name a point on them, and the per-family
/// trims a popover has no room for.
///
/// **Every control here is the one the status-bar popover draws** — `ui::size` builds both, so a
/// change to either lands in one place. What is extra is what does not belong in a popover: the
/// preset list with rename and delete, and the three trims. Reset is the bar's own ghost button.
fn size_section(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    let metrics = theme::metrics();
    let reset = ghost_button(
        "app-settings-size-reset",
        None,
        "Reset",
        cx.listener(|this, _, window, cx| this.reset_size(window, cx)),
    )
    .tooltip(|window, cx| {
        gpui_component::tooltip::Tooltip::new(
            "Both sizes back to the defaults. The three text trims stay where you put them.",
        )
        .build(window, cx)
    })
    .into_any_element();

    section_page(
        "app-size",
        section_bar("app-size", "Size", None, None, None, Some(reset)),
        vec![
            setting_row(
                "Interface size",
                "How big the whole window is drawn: rows, rail, padding, icons and text, in the \
                 same proportions. Regions you dragged to a size keep it.",
                size::settings_slider(
                    size::interface_slider(app, "app-settings-ui-scale"),
                    metrics.ui_scale,
                ),
            ),
            setting_row(
                "Text size",
                "How big text is drawn inside that window. It is the one control here that \
                 changes a proportion.",
                size::settings_slider(
                    size::text_slider(app, "app-settings-text-ratio"),
                    metrics.text_ratio,
                ),
            ),
            size::preset_list(app, window, cx),
            setting_row(
                "Chrome text",
                "The titlebar, status bar, rail, tabs, menus, modals and settings. Growing it \
                 reflows the window.",
                trim_choice(theme::Family::Chrome, metrics.chrome_trim, cx),
            ),
            setting_row(
                "Conversation text",
                "The transcript, tool blocks, composer and agents columns.",
                trim_choice(theme::Family::Conversation, metrics.conversation_trim, cx),
            ),
            setting_row(
                "Content text",
                "The editor, viewer, explorer tree, search results and terminal panes. \u{2318}= \
                 and \u{2318}- move the same value.",
                trim_choice(theme::Family::Content, metrics.content_trim, cx),
            ),
        ],
    )
}

/// One family's trim, as the ladder in [`TRIMS`], one lit.
fn trim_choice(family: theme::Family, current: f32, cx: &mut Context<AppState>) -> AnyElement {
    let labels: Vec<(&str, Option<&str>)> = TRIMS.iter().map(|(_, label)| (*label, None)).collect();
    let view = cx.entity();
    choice_group(
        ElementId::Name(format!("app-settings-{}-trim", family.name()).into()),
        &labels,
        TRIMS
            .iter()
            .position(|(trim, _)| (current - trim).abs() < PILL_EPSILON)
            .unwrap_or(usize::MAX),
        true,
        crate::ui::indexed(&view, move |this, ix, _, cx| {
            if let Some((trim, _)) = TRIMS.get(ix) {
                this.set_trim(family, *trim, cx);
            }
        }),
    )
    .into_any_element()
}

fn file_explorer(app: &AppState, cx: &mut Context<AppState>) -> AnyElement {
    let on = app.workbench.settings.ui.explorer_preview;
    let host = &app.workbench.settings.host;
    let mut rows = vec![
        hint_row(
            "app-settings-explorer-preview-hint",
            "Open files in previews",
            "A single click opens a temporary tab, replaced by the next preview. Double-click, \
             Shift-click and Shift-Enter open permanently either way.",
            check_box(
                "app-settings-explorer-preview",
                on,
                cx.listener(|this, _, _, cx| this.toggle_explorer_preview(cx)),
            )
            .into_any_element(),
        ),
        hint_row(
            "app-settings-explorer-hidden-hint",
            "Show hidden files",
            "Dotfiles and dot-folders in the tree, the flat list and the filter. The eye in the \
             explorer's header is the same switch.",
            check_box(
                "app-settings-explorer-hidden",
                app.workbench.settings.ui.explorer_hidden,
                cx.listener(|this, _, _, cx| this.toggle_explorer_hidden(cx)),
            )
            .into_any_element(),
        ),
    ];
    rows.extend(
        crate::state::node::RootKind::ALL
            .into_iter()
            .map(|root| explorer_section_row(app, root, cx)),
    );
    rows.extend([
        folder_row(
            "Default project folder",
            "Where a clone lands unless the clone modal points somewhere else.",
            "app-settings-projects-root",
            host.projects_root.as_deref(),
            false,
            cx,
        ),
        folder_row(
            "Ephemeral folder",
            "Where a throwaway clone lands. It is the only tree Kubiq deletes a project folder \
             from.",
            "app-settings-ephemeral-root",
            host.ephemeral_root.as_deref(),
            true,
            cx,
        ),
    ]);
    // A chooser the system refused to open is said here, where it was asked.
    if let Some(error) = app
        .workbench
        .settings
        .error(SettingsSection(ids::FILE_EXPLORER))
    {
        rows.insert(
            0,
            banner(
                "app-file-explorer-error",
                Status::Error,
                error,
                Some(Box::new(cx.listener(|this, _, _, cx| {
                    this.dismiss_section_notice(SettingsSection(ids::FILE_EXPLORER), cx)
                }))),
            ),
        );
    }
    section_page(
        "app-file-explorer",
        section_bar("app-file-explorer", "File explorer", None, None, None, None),
        rows,
    )
}

/// Whether the explorer shows one section: `Auto` lets the mode that owns it decide, `Show` and
/// `Hide` decide for every mode.
fn explorer_section_row(
    app: &AppState,
    root: crate::state::node::RootKind,
    cx: &mut Context<AppState>,
) -> AnyElement {
    use crate::state::explorer::sections::SectionShow;
    let current = app
        .workbench
        .settings
        .ui
        .explorer_sections
        .get(&root)
        .copied()
        .unwrap_or_default();
    let labels: Vec<(&str, Option<&str>)> = SectionShow::ALL
        .iter()
        .map(|show| (show.label(), None))
        .collect();
    let view = cx.entity();
    setting_row(
        &format!("{} section", root.label()),
        "Auto shows the section while the mode that owns it is enabled. Show shows it while \
         that mode is off too. Hide never shows it.",
        choice_group(
            ElementId::Name(format!("app-settings-explorer-section-{}", root.label()).into()),
            &labels,
            SectionShow::ALL
                .iter()
                .position(|show| *show == current)
                .unwrap_or(0),
            true,
            crate::ui::indexed(&view, move |this, ix, _, cx| {
                if let Some(show) = SectionShow::ALL.get(ix) {
                    this.set_section_show(root, *show, cx);
                }
            }),
        )
        .into_any_element(),
    )
}

/// One host-owned folder, and the platform's own chooser for it.
///
/// **An empty value is drawn as a placeholder, never as a path.** The host resolves its own
/// default and the contract does not name one, so the interface saying where that is would be a
/// guess the user could not correct. Clear is disabled while the value is the default.
fn folder_row(
    label: &str,
    note: &str,
    id: &'static str,
    value: Option<&str>,
    ephemeral: bool,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let held = value.map(str::trim).filter(|path| !path.is_empty());
    let (text, colour) = match held {
        Some(path) => (path.to_string(), theme::text_muted()),
        None => ("Default".to_string(), theme::text_faint()),
    };

    setting_row(
        label,
        note,
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                elided(
                    ElementId::Name(format!("{id}-value").into()),
                    text,
                    colour,
                    theme::font(theme::Family::Chrome, theme::Role::Body),
                )
                .max_w(px(220.)),
            )
            .child(ghost_button(
                ElementId::Name(format!("{id}-choose").into()),
                None,
                "Choose\u{2026}",
                cx.listener(move |this, _, _, cx| this.choose_clone_root(ephemeral, cx)),
            ))
            .child(ghost_button_if(
                ElementId::Name(format!("{id}-clear").into()),
                None,
                "Clear",
                held.is_some(),
                "Already the default.",
                cx.listener(move |this, _, _, cx| {
                    this.set_clone_root(String::new(), ephemeral, cx)
                }),
            ))
            .into_any_element(),
    )
}

fn editor(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    let current = app.workbench.settings.ui.markdown_open;
    let vim = app.workbench.settings.ui.vim_mode;
    let view = cx.entity();
    let open = MarkdownOpen::all();
    let open_labels: Vec<(&str, Option<&str>)> =
        open.iter().map(|choice| (choice.label(), None)).collect();
    let markdown = choice_group(
        "app-settings-markdown",
        &open_labels,
        open.iter()
            .position(|choice| *choice == current)
            .unwrap_or(0),
        true,
        crate::ui::indexed(&view, move |this, ix, _, cx| {
            if let Some(choice) = open.get(ix) {
                this.set_markdown_open(*choice, cx);
            }
        }),
    );

    section_page(
        "app-editor",
        section_bar("app-editor", "Editor", None, None, None, None),
        // A page with form groups puts every row in one, so each group has the same rule and
        // the same space above it.
        vec![
            form_group(
                "Editing",
                vec![
                    hint_row(
                        "app-settings-markdown-hint",
                        "Markdown opens in",
                        "New markdown files start in this layout. Open tabs keep theirs.",
                        markdown.into_any_element(),
                    ),
                    hint_row(
                        "app-settings-vim-hint",
                        "Vim mode",
                        "Modal editing in the code editor and in every multi-line box. \
                         Single-line fields are unaffected. The status bar reports the mode and \
                         switches it too.",
                        check_box(
                            "app-settings-vim-mode",
                            vim,
                            cx.listener(|this, _, _, cx| this.toggle_vim_mode(cx)),
                        )
                        .into_any_element(),
                    ),
                    hint_row(
                        "app-settings-restore-hint",
                        "Restore conversations",
                        "A chat left open when Kubiq stops comes back at the next start and \
                         loads its session again. Only for an agent that can load a past \
                         session. Off, the tab comes back and waits for Restore.",
                        check_box(
                            "app-settings-restore-conversations",
                            app.workbench.settings.host.restore_conversations,
                            cx.listener(|this, _, _, cx| this.toggle_restore_conversations(cx)),
                        )
                        .into_any_element(),
                    ),
                    hint_row(
                        "app-settings-figures-hint",
                        "Agents can draw figures",
                        "Agents get a tool that draws a diagram or a chart into the \
                         conversation. A change applies to agents started after it.",
                        check_box(
                            "app-settings-figures",
                            app.workbench.settings.host.figures,
                            cx.listener(|this, _, _, cx| this.toggle_figures(cx)),
                        )
                        .into_any_element(),
                    ),
                    hint_row(
                        "app-settings-canvas-hint",
                        "Agents can open a canvas",
                        "Agents get a tool that keeps a live page beside the conversation. A \
                         second agent writes the page, and its scripts run on this computer. \
                         Kubiq gives the page no files and blocks its requests. A change applies to \
                         agents started after it.",
                        check_box(
                            "app-settings-canvas",
                            app.workbench.settings.host.canvas,
                            cx.listener(|this, _, _, cx| this.toggle_canvas(cx)),
                        )
                        .into_any_element(),
                    ),
                    // In the open, not in the hint: the user must read it before the switch.
                    status_line(
                        Status::Warning,
                        "A page can still send short texts out through name lookups. The other \
                         walls are tested in Chromium only, not on macOS and Windows.",
                    ),
                ],
            ),
            form_group(
                "Closing a tab",
                vec![
                    hint_row(
                        "app-settings-terminal-close-hint",
                        "Terminal tab",
                        "A pane running a plain shell. Hide leaves it running. Close kills it \
                         and asks first.",
                        tab_close_choice(
                            "terminal",
                            app.workbench.settings.ui.terminal_close,
                            cx,
                            |this, choice, cx| this.set_terminal_close(choice, cx),
                        ),
                    ),
                    hint_row(
                        "app-settings-agent-terminal-close-hint",
                        "Agent terminal tab",
                        "A pane running an agent harness. Hide leaves the harness working. \
                         Close kills it.",
                        tab_close_choice(
                            "agent-terminal",
                            app.workbench.settings.ui.agent_terminal_close,
                            cx,
                            |this, choice, cx| this.set_agent_terminal_close(choice, cx),
                        ),
                    ),
                    hint_row(
                        "app-settings-agent-chat-close-hint",
                        "Agent chat tab",
                        "A view onto a conversation the host owns. Hide leaves the conversation \
                         running. Close deletes it and asks first.",
                        tab_close_choice(
                            "agent-chat",
                            app.workbench.settings.ui.agent_chat_close,
                            cx,
                            |this, choice, cx| this.set_agent_chat_close(choice, cx),
                        ),
                    ),
                ],
            ),
            form_group(
                "Board",
                vec![setting_row_status(
                    "Mission term",
                    "The word for a task that can have children and a plan: mission, epic, user \
                     story. A project may override it.",
                    text_field(
                        "app-settings-mission-term",
                        &app.mission_term_input,
                        Width::Fixed(px(theme::scaled(220.))),
                        window,
                        cx,
                    )
                    .into_any_element(),
                    field_status(app, crate::state::settings::FIELD_MISSION_TERM),
                )],
            ),
        ],
    )
}

/// The two endings a tab's × can have, one lit, for the three rows that each pick between the
/// same pair.
///
/// The mutator is passed in rather than the setting being named here: the three differ only in
/// which field they write, and a control that knew which one it was would be three controls.
fn tab_close_choice(
    slug: &'static str,
    current: TabClose,
    cx: &mut Context<AppState>,
    set: impl Fn(&mut AppState, TabClose, &mut Context<AppState>) + 'static,
) -> AnyElement {
    let all = TabClose::all();
    let labels: Vec<(&str, Option<&str>)> =
        all.iter().map(|choice| (choice.label(), None)).collect();
    let view = cx.entity();
    choice_group(
        ElementId::Name(format!("app-settings-{slug}-close").into()),
        &labels,
        all.iter()
            .position(|choice| *choice == current)
            .unwrap_or(0),
        true,
        crate::ui::indexed(&view, move |this, ix, _, cx| {
            if let Some(choice) = all.get(ix) {
                set(this, *choice, cx);
            }
        }),
    )
    .into_any_element()
}

/// What every project search does: how much is indexed, what is skipped, and what it falls back
/// to. The excludes are tags with a field that adds. The fallback tools are a comma-separated
/// line. Both commit on Enter and on blur with "Saved" under them — see the subscriptions in
/// `app/boot.rs`, and `sync_settings_fields` for what fills the fallback line.
fn search(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    use crate::state::settings::{FIELD_SEARCH_EXCLUDES, FIELD_SEARCH_FALLBACKS};

    let excludes = &app.workbench.settings.host.search_excludes;
    let pending = app.workbench.settings.row_confirm.as_deref();
    let tags: Vec<AnyElement> = excludes
        .iter()
        .enumerate()
        .map(|(index, glob)| {
            // Keyed on the pattern, not its index: a list that changes under the question must
            // not move it onto another pattern.
            let ask = format!("app-settings-exclude:{glob}");
            removable_tag(
                ElementId::Name(format!("app-settings-exclude-tag-{index}").into()),
                ElementId::Name(format!("app-settings-exclude-remove-{index}").into()),
                glob.clone(),
                glob.clone(),
                theme::surface(),
                theme::border(),
                theme::text(),
                false,
                |_, _, _| {},
                cx.listener(move |this, _, _, cx| this.ask_row_delete(ask.clone(), cx)),
            )
            .into_any_element()
        })
        .collect();
    let confirm = excludes
        .iter()
        .find(|glob| pending == Some(format!("app-settings-exclude:{glob}").as_str()))
        .map(|glob| {
            let removed = glob.clone();
            row_delete_confirm(
                &format!("app-settings-exclude:{glob}"),
                "this pattern",
                cx.listener(move |this, _, _, cx| {
                    this.keep_row(cx);
                    this.remove_search_exclude(&removed, cx)
                }),
                cx.listener(|this, _, _, cx| this.keep_row(cx)),
            )
        });
    let mut excluded = div()
        .w(gpui::relative(1.))
        .py_3()
        .flex()
        .flex_col()
        .gap_2()
        .border_b_1()
        .border_color(theme::border())
        .child(label_block(
            "Excluded paths",
            "Globs every project search skips, on top of the project's ignore rules. Press \
             Enter or leave the field to add one.",
        ));
    excluded = if tags.is_empty() {
        excluded.child(
            div()
                .text_size(theme::font(Family::Chrome, Role::Label))
                .text_color(theme::text_faint())
                .child("Nothing excluded."),
        )
    } else {
        excluded.child(pill_row(tags))
    };
    excluded = excluded.children(confirm).child(text_field(
        "app-settings-search-excludes",
        &app.search_excludes_input,
        Width::Fill,
        window,
        cx,
    ));
    if let Some((kind, text)) = field_status(app, FIELD_SEARCH_EXCLUDES) {
        excluded = excluded.child(status_line(kind, text));
    }

    section_page(
        "app-search",
        section_bar("app-search", "Search", None, None, None, None),
        vec![
            excluded.into_any_element(),
            hint_row(
                "app-settings-index-hint",
                "Keep an index",
                "Off: every search reads all files. Full text: faster search. Full text + \
                 symbols: also Go to definition.",
                index_level_choice(app.workbench.settings.host.index_level, cx),
            ),
            setting_row_status(
                "Fallback tools",
                "External tools tried in order when the built-in matcher cannot answer. Empty \
                 means no fallback, and tools that match file names only are refused.",
                div()
                    .flex()
                    .flex_1()
                    .min_w(px(220.))
                    .max_w(px(crate::ui::kit::TEXT_FIELD_MAX))
                    .child(text_field(
                        "app-settings-search-fallbacks",
                        &app.search_fallbacks_input,
                        Width::Fill,
                        window,
                        cx,
                    ))
                    .into_any_element(),
                field_status(app, FIELD_SEARCH_FALLBACKS),
            ),
        ],
    )
}

/// Where the host finds the PostgreSQL client tools a backup or restore runs: one folder per
/// major version, as `<version>=<folder>` pairs. Commits on Enter and on blur, the Search lists'
/// rule.
fn databases(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    use crate::state::settings::FIELD_PG_TOOL_DIRS;
    section_page(
        "app-databases",
        section_bar("app-databases", "Databases", None, None, None, None),
        vec![setting_row_status(
            "PostgreSQL tools",
            "The folder of pg_dump, pg_restore and psql for each major version, as \
             16=/usr/lib/postgresql/16/bin, semicolon-separated. A backup or restore looks \
             here first, the newest version first, then in PATH and the install folders.",
            div()
                .flex()
                .flex_1()
                .min_w(px(220.))
                .max_w(px(crate::ui::kit::TEXT_FIELD_MAX))
                .child(text_field(
                    "app-settings-pg-tool-dirs",
                    &app.pg_tool_dirs_input,
                    Width::Fill,
                    window,
                    cx,
                ))
                .into_any_element(),
            field_status(app, FIELD_PG_TOOL_DIRS),
        )],
    )
}

/// What an available backend's chip says: the name the host gave it, and how much it can hold.
fn assist_available(info: &AssistInfo) -> String {
    match &info.limits {
        Some(limits) => format!(
            "{} \u{b7} {} tokens of context",
            limits.label, limits.context_tokens
        ),
        None => "Assistance is available on this host".to_string(),
    }
}

/// The three indexing levels, one lit.
///
/// Named for what they cost the user rather than for what they are: "Full text" and "Full text +
/// symbols" say what is kept, where `light` and `full` would only say which is bigger.
fn index_level_choice(current: IndexLevel, cx: &mut Context<AppState>) -> AnyElement {
    const LEVELS: [(IndexLevel, &str); 3] = [
        (IndexLevel::None, "Off"),
        (IndexLevel::Light, "Full text"),
        (IndexLevel::Full, "Full text + symbols"),
    ];
    let labels: Vec<(&str, Option<&str>)> =
        LEVELS.iter().map(|(_, label)| (*label, None)).collect();
    let view = cx.entity();
    choice_group(
        "app-settings-index",
        &labels,
        LEVELS
            .iter()
            .position(|(level, _)| *level == current)
            .unwrap_or(0),
        true,
        crate::ui::indexed(&view, |this, ix, _, cx| {
            if let Some((level, _)) = LEVELS.get(ix) {
                this.set_index_level(*level, cx);
            }
        }),
    )
    .into_any_element()
}

/// The Agent definitions section: the shared renderer, at the application level.
fn agent_definitions(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    crate::ui::agent_definitions::panel(
        app,
        window,
        cx,
        crate::ui::agent_definitions::Level::App,
        true,
    )
}

/// The `kubiq` command on the shell's `PATH`.
///
/// Everything drawn here is the host's answer — where the shortcut is, where one would go, which
/// directories were considered. The interface owns none of these paths and asks for one of three
/// actions; `app/settings.rs` sends them and the answer redraws this section.
fn command_line(app: &AppState, cx: &mut Context<AppState>) -> AnyElement {
    let bar = section_bar("app-command-line", "Command line", None, None, None, None);
    let intro = note(COMMAND_LINE_NOTE, theme::text_muted());
    let Some(cli) = app.workbench.settings.cli.clone() else {
        return section_page(
            "app-command-line",
            bar,
            vec![
                intro,
                loading("app-command-line-loading", Some("Looking\u{2026}")).into_any_element(),
            ],
        );
    };

    let installed = cli.installed.is_some();
    let (verb, action) = match (installed, cli.stale) {
        (true, true) => ("Update", CliShortcutAction::Install),
        (true, false) => ("Remove", CliShortcutAction::Remove),
        (false, _) => ("Install", CliShortcutAction::Install),
    };
    let target = cli.target.clone().unwrap_or_default();
    let on_path = cli
        .candidates
        .iter()
        .find(|dir| dir.chosen)
        .is_some_and(|dir| dir.on_path);

    // `None` is a plain fact with no verdict in it, drawn as a faint line.
    let (text, kind) = match (&cli.installed, cli.stale, cli.target.is_some(), on_path) {
        (_, _, false, _) => (
            "Cannot install: no writable folder on PATH.".to_string(),
            Some(Status::Error),
        ),
        (Some(path), true, ..) => (
            format!("Out of date: {path} opens a different Kubiq build."),
            Some(Status::Error),
        ),
        (Some(path), false, _, true) => (format!("{path} is on PATH."), Some(Status::Ok)),
        (Some(path), false, _, false) => (
            format!("{path} is not on PATH. Add its folder to your shell profile."),
            Some(Status::Warning),
        ),
        (None, .., true) => (format!("Installs to {target}."), None),
        (None, ..) => (
            format!("Installs to {target}. That folder is not on PATH."),
            Some(Status::Warning),
        ),
    };

    let remove_key = "app-settings-cli-remove";
    let control = if verb == "Remove" {
        if app.workbench.settings.row_confirm.as_deref() == Some(remove_key) {
            inline_confirm(
                remove_key,
                "Remove the kubiq command?",
                "Remove",
                "Keep",
                true,
                cx.listener(move |this, _, _, cx| {
                    this.keep_row(cx);
                    this.ask_cli_shortcut(action);
                    cx.notify();
                }),
                cx.listener(|this, _, _, cx| this.keep_row(cx)),
            )
        } else {
            ghost_button(
                remove_key,
                Some(IconName::Delete),
                verb,
                cx.listener(|this, _, _, cx| this.ask_row_delete(remove_key.to_string(), cx)),
            )
            .into_any_element()
        }
    } else {
        primary_button_if(
            "app-settings-cli-action",
            Some(IconName::SquareTerminal),
            verb,
            cli.target.is_some(),
            "Cannot install: no writable folder on PATH.",
            cx.listener(move |this, _, _, cx| {
                this.ask_cli_shortcut(action);
                cx.notify();
            }),
        )
        .into_any_element()
    };

    let mut rows = vec![intro];
    if let Some(error) = cli.error.clone() {
        rows.push(banner(
            "app-command-line-error",
            Status::Error,
            &error,
            Some(Box::new(cx.listener(|this, _, _, cx| {
                this.dismiss_section_notice(SettingsSection(ids::COMMAND_LINE), cx)
            }))),
        ));
    }
    rows.push(match kind {
        Some(kind) => setting_row_status(
            "The kubiq command",
            "kubiq . opens a folder as a project. kubiq README.md opens a file. Both use the \
             window that already holds it, when there is one.",
            control,
            Some((kind, text.as_str())),
        ),
        None => setting_row_status(
            "The kubiq command",
            &format!("kubiq . opens a folder as a project. kubiq README.md opens a file. {text}"),
            control,
            None,
        ),
    });
    rows.push(candidate_list(&cli));
    section_page("app-command-line", bar, rows)
}

/// The section's own intro, named once because the "looking" state draws it too.
const COMMAND_LINE_NOTE: &str = "A small script Kubiq writes into a directory on your PATH. \
     Removing it removes only that script, never a kubiq you put there yourself.";

/// *Open in Kubiq* on Explorer's right-click menu.
///
/// On [`command_line`]'s terms: everything drawn is the host's answer, the interface touches no
/// registry key and names no executable, and `app/settings.rs` sends one of three actions whose
/// answer redraws this section.
fn shell_integration(app: &AppState, cx: &mut Context<AppState>) -> AnyElement {
    let bar = section_bar(
        "app-shell-integration",
        "Shell integration",
        None,
        None,
        None,
        None,
    );
    let intro = note(SHELL_INTEGRATION_NOTE, theme::text_muted());
    let Some(shell) = app.workbench.settings.shell.clone() else {
        return section_page(
            "app-shell-integration",
            bar,
            vec![
                intro,
                loading("app-shell-integration-loading", Some("Looking\u{2026}"))
                    .into_any_element(),
            ],
        );
    };
    if !shell.supported {
        return section_page(
            "app-shell-integration",
            bar,
            vec![
                intro,
                note("Not available on this system.", theme::text_faint()),
            ],
        );
    }

    let (verb, action) = match (shell.installed, shell.stale) {
        (true, true) => ("Update", ShellIntegrationAction::Install),
        (true, false) => ("Remove", ShellIntegrationAction::Remove),
        (false, _) => ("Install", ShellIntegrationAction::Install),
    };
    let status = match (shell.installed, shell.stale) {
        (true, true) => (
            "Out of date: it opens a different Kubiq build.",
            Some(Status::Error),
        ),
        (true, false) => ("Installed on the right-click menu.", Some(Status::Ok)),
        (false, _) => ("Not installed.", None),
    };

    let remove_key = "app-settings-shell-remove";
    let control = if verb == "Remove" {
        if app.workbench.settings.row_confirm.as_deref() == Some(remove_key) {
            inline_confirm(
                remove_key,
                "Remove Open in Kubiq?",
                "Remove",
                "Keep",
                true,
                cx.listener(move |this, _, _, cx| {
                    this.keep_row(cx);
                    this.ask_shell_integration(action);
                    cx.notify();
                }),
                cx.listener(|this, _, _, cx| this.keep_row(cx)),
            )
        } else {
            ghost_button(
                remove_key,
                Some(IconName::Delete),
                verb,
                cx.listener(|this, _, _, cx| this.ask_row_delete(remove_key.to_string(), cx)),
            )
            .into_any_element()
        }
    } else {
        primary_button_if(
            "app-settings-shell-action",
            Some(IconName::FolderOpen),
            verb,
            shell.command.is_some(),
            "Kubiq cannot find its own executable.",
            cx.listener(move |this, _, _, cx| {
                this.ask_shell_integration(action);
                cx.notify();
            }),
        )
        .into_any_element()
    };

    let mut rows = vec![
        intro,
        setting_row_status(
            "Open in Kubiq",
            "Right-click a file, a folder, or the empty space inside an open folder and pick \
             Open in Kubiq. The path opens in the window that is already up.",
            control,
            status.1.map(|kind| (kind, status.0)),
        ),
    ];
    if status.1.is_none() {
        rows.push(note(status.0, theme::text_faint()));
    }
    if let Some(command) = &shell.command {
        rows.push(
            elided(
                "app-shell-command",
                format!("Runs {command}"),
                theme::text_faint(),
                theme::font(Family::Chrome, Role::Meta),
            )
            .into_any_element(),
        );
    }
    if let Some(error) = shell.error.clone() {
        rows.push(banner(
            "app-shell-integration-error",
            Status::Error,
            &error,
            Some(Box::new(cx.listener(|this, _, _, cx| {
                this.dismiss_section_notice(SettingsSection(ids::SHELL_INTEGRATION), cx)
            }))),
        ));
    }
    section_page("app-shell-integration", bar, rows)
}

/// The section's own intro, named once because the "looking" state draws it too.
const SHELL_INTEGRATION_NOTE: &str = "Adds Open in Kubiq to the Explorer right-click menu for \
     files, folders and folder backgrounds, for the current user only. Removing it removes only \
     the entries Kubiq wrote.";

/// Every directory considered, in the order the host considered them, so a machine that has none
/// of them says why rather than failing silently.
fn candidate_list(cli: &CliShortcut) -> AnyElement {
    let rows: Vec<AnyElement> = cli
        .candidates
        .iter()
        .enumerate()
        .map(|(index, dir)| {
            let state = match (dir.exists, dir.on_path) {
                (false, _) => "Missing",
                (true, true) => "Exists, on PATH",
                (true, false) => "Exists, not on PATH",
            };
            let chips = if dir.chosen {
                vec![state_chip("Chosen", theme::success(), 1.0).into_any_element()]
            } else {
                Vec::new()
            };
            list_row(
                ElementId::Name(format!("app-cli-dir-{index}").into()),
                &dir.path,
                state,
                chips,
                Vec::new(),
            )
        })
        .collect();

    record_list(
        "app-cli-dirs",
        ListHeader {
            title: "Folders considered".into(),
            count: rows.len(),
            filter: None,
            add: None,
        },
        rows,
        note("No folder on PATH was considered.", theme::text_faint()),
    )
}

/// One line of status beside a control, in the weight the settings rows use for it.
fn note(text: &str, colour: gpui::Rgba) -> AnyElement {
    div()
        .text_size(theme::font(Family::Chrome, Role::Meta))
        .text_color(colour)
        .child(SharedString::from(text.to_string()))
        .into_any_element()
}

/// The harness's display name, resolved through what the host offers — falling back to the
/// raw id when the host does not (or no longer) list that harness.
fn harness_label<'a>(app: &'a AppState, agent_type: &'a str) -> &'a str {
    app.workbench
        .agent_types
        .iter()
        .find(|info| info.id == agent_type)
        .map(|info| info.label.as_str())
        .unwrap_or(agent_type)
}

/// Which section a quota block is drawn in. Two things turn on it, and both are why this is a
/// parameter rather than something the block could work out for itself.
///
/// **Element ids.** `Installed` and `Accounts` are two sections of one page, drawn in one frame
/// with no id-bearing element between them, and the same `(account, harness)` pair reaches both —
/// the harness row shows its first signed-in identity's reading. Two blocks built from the same
/// id are one `GlobalElementId`, and the two `Refresh` buttons then share hover and press state.
///
/// **Whose figures these are.** Under `Accounts` the block sits inside the account's own header,
/// so naming the identity again would be saying it twice. Under `Installed` the row is the
/// harness, which runs as nobody, and an unattributed gauge there reads as the harness's own
/// total rather than as one login's.
#[derive(Clone, Copy, PartialEq, Eq)]
enum QuotaScope {
    /// A harness row under `Installed`, drawn on its first signed-in identity.
    Harness,
    /// One login under the account it belongs to.
    Account,
}

impl QuotaScope {
    fn tag(self) -> &'static str {
        match self {
            Self::Harness => "harness",
            Self::Account => "account",
        }
    }

    /// The identity the figures belong to, where the section around them has not already said it.
    fn whose(self, account: &str) -> String {
        match self {
            Self::Harness if account.is_empty() => String::new(),
            Self::Harness => format!("{account} \u{b7} "),
            Self::Account => String::new(),
        }
    }
}

/// How much of one login's plan is left: a row per window the provider states, then the plan,
/// the age of the reading and a refresh.
///
/// This is the surface that works when nothing is running, which is why every negative answer is
/// drawn in place rather than hidden — except the two that the foot line already says (asked and
/// nothing named, not asked yet) and a harness that states no limit, which draws nothing.
///
/// `account` is `None` where the surface has no identity in hand — a **harness** row under
/// `Installed` that nobody has signed into. Then what is drawn is one sentence saying so and
/// nothing else: no gauges, because a gauge is a reading of one login, and no `Refresh`, because
/// there is no login to ask.
fn harness_quota(
    app: &AppState,
    account: Option<&str>,
    agent_type: &str,
    now_ms: i64,
    scope: QuotaScope,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let note = |text: String, colour| {
        div()
            .text_size(theme::font(Family::Chrome, Role::Meta))
            .text_color(colour)
            .child(SharedString::from(text))
            .into_any_element()
    };

    let source = app
        .workbench
        .agent_types
        .iter()
        .find(|info| info.id == agent_type)
        .map(|info| info.quota)
        .unwrap_or_default();
    if !source.reports() {
        return div().into_any_element();
    }

    // No identity: the harness reports a limit, but a limit is always somebody's. Say that, and
    // stop. Not "Not read yet." — there is no `Refresh` on this block and nothing for one to ask,
    // so a sentence implying a reading is pending is an invitation to do something impossible.
    let Some(account) = account else {
        return div()
            .pl_2()
            .pb_1()
            .child(note(
                "Nobody is signed in \u{2014} a plan is always some identity's.".to_string(),
                theme::text_faint(),
            ))
            .into_any_element();
    };

    let snapshot = app.workbench.settings.quota(agent_type, account);
    let mut block = div().flex().flex_col().gap_1().pl_2().pb_1();

    match snapshot {
        Some(snapshot) if !snapshot.gauges.is_empty() => {
            // The double ring is the meter: both windows, each with its pace tick, and the
            // tooltip the footer's ring carries. The rows beside it keep the words.
            let ring = kit_quota_ring(
                ElementId::Name(
                    format!(
                        "app-settings-{}-{account}-{agent_type}-quota-ring",
                        scope.tag()
                    )
                    .into(),
                ),
                snapshot,
                28.,
                now_ms,
            );
            let mut drawn = 0;
            let rows = div()
                .flex_1()
                .min_w(px(0.))
                .flex()
                .flex_col()
                .gap_1()
                .children(snapshot.gauges.iter().map(|gauge| {
                    // The ring draws the first two windows that state a percentage; any further
                    // one keeps the linear meter, so it is not left with no graphic at all.
                    let ringed = gauge.reading.used_pct().is_some() && {
                        drawn += 1;
                        drawn <= 2
                    };
                    quota_gauge_row(gauge, now_ms, ringed)
                }));
            block = block.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .children(ring)
                    .child(rows),
            );
        }
        // Asked and nothing named, or not asked yet: the foot line below ("plan —", "read … ago")
        // already says which, so no sentence is drawn.
        Some(_) => {}
        None if source.probeable() => {}
        // A push-only harness has nothing to read while it is idle: the provider states its
        // window during a turn and offers no way to ask.
        None => {
            block = block.child(note(
                "Read while a turn runs \u{2014} this harness states its window unasked and \
                 offers no way to ask."
                    .to_string(),
                theme::text_faint(),
            ));
        }
    }

    // The host's sentence, verbatim: it is written to be read. Drawn beside whatever reading is
    // already on screen rather than in place of it — a refresh that failed does not make the last
    // good reading untrue.
    if let Some(error) = app.workbench.settings.quota_error(agent_type, account) {
        block = block.child(note(error.to_string(), theme::danger()));
    }

    let mut foot = div().flex().items_center().gap_2().child(
        div()
            .flex_1()
            .min_w(px(0.))
            .text_size(theme::font(Family::Chrome, Role::Meta))
            .text_color(theme::text_faint())
            .child(SharedString::from(match snapshot {
                // Who the provider says the home is signed in as, where it says (Codex): the one
                // way to tell two identities signed in to the same provider account apart.
                Some(snapshot) => format!(
                    "{}plan {}{} \u{b7} read {} ago",
                    scope.whose(account),
                    snapshot.plan.as_deref().unwrap_or("\u{2014}"),
                    snapshot
                        .email
                        .as_deref()
                        .map(|email| format!(" \u{b7} {email}"))
                        .unwrap_or_default(),
                    magnitude(now_ms - snapshot.as_of * 1000)
                ),
                None => format!("{}plan \u{2014}", scope.whose(account)),
            })),
    );
    foot = foot.child(ghost_button(
        ElementId::Name(
            format!(
                "app-settings-{}-{account}-{agent_type}-quota-refresh",
                scope.tag()
            )
            .into(),
        ),
        None,
        "Refresh",
        cx.listener({
            let account = account.to_string();
            let agent_type = agent_type.to_string();
            move |this, _, _, cx| this.refresh_quota(agent_type.clone(), account.clone(), cx)
        }),
    ));

    block.child(foot).into_any_element()
}

/// One window the provider states: what it calls it, how full it is, the reading in words, and
/// when it comes back.
///
/// A window the ring draws has no bar here (`ringed`); a reading with no denominator draws none — a meter without one somebody stated is the exact
/// thing the stats screen refuses to draw — and a reset nobody named is an em dash, never a zero.
fn quota_gauge_row(
    gauge: &kubiq_proto::quota::QuotaGauge,
    now_ms: i64,
    ringed: bool,
) -> AnyElement {
    let pct = gauge.reading.used_pct();
    let reset = match gauge.resets_at {
        Some(resets_at) if resets_at * 1000 >= now_ms => {
            format!("resets in {}", magnitude(resets_at * 1000 - now_ms))
        }
        Some(resets_at) => format!("reset {} ago", magnitude(now_ms - resets_at * 1000)),
        None => "\u{2014}".to_string(),
    };

    let row = div()
        .flex()
        .items_center()
        .gap_2()
        .child(
            div()
                .w(px(84.))
                .flex_none()
                .text_size(theme::font(Family::Chrome, Role::Meta))
                .text_color(theme::text_muted())
                .child(SharedString::from(gauge.label.clone())),
        )
        .child(
            div().flex_1().min_w(px(0.)).children(
                pct.filter(|_| !ringed)
                    .map(|pct| meter(pct as f32 / 100.0, theme::usage_tone(pct))),
            ),
        )
        .child(
            div()
                .flex_none()
                .text_size(theme::font(Family::Chrome, Role::Meta))
                .text_color(pct.map_or(theme::text_muted(), theme::usage_tone))
                .child(SharedString::from(gauge.reading.say())),
        )
        .child(
            div()
                .w(px(104.))
                .flex_none()
                .text_size(theme::font(Family::Chrome, Role::Meta))
                .text_color(theme::text_faint())
                .child(SharedString::from(reset)),
        );

    // The provider's own line about this window, where it gives one — carried through rather
    // than reworded, so a reader comparing Kubiq with the provider's dashboard finds both saying
    // the same thing.
    match &gauge.detail {
        None => row.into_any_element(),
        Some(detail) => div()
            .flex()
            .flex_col()
            .child(row)
            .child(
                div()
                    .pl(px(92.))
                    .text_size(theme::font(Family::Chrome, Role::Meta))
                    .text_color(theme::text_faint())
                    .child(SharedString::from(detail.clone())),
            )
            .into_any_element(),
    }
}

/// One URL the login pane printed: a button that opens it, and a small icon that copies it.
/// Truncated so a long URL cannot blow out the modal's fixed width — the full string is still
/// the element's tooltip, via [`elided`].
pub(crate) fn login_link_row(index: usize, url: String, cx: &mut Context<AppState>) -> AnyElement {
    let open_url = url.clone();
    let copy_url = url.clone();

    div()
        .flex()
        .items_center()
        .gap_1()
        .child(
            div()
                .id(ElementId::Name(
                    format!("app-settings-login-link-{index}").into(),
                ))
                .flex_1()
                .min_w(px(0.))
                .h(px(24.))
                .px_2()
                .flex()
                .items_center()
                .bg(theme::surface())
                .border_l(px(theme::accent_edge()))
                .border_color(theme::accent())
                .cursor_pointer()
                .hover(|this| this.bg(theme::hover()))
                .child(elided(
                    ElementId::Name(format!("app-settings-login-link-{index}-text").into()),
                    url,
                    theme::accent(),
                    theme::font(theme::Family::Chrome, theme::Role::Label),
                ))
                .on_click(cx.listener(move |_, _, _, cx| {
                    if crate::app::is_web_url(&open_url) {
                        cx.open_url(&open_url)
                    }
                })),
        )
        .child(icon_button(
            ElementId::Name(format!("app-settings-login-link-{index}-copy").into()),
            IconName::Copy,
            "Copy link",
            false,
            cx.listener(move |_, _, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(copy_url.clone()));
            }),
        ))
        .into_any_element()
}

/// The Remote section's base blocks (`ext::remote`): saved hosts, SSH profiles and the drones they
/// run on Remotes; the drone modes on Host mode; the drone list URL on Settings. The tiers are the
/// former sections' own — Hosts and Drones were experimental, SSH profiles were not.
pub fn remote_blocks(reg: &mut Registry<crate::ext::remote::RemoteBlockSpec>) {
    use crate::ext::remote::{RemoteBlockSpec, RemoteTab, register};
    let block = |id, tab, tier, render| RemoteBlockSpec {
        id,
        tab,
        tier,
        on_show: None,
        render,
        detail: None,
    };
    register(
        reg,
        block(
            ids::REMOTE_HOSTS,
            RemoteTab::Remotes,
            Tier::Experimental,
            |ctx, _, cx| hosts_section(ctx.app, cx),
        ),
    );
    register(
        reg,
        RemoteBlockSpec {
            detail: Some(|ctx, window, cx| ssh_detail(ctx.app, window, cx)),
            ..block(
                ids::REMOTE_SSH,
                RemoteTab::Remotes,
                Tier::Stable,
                |ctx, _, cx| ssh_profiles(ctx.app, cx),
            )
        },
    );
    register(
        reg,
        RemoteBlockSpec {
            detail: Some(|ctx, window, cx| tunnels_detail(ctx.app, window, cx)),
            ..block(
                ids::REMOTE_DRONES,
                RemoteTab::Remotes,
                Tier::Experimental,
                |ctx, window, cx| drones_section(ctx.app, window, cx),
            )
        },
    );
    register(
        reg,
        RemoteBlockSpec {
            detail: Some(|ctx, window, cx| crate::ui::drone_modes::detail(ctx.app, window, cx)),
            ..block(
                ids::REMOTE_DRONE_MODES,
                RemoteTab::HostMode,
                Tier::Experimental,
                |ctx, _, cx| crate::ui::drone_modes::list_page(ctx.app, cx),
            )
        },
    );
    register(
        reg,
        block(
            ids::REMOTE_DRONE_LIST,
            RemoteTab::Settings,
            Tier::Experimental,
            drone_list_block,
        ),
    );
}

/// The Remote section: a section bar with the tab strip, over the blocks registered for the tab it
/// stands on — or, while one of those blocks has its drill-in editor open, that editor alone. The
/// bar is hidden then:
/// the breadcrumb names the tab and Back returns to it, and a tab switch cannot strand an editor
/// with unsaved changes behind another tab.
fn remote_section(ctx: &SectionCtx<'_>, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    use crate::state::settings::RemoteTab;
    let app = ctx.app;
    let current = app.workbench.settings.remote_tab;
    for block in crate::ext::remote::tab_blocks(current) {
        if let Some(detail) = block.detail
            && app.offers(block.tier)
            && let Some(page) = detail(ctx, window, cx)
        {
            return page;
        }
    }
    let view = cx.entity();
    let active = RemoteTab::ALL
        .iter()
        .position(|tab| *tab == current)
        .unwrap_or(0);
    let strip = tab_strip(
        "app-settings-remote-tabs",
        RemoteTab::ALL
            .iter()
            .map(|tab| Tab::new(tab.label()))
            .collect(),
        active,
        move |ix, _, cx| {
            if let Some(tab) = RemoteTab::ALL.get(ix).copied() {
                view.update(cx, |this, cx| this.set_remote_tab(tab, cx));
            }
        },
        None,
        None,
    );
    let bar = crate::ui::kit::section_bar(
        "app-settings-remote",
        "Remote",
        None,
        Some(strip.into_any_element()),
        None,
        None,
    );
    let mut rows = Vec::new();
    let blocks: Vec<AnyElement> = crate::ext::remote::tab_blocks(current)
        .filter(|block| app.offers(block.tier))
        .map(|block| (block.render)(ctx, window, cx))
        .collect();
    if blocks.is_empty() {
        rows.push(note(
            "Turn on Experimental settings to manage remote hosts.",
            theme::text_faint(),
        ));
        rows.push(
            div()
                .flex()
                .child(ghost_button(
                    "app-settings-remote-open-experimental",
                    None,
                    "Open Experimental",
                    cx.listener(|this, _, _, cx| {
                        this.set_settings_nav(SettingsSection(ids::EXPERIMENTAL), cx);
                    }),
                ))
                .into_any_element(),
        );
    }
    rows.extend(blocks);
    crate::ui::kit::section_page("app-settings-remote", bar, rows)
}

/// The live HTTP publishes, grouped by project: the project's name, then a row for each folder.
fn publishes_section(app: &AppState, cx: &mut Context<AppState>) -> AnyElement {
    let mut groups: Vec<(ProjectId, Vec<&kubiq_proto::publish::PublishInfo>)> = Vec::new();
    for publish in &app.publishes.live {
        match groups.iter_mut().find(|(id, _)| *id == publish.project_id) {
            Some((_, rows)) => rows.push(publish),
            None => groups.push((publish.project_id, vec![publish])),
        }
    }
    let bar = section_bar(
        "app-publishes",
        "HTTP publish",
        Some(app.publishes.live.len()),
        None,
        None,
        None,
    );
    let mut page = vec![note(
        "Project folders served over HTTP. A publish also stops when its project closes, when the window closes or when the project is forgotten.",
        theme::text_faint(),
    )];
    let pending = app.workbench.settings.row_confirm.as_deref();
    if groups.is_empty() {
        page.push(note("Nothing is published.", theme::text_faint()));
    }
    for (project, rows) in groups {
        let name = crate::state::windows::WindowRegistry::read(cx)
            .project(project)
            .map(|snapshot| snapshot.record.name.clone())
            .unwrap_or_else(|| "Unknown project".to_string());
        let count = rows.len();
        let rows: Vec<AnyElement> = rows
            .into_iter()
            .map(|publish| {
                let folder = match publish.rel_path.is_empty() {
                    true => "/ (project root)".to_string(),
                    false => publish.rel_path.clone(),
                };
                let mut detail = format!("{}  \u{b7}  bind {}", publish.url, publish.bind);
                if crate::app::publish::is_unspecified(&publish.bind)
                    && let Some(ip) = crate::app::publish::lan_ipv4()
                {
                    detail.push_str(&format!("  \u{b7}  network http://{ip}:{}/", publish.port));
                }
                let url = publish.url.clone();
                let id = publish.id;
                let key = format!("app-settings-publish-{id}");
                let stop_key = format!("{key}:stop");
                let sub = (pending == Some(stop_key.as_str())).then(|| {
                    inline_confirm(
                        &stop_key,
                        "Stop publishing this folder?",
                        "Stop",
                        "Keep",
                        true,
                        cx.listener(move |this, _, _, cx| {
                            this.keep_row(cx);
                            this.stop_publish(project, id);
                        }),
                        cx.listener(|this, _, _, cx| this.keep_row(cx)),
                    )
                });
                list_row_with(
                    ElementId::Name(key.clone().into()),
                    &folder,
                    &detail,
                    Vec::new(),
                    vec![
                        row_action(
                            ElementId::Name(format!("{key}-open").into()),
                            RowAction::Open,
                            cx.listener(move |this, _, _, cx| {
                                this.open_publish_url(url.clone(), cx)
                            }),
                        )
                        .into_any_element(),
                        row_action(
                            ElementId::Name(format!("{key}-stop").into()),
                            RowAction::Stop,
                            cx.listener(move |this, _, _, cx| {
                                this.ask_row_delete(stop_key.clone(), cx)
                            }),
                        )
                        .tip("Stop publish")
                        .into_any_element(),
                    ],
                    sub,
                )
            })
            .collect();
        page.push(record_list(
            &format!("app-publishes-{project}"),
            ListHeader {
                title: name.into(),
                count,
                filter: None,
                add: None,
            },
            rows,
            note("Nothing is published.", theme::text_faint()),
        ));
    }
    crate::ui::kit::section_page("app-publishes", bar, page)
}

/// Arriving at the Remote section runs every offered block's own `on_show`.
fn remote_on_show(app: &mut AppState, cx: &mut Context<AppState>) {
    for block in crate::ext::remote::blocks() {
        if let Some(show) = block.on_show
            && app.offers(block.tier)
        {
            show(app, cx);
        }
    }
}

/// Settings: the URL a list of drones reachable over ssh is fetched from. Stored, not yet fetched.
fn drone_list_block(
    ctx: &SectionCtx<'_>,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let input = &ctx.app.drone_list_url_input;
    let focused = input.read(cx).focus_handle(cx).is_focused(window);
    column(vec![
        heading(
            "Drone list",
            "Where the drones reachable over ssh are listed. Written when the field is left or \
             Enter is pressed; nothing fetches it yet.",
        ),
        setting_row(
            "Drone list URL",
            "An http(s) URL answering the list of drones for ssh mode. Empty is none.",
            field(theme::border(), focused)
                .h(px(30.))
                .w(px(300.))
                .px_2()
                .child(
                    Input::new(input)
                        .appearance(false)
                        .text_size(theme::font(Family::Chrome, Role::Body)),
                )
                .into_any_element(),
        ),
    ])
}

/// `Local`, every attached remote, and every saved host with no live connection — one dropdown to
/// set which host a message naming neither a pane nor a project reaches, and a list below it to
/// manage what is remembered.
fn hosts_section(app: &AppState, cx: &mut Context<AppState>) -> AnyElement {
    let view = cx.entity();
    let remotes = app.live_remotes();
    let saved = app.workbench.settings.host.remote_hosts.clone();
    let rows = host_menu_rows(&remotes, &saved, &app.workbench.settings.failed_hosts);
    let items: Vec<String> = rows
        .iter()
        .map(|(entry, status)| host_row_label(entry, *status))
        .collect();
    let active = app.active_host();
    let selected = rows
        .iter()
        .position(|(entry, _)| match (entry, active) {
            (HostEntry::Local, HostRef::Local) => true,
            (HostEntry::Remote { host, .. }, HostRef::Remote(active)) => *host == active,
            _ => false,
        })
        .unwrap_or(0);
    let open = app.workbench.settings.host_picker_open;

    column(vec![
        crate::ui::kit::section_note(
            "The local machine is always attached. Picking a host here sets where a new pane or project starts. It never moves an existing one.",
        ),
        setting_row(
            "Active host",
            "Where a new pane or a new project lands by default.",
            Picker::new(
                "app-settings-host-picker",
                items.get(selected).cloned().unwrap_or_default(),
            )
            .above_modal()
            .items(items)
            .selected(selected)
            .open(open)
            .on_toggle(crate::ui::handler(&view, |this, _, cx| {
                this.toggle_host_picker(cx)
            }))
            .on_pick({
                let view = view.clone();
                let rows = rows.clone();
                move |index, window, cx| {
                    let Some((entry, _)) = rows.get(index).cloned() else {
                        return;
                    };
                    view.update(cx, |this, cx| this.pick_host_menu_entry(entry, window, cx));
                }
            })
            .on_dismiss(crate::ui::handler(&view, |this, _, cx| {
                this.toggle_host_picker(cx)
            }))
            .into_any_element(),
        ),
        div()
            .flex()
            .flex_col()
            .gap_2()
            .pt_4()
            .child(list_header("Saved hosts", Some(saved.len()), "", None))
            .children(if saved.is_empty() {
                Some(
                    div()
                        .text_size(theme::font(Family::Chrome, Role::Meta))
                        .text_color(theme::text_faint())
                        .child(SharedString::from(
                            "None yet. Connecting to a host from the titlebar saves it here.",
                        ))
                        .into_any_element(),
                )
            } else {
                None
            })
            .children(saved.iter().map(|host| {
                let attached = remotes
                    .iter()
                    .find(|remote| {
                        (!host.id.is_empty() && remote.save_id == host.id)
                            || remote.address == host.address
                    })
                    .map(|remote| remote.id);
                let key = crate::app::host_secrets::key_for(&host.id, &host.address);
                let reconnecting = app.workbench.settings.reconnects.contains_key(&key);
                host_row(
                    host,
                    attached,
                    reconnecting,
                    &app.workbench.settings.failed_hosts,
                    app.workbench.settings.row_confirm.as_deref(),
                    cx,
                )
            }))
            .into_any_element(),
        crate::ui::remote_hosts::manager_link(cx),
    ])
}

/// One saved host: its address, whether it is attached or last failed to reach, and a way to let
/// it go. The token it was dialled with is never shown here, because it was never kept — see
/// [`kubiq_proto::settings::HostSettings::remote_hosts`].
///
/// `attached` names the live connection to this host, when there is one. Disconnect closes every
/// pane it was running and drops the socket, but leaves the saved record alone — Forget is the
/// other way round, and a host can be either without being the other.
fn host_row(
    host: &kubiq_proto::settings::SavedRemoteHost,
    attached: Option<HostId>,
    reconnecting: bool,
    failed: &std::collections::HashSet<String>,
    pending: Option<&str>,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let address = host.address.clone();
    let forget_key = format!("app-settings-host-{address}-forget");
    let confirming = pending == Some(forget_key.as_str());
    let save_id = host.id.clone();
    // A saved host with nothing to report wears no chip: every row here is saved.
    let chip = if attached.is_some() {
        Some(("Attached", theme::success()))
    } else if reconnecting {
        Some(("Reconnecting", theme::warning()))
    } else if failed.contains(&host.address) {
        Some(("Last attempt failed", theme::danger()))
    } else {
        None
    };

    let mut actions: Vec<AnyElement> = attached
        .map(|id| {
            row_verb(
                ElementId::Name(format!("app-settings-host-{address}-disconnect").into()),
                "Disconnect",
                true,
                "",
                cx.listener(move |this, _, _, cx| {
                    this.disconnect_host(id, cx);
                }),
            )
        })
        .into_iter()
        .collect();
    actions.push(if confirming {
        row_delete_confirm(
            &forget_key,
            "this host",
            cx.listener(move |this, _, _, cx| {
                this.keep_row(cx);
                this.forget_remote_host(save_id.clone(), cx)
            }),
            cx.listener(|this, _, _, cx| this.keep_row(cx)),
        )
    } else {
        row_action(
            ElementId::Name(forget_key.clone().into()),
            RowAction::Delete,
            cx.listener(move |this, _, _, cx| this.ask_row_delete(forget_key.clone(), cx)),
        )
        .tip("Forget")
        .into_any_element()
    });
    list_row(
        ElementId::Name(format!("app-settings-host-{address}").into()),
        &host.name,
        &host.address,
        chip.map(|(chip, colour)| state_chip(chip, colour, 1.0).into_any_element())
            .into_iter()
            .collect(),
        actions,
    )
}

/// The SSH targets this machine knows how to dial, one row each, with a way to add the next one.
///
/// Drawn whether or not there are any, for the reason [`ai_providers`] is: a section that
/// vanishes when the list is empty is a section with no way to add the first row, which is
/// exactly the state every user arrives in.
fn ssh_profiles(app: &AppState, cx: &mut Context<AppState>) -> AnyElement {
    let profiles = app.workbench.settings.host.ssh_profiles.clone();
    let mut rows = vec![list_header(
        "SSH profiles",
        Some(profiles.len()),
        "Where an SSH connection goes and how it proves who it is, and what it is used for. A \
         passphrase or a password never rides the settings file \u{2014} it goes to this \
         machine\u{2019}s own credential store, under the profile\u{2019}s id.",
        Some(
            primary_button(
                "app-settings-ssh-add",
                Some(IconName::Plus),
                "Add SSH profile",
                cx.listener(|this, _, window, cx| this.open_ssh_form(None, window, cx)),
            )
            .into_any_element(),
        ),
    )];

    if profiles.is_empty() {
        rows.push(note(
            "No profiles. Nothing here is needed for a machine already set up with an \
             ssh-agent \u{2014} a profile is how Kubiq is told which target to use, and what it \
             takes to unlock it.",
            theme::text_faint(),
        ));
        return column(rows);
    }

    rows.extend(
        profiles
            .iter()
            .map(|profile| ssh_profile_row(app, profile, cx)),
    );
    column(rows)
}

/// One target: what it is called, where it goes, how it authenticates, whether a secret is filed
/// for it, and the three things that can be done to it.
///
/// The badge says what is true of *this* method rather than a shared word: an agent profile and
/// a config alias have nothing to file, so they carry no badge at all — an empty one would read
/// as something missing.
fn ssh_profile_row(app: &AppState, profile: &SshProfile, cx: &mut Context<AppState>) -> AnyElement {
    let id = profile.id;
    let testing = app.workbench.settings.ssh_check_busy.contains(&id);
    let verdict = app.workbench.settings.ssh_checks.get(&id);
    let (method, address) = match &profile.auth {
        // The alias is the whole address: every other field on the record is left to the file
        // it names, so the row does not pretend to know a port or a user.
        SshAuth::ConfigAlias => (
            "ssh config alias".to_string(),
            format!("{} \u{b7} from ~/.ssh/config", profile.host),
        ),
        auth => {
            let user = if profile.user.is_empty() {
                String::new()
            } else {
                format!("{}@", profile.user)
            };
            let method = match auth {
                SshAuth::Agent => "agent".to_string(),
                SshAuth::KeyFile { path, .. } => format!("key file \u{b7} {path}"),
                SshAuth::Password { .. } => "password".to_string(),
                SshAuth::ConfigAlias => unreachable!("handled above"),
            };
            (method, format!("{user}{}:{}", profile.host, profile.port))
        }
    };
    // The presence of a secret, in the method's own word. Nothing for the two methods that take
    // none — see this function's own note.
    let filed = profile.auth.has_secret();
    let chip = match &profile.auth {
        SshAuth::KeyFile { .. } if filed => Some(("Passphrase filed", theme::success())),
        SshAuth::KeyFile { .. } => Some(("No passphrase", theme::text_faint())),
        SshAuth::Password { .. } if filed => Some(("Password filed", theme::success())),
        // Warning rather than danger: nothing is wrong, something is not finished — a password
        // profile with no password cannot dial.
        SshAuth::Password { .. } => Some(("No password", theme::warning())),
        SshAuth::Agent | SshAuth::ConfigAlias => None,
    };

    // The same Test the RDP targets carry: the button turns into "Stop test" while it runs, and
    // the verdict is a line under the row.
    let test_button = if testing {
        row_verb(
            ElementId::Name(format!("app-settings-ssh-{id}-test").into()),
            "Stop test",
            true,
            "",
            cx.listener(move |this, _, _, cx| this.stop_ssh_test(id, cx)),
        )
    } else {
        row_verb(
            ElementId::Name(format!("app-settings-ssh-{id}-test").into()),
            "Test",
            true,
            "",
            cx.listener(move |this, _, _, cx| this.check_picked_ssh_profile(id, cx)),
        )
    };
    let verdict_line = if testing {
        Some(note("Testing the connection\u{2026}", theme::text_faint()))
    } else {
        verdict.map(|result| match result {
            Ok(_) => note("Test passed: the session connected.", theme::success()),
            Err(why) => note(&format!("Test failed: {why}"), theme::danger()),
        })
    };

    // One quick verb (Test) and Edit. The terminal opens from the new-pane menu. Forget secret,
    // Clone and Delete are in the editor.
    let actions = vec![
        test_button,
        row_action(
            ElementId::Name(format!("app-settings-ssh-{id}-edit").into()),
            RowAction::Edit,
            cx.listener(move |this, _, window, cx| this.open_ssh_form(Some(id), window, cx)),
        )
        .into_any_element(),
    ];
    let row = list_row(
        ElementId::Name(format!("app-settings-ssh-{id}").into()),
        &profile.name,
        &format!("{address} \u{b7} {method}"),
        chip.map(|(text, colour)| state_chip(text, colour, 1.0).into_any_element())
            .into_iter()
            .collect(),
        actions,
    );
    div()
        .flex()
        .flex_col()
        .child(row)
        .child(ssh_features_line(profile, cx))
        .children(verdict_line.map(|line| div().pb_2().child(line)))
        .into_any_element()
}

/// One profile's feature switches, under its row: Terminal, Remote drone, Persistent and — while
/// persistent — the drone's idle timeout. Each click writes the profile ([`AppState::set_ssh_feature`]).
fn ssh_features_line(profile: &SshProfile, cx: &mut Context<AppState>) -> AnyElement {
    use crate::state::settings::SshFeature;
    let id = profile.id;
    let features = &profile.features;
    let check = |what: SshFeature, label: &'static str, on: bool, cx: &mut Context<AppState>| {
        check_label(
            ElementId::Name(format!("app-settings-ssh-{id}-feature-{label}").into()),
            label,
            on,
            true,
            cx.listener(move |this, _, _, cx| this.set_ssh_feature(id, what, !on, cx)),
        )
        .into_any_element()
    };
    let mut line = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_3()
        .pb_2()
        .child(check(
            SshFeature::Terminal,
            "Terminal",
            profile.terminal_enabled,
            cx,
        ))
        .child(check(SshFeature::Drone, "Remote drone", features.drone, cx))
        .child(check(
            SshFeature::Persistent,
            "Persistent",
            features.persistent,
            cx,
        ));
    if features.persistent {
        let linger = features.linger_secs;
        line = line
            .child(mono("timeout", theme::text_faint()))
            .child(toggle_pill(
                ElementId::Name(format!("app-settings-ssh-{id}-linger-default").into()),
                "10 min",
                theme::accent(),
                linger.is_none(),
                cx.listener(move |this, _, _, cx| this.set_ssh_linger(id, None, cx)),
            ));
        for &(secs, label) in crate::app::ssh_connect::SESSION_LINGERS {
            line = line.child(toggle_pill(
                ElementId::Name(format!("app-settings-ssh-{id}-linger-{secs}").into()),
                label,
                theme::accent(),
                linger == Some(secs),
                cx.listener(move |this, _, _, cx| this.set_ssh_linger(id, Some(secs), cx)),
            ));
        }
    }
    line.into_any_element()
}

/// The drones running on every saved ssh-carrier host, one sub-section per host.
///
/// Drawn whether or not there are any saved ssh hosts, on [`ssh_profiles`]'s footing: a section
/// that vanishes when the list is empty is a section nobody finds the first time they need it.
fn drones_section(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    let hosts: Vec<_> = app
        .workbench
        .settings
        .host
        .remote_hosts
        .iter()
        .filter(|host| matches!(host.carrier, RemoteCarrier::Ssh { .. }))
        .cloned()
        .collect();

    let mut rows = vec![heading(
        "Drones",
        "What is running on the machines Kubiq reaches over ssh \u{2014} a drone launched with \
         the Session or Managed lifetime outlives the connection that started it, and this is \
         where it is found again, or stopped.",
    )];

    if hosts.is_empty() {
        rows.push(note(
            "No saved ssh hosts yet. Connect to one with the Session or Managed lifetime, and \
             it appears here.",
            theme::text_faint(),
        ));
    }

    rows.extend(
        hosts
            .iter()
            .map(|host| drone_host_section(app, host, window, cx)),
    );

    // Served hosts (`kubiq --serve`) run no drone, but forward ports the same way (`D227`).
    let served: Vec<_> = app
        .workbench
        .settings
        .host
        .remote_hosts
        .iter()
        .filter(|host| matches!(host.carrier, RemoteCarrier::Socket))
        .cloned()
        .collect();
    if !served.is_empty() {
        rows.push(heading(
            "Served hosts",
            "Hosts reached over a socket (kubiq --serve): their tunnels ride a second \
             connection with the same token and the same pinned key.",
        ));
        rows.extend(served.iter().map(|host| {
            let mut children = vec![label_block(&host.name, &host.address).into_any_element()];
            children.extend(tunnels_block(app, host, window, cx));
            div()
                .flex()
                .flex_col()
                .gap_2()
                .pt_3()
                .pb_4()
                .border_b_1()
                .border_color(theme::border())
                .children(children)
                .into_any_element()
        }));
    }
    column(rows)
}

/// One saved host's own drones: its name and target, a Refresh, and a row per drone the last
/// refresh found. `Refresh` reaches the target itself — the list here is never pushed, only
/// pulled, on [`crate::app::AppState::test_saved_host`]'s footing.
fn drone_host_section(
    app: &AppState,
    host: &kubiq_proto::settings::SavedRemoteHost,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let host_id = host.id.clone();
    let busy = app.workbench.settings.drones_busy.contains(&host_id);
    let error = app.workbench.settings.drones_error.get(&host_id);
    let drones = app.workbench.settings.drones.get(&host_id);
    let RemoteCarrier::Ssh {
        profile: profile_id,
        ..
    } = host.carrier
    else {
        unreachable!("drones_section only ever collects ssh-carrier hosts")
    };
    let check_busy = app.workbench.settings.ssh_check_busy.contains(&profile_id);
    let check_result = app.workbench.settings.ssh_checks.get(&profile_id);

    let refresh_id = host_id.clone();
    let refresh_button = row_action(
        ElementId::Name(format!("app-settings-drones-{host_id}-refresh").into()),
        RowAction::Refresh,
        cx.listener(move |this, _, _, cx| this.refresh_drones(refresh_id.clone(), cx)),
    )
    .tip(if busy {
        "Refreshing\u{2026}"
    } else {
        "Refresh the running drones"
    })
    .enabled(!busy);

    let check_host_id = host_id.clone();
    let check_button = row_action(
        ElementId::Name(format!("app-settings-drones-{host_id}-check").into()),
        RowAction::Check,
        cx.listener(move |this, _, _, cx| this.check_saved_ssh_host(check_host_id.clone(), cx)),
    )
    .tip(if check_busy {
        "Checking\u{2026}"
    } else {
        "Check the host is reachable"
    })
    .enabled(!check_busy);

    let mut children = vec![list_row(
        ElementId::Name(format!("app-settings-drones-{host_id}").into()),
        &host.name,
        &host.address,
        Vec::new(),
        vec![
            check_button.into_any_element(),
            refresh_button.into_any_element(),
        ],
    )];
    if let Some((text, colour)) = check_result.map(crate::ui::host_check_line) {
        children.push(note(&text, colour));
    }
    if let Some(error) = error {
        children.push(note(&format!("Last attempt: {error}"), theme::danger()));
    }
    match drones {
        None => children.push(note("Not checked yet in this window.", theme::text_faint())),
        Some(list) if list.is_empty() => {
            children.push(note("No drones running.", theme::text_faint()))
        }
        Some(list) => children.extend(
            list.iter()
                .map(|drone| drone_row(app, &host_id, drone, busy, cx)),
        ),
    }
    children.extend(tunnels_block(app, host, window, cx));
    div()
        .flex()
        .flex_col()
        .gap_2()
        .pt_3()
        .pb_4()
        .border_b_1()
        .border_color(theme::border())
        .children(children)
        .into_any_element()
}

/// One saved SSH or socket host's forwarded ports (`D227`): a status line per enabled tunnel while it is
/// attached, and an Edit that opens the shared tunnel form in place. The form saves onto the
/// host's record; an attached host relinks with the new list.
fn tunnels_block(
    app: &AppState,
    host: &kubiq_proto::settings::SavedRemoteHost,
    _window: &Window,
    cx: &mut Context<AppState>,
) -> Vec<AnyElement> {
    use crate::ui::tunnels::status_lines;
    let host_id = host.id.clone();
    let enabled = host.tunnels.iter().filter(|spec| spec.enabled).count();
    let summary = match (host.tunnels.len(), enabled) {
        (0, _) => "Tunnels: none. A tunnel forwards a port on this machine to one the far host \
                   can reach."
            .to_string(),
        (all, on) => format!("Tunnels: {all} configured, {on} enabled."),
    };
    let mut out = vec![
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .child(note(&summary, theme::text_faint()))
            .child(
                row_action(
                    ElementId::Name(format!("app-settings-drones-{host_id}-tunnels-edit").into()),
                    RowAction::Edit,
                    cx.listener(move |this, _, window, cx| {
                        this.open_tunnel_form(host_id.clone(), window, cx);
                        let values = tunnel_form_values(this, cx);
                        this.detail_begin(values);
                    }),
                )
                .tip("Edit tunnels"),
            )
            .into_any_element(),
    ];
    if let Some(live) = app.tunnel_live(&host.id) {
        out.extend(status_lines(&host.tunnels, &live));
    }
    out
}

/// What the open tunnel form holds, flattened — what Back compares against.
fn tunnel_form_values(app: &AppState, cx: &gpui::App) -> Vec<String> {
    let Some(form) = &app.tunnel_form else {
        return Vec::new();
    };
    let mut values = vec![
        format!("{:?}", form.specs),
        form.rate.read(cx).value().to_string(),
    ];
    values.extend(
        form.inputs
            .iter()
            .map(|inputs| format!("{:?}", inputs.fields(cx))),
    );
    values
}

/// A saved host's tunnels as a drill-in page (`D227`): the rate limit, a row per tunnel, Add.
/// The form saves onto the host's record; an attached host relinks with the new list.
fn tunnels_detail(
    app: &AppState,
    window: &Window,
    cx: &mut Context<AppState>,
) -> Option<AnyElement> {
    use crate::ui::tunnels::{OnEdit, tunnel_row};
    let form = app.tunnel_form.as_ref()?;
    let host = app
        .workbench
        .settings
        .host
        .remote_hosts
        .iter()
        .find(|host| host.id == form.save_id)?;
    let view = cx.entity();
    let on_edit: OnEdit =
        std::rc::Rc::new(|this: &mut AppState, id, edit, cx| this.edit_tunnel(id, edit, cx));
    let prefix = format!("app-settings-drones-{}", host.id);
    let mut rows: Vec<AnyElement> = form
        .specs
        .iter()
        .zip(&form.inputs)
        .map(|(spec, inputs)| tunnel_row(&view, &prefix, spec, inputs, &on_edit, window, cx))
        .collect();
    if rows.is_empty() {
        rows.push(note("No tunnels yet.", theme::text_faint()));
    }
    let mut body = vec![
        form_group(
            "Link",
            vec![setting_row(
                "Rate limit",
                "Bytes per second over the tunnel channel, shared by every tunnel. Empty is \
                 unlimited.",
                crate::ui::tunnels::sized_field(&form.rate, 260., window, cx),
            )],
        ),
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(list_header(
                "Tunnels",
                Some(form.specs.len()),
                "Each forwards a port on this machine to one the far host can reach.",
                Some(
                    primary_button(
                        ElementId::Name(format!("{prefix}-tunnel-add").into()),
                        Some(IconName::Plus),
                        "Add tunnel",
                        cx.listener(|this, _, window, cx| this.add_tunnel(window, cx)),
                    )
                    .into_any_element(),
                ),
            ))
            .children(rows)
            .into_any_element(),
    ];
    if let Some(error) = &form.error {
        body.push(note(error, theme::danger()));
    }
    let banner = app.workbench.settings.detail.confirm_back.then(|| {
        inline_confirm(
            "app-settings-tunnels-discard",
            "Discard unsaved changes?",
            "Discard",
            "Keep editing",
            false,
            cx.listener(|this, _, _, cx| this.close_tunnel_form(cx)),
            cx.listener(|this, _, _, cx| this.detail_keep(cx)),
        )
    });
    let footer = detail_footer(
        &prefix,
        true,
        "",
        None,
        cx.listener(|this, _, _, cx| this.close_tunnel_form(cx)),
        cx.listener(|this, _, _, cx| this.save_tunnel_form(cx)),
    );
    Some(detail_page(
        "app-settings-tunnels",
        &["Remote", &host.name, "Tunnels"],
        move |_, _, cx| {
            view.update(cx, |this, cx| {
                let values = tunnel_form_values(this, cx);
                if this.detail_may_leave(values, cx) {
                    this.close_tunnel_form(cx);
                }
            })
        },
        banner,
        body,
        footer,
    ))
}

/// One running drone: its roots, uptime, pane count, version (flagged on skew) and linger, with
/// a Stop that asks in place rather than acting at once: stopping kills every pane it holds.
fn drone_row(
    app: &AppState,
    host_id: &str,
    drone: &DroneState,
    busy: bool,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let now = chrono::Utc::now().timestamp().max(0) as u64;
    let uptime = drone_uptime(drone.started_at, now);
    let roots = if drone.roots.is_empty() {
        "(login directory)".to_string()
    } else {
        drone.roots.join(", ")
    };
    let skew = drone_version_skew(&drone.version);

    let host_id = host_id.to_string();
    let socket = drone.socket.clone();
    let key = format!("app-settings-drones-{host_id}-{socket}-stop");
    let verb = if app.workbench.settings.row_confirm.as_deref() == Some(key.as_str()) {
        inline_confirm(
            &key,
            "Stop this drone? Every pane it holds ends.",
            "Stop",
            "Keep",
            true,
            cx.listener(move |this, _, _, cx| this.stop_drone(host_id.clone(), socket.clone(), cx)),
            cx.listener(|this, _, _, cx| this.keep_row(cx)),
        )
    } else {
        row_action(
            ElementId::Name(key.clone().into()),
            RowAction::Stop,
            cx.listener(move |this, _, _, cx| this.ask_row_delete(key.clone(), cx)),
        )
        .tip("Stop the drone")
        .enabled(!busy)
        .into_any_element()
    };

    setting_row(
        &roots,
        &format!(
            "up {uptime} \u{b7} {} pane{} \u{b7} linger {} \u{b7} {}",
            drone.panes,
            if drone.panes == 1 { "" } else { "s" },
            drone.linger,
            drone.version,
        ),
        div()
            .flex()
            .items_center()
            .gap_2()
            .children(skew.then(|| {
                state_chip(
                    "Version differs \u{2014} stop, redeploy, reattach",
                    theme::warning(),
                    1.0,
                )
            }))
            .child(verb)
            .into_any_element(),
    )
}

/// How many connections live at an origin — what a "forget this certificate" question has to
/// say out loud, since a pin is instance-wide rather than per connection.
fn certificate_uses(app: &AppState, at: &str) -> usize {
    app.workbench
        .settings
        .host
        .connections
        .iter()
        .filter(|connection| {
            connection
                .instance
                .as_deref()
                .and_then(origin)
                .is_some_and(|from| from == at)
        })
        .count()
}

/// An epoch-second timestamp as a date. The host sends seconds and has no opinion about how a
/// date is written; this is that opinion, in one place.
fn on_day(epoch_seconds: i64) -> String {
    chrono::DateTime::from_timestamp(epoch_seconds, 0)
        .map(|at| at.format("%Y-%m-%d").to_string())
        .unwrap_or_else(|| "unknown".to_string())
}

/// A SHA-256 as `AB:CD:` groups, which is how every other tool prints one and therefore the only
/// form a user can check against what their administrator told them.
fn fingerprint(sha256: &str) -> String {
    sha256
        .to_uppercase()
        .as_bytes()
        .chunks(2)
        .map(|pair| String::from_utf8_lossy(pair).to_string())
        .collect::<Vec<_>>()
        .join(":")
}

/// One read-only value with a copy button — the redirect URL, which the user has to paste into the
/// provider's own form and cannot guess.
fn copyable(id: &'static str, value: &str, cx: &mut Context<AppState>) -> AnyElement {
    let copy = value.to_string();
    div()
        .flex()
        .items_center()
        .gap_1()
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .h(px(30.))
                .px_2()
                .flex()
                .items_center()
                .bg(theme::surface())
                .border_1()
                .border_color(theme::border())
                .child(
                    mono(value.to_string(), theme::text())
                        .text_size(theme::font(Family::Chrome, Role::Meta)),
                ),
        )
        .child(icon_button(
            ElementId::Name(format!("{id}-copy").into()),
            IconName::Copy,
            "Copy",
            false,
            cx.listener(move |_, _, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
            }),
        ))
        .into_any_element()
}

/// One labelled box in a form modal — [`app_form`]'s own field shape, as a function because the
/// provider form's fields are built in two places (a picker replaces two of them on an edit) and a
/// closure holding the render context would be alive across both.
fn form_field(
    label: &str,
    note: &str,
    input: &gpui::Entity<gpui_component::input::InputState>,
    focused: bool,
) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(label_block(label, note))
        .child(
            // A field under its label: `Width::Fill`'s width, capped like every drill-in field.
            field(theme::border(), focused)
                .h(px(30.))
                .w_full()
                .max_w(px(crate::ui::kit::TEXT_FIELD_MAX))
                .px_2()
                .child(
                    Input::new(input)
                        .appearance(false)
                        .text_size(theme::font(Family::Chrome, Role::Body)),
                ),
        )
        .into_any_element()
}

/// One model question on an edit: the box the id lives in, the picker that fills it, and — on the
/// fast row — the button that re-asks the provider for its list.
///
/// The box is [`form_field`]'s own shape with the picker beside it rather than instead of it,
/// because the list is a convenience and the field is the way through: a provider whose models
/// cannot be listed is configured by typing an id, and there has to be somewhere to type it.
fn model_row(
    app: &AppState,
    form: &AiProviderForm,
    role: ModelRole,
    focused: bool,
    view: &gpui::Entity<AppState>,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let (label, about, input) = match role {
        ModelRole::Fast => (
            "Fast model",
            "What every subject uses unless it asks for the other one. Pick one from the \
             list, or type the id the provider answers to.",
            &app.ai_fast_model_input,
        ),
        ModelRole::Smart => (
            "Smart model",
            "The capable, slower one, for a subject that will not fit in the fast model. Leave \
             it empty and the fast model answers those too.",
            &app.ai_smart_model_input,
        ),
    };

    let mut row = div()
        .flex()
        .items_center()
        .gap_2()
        .child(
            field(theme::border(), focused)
                .h(px(30.))
                .flex_1()
                .min_w(px(0.))
                .px_2()
                .child(
                    Input::new(input)
                        .appearance(false)
                        .text_size(theme::font(Family::Chrome, Role::Body)),
                ),
        )
        .child(model_picker(app, form, role, view, window, cx));
    // One Refresh for the two rows: it re-asks for the provider's whole list, which is what both
    // pickers read, so a second button would be the same call under another name.
    if role == ModelRole::Fast {
        row = row.child(ghost_button(
            "app-settings-ai-models-refresh",
            None,
            "Refresh",
            cx.listener(|this, _, _, cx| this.refresh_ai_models(cx)),
        ));
    }

    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(label_block(label, about))
        .child(row)
        .into_any_element()
}

/// One model picker: the provider's cached list, filtered by what is typed above it.
///
/// [`Picker::above_modal`] because it is drawn inside one, and [`Picker::search`] because a
/// provider's list runs to hundreds of rows — the caller filters and the kit draws the field,
/// which is the split that method documents. The smart picker's first row is None, meaning the
/// fast model, and it is kept whatever is typed: it is the way back rather than a model.
///
/// **The list is a convenience over the field beside it, not a replacement for it**, because a
/// provider that will not list its models must still be usable — Azure OpenAI addresses
/// deployments rather than models, and a listing can fail outright at a proxy or on a key scoped
/// to inference. So picking a row writes an id into the box, which is the only store either way,
/// and which row reads as selected is whatever that box currently holds.
fn model_picker(
    app: &AppState,
    form: &AiProviderForm,
    role: ModelRole,
    view: &gpui::Entity<AppState>,
    window: &Window,
    cx: &gpui::App,
) -> AnyElement {
    let (value_input, search_input) = match role {
        ModelRole::Fast => (&app.ai_fast_model_input, &app.ai_fast_search),
        ModelRole::Smart => (&app.ai_smart_model_input, &app.ai_smart_search),
    };
    let chosen = value_input.read(cx).value().trim().to_string();
    let query = search_input.read(cx).value().trim().to_lowercase();

    // What each row is called, and what picking it stores. `None` is the smart picker's own first
    // row; every other row is a model the provider said it has.
    let mut rows: Vec<(String, Option<String>)> = Vec::new();
    if role == ModelRole::Smart {
        rows.push(("None (use the fast model)".to_string(), None));
    }
    rows.extend(
        form.id
            .and_then(|id| app.workbench.settings.ai_models.get(&id))
            .map(|list| list.models.as_slice())
            .unwrap_or_default()
            .iter()
            .filter(|model| {
                query.is_empty()
                    || model.id.to_lowercase().contains(&query)
                    || model.label.to_lowercase().contains(&query)
            })
            .map(|model| (model.label.clone(), Some(model.id.clone()))),
    );

    // An empty box is the None row on the smart picker — its own first row, at index 0 — and is
    // nothing at all on the fast one, where no row means "no model".
    let selected = if chosen.is_empty() {
        (role == ModelRole::Smart).then_some(0)
    } else {
        rows.iter()
            .position(|(_, id)| id.as_deref() == Some(chosen.as_str()))
    };
    let picks: Vec<Option<String>> = rows.iter().map(|(_, id)| id.clone()).collect();
    let items: Vec<String> = rows.into_iter().map(|(label, _)| label).collect();

    // The trigger names the list rather than the value: the value is already on screen in the box
    // beside it, and a trigger repeating it would draw one fact twice.
    let mut picker = Picker::new(
        ElementId::Name(format!("app-settings-ai-model-{}", role.code()).into()),
        "Pick\u{2026}",
    )
    .items(items)
    .open(form.open == Some(role))
    .above_modal()
    .search(
        search_input,
        search_input.read(cx).focus_handle(cx).is_focused(window),
    )
    .on_toggle(crate::ui::handler(view, move |this, _, cx| {
        this.toggle_ai_model_picker(role, cx)
    }))
    .on_pick({
        let view = view.clone();
        move |index, window, cx| {
            let Some(model) = picks.get(index).cloned() else {
                return;
            };
            view.update(cx, |this, cx| {
                this.pick_ai_model(role, model, window, cx);
            });
        }
    })
    .on_dismiss(crate::ui::handler(view, move |this, _, cx| {
        this.toggle_ai_model_picker(role, cx)
    }));
    if let Some(index) = selected {
        picker = picker.selected(index);
    }

    picker.into_any_element()
}

/// The SSH-profile editor: what to call the target, where it is, and what it takes to unlock it —
/// a drill-in page of the Remote section (`ui::kit::detail_page`), drawn in place of the Remotes
/// tab while [`SettingsState::ssh_form`](crate::state::settings::SettingsState) is open.
///
/// **The secret is write-only.** The box is always empty when the form opens, because nothing on
/// this side has ever been sent one. On an edit that is also how a filed secret is kept: blank
/// means nothing is sent, and only a typed one replaces what is stored — "Forget secret" on the
/// row is the way to clear one.
///
/// **The method decides which boxes exist.** A config alias defers wholly to `~/.ssh/config`, so
/// the port and the user are not asked for at all — a box whose value the record ignores is a box
/// that lies. A key file asks for its path; a key file and a password each ask for their secret;
/// an agent asks for neither.
pub fn ssh_detail(
    app: &AppState,
    window: &Window,
    cx: &mut Context<AppState>,
) -> Option<AnyElement> {
    let form = app.workbench.settings.ssh_form?;
    let view = cx.entity();
    let editing = form.id.is_some();
    let alias = form.method == SshMethod::ConfigAlias;
    let typed_name = app.ssh_name_input.read(cx).value().trim().to_string();
    let named = !typed_name.is_empty();
    let addressed = !app.ssh_host_input.read(cx).value().trim().is_empty();
    let keyed = !app.ssh_key_path_input.read(cx).value().trim().is_empty();
    // A name and an address are what make a record dialable at all, and a key file with no path
    // names nothing. A secret is required by none of them: an encrypted key is one case of a key
    // file, and an unencrypted one is the other.
    let ready = named && addressed && (form.method != SshMethod::KeyFile || keyed);

    let focused = |input: &gpui::Entity<gpui_component::input::InputState>| {
        input.read(cx).focus_handle(cx).is_focused(window)
    };

    let method_options: Vec<(&str, Option<&str>)> = SshMethod::ALL
        .iter()
        .map(|method| (method.label(), None))
        .collect();
    let methods = choice_dropdown(
        &view,
        app.workbench.open_menu,
        "app-settings-ssh-method",
        &method_options,
        SshMethod::ALL
            .iter()
            .position(|method| *method == form.method)
            .unwrap_or(0),
        {
            let view = view.clone();
            move |ix, _, cx| {
                if let Some(method) = SshMethod::ALL.get(ix).copied() {
                    view.update(cx, |this, cx| this.pick_ssh_method(method, cx));
                }
            }
        },
    );

    let mut connection = vec![
        form_field(
            "Name",
            "What to call this target. The name tells apart several targets on one machine.",
            &app.ssh_name_input,
            focused(&app.ssh_name_input),
        ),
        form_field(
            if alias { "Alias" } else { "Host" },
            if alias {
                "The name of a Host block in \u{7e}/.ssh/config. Everything else about the \
                 target \u{2014} its address, its port, its user, its identity file \u{2014} \
                 comes from that file."
            } else {
                "The hostname or address to dial."
            },
            &app.ssh_host_input,
            focused(&app.ssh_host_input),
        ),
    ];
    // Not asked for a config alias: the file the alias names answers both, and a box whose value
    // the record ignores is a box that lies.
    if !alias {
        connection.push(form_field(
            "Port",
            "Empty means 22.",
            &app.ssh_port_input,
            focused(&app.ssh_port_input),
        ));
        connection.push(form_field(
            "User",
            "Empty means whatever \u{201c}ssh\u{201d} would pick \u{2014} the local username, \
             or what the config file says.",
            &app.ssh_user_input,
            focused(&app.ssh_user_input),
        ));
    }

    let mut auth = vec![
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(label_block(
                "Method",
                "How the connection authenticates. The agent is what an already-working setup \
                 usually is; the alias hands the whole question to \u{7e}/.ssh/config, for a \
                 target Kubiq should not try to re-describe. A passphrase or a password is filed \
                 in this machine\u{2019}s credential store and never read back.",
            ))
            .child(div().w(px(theme::SETTINGS_CONTROL_WIDTH)).child(methods))
            .into_any_element(),
    ];
    if form.method == SshMethod::KeyFile {
        auth.push(form_field(
            "Key file",
            "The private key on this machine, absolute or \u{7e}-prefixed. The path is a \
             reference and rides the settings file; the key itself is never read here.",
            &app.ssh_key_path_input,
            focused(&app.ssh_key_path_input),
        ));
    }
    if form.method.takes_secret() {
        auth.push(form_field(
            form.method.secret_label(),
            if editing {
                "Leave it blank to keep what is already filed. Typing one replaces it. \
                 \u{201c}Forget secret\u{201d} clears it."
            } else {
                "Optional \u{2014} an unencrypted key needs none. It crosses once, on its way to \
                 this machine\u{2019}s credential store."
            },
            &app.ssh_secret_input,
            focused(&app.ssh_secret_input),
        ));
    }
    // Offered only where there is one to forget: a control that clears nothing is a control that
    // lies about what is filed.
    if let Some(id) = form.id
        && app
            .workbench
            .settings
            .ssh_profile(id)
            .is_some_and(|profile| profile.auth.has_secret())
    {
        auth.push(
            div()
                .flex()
                .child(ghost_button(
                    "app-settings-ssh-forget",
                    Some(IconName::Delete),
                    "Forget secret",
                    cx.listener(move |this, _, _, cx| this.forget_ssh_secret(id, cx)),
                ))
                .into_any_element(),
        );
    }

    let mut terminal = vec![
        check_label(
            "app-settings-ssh-terminal-enabled",
            "Offer this profile as a terminal in the new-pane menu",
            form.terminal,
            true,
            cx.listener(|this, _, _, cx| this.toggle_ssh_terminal(cx)),
        )
        .into_any_element(),
    ];
    if form.terminal {
        terminal.push(form_field(
            "Initial command",
            "Optional. Run on the far side when the terminal opens; the session stays at a login \
             shell afterwards.",
            &app.ssh_initial_command_input,
            focused(&app.ssh_initial_command_input),
        ));
    }

    let detail = &app.workbench.settings.detail;
    let banner = detail.confirm_back.then(|| {
        inline_confirm(
            "app-settings-ssh-discard",
            "Discard unsaved changes?",
            "Discard",
            "Keep editing",
            false,
            cx.listener(|this, _, window, cx| this.close_ssh_form(window, cx)),
            cx.listener(|this, _, _, cx| this.detail_keep(cx)),
        )
    });
    // The footer's left: Delete and, for a saved profile, Clone (a copy in the list).
    let delete = form.id.map(|id| {
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(delete_control(
                "app-settings-ssh-form",
                "this profile and its filed secret",
                detail.confirm_delete,
                cx.listener(|this, _, _, cx| this.detail_ask_delete(cx)),
                cx.listener(move |this, _, window, cx| {
                    this.remove_ssh_profile(id, cx);
                    this.close_ssh_form(window, cx);
                }),
                cx.listener(|this, _, _, cx| this.detail_keep(cx)),
            ))
            .when(!detail.confirm_delete, |this| {
                this.child(ghost_button(
                    "app-settings-ssh-clone",
                    Some(IconName::Copy),
                    "Clone",
                    cx.listener(move |this, _, _, cx| this.clone_ssh_profile(id, cx)),
                ))
            })
            .into_any_element()
    });
    let footer = detail_footer(
        "app-settings-ssh-form",
        ready,
        "Name and address are required, and a key file needs a path.",
        delete,
        cx.listener(|this, _, window, cx| this.close_ssh_form(window, cx)),
        cx.listener(|this, _, window, cx| this.save_ssh_form(window, cx)),
    );
    let crumb = if editing && named {
        typed_name
    } else if editing {
        "SSH profile".to_string()
    } else {
        "New SSH profile".to_string()
    };

    Some(detail_page(
        "app-settings-ssh-form",
        &["Remote", &crumb],
        move |_, window, cx| view.update(cx, |this, cx| this.ssh_detail_back(window, cx)),
        banner,
        vec![
            form_group("Connection", connection),
            form_group("Authentication", auth),
            form_group("Terminal", terminal),
        ],
        footer,
    ))
}

/// Which application the flow authenticates as, as a list of what is actually available.
///
/// "Default" is offered only where the *host* said this build ships a registered application for
/// the provider — the interface never guesses at one, because a browser sent to an authorization
/// URL with no client id in it fails at the provider rather than here.
fn application_picker(
    app: &AppState,
    provider: ProviderId,
    picked: ConnectApp,
    open: bool,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let view = cx.entity();
    let bundled = app.workbench.settings.bundled.contains(&provider);
    let registrations: Vec<OauthApp> = app
        .workbench
        .settings
        .host
        .oauth_apps
        .iter()
        .filter(|held| held.provider == provider)
        .cloned()
        .collect();

    let mut choices = Vec::new();
    let mut items: Vec<String> = Vec::new();
    if bundled {
        choices.push(ConnectApp::Bundled);
        items.push("Default".to_string());
    }
    for held in &registrations {
        choices.push(ConnectApp::Registration(held.id));
        items.push(format!(
            "{} \u{b7} {}",
            held.name,
            held.origin.clone().unwrap_or_else(|| "cloud".to_string())
        ));
    }
    choices.push(ConnectApp::Instance);
    items.push("Another instance\u{2026}".to_string());

    let selected = choices.iter().position(|choice| *choice == picked);
    let label = selected
        .and_then(|index| items.get(index).cloned())
        .unwrap_or_else(|| "Another instance\u{2026}".to_string());
    let note = if bundled {
        "The application Kubiq signs in through. \"Default\" is the one this build ships."
    } else {
        "The application Kubiq signs in through. This build ships none for this provider, so a \
         browser flow needs a registration."
    };

    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(label_block("Application", note))
        .child(
            Picker::new("app-settings-connect-app", label)
                .items(items)
                .selected(selected.unwrap_or(choices.len() - 1))
                .open(open)
                .above_modal()
                .on_toggle(crate::ui::handler(&view, |this, _, cx| {
                    this.toggle_connect_app_picker(cx)
                }))
                .on_pick({
                    let view = view.clone();
                    move |index, _, cx| {
                        let Some(choice) = choices.get(index).copied() else {
                            return;
                        };
                        view.update(cx, |this, cx| this.pick_connect_app(choice, cx));
                    }
                })
                .on_dismiss(crate::ui::handler(&view, |this, _, cx| {
                    this.toggle_connect_app_picker(cx)
                })),
        )
        .into_any_element()
}

/// How a flow reads in the picker. The wire's own names are about mechanism; these are about
/// what the user is about to do.
fn auth_label(kind: AuthKind) -> &'static str {
    match kind {
        AuthKind::Token => "Paste a token",
        AuthKind::Device => "Enter a code",
        AuthKind::Oauth => "Open a browser",
        AuthKind::Probe => "Check",
        AuthKind::Cli => "Use the signed-in CLI",
        AuthKind::Entra => "Microsoft Entra connection",
    }
}

/// The Entra connection that signs an Azure DevOps connection in, picked from the ones that exist.
/// The last item, "New Entra connection…", turns the page to the Entra provider.
fn entra_picker(
    app: &AppState,
    picked: Option<ConnectionId>,
    open: bool,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let view = cx.entity();
    let entras: Vec<(ConnectionId, String)> = app
        .workbench
        .settings
        .host
        .connections
        .iter()
        .filter(|held| held.provider == ProviderId::Entra)
        .map(|held| (held.id, format!("{} \u{b7} {}", held.label, held.account)))
        .collect();
    let selected = entras.iter().position(|(id, _)| Some(*id) == picked);
    let label = selected
        .and_then(|index| entras.get(index).map(|(_, name)| name.clone()))
        .unwrap_or_else(|| "Pick an Entra connection".to_string());
    let mut items: Vec<String> = entras.iter().map(|(_, name)| name.clone()).collect();
    items.push("New Entra connection\u{2026}".to_string());
    let ids: Vec<ConnectionId> = entras.iter().map(|(id, _)| *id).collect();
    let mut picker = Picker::new("app-settings-connect-via", label)
        .items(items)
        .open(open)
        .above_modal()
        .on_toggle(crate::ui::handler(&view, |this, _, cx| {
            this.toggle_connect_via_picker(cx)
        }))
        .on_pick({
            let view = view.clone();
            move |index, _, cx| match ids.get(index).copied() {
                Some(id) => view.update(cx, |this, cx| this.pick_connect_via(id, cx)),
                None => view.update(cx, |this, cx| this.connect_new_entra(cx)),
            }
        })
        .on_dismiss(crate::ui::handler(&view, |this, _, cx| {
            this.toggle_connect_via_picker(cx)
        }));
    if let Some(index) = selected {
        picker = picker.selected(index);
    }
    labelled(
        "Entra connection",
        "The Microsoft Entra connection that signs in to Azure DevOps. Kubiq asks it for a token \
         at each use and stores none for this connection.",
        picker.into_any_element(),
    )
}

/// The device flow: a code to type somewhere else. Drawn large and monospaced because it is
/// transcribed by hand, and offered to the clipboard beside it.
fn device_code(
    user_code: &str,
    verification_url: &str,
    expires_in: u64,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let copy = user_code.to_string();
    div()
        .flex()
        .flex_col()
        .gap_3()
        .pt_3()
        .child(modal_note(&format!(
            // settings-lint: allow
            "Open the link below and type this code. It is good for about {} minutes.",
            expires_in / 60
        )))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(slab(theme::accent()).px_3().py_2().child(
                    mono(user_code.to_string(), theme::text()).text_size(theme::font_display()),
                ))
                .child(icon_button(
                    "app-settings-connect-code-copy",
                    IconName::Copy,
                    "Copy code",
                    false,
                    cx.listener(move |_, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                    }),
                )),
        )
        .child(login_link_row(0, verification_url.to_string(), cx))
        .into_any_element()
}

/// The "Paste the redirect URL" field of a sign-in that waits for its browser callback.
///
/// The way out when the host runs on another machine: the browser redirects to a loopback port
/// where nothing listens, and the user pastes the address it ended on (`G490`). Shared by the
/// connect modal and the MCP sign-in panel, so both say the same thing.
pub(crate) fn redirect_paste(
    app: &AppState,
    id: &'static str,
    window: &Window,
    cx: &mut Context<AppState>,
    submit: fn(&mut AppState, &mut Window, &mut Context<AppState>),
) -> AnyElement {
    let focused = app
        .connect_redirect_input
        .read(cx)
        .focus_handle(cx)
        .is_focused(window);
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(modal_note(
            // settings-lint: allow
            "Paste the redirect URL. Use it when the browser ends on a page that does not load, \
             for example when Kubiq runs on another machine. Copy the address from the browser.",
        ))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    field(theme::border(), focused)
                        .flex_1()
                        .min_w(px(0.))
                        .h(px(30.))
                        .px_2()
                        .child(
                            Input::new(&app.connect_redirect_input)
                                .appearance(false)
                                .text_size(theme::font(Family::Chrome, Role::Body)),
                        ),
                )
                .child(primary_button(
                    id,
                    None,
                    "Submit",
                    cx.listener(move |this, _, window, cx| submit(this, window, cx)),
                )),
        )
        .into_any_element()
}

// ── Section furniture shared by Harnesses, Connectors, Assistance and Isolation ──

/// A faint one-line note: what an empty list or an absent reading says.
fn faint(text: &str) -> AnyElement {
    note(text, theme::text_faint())
}

/// A label and its note over one control, in a drill-in form.
fn labelled(label: &str, about: &str, control: AnyElement) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(label_block(label, about))
        .child(control)
        .into_any_element()
}

/// The host's last refusal for `section`, as that section's banner. `None` when nothing was
/// refused. A drill-in page draws it too, so a refusal that lands while the page is open is seen.
pub(crate) fn section_banner(
    app: &AppState,
    id: &str,
    section: SettingsSection,
    cx: &mut Context<AppState>,
) -> Option<AnyElement> {
    let notice = app.workbench.settings.notice(section)?;
    Some(banner(
        id,
        notice.kind,
        &crate::ui::kit::plain_error(&notice.text),
        Some(Box::new(cx.listener(move |this, _, _, cx| {
            this.dismiss_section_notice(section, cx)
        }))),
    ))
}

/// A section's tabs, for its section bar.
fn section_tabs<T: Copy + PartialEq + 'static>(
    id: &'static str,
    all: &'static [T],
    current: T,
    label: fn(T) -> &'static str,
    set: fn(&mut AppState, T, &mut Context<AppState>),
    cx: &mut Context<AppState>,
) -> AnyElement {
    let view = cx.entity();
    let active = all.iter().position(|tab| *tab == current).unwrap_or(0);
    tab_strip(
        id,
        all.iter().map(|tab| Tab::new(label(*tab))).collect(),
        active,
        move |ix, _, cx| {
            if let Some(tab) = all.get(ix).copied() {
                view.update(cx, |this, cx| set(this, tab, cx));
            }
        },
        None,
        None,
    )
    .into_any_element()
}

/// A footer with no draft to save: the buttons at the right.
fn page_footer(buttons: Vec<AnyElement>) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(div().flex_1())
        .children(buttons)
        .into_any_element()
}

/// The status kind a login check reads as.
fn login_status_kind(status: &LoginStatus) -> Status {
    match status {
        LoginStatus::Valid { .. } => Status::Ok,
        LoginStatus::Expired { .. } => Status::Error,
        LoginStatus::Missing => Status::Warning,
        LoginStatus::Unknown => Status::Pending,
    }
}

// ── Assistance ──────────────────────────────────────────────────────

/// Assistance: which backend writes a suggestion, whether conversations are named, and the API
/// providers. A provider's form, test and removal are one drill-in page.
fn assist(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    if app.workbench.settings.ai_form.is_some() {
        return ai_provider_detail(app, window, cx);
    }
    let state = app.workbench.settings.assist.clone();
    // Nothing has answered yet reads as "checking", never as a refusal. Only the on-device
    // backend is gated by the host's answer: a configured API provider never is.
    let switchable = state.as_ref().is_none_or(AssistInfo::switchable);

    let bar = section_bar(
        "app-settings-assist",
        "Assistance",
        None,
        None,
        None,
        Some(
            primary_button(
                "app-settings-ai-add",
                Some(IconName::Plus),
                "Add provider",
                cx.listener(|this, _, window, cx| this.open_ai_provider(None, window, cx)),
            )
            .into_any_element(),
        ),
    );

    let mut body = Vec::new();
    body.extend(section_banner(
        app,
        "app-settings-assist-banner",
        SettingsSection(ids::ASSIST),
        cx,
    ));
    match &state {
        None => body.push(
            loading(
                "app-settings-assist-checking",
                Some("Checking assistance on this host\u{2026}"),
            )
            .into_any_element(),
        ),
        Some(info) if info.available => {
            body.push(status_line(Status::Ok, &assist_available(info)));
            if let Some(detail) = &info.detail {
                body.push(note(detail, theme::text_muted()));
            }
        }
        Some(info) => body.push(status_line(
            Status::Warning,
            info.detail
                .as_deref()
                .unwrap_or("Assistance is not available on this host."),
        )),
    }

    body.push(setting_row(
        "Suggestions",
        "Which backend writes a suggestion, such as a commit message. Off calls no model.",
        assist_provider_picker(app, switchable, cx),
    ));

    let namable = !matches!(app.workbench.settings.host.assist, AssistProvider::Off);
    body.push(setting_row(
        "Name conversations",
        "Writes a title for a conversation's tab from its opening exchange. It uses the \
         Suggestions backend.",
        check_box_if(
            "app-settings-auto-name",
            app.workbench.settings.host.auto_name_conversations,
            namable,
            "Choose a Suggestions backend first.",
            cx.listener(|this, _, _, cx| this.toggle_auto_name_conversations(cx)),
        )
        .into_any_element(),
    ));

    let providers = &app.workbench.settings.ai_providers;
    let rows = providers
        .iter()
        .map(|info| ai_provider_row(info, cx))
        .collect();
    body.push(record_list(
        "app-settings-ai-providers",
        ListHeader {
            title: "API providers".into(),
            count: providers.len(),
            filter: None,
            add: None,
        },
        rows,
        faint("No API providers. Add one to use a hosted or local model."),
    ));

    section_page("app-settings-assist", bar, body)
}

/// Every backend on offer: Off, this platform's own model, and each configured API provider.
/// The on-device row is disabled, with the reason, where the host says it cannot run.
fn assist_provider_picker(
    app: &AppState,
    switchable: bool,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let view = cx.entity();
    let current = app.workbench.settings.host.assist.clone();
    let mut choices = vec![AssistProvider::Off, AssistProvider::OnDevice];
    let mut items = vec!["Off".to_string(), "On-device".to_string()];
    for info in &app.workbench.settings.ai_providers {
        choices.push(AssistProvider::Api {
            provider_id: info.provider.id,
        });
        items.push(info.provider.name.clone());
    }
    let selected = choices
        .iter()
        .position(|choice| *choice == current)
        .unwrap_or(0);
    let label = items.get(selected).cloned().unwrap_or_default();
    let mut picker = Picker::new("app-settings-assist-provider", label)
        .above_modal()
        .items(items)
        .selected(selected)
        .open(app.workbench.settings.assist_picker_open)
        .on_toggle(crate::ui::handler(&view, |this, _, cx| {
            this.toggle_assist_picker(cx)
        }))
        .on_dismiss(crate::ui::handler(&view, |this, _, cx| {
            this.toggle_assist_picker(cx)
        }))
        .on_pick({
            let view = view.clone();
            move |index, _, cx| {
                let Some(choice) = choices.get(index).cloned() else {
                    return;
                };
                view.update(cx, |this, cx| {
                    this.toggle_assist_picker(cx);
                    this.set_assist_provider(choice, cx);
                });
            }
        });
    if !switchable {
        picker = picker
            .disabled([1])
            .row_tooltips([("On-device", "No on-device model is available on this host.")]);
    }
    picker.into_any_element()
}

/// One provider: its name and kind, its models and endpoint, and Edit. A provider with no key
/// says so under the row.
fn ai_provider_row(info: &AiProviderInfo, cx: &mut Context<AppState>) -> AnyElement {
    let id = info.provider.id;
    let unset = info.provider.fast_model.trim().is_empty();
    let models = match (&info.provider.smart_model, unset) {
        (_, true) => "No model selected.".to_string(),
        (Some(smart), false) => format!("{} \u{b7} {smart}", info.provider.fast_model),
        (None, false) => info.provider.fast_model.clone(),
    };
    let where_it_is = info
        .provider
        .base_url
        .clone()
        .unwrap_or_else(|| "Default endpoint".to_string());
    list_row_with(
        ElementId::Name(format!("app-settings-ai-{id}").into()),
        &format!(
            "{} \u{b7} {}",
            info.provider.name,
            info.provider.kind.label()
        ),
        &format!("{models} \u{b7} {where_it_is}"),
        Vec::new(),
        vec![
            row_action(
                ElementId::Name(format!("app-settings-ai-{id}-edit").into()),
                RowAction::Edit,
                cx.listener(move |this, _, window, cx| this.open_ai_provider(Some(id), window, cx)),
            )
            .into_any_element(),
        ],
        (!info.has_key).then(|| status_line(Status::Warning, "No key is stored.")),
    )
}

/// The provider page: the record, its models and its test, with Delete, Cancel and Save in the
/// footer.
///
/// **The key is write-only.** The box is always empty when the page opens. On an edit a blank
/// key keeps the stored one. **The model questions and the test exist only on an edit**: an add
/// has no id yet, so there is no model list to pick from and nothing to test.
fn ai_provider_detail(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    let Some(form) = app.workbench.settings.ai_form.clone() else {
        return div().into_any_element();
    };
    let prefix = "app-settings-ai-form";
    let view = cx.entity();
    let editing = form.id.is_some();
    let name = app.ai_name_input.read(cx).value().trim().to_string();
    let keyed = !app.ai_key_input.read(cx).value().trim().is_empty();
    let ready = !name.is_empty() && (editing || keyed);
    let crumb = if name.is_empty() || !editing {
        "New provider".to_string()
    } else {
        name
    };
    let detail = &app.workbench.settings.detail;

    let confirm = detail.confirm_back.then(|| {
        discard_confirm(
            prefix,
            cx.listener(|this, _, window, cx| this.close_ai_provider(window, cx)),
            cx.listener(|this, _, _, cx| this.detail_keep(cx)),
        )
    });
    // A provider the host refused files its refusal under the section: shown on this page too.
    let refusal = section_banner(
        app,
        "app-settings-assist-banner",
        SettingsSection(ids::ASSIST),
        cx,
    );
    let banner = detail_banners([confirm, refusal]);
    let delete = form.id.map(|id| {
        delete_control(
            prefix,
            "this provider and its key",
            detail.confirm_delete,
            cx.listener(|this, _, _, cx| this.detail_ask_delete(cx)),
            cx.listener(move |this, _, window, cx| this.remove_ai_provider(id, window, cx)),
            cx.listener(|this, _, _, cx| this.detail_keep(cx)),
        )
    });
    let footer = detail_footer(
        prefix,
        ready,
        "Name and key are required.",
        delete,
        cx.listener(|this, _, window, cx| this.close_ai_provider(window, cx)),
        cx.listener(|this, _, window, cx| this.save_ai_provider(window, cx)),
    );

    let kinds: Vec<(&str, Option<&str>)> = AiProviderKind::ALL
        .iter()
        .map(|kind| (kind.label(), None))
        .collect();
    let kind_view = view.clone();
    let kind = choice_group(
        format!("{prefix}-kind"),
        &kinds,
        AiProviderKind::ALL
            .iter()
            .position(|kind| *kind == form.kind)
            .unwrap_or(0),
        true,
        move |ix, _, cx| {
            if let Some(kind) = AiProviderKind::ALL.get(ix).copied() {
                kind_view.update(cx, |this, cx| this.pick_ai_kind(kind, cx));
            }
        },
    )
    .into_any_element();

    let field = |key: &str, input: &gpui::Entity<gpui_component::input::InputState>| {
        text_field(format!("{prefix}-{key}"), input, Width::Fill, window, cx).into_any_element()
    };
    let mut groups = vec![form_group(
        "Provider",
        vec![
            labelled("Kind", "The wire protocol the endpoint speaks.", kind),
            labelled(
                "Name",
                "What to call it, such as \"local\" or \"work\".",
                field("name", &app.ai_name_input),
            ),
            labelled(
                "Base URL",
                "The endpoint. Empty uses the kind's default endpoint.",
                field("base-url", &app.ai_base_url_input),
            ),
            labelled(
                "API key",
                if editing {
                    "Empty keeps the stored key. A typed key replaces it."
                } else {
                    "Required. It is kept in this machine's credential store."
                },
                field("key", &app.ai_key_input),
            ),
        ],
    )];

    match form.id {
        Some(provider_id) => {
            let now_ms = chrono::Utc::now().timestamp_millis();
            let listed = match app.workbench.settings.ai_models.get(&provider_id) {
                Some(list) => format!(
                    "{} models \u{b7} listed {} ago",
                    list.models.len(),
                    magnitude(now_ms - list.fetched_at_ms)
                ),
                None => "Never listed. Press Refresh, or type the model id.".to_string(),
            };
            let fast_focus = app
                .ai_fast_model_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window);
            let smart_focus = app
                .ai_smart_model_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window);
            groups.push(form_group(
                "Models",
                vec![
                    model_row(app, &form, ModelRole::Fast, fast_focus, &view, window, cx),
                    model_row(app, &form, ModelRole::Smart, smart_focus, &view, window, cx),
                    faint(&listed),
                ],
            ));
            groups.push(ai_test_group(app, cx));
        }
        None => groups.push(faint(
            "Save the provider to list its models. Then edit it to choose one.",
        )),
    }

    detail_page(
        prefix,
        &["Assistance", &crumb],
        move |_, window, cx| {
            view.update(cx, |this, cx| {
                let values = this.ai_form_values(cx);
                if this.detail_may_leave(values, cx) {
                    this.close_ai_provider(window, cx);
                }
            })
        },
        banner,
        groups,
        footer,
    )
}

/// The provider test, on the provider page: which model answers, the run button, and the answer
/// as it streams in.
fn ai_test_group(app: &AppState, cx: &mut Context<AppState>) -> AnyElement {
    let Some(test) = app.workbench.settings.ai_test.clone() else {
        return div().into_any_element();
    };
    let view = cx.entity();
    let running = test.suggest_id.is_some();
    let ran = !test.answer.is_empty() || test.error.is_some();
    let role = choice_group(
        "app-settings-ai-test-role",
        &[
            ("Fast", None),
            (
                "Smart",
                Some(if test.has_smart {
                    "Test the smart model."
                } else {
                    "No smart model is set."
                }),
            ),
        ],
        match test.role {
            ModelRole::Fast => 0,
            ModelRole::Smart => 1,
        },
        true,
        move |ix, _, cx| {
            let role = if ix == 1 {
                ModelRole::Smart
            } else {
                ModelRole::Fast
            };
            view.update(cx, |this, cx| this.pick_ai_test_role(role, cx));
        },
    )
    .into_any_element();

    let answer: Option<AnyElement> = match &test.error {
        Some(error) => Some(status_line(Status::Error, &format!("Test failed: {error}"))),
        None if !test.answer.is_empty() => Some(
            slab(theme::accent())
                .p_2()
                .child(
                    div()
                        .text_size(theme::font(Family::Chrome, Role::Body))
                        .text_color(theme::text())
                        .child(SharedString::from(test.answer.clone())),
                )
                .into_any_element(),
        ),
        None if running => Some(
            loading(
                "app-settings-ai-test-waiting",
                Some("Waiting for the first token\u{2026}"),
            )
            .into_any_element(),
        ),
        None => None,
    };

    form_group(
        "Test",
        vec![labelled(
            "Model",
            "Which model answers the test prompt.",
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(role)
                .child(ghost_button(
                    "app-settings-ai-test-run",
                    Some(IconName::Play),
                    if ran { "Run again" } else { "Run test" },
                    cx.listener(|this, _, _, cx| this.run_ai_test(cx)),
                ))
                .into_any_element(),
        )]
        .into_iter()
        .chain(answer)
        .collect(),
    )
}

// ── Isolation ───────────────────────────────────────────────────────

/// Confinement, the home a confined agent runs with, and the folders it may reach past its
/// policy. Every value here is host-owned, so each control writes the Host layer.
///
/// **Confinement of terminal panes is macOS, Linux and Windows.** Anywhere else the check box is
/// disabled, with the reason.
fn isolation(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    let host = &app.workbench.settings.host;
    let supported = cfg!(any(
        target_os = "macos",
        target_os = "linux",
        target_os = "windows"
    ));
    let bar = section_bar(
        "app-settings-isolation",
        "Isolation",
        None,
        None,
        None,
        None,
    );

    let mut body = Vec::new();
    body.extend(section_banner(
        app,
        "app-settings-isolation-banner",
        SettingsSection(ids::ISOLATION),
        cx,
    ));
    body.push(setting_row_status(
        "Confine agents to their project",
        "An agent reads and writes only its project's folder and a temporary configuration. \
         Off, an agent can reach anywhere on the machine.",
        check_box_if(
            "app-settings-isolate-agents",
            host.isolate_agents,
            supported,
            "Confinement is available on macOS, Linux and Windows only.",
            cx.listener(|this, _, _, cx| this.toggle_isolate_agents(cx)),
        )
        .into_any_element(),
        (!supported).then_some((Status::Warning, "Agents on this machine run unconfined.")),
    ));

    let view = cx.entity();
    let selected = match host.agent_home {
        AgentHome::Inherit => 0,
        AgentHome::Ephemeral => 1,
        AgentHome::Named(_) => 2,
    };
    body.push(setting_row(
        "The agent's home",
        "Which $HOME a confined agent runs with.",
        choice_group(
            "app-settings-home",
            &[
                (
                    "Your home",
                    Some(
                        "Recommended. The agent uses your own home, limited to what its policy \
                         grants, so your toolchain works.",
                    ),
                ),
                (
                    "Fresh each run",
                    Some(
                        "Nothing the agent leaves survives. Tool caches, such as cargo and npm, \
                         are not there either.",
                    ),
                ),
                (
                    "Named home",
                    Some(
                        "Kept under Kubiq's own state, so the next run finds what the last one \
                         left. You fill it yourself.",
                    ),
                ),
            ],
            selected,
            true,
            move |ix, _, cx| {
                let home = match ix {
                    1 => AgentHome::Ephemeral,
                    2 => AgentHome::Named(String::new()),
                    _ => AgentHome::Inherit,
                };
                view.update(cx, |this, cx| this.set_agent_home(home, cx));
            },
        )
        .into_any_element(),
    ));
    if matches!(host.agent_home, AgentHome::Named(_)) {
        let status = field_status(app, FIELD_AGENT_HOME);
        body.push(setting_row_status(
            "Home name",
            "The folder name of the kept home. Saved on Enter or when you leave the field.",
            text_field(
                "app-settings-home-name",
                &app.agent_home_input,
                Width::Fixed(px(240.)),
                window,
                cx,
            )
            .into_any_element(),
            status,
        ));
    }

    body.push(grants(app, window, cx));
    section_page("app-settings-isolation", bar, body)
}

/// One field's last result, while it is still shown.
fn field_status<'a>(app: &'a AppState, field: &'static str) -> Option<(Status, &'a str)> {
    app.workbench
        .settings
        .field_notices
        .get(field)
        .filter(|notice| notice.shown())
        .map(|notice| (notice.kind, notice.text.as_str()))
}

/// The extra grants, one row each, then the field a path is added from.
fn grants(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    let grants = &app.workbench.settings.host.extra_grants;
    let rows = grants
        .iter()
        .enumerate()
        .map(|(index, grant)| grant_row(app, index, &grant.path, grant.write, cx))
        .collect();
    let status = field_status(app, FIELD_GRANT_PATH);
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(record_list(
            "app-settings-grants",
            ListHeader {
                title: "Extra grants".into(),
                count: grants.len(),
                filter: None,
                add: None,
            },
            rows,
            faint("No extra grants. An agent reaches only what its policy allows."),
        ))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(text_field(
                    "app-settings-grant-path",
                    &app.grant_path_input,
                    Width::Fill,
                    window,
                    cx,
                ))
                .child(icon_button(
                    "app-settings-grant-add",
                    IconName::Plus,
                    "Add grant",
                    false,
                    cx.listener(|this, _, window, cx| this.add_extra_grant(window, cx)),
                )),
        )
        .children(status.map(|(kind, text)| status_line(kind, text)))
        .child(faint(
            "A folder an agent may reach beyond its policy. A new grant is read-only.",
        ))
        .into_any_element()
}

/// One grant: its path, its access, and Delete, which asks in place.
fn grant_row(
    app: &AppState,
    index: usize,
    path: &str,
    write: bool,
    cx: &mut Context<AppState>,
) -> AnyElement {
    // Keyed on the path, not the index, on the excludes' rule.
    let key = format!("app-settings-grant-drop:{path}");
    let actions = if app.workbench.settings.row_confirm.as_deref() == Some(key.as_str()) {
        vec![row_delete_confirm(
            &key,
            "this grant",
            cx.listener(move |this, _, _, cx| {
                this.keep_row(cx);
                this.remove_extra_grant(index, cx)
            }),
            cx.listener(|this, _, _, cx| this.keep_row(cx)),
        )]
    } else {
        let view = cx.entity();
        vec![
            choice_group(
                format!("app-settings-grant-{index}-access"),
                &[
                    ("Read", Some("The agent may read this folder.")),
                    (
                        "Read-write",
                        Some("The agent may read and write this folder."),
                    ),
                ],
                usize::from(write),
                true,
                move |ix, _, cx| {
                    view.update(cx, |this, cx| this.set_grant_write(index, ix == 1, cx));
                },
            )
            .into_any_element(),
            row_action(
                ElementId::Name(format!("app-settings-grant-{index}-delete").into()),
                RowAction::Delete,
                cx.listener(move |this, _, _, cx| this.ask_row_delete(key.clone(), cx)),
            )
            .into_any_element(),
        ]
    };
    list_row(
        ElementId::Name(format!("app-settings-grant-{index}").into()),
        path,
        "",
        Vec::new(),
        actions,
    )
}

// ── Harnesses ───────────────────────────────────────────────────────

/// Harnesses: the tools this machine has, the ACP registry, and the identities they sign in as,
/// one tab each. A command, a sign-in, a harness's capabilities and an identity each open a
/// drill-in page in place of the tabs.
/// The Harnesses section's refusal banner: over the tabs, and over each of its drill-in pages, so a
/// refusal that lands while one is open is seen there.
fn harnesses_banner(app: &AppState, cx: &mut Context<AppState>) -> Option<AnyElement> {
    section_banner(
        app,
        "app-settings-harnesses-banner",
        SettingsSection(ids::HARNESSES),
        cx,
    )
}

fn harnesses(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    let settings = &app.workbench.settings;
    if settings.login.is_some() {
        return login_detail(app, window, cx);
    }
    if let Some(agent_type) = settings.harness_capabilities.clone() {
        return capabilities_detail(app, &agent_type, cx);
    }
    if let Some(account) = settings
        .identity
        .as_ref()
        .and_then(|id| settings.accounts.iter().find(|it| it.id == *id))
        .cloned()
    {
        return identity_detail(app, &account, window, cx);
    }

    let tab = settings.harness_tab;
    let tabs = section_tabs(
        "app-settings-harness-tabs",
        HarnessTab::ALL,
        tab,
        HarnessTab::label,
        AppState::set_harness_tab,
        cx,
    );
    let primary = match tab {
        HarnessTab::Installed => None,
        HarnessTab::Registry if settings.acp_registry.checking => Some(
            loading(
                "app-settings-acp-registry-checking",
                Some("Checking\u{2026}"),
            )
            .into_any_element(),
        ),
        HarnessTab::Registry => Some(
            ghost_button(
                "app-settings-acp-registry-check",
                Some(IconName::Search),
                "Check registry",
                cx.listener(|this, _, _, cx| this.check_acp_registry(cx)),
            )
            .tooltip(|window, cx| {
                gpui_component::tooltip::Tooltip::new(
                    "Fetch the ACP agent registry and look for its agents on this machine",
                )
                .build(window, cx)
            })
            .into_any_element(),
        ),
        HarnessTab::Identities => Some(
            primary_button(
                "app-settings-add-identity",
                Some(IconName::Plus),
                "Add identity",
                cx.listener(|this, _, window, cx| this.open_harness_login(window, cx)),
            )
            .into_any_element(),
        ),
    };
    // Each tab is one list: its count is on the bar, and the list has no sub-heading.
    let count = match tab {
        HarnessTab::Installed => Some(
            app.workbench
                .agent_types
                .iter()
                .filter(|info| !app.workbench.acp_sibling_gated(info))
                .count(),
        ),
        HarnessTab::Registry => acp_registry_shown(&settings.acp_registry),
        HarnessTab::Identities => Some(settings.accounts.len()),
    };
    let bar = section_bar(
        "app-settings-harnesses",
        "Harnesses",
        count,
        Some(tabs),
        None,
        primary,
    );

    let mut body = Vec::new();
    body.extend(harnesses_banner(app, cx));
    match tab {
        HarnessTab::Installed => body.push(harness_list(app, cx)),
        HarnessTab::Registry => body.extend(acp_registry(app, cx)),
        HarnessTab::Identities => body.push(identity_list(app, cx)),
    }
    section_page("app-settings-harnesses", bar, body)
}

/// One row per harness the host lists: its name, its command, its ACP switch where it has an
/// ACP sibling, its capabilities where it speaks ACP, and the plan of its first signed-in
/// identity under it.
///
/// **An ACP harness with a native sibling and its switch off draws no row** — it is offered
/// nowhere. Its switch is on the native tool's row, which is what brings it back.
fn harness_list(app: &AppState, cx: &mut Context<AppState>) -> AnyElement {
    let now_ms = chrono::Utc::now().timestamp_millis();
    let infos: Vec<&kubiq_proto::messages::AgentTypeInfo> = app
        .workbench
        .agent_types
        .iter()
        .filter(|info| !app.workbench.acp_sibling_gated(info))
        .collect();
    if infos.is_empty() {
        return loading(
            "app-settings-harnesses-loading",
            Some("Loading harnesses\u{2026}"),
        )
        .into_any_element();
    }
    div()
        .flex()
        .flex_col()
        .children(
            infos
                .iter()
                .map(|info| installed_row(app, info, now_ms, cx)),
        )
        .into_any_element()
}

fn installed_row(
    app: &AppState,
    info: &kubiq_proto::messages::AgentTypeInfo,
    now_ms: i64,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let id = info.id.clone();
    let custom = app
        .workbench
        .settings
        .host
        .agent_commands
        .contains_key(&info.id);
    let detail = if !info.available {
        "Not installed. Set its command to use it."
    } else if custom {
        "Custom command"
    } else {
        "Default command"
    };

    let mut actions = Vec::new();
    // The ACP sibling's switch, named for the tool: the native row holds the tool's own name.
    for sibling in app.workbench.acp_siblings() {
        if app
            .workbench
            .native_sibling(sibling)
            .is_none_or(|native| native.id != info.id)
        {
            continue;
        }
        let sibling_id = sibling.id.clone();
        let on = app.workbench.settings.ui.acp_enabled.contains(&sibling.id);
        let tip = SharedString::from(format!(
            "Adds {}'s ACP connection as a separate harness. The native connection reports more.",
            info.label
        ));
        actions.push(
            check_label(
                ElementId::Name(format!("app-settings-acp-enable-{}", sibling.id).into()),
                "ACP",
                on,
                true,
                cx.listener(move |this, _, _, cx| this.toggle_acp_harness(sibling_id.clone(), cx)),
            )
            .tooltip(move |window, cx| {
                gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
            })
            .into_any_element(),
        );
    }
    if info.acp {
        let caps = id.clone();
        actions.push(
            icon_button(
                ElementId::Name(format!("app-settings-{}-capabilities", info.id).into()),
                IconName::Info,
                "Capabilities",
                false,
                cx.listener(move |this, _, _, cx| this.open_harness_capabilities(caps.clone(), cx)),
            )
            .into_any_element(),
        );
    }
    actions.push(
        row_action(
            ElementId::Name(format!("app-settings-{}-command", info.id).into()),
            RowAction::Edit,
            cx.listener(move |this, _, window, cx| {
                this.open_harness_command(Some(id.clone()), window, cx)
            }),
        )
        .tip("Edit command")
        .into_any_element(),
    );

    // One sign-in row per identity, the same ones the identity page draws. Each carries its own
    // plan, so the harness-level block only speaks when nobody is signed in.
    let accounts: Vec<String> = app
        .workbench
        .settings
        .accounts_for(&info.id)
        .iter()
        .map(|it| it.id.clone())
        .collect();
    // The native row comes first for every installed harness: the default login, with Check only.
    // It carries the harness-level plan, so the "nobody is signed in" sentence is never drawn.
    let native = info
        .available
        .then(|| login_row(app, "", &info.id, true, now_ms, cx));
    let quota = if native.is_none() && accounts.is_empty() {
        harness_quota(app, None, &info.id, now_ms, QuotaScope::Harness, cx)
    } else {
        div()
            .flex()
            .flex_col()
            .gap_1()
            .children(native)
            .children(
                accounts
                    .iter()
                    .map(|account| login_row(app, account, &info.id, false, now_ms, cx)),
            )
            .into_any_element()
    };
    let quota = Some(quota);
    list_row_with(
        ElementId::Name(format!("app-settings-harness-{}", info.id).into()),
        &info.label,
        detail,
        Vec::new(),
        actions,
        quota,
    )
}

/// The ACP registry: one row per registry agent this machine has something of. Agents not
/// found, downloadable or run through a runner are counted behind "Show N more".
/// A registry agent the list folds away until "Show more": not built in, and not on this machine.
fn acp_registry_hidden(agent: &kubiq_proto::messages::AcpRegistryAgent) -> bool {
    agent.builtin.is_none()
        && matches!(
            agent.status,
            AcpRegistryStatus::NotInstalled
                | AcpRegistryStatus::Downloadable
                | AcpRegistryStatus::ViaRunner
        )
}

/// How many registry rows the list shows, for the section bar. `None` before the first check.
fn acp_registry_shown(view: &crate::state::settings::AcpRegistryView) -> Option<usize> {
    let agents = view.agents.as_ref()?;
    Some(
        agents
            .iter()
            .filter(|agent| view.show_more || !acp_registry_hidden(agent))
            .count(),
    )
}

fn acp_registry(app: &AppState, cx: &mut Context<AppState>) -> Vec<AnyElement> {
    let view = &app.workbench.settings.acp_registry;
    let mut out = Vec::new();
    if let Some(text) = &view.note {
        out.push(status_line(Status::Warning, text));
    }
    let Some(agents) = view.agents.clone() else {
        out.push(faint(
            "Check the registry to list the ACP agents it knows and find them on this machine.",
        ));
        return out;
    };
    let more = agents
        .iter()
        .filter(|agent| acp_registry_hidden(agent))
        .count();
    let shown: Vec<_> = agents
        .iter()
        .filter(|agent| view.show_more || !acp_registry_hidden(agent))
        .collect();
    let count = shown.len();
    let rows = shown
        .into_iter()
        .map(|agent| registry_row(app, agent, cx))
        .collect();
    out.push(record_list(
        "app-settings-acp-registry",
        ListHeader::untitled(count, None),
        rows,
        faint("No registry agent is installed on this machine."),
    ));
    if more > 0 {
        out.push(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(ghost_button(
                    "app-settings-acp-registry-more",
                    None,
                    if view.show_more {
                        "Show fewer".to_string()
                    } else {
                        format!("Show {more} more")
                    },
                    cx.listener(|this, _, _, cx| this.toggle_acp_show_more(cx)),
                ))
                .child(faint("Registry agents not installed on this machine."))
                .into_any_element(),
        );
    }
    out
}

/// One registry agent. Add and Remove are text verbs on the row; download, update, install and
/// locate are icon buttons. The last outcome is a status line under the row.
fn registry_row(
    app: &AppState,
    agent: &kubiq_proto::messages::AcpRegistryAgent,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let view = &app.workbench.settings.acp_registry;
    let id = agent.id.clone();
    let added = app.workbench.settings.host.acp_agents.contains(&agent.id);
    let busy = view.installing.contains(&agent.id);
    let key = format!("app-settings-acp-{}-unverified", agent.id);
    let element =
        |verb: &str| ElementId::Name(format!("app-settings-acp-{}-{verb}", agent.id).into());

    let locate = |cx: &mut Context<AppState>| {
        let id = id.clone();
        icon_button(
            element("locate"),
            IconName::FolderOpen,
            "Locate its command",
            false,
            cx.listener(move |this, _, window, cx| {
                this.open_harness_command(Some(id.clone()), window, cx)
            }),
        )
        .into_any_element()
    };
    let add_remove = |cx: &mut Context<AppState>| {
        let id = id.clone();
        ghost_button(
            element("add"),
            None,
            if added { "Remove" } else { "Add" },
            cx.listener(move |this, _, _, cx| this.toggle_acp_agent(id.clone(), cx)),
        )
        .into_any_element()
    };
    // A download with no published checksum asks in place first.
    let download = |verb: &str, tip: String, cx: &mut Context<AppState>| {
        let (id, key, verified) = (id.clone(), key.clone(), agent.verified);
        icon_button(
            element(verb),
            IconName::ArrowDown,
            tip,
            false,
            cx.listener(move |this, _, _, cx| {
                if verified {
                    this.install_acp_adapter(id.clone(), false, cx)
                } else {
                    this.ask_row_delete(key.clone(), cx)
                }
            }),
        )
        .into_any_element()
    };
    let waiting = |verb: &str, text: &str| loading(element(verb), Some(text)).into_any_element();

    let mut chips = Vec::new();
    let mut sub = None;
    let mut detail = match agent.status {
        AcpRegistryStatus::Installed => agent.detail.clone(),
        _ => agent.description.clone(),
    };
    let actions: Vec<AnyElement> = if app.workbench.settings.row_confirm.as_deref()
        == Some(key.as_str())
    {
        let yes = id.clone();
        vec![inline_confirm(
            &key,
            "No checksum is published. Download anyway?",
            "Download",
            "Keep",
            true,
            cx.listener(move |this, _, _, cx| this.download_unverified(yes.clone(), cx)),
            cx.listener(|this, _, _, cx| this.keep_row(cx)),
        )]
    } else if let Some(builtin) = &agent.builtin {
        detail = format!("Built in as {builtin}");
        Vec::new()
    } else {
        match agent.status {
            AcpRegistryStatus::NotInstalled => vec![locate(cx)],
            AcpRegistryStatus::Downloadable if busy => {
                vec![waiting("downloading", "Downloading\u{2026}")]
            }
            AcpRegistryStatus::Downloadable => {
                if !agent.verified {
                    chips.push(state_chip("Unverified", theme::warning(), 1.0).into_any_element());
                }
                vec![
                    download("download", format!("Download {}", agent.detail), cx),
                    locate(cx),
                ]
            }
            AcpRegistryStatus::ViaRunner => {
                let runner = agent.runner.clone().unwrap_or_else(|| "npx".to_string());
                detail = format!("Runs through {runner} \u{b7} {detail}");
                vec![add_remove(cx), locate(cx)]
            }
            AcpRegistryStatus::Installed => {
                let mut verbs = Vec::new();
                if let Some(version) = &agent.update {
                    verbs.push(if busy {
                        waiting("updating", "Updating\u{2026}")
                    } else {
                        download("update", format!("Update to {version}"), cx)
                    });
                }
                verbs.push(add_remove(cx));
                verbs
            }
            AcpRegistryStatus::NeedsAdapter if busy => {
                vec![waiting("installing", "Installing\u{2026}")]
            }
            AcpRegistryStatus::NeedsAdapter => {
                let id = id.clone();
                vec![
                    icon_button(
                        element("install"),
                        IconName::ArrowDown,
                        format!("Install: {}", agent.detail),
                        false,
                        cx.listener(move |this, _, _, cx| {
                            this.install_acp_adapter(id.clone(), false, cx)
                        }),
                    )
                    .into_any_element(),
                ]
            }
            AcpRegistryStatus::NeedsInstaller => {
                sub = Some(status_line(
                    Status::Warning,
                    &format!("Needs {} to install its adapter.", agent.detail),
                ));
                Vec::new()
            }
        }
    };

    if let Some((ok, text)) = view.installed.get(&agent.id) {
        let text = match (text.is_empty(), ok) {
            (false, _) => text.clone(),
            (true, true) => "Installed.".to_string(),
            (true, false) => "Install failed.".to_string(),
        };
        sub = Some(status_line(
            if *ok { Status::Ok } else { Status::Error },
            &text,
        ));
    } else if added
        && agent.builtin.is_none()
        && matches!(
            agent.status,
            AcpRegistryStatus::Installed | AcpRegistryStatus::ViaRunner
        )
    {
        sub = sub.or_else(|| Some(status_line(Status::Ok, "Added as a harness.")));
    }

    list_row_with(
        element("row"),
        &agent.name,
        &format!("{} \u{b7} {detail}", agent.version),
        chips,
        actions,
        sub,
    )
}

/// The identities registered here, one row each: who, and which harnesses it is signed in to.
fn identity_list(app: &AppState, cx: &mut Context<AppState>) -> AnyElement {
    let settings = &app.workbench.settings;
    let rows = settings
        .accounts
        .iter()
        .map(|account| {
            let id = account.id.clone();
            let signed = if account.logged_in.is_empty() {
                "Not signed in".to_string()
            } else {
                account
                    .logged_in
                    .iter()
                    .map(|agent_type| harness_label(app, agent_type))
                    .collect::<Vec<_>>()
                    .join(" \u{b7} ")
            };
            let expired: Vec<&str> = account
                .logged_in
                .iter()
                .filter(|agent_type| {
                    matches!(
                        settings
                            .statuses
                            .get(&((*agent_type).clone(), account.id.clone())),
                        Some(LoginStatus::Expired { .. })
                    )
                })
                .map(|agent_type| harness_label(app, agent_type))
                .collect();
            let sub = (!expired.is_empty()).then(|| {
                status_line(
                    Status::Error,
                    &format!("Sign-in expired: {}.", expired.join(", ")),
                )
            });
            list_row_with(
                ElementId::Name(format!("app-settings-account-{id}").into()),
                &account.id,
                &signed,
                Vec::new(),
                vec![
                    row_action(
                        ElementId::Name(format!("app-settings-account-{id}-edit").into()),
                        RowAction::Edit,
                        cx.listener(move |this, _, window, cx| {
                            this.open_identity(id.clone(), window, cx)
                        }),
                    )
                    .into_any_element(),
                ],
                sub,
            )
        })
        .collect();
    record_list(
        "app-settings-identities",
        ListHeader::untitled(settings.accounts.len(), None),
        rows,
        faint("No identities. Add one to sign in to a harness."),
    )
}

/// One identity's page: its name, then one row per harness it is signed in to, with Check,
/// Sign in again and Sign out. Delete, Cancel and Save in the footer.
fn identity_detail(
    app: &AppState,
    account: &AccountInfo,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let prefix = "app-settings-identity";
    let view = cx.entity();
    let now_ms = chrono::Utc::now().timestamp_millis();
    let detail = &app.workbench.settings.detail;
    let ready = !app.account_rename_input.read(cx).value().trim().is_empty();

    let confirm = detail.confirm_back.then(|| {
        discard_confirm(
            prefix,
            cx.listener(|this, _, _, cx| this.close_identity(cx)),
            cx.listener(|this, _, _, cx| this.detail_keep(cx)),
        )
    });
    let banner = detail_banners([confirm, harnesses_banner(app, cx)]);
    let delete = Some(delete_control(
        prefix,
        "this identity and its sign-ins",
        detail.confirm_delete,
        cx.listener(|this, _, _, cx| this.detail_ask_delete(cx)),
        cx.listener(|this, _, _, cx| this.delete_identity(cx)),
        cx.listener(|this, _, _, cx| this.detail_keep(cx)),
    ));
    let footer = detail_footer(
        prefix,
        ready,
        "Name the identity first.",
        delete,
        cx.listener(|this, _, _, cx| this.close_identity(cx)),
        cx.listener(|this, _, _, cx| this.save_identity(cx)),
    );

    let logins: Vec<AnyElement> = if account.logged_in.is_empty() {
        vec![faint("Not signed in to any harness.")]
    } else {
        account
            .logged_in
            .iter()
            .map(|agent_type| login_row(app, &account.id, agent_type, false, now_ms, cx))
            .collect()
    };
    let body = vec![
        form_group(
            "Identity",
            vec![labelled(
                "Name",
                "What to call this identity. Every harness signed in here keeps its login.",
                text_field(
                    format!("{prefix}-name"),
                    &app.account_rename_input,
                    Width::Fill,
                    window,
                    cx,
                )
                .into_any_element(),
            )],
        ),
        form_group("Sign-ins", logins),
    ];

    detail_page(
        prefix,
        &["Identities", &account.id],
        move |_, _, cx| {
            view.update(cx, |this, cx| {
                let values = this.identity_values(cx);
                if this.detail_may_leave(values, cx) {
                    this.close_identity(cx);
                }
            })
        },
        banner,
        body,
        footer,
    )
}

/// One harness under one identity: its last-checked status and its plan under it, with Check,
/// Sign in again and Sign out (which asks in place).
///
/// `native` draws the default login instead: the harness running from the user's own config,
/// account `""` (`D194`). It has Check only. Kubiq never signs out of it or signs in to it,
/// because both would touch the user's own config.
fn login_row(
    app: &AppState,
    account: &str,
    agent_type: &str,
    native: bool,
    now_ms: i64,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let label = if native {
        "Default (your own sign-in)".to_string()
    } else {
        harness_label(app, agent_type).to_string()
    };
    let status = app
        .workbench
        .settings
        .statuses
        .get(&(agent_type.to_string(), account.to_string()));
    let key = format!("app-settings-identity-signout-{account}-{agent_type}");
    let element = |verb: &str| {
        ElementId::Name(format!("app-settings-account-{account}-{agent_type}-{verb}").into())
    };
    let actions = if native {
        let check = (agent_type.to_string(), account.to_string());
        vec![
            row_action(
                element("check"),
                RowAction::Check,
                cx.listener(move |this, _, _, cx| {
                    this.check_harness_login(check.0.clone(), check.1.clone(), cx)
                }),
            )
            .tip("Check sign-in")
            .into_any_element(),
        ]
    } else if app.workbench.settings.row_confirm.as_deref() == Some(key.as_str()) {
        let (agent_type, account) = (agent_type.to_string(), account.to_string());
        vec![inline_confirm(
            &key,
            &format!("Sign out of {label}?"),
            "Sign out",
            "Keep",
            true,
            cx.listener(move |this, _, _, cx| {
                this.sign_out_identity(agent_type.clone(), account.clone(), cx)
            }),
            cx.listener(|this, _, _, cx| this.keep_row(cx)),
        )]
    } else {
        let (check, reauth) = (
            (agent_type.to_string(), account.to_string()),
            (agent_type.to_string(), account.to_string()),
        );
        vec![
            row_action(
                element("check"),
                RowAction::Check,
                cx.listener(move |this, _, _, cx| {
                    this.check_harness_login(check.0.clone(), check.1.clone(), cx)
                }),
            )
            .tip("Check sign-in")
            .into_any_element(),
            icon_button(
                element("reauth"),
                IconName::Redo,
                "Sign in again",
                false,
                cx.listener(move |this, _, _, cx| {
                    this.reauthenticate_harness(reauth.0.clone(), reauth.1.clone(), cx)
                }),
            )
            .into_any_element(),
            row_action(
                element("signout"),
                RowAction::Disconnect,
                cx.listener(move |this, _, _, cx| this.ask_row_delete(key.clone(), cx)),
            )
            .tip("Sign out")
            .into_any_element(),
        ]
    };
    let sub =
        div()
            .flex()
            .flex_col()
            .gap_1()
            .children(status.map(|status| {
                status_line(login_status_kind(status), &describe_status(status, now_ms))
            }))
            .child(harness_quota(
                app,
                Some(account),
                agent_type,
                now_ms,
                if native {
                    QuotaScope::Harness
                } else {
                    QuotaScope::Account
                },
                cx,
            ))
            .into_any_element();
    list_row_with(element("row"), &label, "", Vec::new(), actions, Some(sub))
}

/// What an ACP harness said it can do, as a drill-in page of the Installed tab.
fn capabilities_detail(app: &AppState, agent_type: &str, cx: &mut Context<AppState>) -> AnyElement {
    let info = app.workbench.agent_type(agent_type);
    let acp = info.is_some_and(|info| info.acp);
    let title = info
        .map(|info| info.label.clone())
        .filter(|label| !label.is_empty())
        .unwrap_or_else(|| agent_type.to_string());
    let now_ms = chrono::Utc::now().timestamp_millis();
    let view = cx.entity();
    detail_page(
        "app-settings-capabilities",
        &["Installed", &title, "Capabilities"],
        move |_, _, cx| view.update(cx, |this, cx| this.close_harness_capabilities(cx)),
        harnesses_banner(app, cx),
        vec![crate::ui::acp_capabilities::panel(
            agent_type,
            app.workbench.settings.acp_capabilities(agent_type),
            acp,
            now_ms,
        )],
        page_footer(vec![
            ghost_button(
                "app-settings-capabilities-close",
                None,
                "Close",
                cx.listener(|this, _, _, cx| this.close_harness_capabilities(cx)),
            )
            .into_any_element(),
        ]),
    )
}

/// The sign-in flow and the harness command editor, as a drill-in page of the Harnesses section.
///
/// Every step can be left: Back abandons the step on screen, which is always safe. A running
/// login is a full-screen harness in a real terminal, so that step gives the terminal a fixed
/// height inside the page.
fn login_detail(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    let Some(login) = app.workbench.settings.login.clone() else {
        return div().into_any_element();
    };
    let prefix = "app-settings-login";
    let view = cx.entity();
    // Only the first step holds a draft (`AppState::login_values`), so only it can raise this.
    let confirm = app.workbench.settings.detail.confirm_back.then(|| {
        discard_confirm(
            prefix,
            cx.listener(|this, _, _, cx| this.close_harness_login(cx)),
            cx.listener(|this, _, _, cx| this.detail_keep(cx)),
        )
    });
    let cancel = |id: &'static str, cx: &mut Context<AppState>| {
        page_footer(vec![
            ghost_button(
                id,
                Some(IconName::Close),
                "Cancel",
                cx.listener(|this, _, _, cx| this.close_harness_login(cx)),
            )
            .into_any_element(),
        ])
    };

    let (crumb, body, footer): (&str, Vec<AnyElement>, AnyElement) = match &login.step {
        LoginStep::Choosing { agent_type } => (
            if login.command_only {
                "Harness command"
            } else {
                "Add identity"
            },
            choosing(app, agent_type.as_deref(), login.command_only, window, cx),
            choosing_footer(
                app,
                agent_type.is_some(),
                login.command_only,
                // A harness that can sign in by code offers that beside its pane sign-in.
                agent_type.as_deref().is_some_and(|id| {
                    app.workbench
                        .agent_types
                        .iter()
                        .any(|info| info.id == id && info.device_login)
                }),
                cx,
            ),
        ),
        // The window a device code is good for is the host's wait, fifteen minutes.
        LoginStep::DeviceCode {
            verification_url,
            user_code,
            ..
        } => (
            "Signing in",
            vec![device_code(user_code, verification_url, 15 * 60, cx)],
            cancel("app-settings-login-cancel-code", cx),
        ),
        LoginStep::Starting { agent_type } => (
            "Signing in",
            vec![
                loading(
                    "app-settings-login-starting",
                    Some(&format!(
                        "Starting {}\u{2026}",
                        harness_label(app, agent_type)
                    )),
                )
                .into_any_element(),
            ],
            cancel("app-settings-login-cancel-starting", cx),
        ),
        LoginStep::Running { pane } => (
            "Signing in",
            running(app, *pane, &login.links, cx),
            // Not "Abort": a harness whose login is its ordinary screen never ends by itself,
            // so this is how a finished sign-in gets reported. Back reports nothing.
            page_footer(vec![
                primary_button(
                    "app-settings-login-abort",
                    Some(IconName::Check),
                    "Done",
                    cx.listener(|this, _, _, cx| this.finish_harness_login(cx)),
                )
                .into_any_element(),
            ]),
        ),
        LoginStep::Done { signed_in, message } => (
            if *signed_in {
                "Signed in"
            } else {
                "Not signed in"
            },
            vec![status_line(
                if *signed_in {
                    Status::Ok
                } else {
                    Status::Error
                },
                message,
            )],
            page_footer(vec![
                primary_button(
                    "app-settings-login-done",
                    None,
                    "Close",
                    cx.listener(|this, _, _, cx| this.close_harness_login(cx)),
                )
                .into_any_element(),
            ]),
        ),
    };

    detail_page(
        prefix,
        &[
            if login.command_only {
                "Installed"
            } else {
                "Identities"
            },
            crumb,
        ],
        move |_, _, cx| view.update(cx, |this, cx| this.login_back(cx)),
        detail_banners([confirm, harnesses_banner(app, cx)]),
        body,
        footer,
    )
}

/// Step one: which harness, and what to call the identity — the command editor being the same
/// step without the identity half.
fn choosing(
    app: &AppState,
    chosen: Option<&str>,
    command_only: bool,
    window: &Window,
    cx: &mut Context<AppState>,
) -> Vec<AnyElement> {
    // Every harness for the command editor, installed or not: a missing one is exactly what a
    // custom command fixes, so it stays pickable and its tooltip says why it is not installed.
    // A sign-in offers only a harness that is offered somewhere a run begins and that runs
    // from the identity's own config home (`D194`).
    let mut pills: Vec<AnyElement> = app
        .workbench
        .agent_types
        .iter()
        .filter(|agent_type| command_only || app.workbench.harness_offered(agent_type))
        .filter(|agent_type| command_only || agent_type.shares_home)
        .map(|agent_type| {
            let id = agent_type.id.clone();
            let pill = choice_pill(
                ElementId::Name(format!("app-settings-login-harness-{}", agent_type.id).into()),
                &agent_type.label,
                chosen == Some(agent_type.id.as_str()),
                cx.listener(move |this, _, window, cx| {
                    this.pick_login_harness(id.clone(), window, cx)
                }),
            );
            if agent_type.available {
                pill.into_any_element()
            } else {
                pill.tooltip(|window, cx| {
                    gpui_component::tooltip::Tooltip::new(
                        "Not installed on this machine. Set its command to use it.",
                    )
                    .build(window, cx)
                })
                .into_any_element()
            }
        })
        .collect();
    // A registry agent that was not found is in no list yet: its pill names what the command
    // is for.
    if let Some(id) =
        chosen.filter(|id| command_only && !app.workbench.agent_types.iter().any(|it| it.id == *id))
    {
        let name = app
            .workbench
            .settings
            .acp_registry
            .agents
            .iter()
            .flatten()
            .find(|it| it.id == id)
            .map_or(id, |it| it.name.as_str());
        pills.push(
            choice_pill(
                ElementId::Name(format!("app-settings-login-harness-{id}").into()),
                name,
                true,
                |_, _, _| {},
            )
            .into_any_element(),
        );
    }

    let mut rows = vec![labelled(
        "Harness",
        if command_only {
            "The tool this command starts. Empty runs the harness's own command."
        } else {
            "The tool this identity signs in to. The harness runs its own sign-in."
        },
        pill_row(pills).into_any_element(),
    )];
    if chosen.is_some() {
        rows.push(login_command(app, window, cx));
    }
    if !command_only {
        rows.push(labelled(
            "Name",
            "What to call this identity. One identity can sign in to several harnesses.",
            text_field(
                "app-settings-login-account",
                &app.login_account_input,
                Width::Fill,
                window,
                cx,
            )
            .into_any_element(),
        ));
    }
    vec![form_group(
        if command_only { "Command" } else { "Sign-in" },
        rows,
    )]
}

/// The custom command for the picked harness: a toggle that opens the field, the field, and the
/// answer of the last Check under it. Empty means the library's own command.
fn login_command(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    let login = app.workbench.settings.login.as_ref();
    let open = login.is_some_and(|it| it.command_open);
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(div().child(ghost_button(
            "app-settings-login-command-toggle",
            None,
            if open {
                "Hide command"
            } else {
                "Custom command"
            },
            cx.listener(|this, _, _, cx| this.toggle_login_command(cx)),
        )))
        .when(open, |body| {
            body.child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(text_field(
                        "app-settings-login-command",
                        &app.login_command_input,
                        Width::Fill,
                        window,
                        cx,
                    ))
                    // A chooser opens on the machine the window runs on, so it is offered only
                    // when that is the host the path is for.
                    .when(matches!(app.active_host(), HostRef::Local), |row| {
                        row.child(icon_button(
                            "app-settings-login-command-browse",
                            IconName::FolderOpen,
                            "Choose file",
                            false,
                            cx.listener(|this, _, window, cx| {
                                this.browse_harness_command(window, cx)
                            }),
                        ))
                    })
                    .child(ghost_button(
                        "app-settings-login-command-check",
                        None,
                        "Check",
                        cx.listener(|this, _, _, cx| this.check_login_command(cx)),
                    )),
            )
            .children(
                login
                    .and_then(|it| it.command_check.as_ref())
                    .map(|(ok, detail)| {
                        status_line(if *ok { Status::Ok } else { Status::Error }, detail)
                    }),
            )
        })
        .into_any_element()
}

/// Step one's footer: Cancel, "Sign in with a code" where the harness offers it, and Sign in —
/// or Save when the page only edits a command.
fn choosing_footer(
    app: &AppState,
    picked: bool,
    command_only: bool,
    by_code: bool,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let named = !app.login_account_input.read(cx).value().trim().is_empty();
    let mut buttons = vec![
        ghost_button(
            "app-settings-login-cancel",
            Some(IconName::Close),
            "Cancel",
            cx.listener(|this, _, _, cx| this.close_harness_login(cx)),
        )
        .into_any_element(),
    ];
    if command_only {
        buttons.push(
            primary_button_if(
                "app-settings-login-save",
                Some(IconName::Check),
                "Save",
                picked,
                "Pick a harness first.",
                cx.listener(|this, _, _, cx| this.save_harness_command(cx)),
            )
            .into_any_element(),
        );
    } else {
        let ready = picked && named;
        if by_code {
            buttons.push(
                ghost_button_if(
                    "app-settings-login-start-code",
                    None,
                    "Sign in with a code",
                    ready,
                    "Pick a harness and name the identity first.",
                    cx.listener(|this, _, _, cx| this.start_device_login(cx)),
                )
                .into_any_element(),
            );
        }
        buttons.push(
            primary_button_if(
                "app-settings-login-start",
                None,
                "Sign in",
                ready,
                "Pick a harness and name the identity first.",
                cx.listener(|this, _, _, cx| this.start_harness_login(cx)),
            )
            .into_any_element(),
        );
    }
    page_footer(buttons)
}

/// Step two: the harness's own login, in a real terminal.
///
/// The page body scrolls, so the terminal box gets a fixed height: a box inside a scroller
/// resolves no height for the emulator to measure. The links list is capped and scrolls on its
/// own, so a long list cannot squeeze the terminal.
fn running(
    app: &AppState,
    pane: PaneId,
    links: &[String],
    cx: &mut Context<AppState>,
) -> Vec<AnyElement> {
    let mut body = vec![
        note(
            "Finish the sign-in below. It may open a browser. Come back here when it is done.",
            theme::text_muted(),
        ),
        div()
            .flex()
            .flex_col()
            .flex_none()
            .h(px((theme::settings_detail_height() - 200.).max(220.)))
            .border_1()
            .border_color(theme::border())
            .child(crate::ui::terminal::pane(app, pane, cx))
            .into_any_element(),
    ];
    if !links.is_empty() {
        body.push(note(
            "Links the harness printed. Click one to open it.",
            theme::text_muted(),
        ));
        body.push(
            div()
                .id("app-settings-login-links")
                .flex_none()
                .max_h(px(140.))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap_1()
                .children(
                    links
                        .iter()
                        .enumerate()
                        .map(|(index, url)| login_link_row(index, url.clone(), cx)),
                )
                .into_any_element(),
        );
    }
    body
}

// ── Connectors ──────────────────────────────────────────────────────

/// The identities Kubiq holds at external services, the certificates the user pinned, and the
/// applications it signs in through — one tab each. Connect, a certificate question and an app
/// registration each open a drill-in page.
///
/// Nothing here calls the network: a row's status is whatever the host last said.
fn connectors(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    let settings = &app.workbench.settings;
    if settings.app_form.is_some() {
        return app_form_detail(app, window, cx);
    }
    if settings.connect.is_some() {
        return connect_detail(app, window, cx);
    }
    let tab = settings.connector_tab;
    let tabs = section_tabs(
        "app-settings-connector-tabs",
        ConnectorTab::ALL,
        tab,
        ConnectorTab::label,
        AppState::set_connector_tab,
        cx,
    );
    let primary = match tab {
        ConnectorTab::Connections => Some(
            primary_button(
                "app-settings-connect",
                Some(IconName::Plus),
                "Add connection",
                cx.listener(|this, _, window, cx| this.open_connect(window, cx)),
            )
            .into_any_element(),
        ),
        ConnectorTab::Certificates => None,
        ConnectorTab::AppRegistrations => Some(
            primary_button(
                "app-settings-app-registration",
                Some(IconName::Plus),
                "Add app registration",
                cx.listener(|this, _, window, cx| this.open_app_registration(None, window, cx)),
            )
            .into_any_element(),
        ),
    };
    // Each tab is one list: its count is on the bar, and the list has no sub-heading.
    let count = match tab {
        ConnectorTab::Connections => settings.host.connections.len(),
        ConnectorTab::Certificates => settings.host.trusted_certs.len(),
        ConnectorTab::AppRegistrations => settings.host.oauth_apps.len(),
    };
    let bar = section_bar(
        "app-settings-connectors",
        "Connectors",
        Some(count),
        Some(tabs),
        None,
        primary,
    );

    let mut body = Vec::new();
    body.extend(connectors_banner(app, cx));
    match tab {
        ConnectorTab::Connections => {
            let now_ms = chrono::Utc::now().timestamp_millis();
            let connections = &settings.host.connections;
            let rows = connections
                .iter()
                .map(|connection| connection_row(app, connection, now_ms, window, cx))
                .collect();
            body.push(record_list(
                "app-settings-connections",
                ListHeader::untitled(connections.len(), None),
                rows,
                faint("No connections. Add one to let agents reach its issues and pull requests."),
            ));
        }
        ConnectorTab::Certificates => {
            let certs = &settings.host.trusted_certs;
            let rows = certs.iter().map(|cert| cert_row(app, cert, cx)).collect();
            body.push(record_list(
                "app-settings-certs",
                ListHeader::untitled(certs.len(), None),
                rows,
                faint("No pinned certificates. A connect flow asks before it pins one."),
            ));
        }
        ConnectorTab::AppRegistrations => {
            let apps = &settings.host.oauth_apps;
            let rows = apps.iter().map(|entry| oauth_row(entry, cx)).collect();
            body.push(note(
                &format!("Register an application at the provider with {OAUTH_REDIRECT} as its callback URL."),
                theme::text_muted(),
            ));
            body.push(record_list(
                "app-settings-oauth-apps",
                ListHeader::untitled(apps.len(), None),
                rows,
                faint("No registrations. Connections use the application this build ships, where there is one."),
            ));
        }
    }
    section_page("app-settings-connectors", bar, body)
}

/// The `row_confirm` key of a connection row while its label is edited in place.
pub(crate) fn connection_rename_key(id: kubiq_proto::ids::ConnectionId) -> String {
    format!("app-settings-connection-{id}-rename")
}

/// One connection: its label, its provider, account and instance, and what the host last said
/// about its token under the row. Disconnect asks in place, and Rename edits the label in place.
fn connection_row(
    app: &AppState,
    connection: &Connection,
    now_ms: i64,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let id = connection.id;
    let label = connection.label.clone();
    let status = app.workbench.settings.connection_status.get(&id);
    let pinned = connection
        .instance
        .as_deref()
        .and_then(origin)
        .is_some_and(|at| {
            app.workbench
                .settings
                .host
                .trusted_certs
                .iter()
                .any(|cert| cert.origin == at)
        });
    let connections = &app.workbench.settings.host.connections;
    // An Azure DevOps connection signed in through an Entra connection names it, or says it is gone.
    let via = (connection.auth == AuthKind::Entra).then(|| {
        connection.via.and_then(|via| {
            connections
                .iter()
                .find(|held| held.id == via && held.provider == ProviderId::Entra)
        })
    });
    let where_it_lives = match via {
        Some(Some(entra)) => format!("through {}", entra.label),
        Some(None) => "through a deleted Entra connection".to_string(),
        None => connection
            .instance
            .clone()
            .unwrap_or_else(|| "cloud".to_string()),
    };
    let dependants = connections
        .iter()
        .filter(|held| held.auth == AuthKind::Entra && held.via == Some(id))
        .count();
    let disconnect_question = match dependants {
        0 => "Disconnect? Its stored token is deleted.".to_string(),
        1 => "Disconnect? Its stored token is deleted. 1 Azure DevOps connection signs in \
              through it and stops working."
            .to_string(),
        many => format!(
            "Disconnect? Its stored token is deleted. {many} Azure DevOps connections sign in \
             through it and stop working."
        ),
    };
    let key = format!("app-settings-connection-{id}-disconnect");
    let rename_key = connection_rename_key(id);
    let pending = app.workbench.settings.row_confirm.as_deref();
    let actions = if pending == Some(rename_key.as_str()) {
        let value = app.account_rename_input.read(cx).value().trim().to_string();
        let reason = if value.is_empty() {
            "Type a name first"
        } else if value == label {
            "The name is unchanged"
        } else {
            ""
        };
        vec![
            text_field(
                ElementId::Name(format!("{rename_key}-field").into()),
                &app.account_rename_input,
                Width::Fixed(px(200.)),
                window,
                cx,
            )
            .into_any_element(),
            ghost_button(
                ElementId::Name(format!("{rename_key}-cancel").into()),
                None,
                "Cancel",
                cx.listener(|this, _, _, cx| this.keep_row(cx)),
            )
            .into_any_element(),
            primary_button_if(
                ElementId::Name(format!("{rename_key}-save").into()),
                None,
                "Save",
                reason.is_empty(),
                reason,
                cx.listener(move |this, _, _, cx| this.save_connection_rename(id, cx)),
            )
            .into_any_element(),
        ]
    } else if pending == Some(key.as_str()) {
        vec![inline_confirm(
            &key,
            &disconnect_question,
            "Disconnect",
            "Keep",
            true,
            cx.listener(move |this, _, _, cx| this.disconnect_connection(id, cx)),
            cx.listener(|this, _, _, cx| this.keep_row(cx)),
        )]
    } else {
        vec![
            row_verb(
                ElementId::Name(format!("app-settings-connection-{id}-check").into()),
                "Test",
                true,
                "",
                cx.listener(move |this, _, _, cx| this.check_connection(id, cx)),
            ),
            row_action(
                ElementId::Name(format!("app-settings-connection-{id}-rename").into()),
                RowAction::Rename,
                cx.listener(move |this, _, window, cx| {
                    this.start_connection_rename(id, label.clone(), window, cx)
                }),
            )
            .tip("Rename")
            .into_any_element(),
            row_action(
                ElementId::Name(format!("app-settings-connection-{id}-disconnect").into()),
                RowAction::Delete,
                cx.listener(move |this, _, _, cx| this.ask_row_delete(key.clone(), cx)),
            )
            .tip("Disconnect")
            .into_any_element(),
        ]
    };
    list_row_with(
        ElementId::Name(format!("app-settings-connection-{id}").into()),
        &connection.label,
        &format!(
            "{} \u{b7} {} \u{b7} {where_it_lives}",
            connection.provider.label(),
            connection.account
        ),
        if pinned {
            vec![type_tag("Pinned")]
        } else {
            Vec::new()
        },
        actions,
        if via == Some(None) {
            Some(status_line(
                Status::Error,
                "Its Entra connection was deleted. Connect this one again.",
            ))
        } else {
            status.map(|status| {
                status_line(login_status_kind(status), &describe_status(status, now_ms))
            })
        },
    )
}

/// One pinned certificate: its origin, issuer, expiry, fingerprint and how many connections live
/// there. Forget asks in place.
fn cert_row(app: &AppState, cert: &TrustedCert, cx: &mut Context<AppState>) -> AnyElement {
    let uses = certificate_uses(app, &cert.origin);
    let short: String = fingerprint(&cert.sha256).chars().take(23).collect();
    let origin = cert.origin.clone();
    let key = format!("app-settings-cert-{origin}-forget");
    let actions = if app.workbench.settings.row_confirm.as_deref() == Some(key.as_str()) {
        vec![inline_confirm(
            &key,
            &format!(
                "Forget this certificate? {uses} connection{} stop trusting it.",
                if uses == 1 { "" } else { "s" }
            ),
            "Forget",
            "Keep",
            true,
            cx.listener(move |this, _, _, cx| this.forget_certificate(origin.clone(), cx)),
            cx.listener(|this, _, _, cx| this.keep_row(cx)),
        )]
    } else {
        // No drill-in: the one verb is a labelled "Forget", confirmed in place.
        vec![row_verb(
            ElementId::Name(format!("app-settings-cert-{}-forget", cert.origin).into()),
            "Forget",
            true,
            "",
            cx.listener(move |this, _, _, cx| this.ask_row_delete(key.clone(), cx)),
        )]
    };
    let expired = cert.not_after < chrono::Utc::now().timestamp();
    list_row_with(
        ElementId::Name(format!("app-settings-cert-{}", cert.origin).into()),
        &cert.origin,
        &format!(
            "{} \u{b7} until {} \u{b7} {short} \u{b7} {uses} connection{}",
            cert.issuer,
            on_day(cert.not_after),
            if uses == 1 { "" } else { "s" }
        ),
        Vec::new(),
        actions,
        expired.then(|| {
            status_line(
                Status::Warning,
                &format!("Expired on {}.", on_day(cert.not_after)),
            )
        }),
    )
}

/// One app registration: its name, provider, origin and client id, whether a secret is set, and
/// Edit. Delete is on its page.
fn oauth_row(entry: &OauthApp, cx: &mut Context<AppState>) -> AnyElement {
    let where_it_is = entry.origin.clone().unwrap_or_else(|| "cloud".to_string());
    let id = entry.id;
    let (chip, colour) = if entry.has_secret {
        ("Secret set", theme::success())
    } else {
        ("No secret", theme::text_faint())
    };
    list_row(
        ElementId::Name(format!("app-settings-oauth-{id}").into()),
        &entry.name,
        &format!(
            "{} \u{b7} {where_it_is} \u{b7} {}",
            entry.provider.label(),
            entry.client_id
        ),
        vec![state_chip(chip, colour, 1.0).into_any_element()],
        vec![
            row_action(
                ElementId::Name(format!("app-settings-oauth-{id}-edit").into()),
                RowAction::Edit,
                cx.listener(move |this, _, window, cx| {
                    this.open_app_registration(Some(id), window, cx)
                }),
            )
            .into_any_element(),
        ],
    )
}

/// The app-registration page: name it, say which provider and where, and give it the id the
/// provider issued. Delete, Cancel and Save in the footer.
fn app_form_detail(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    let Some(form) = app.workbench.settings.app_form.clone() else {
        return div().into_any_element();
    };
    let prefix = "app-settings-app-form";
    let view = cx.entity();
    let name = app.login_account_input.read(cx).value().trim().to_string();
    let identified = !app
        .connect_client_id_input
        .read(cx)
        .value()
        .trim()
        .is_empty();
    let ready = !name.is_empty() && identified;
    let crumb = if name.is_empty() || form.id.is_none() {
        "New registration".to_string()
    } else {
        name
    };
    let detail = &app.workbench.settings.detail;

    let confirm = detail.confirm_back.then(|| {
        discard_confirm(
            prefix,
            cx.listener(|this, _, window, cx| this.close_app_form(window, cx)),
            cx.listener(|this, _, _, cx| this.detail_keep(cx)),
        )
    });
    let banner = detail_banners([confirm, connectors_banner(app, cx)]);
    let delete = form.id.map(|_| {
        delete_control(
            prefix,
            "this registration and its secret",
            detail.confirm_delete,
            cx.listener(|this, _, _, cx| this.detail_ask_delete(cx)),
            cx.listener(|this, _, window, cx| this.delete_app_registration(window, cx)),
            cx.listener(|this, _, _, cx| this.detail_keep(cx)),
        )
    });
    let footer = detail_footer(
        prefix,
        ready,
        "Name and client id are required.",
        delete,
        cx.listener(|this, _, window, cx| this.close_app_form(window, cx)),
        cx.listener(|this, _, window, cx| this.save_app_form(window, cx)),
    );

    let providers: Vec<&str> = ProviderId::all()
        .iter()
        .map(|provider| provider.label())
        .collect();
    let picked = ProviderId::all()
        .iter()
        .position(|provider| *provider == form.provider)
        .unwrap_or(0);
    let picker = Picker::new("app-settings-app-form-provider", form.provider.label())
        .above_modal()
        .items(providers)
        .selected(picked)
        .open(form.open)
        .on_toggle(crate::ui::handler(&view, |this, _, cx| {
            this.toggle_app_provider_picker(cx)
        }))
        .on_pick({
            let view = view.clone();
            move |index, window, cx| {
                let provider = ProviderId::all()[index];
                view.update(cx, |this, cx| this.pick_app_provider(provider, window, cx));
            }
        })
        .on_dismiss(crate::ui::handler(&view, |this, _, cx| {
            this.toggle_app_provider_picker(cx)
        }))
        .into_any_element();
    let field = |key: &str, input: &gpui::Entity<gpui_component::input::InputState>| {
        text_field(format!("{prefix}-{key}"), input, Width::Fill, window, cx).into_any_element()
    };
    let body = vec![
        form_group(
            "Registration",
            vec![
                labelled(
                    "Name",
                    "What to call this registration, such as \"team ci\" or \"personal\".",
                    field("name", &app.login_account_input),
                ),
                labelled(
                    "Provider",
                    "The service the application is registered at.",
                    picker,
                ),
                labelled(
                    "URL",
                    "The base URL the application is registered at. Change it for a \
                     self-managed install.",
                    field("url", &app.connect_instance_input),
                ),
                labelled(
                    "Client id",
                    "The id the provider issued for the application.",
                    field("client-id", &app.connect_client_id_input),
                ),
                labelled(
                    "Client secret",
                    "Only for a confidential application. Kept in this machine's credential \
                     store and never shown again.",
                    field("secret", &app.connect_secret_input),
                ),
            ],
        ),
        form_group(
            "Callback",
            vec![labelled(
                "Callback URL",
                "Register this at the provider exactly as it reads. A browser flow fails \
                 without it.",
                copyable("app-settings-app-form-redirect", OAUTH_REDIRECT, cx),
            )],
        ),
    ];

    detail_page(
        prefix,
        &["Connectors", "App registrations", &crumb],
        move |_, window, cx| {
            view.update(cx, |this, cx| {
                let values = this.app_form_values(cx);
                if this.detail_may_leave(values, cx) {
                    this.close_app_form(window, cx);
                }
            })
        },
        banner,
        body,
        footer,
    )
}

/// The connect flow, as a drill-in page of the Connections tab: pick a provider and a flow, then
/// follow it. Back cancels the flow, which stored nothing if it did not finish.
///
/// A certificate the flow stopped on replaces the page until it is answered.
fn connect_detail(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    let Some(connect) = app.workbench.settings.connect.clone() else {
        return div().into_any_element();
    };
    if app.workbench.settings.cert.is_some() {
        return certificate_detail(app, cx);
    }
    let prefix = "app-settings-connect";
    let view = cx.entity();
    // Only the picker step holds a draft (`AppState::connect_values`), so only it can raise this.
    let confirm = app.workbench.settings.detail.confirm_back.then(|| {
        discard_confirm(
            prefix,
            cx.listener(|this, _, window, cx| this.cancel_connect(window, cx)),
            cx.listener(|this, _, _, cx| this.detail_keep(cx)),
        )
    });
    let cancel = |id: &'static str, cx: &mut Context<AppState>| {
        page_footer(vec![
            ghost_button(
                id,
                Some(IconName::Close),
                "Cancel",
                cx.listener(|this, _, window, cx| this.cancel_connect(window, cx)),
            )
            .into_any_element(),
        ])
    };

    let (crumb, body, footer): (&str, Vec<AnyElement>, AnyElement) = match &connect.step {
        ConnectStep::Choosing { provider, auth } => (
            "Connect",
            vec![choosing_connector(
                app, *provider, *auth, &connect, window, cx,
            )],
            connect_footer(
                app,
                provider.is_some()
                    && auth.is_some()
                    && (*auth != Some(AuthKind::Entra) || connect.via.is_some()),
                cx,
            ),
        ),
        ConnectStep::Starting | ConnectStep::Opening => (
            "Connecting",
            vec![
                loading(
                    "app-settings-connect-starting",
                    Some(&format!(
                        "Starting a {} connection\u{2026}",
                        connect.provider.label()
                    )),
                )
                .into_any_element(),
            ],
            cancel("app-settings-connect-cancel-starting", cx),
        ),
        ConnectStep::DeviceCode {
            user_code,
            verification_url,
            expires_in,
        } => (
            "Enter this code",
            vec![device_code(user_code, verification_url, *expires_in, cx)],
            cancel("app-settings-connect-cancel-device", cx),
        ),
        ConnectStep::AwaitingCallback { port, url } => (
            "Waiting for the browser",
            vec![
                note(
                    &format!(
                        "Finish the sign-in in your browser. Kubiq listens on port {port} for \
                         the answer. Open the link if the browser did not open."
                    ),
                    theme::text_muted(),
                ),
                login_link_row(0, url.clone(), cx),
                redirect_paste(
                    app,
                    "app-settings-connect-redirect",
                    window,
                    cx,
                    AppState::submit_connect_redirect,
                ),
            ],
            cancel("app-settings-connect-cancel-callback", cx),
        ),
        ConnectStep::Exchanging => (
            "Connecting",
            vec![
                loading(
                    "app-settings-connect-exchanging",
                    Some("Finishing sign-in\u{2026}"),
                )
                .into_any_element(),
            ],
            cancel("app-settings-connect-cancel-exchanging", cx),
        ),
        ConnectStep::NeedSecret { prompt } => {
            let typed = !app.connect_secret_input.read(cx).value().trim().is_empty();
            (
                "Paste a token",
                vec![labelled(
                    "Token",
                    prompt,
                    text_field(
                        "app-settings-connect-secret",
                        &app.connect_secret_input,
                        Width::Fill,
                        window,
                        cx,
                    )
                    .into_any_element(),
                )],
                page_footer(vec![
                    ghost_button(
                        "app-settings-connect-cancel-secret",
                        Some(IconName::Close),
                        "Cancel",
                        cx.listener(|this, _, window, cx| this.cancel_connect(window, cx)),
                    )
                    .into_any_element(),
                    primary_button_if(
                        "app-settings-connect-submit-secret",
                        None,
                        "Continue",
                        typed,
                        "Paste the token first.",
                        cx.listener(|this, _, window, cx| this.submit_connect_secret(window, cx)),
                    )
                    .into_any_element(),
                ]),
            )
        }
        ConnectStep::AwaitingCertificate => (
            "Waiting on a certificate",
            vec![
                loading(
                    "app-settings-connect-cert",
                    Some("Waiting on the server's certificate\u{2026}"),
                )
                .into_any_element(),
            ],
            cancel("app-settings-connect-cancel-cert", cx),
        ),
        ConnectStep::Failed { error } => (
            "Not connected",
            vec![status_line(Status::Error, &connect_error_note(error))],
            page_footer(vec![
                ghost_button(
                    "app-settings-connect-close",
                    None,
                    "Close",
                    cx.listener(|this, _, window, cx| this.cancel_connect(window, cx)),
                )
                .into_any_element(),
                // Back to the picker with the fields as they were left.
                primary_button(
                    "app-settings-connect-retry",
                    None,
                    "Try again",
                    cx.listener(|this, _, _, cx| this.retry_connect(cx)),
                )
                .into_any_element(),
            ]),
        ),
    };

    detail_page(
        prefix,
        &["Connectors", crumb],
        move |_, window, cx| view.update(cx, |this, cx| this.connect_back(window, cx)),
        detail_banners([confirm, connectors_banner(app, cx)]),
        body,
        footer,
    )
}

/// The Connectors section's refusal banner: over the tabs, and over each of its drill-in pages, so
/// a refusal that lands while one is open is seen there.
fn connectors_banner(app: &AppState, cx: &mut Context<AppState>) -> Option<AnyElement> {
    section_banner(
        app,
        "app-settings-connectors-banner",
        SettingsSection(ids::CONNECTORS),
        cx,
    )
}

/// Step one: which provider, which application, which flow, and the name.
///
/// Where the identity lives is the application's fact: picking a registration sets the instance
/// and the client id together. A typed base URL is still offered, because a pasted token needs no
/// application and a self-hosted install must stay reachable without one.
fn choosing_connector(
    app: &AppState,
    chosen: Option<ProviderId>,
    auth: Option<AuthKind>,
    connect: &ConnectState,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let picked_app = connect.app;
    let app_open = connect.app_open;
    // Another connection signs in: no application and no instance to ask for.
    let through_entra = auth == Some(AuthKind::Entra);
    let typed = app.connect_instance_input.read(cx).value().to_string();
    let registration = match picked_app {
        ConnectApp::Registration(id) => app
            .workbench
            .settings
            .host
            .oauth_apps
            .iter()
            .find(|held| held.id == id),
        _ => None,
    };
    let self_hosted = match picked_app {
        ConnectApp::Bundled => false,
        ConnectApp::Registration(_) => registration.is_some_and(|held| held.origin.is_some()),
        ConnectApp::Instance => !typed.trim().is_empty(),
    };
    let application =
        chosen.map(|provider| application_picker(app, provider, picked_app, app_open, cx));

    let providers: Vec<AnyElement> = ProviderId::all()
        .iter()
        .copied()
        .map(|provider| {
            choice_pill(
                ElementId::Name(format!("app-settings-connect-provider-{provider:?}").into()),
                provider.label(),
                chosen == Some(provider),
                cx.listener(move |this, _, _, cx| this.pick_connect_provider(provider, cx)),
            )
            .into_any_element()
        })
        .collect();

    let mut rows = vec![labelled(
        "Provider",
        "The service this identity is at. The token is kept in this machine's credential store.",
        pill_row(providers).into_any_element(),
    )];

    if let Some(provider) = chosen {
        if !through_entra {
            rows.extend(application);
        }

        // A tenant is asked for whichever application signs in: it is not an install.
        let tenanted = provider.instance_need() == InstanceNeed::Tenant;
        if !through_entra
            && (picked_app == ConnectApp::Instance || tenanted)
            && provider.instance_need() != InstanceNeed::Never
        {
            let about = match provider.instance_need() {
                InstanceNeed::Required => {
                    "The base URL of the install. This provider has no \
                                           hosted service."
                }
                InstanceNeed::Tenant => {
                    "The tenant: a tenant id or a domain, or common. Empty is organizations."
                }
                _ => "The base URL of a self-managed install. Empty is the provider's own cloud.",
            };
            rows.push(labelled(
                "Instance",
                about,
                text_field(
                    "app-settings-connect-instance",
                    &app.connect_instance_input,
                    Width::Fill,
                    window,
                    cx,
                )
                .into_any_element(),
            ));
        }

        // Read off the provider table: a provider with no flow at this location offers none.
        let flows = provider.flows(self_hosted);
        let pills: Vec<AnyElement> = flows
            .iter()
            .copied()
            .map(|kind| {
                choice_pill(
                    ElementId::Name(format!("app-settings-connect-auth-{kind:?}").into()),
                    auth_label(kind),
                    auth == Some(kind),
                    cx.listener(move |this, _, _, cx| this.pick_connect_auth(kind, cx)),
                )
                .into_any_element()
            })
            .collect();
        rows.push(labelled(
            "How",
            if flows.is_empty() {
                "No flow works here. Check the instance URL."
            } else {
                "A pasted token needs no registered application. A browser flow does."
            },
            pill_row(pills).into_any_element(),
        ));

        if through_entra {
            rows.push(entra_picker(app, connect.via, connect.via_open, cx));
        }

        if let Some(kind) = auth
            && provider.needs_client_id(kind, self_hosted)
            && picked_app == ConnectApp::Instance
        {
            if app.workbench.settings.host.oauth_apps.is_empty() {
                rows.push(
                    div()
                        .flex()
                        .flex_col()
                        .items_start()
                        .gap_2()
                        .child(status_line(
                            Status::Warning,
                            "A browser flow on a self-managed install needs an application \
                             registered there. Register one, or paste a token.",
                        ))
                        .child(ghost_button(
                            "app-settings-connect-register",
                            Some(IconName::Plus),
                            "Add app registration",
                            cx.listener(|this, _, window, cx| {
                                this.open_app_registration(None, window, cx)
                            }),
                        ))
                        .into_any_element(),
                );
            }
            rows.push(labelled(
                "Application id",
                "The id of an application registered on that install. Its administrator has it.",
                text_field(
                    "app-settings-connect-client-id",
                    &app.connect_client_id_input,
                    Width::Fill,
                    window,
                    cx,
                )
                .into_any_element(),
            ));
        }
    }

    rows.push(labelled(
        "Name",
        "What to call this identity, such as \"work\" or \"personal\".",
        text_field(
            "app-settings-connect-name",
            &app.login_account_input,
            Width::Fill,
            window,
            cx,
        )
        .into_any_element(),
    ));
    form_group("Connection", rows)
}

/// Step one's footer: Cancel and Connect, which waits for a provider, a flow and a name.
fn connect_footer(app: &AppState, picked: bool, cx: &mut Context<AppState>) -> AnyElement {
    let named = !app.login_account_input.read(cx).value().trim().is_empty();
    page_footer(vec![
        ghost_button(
            "app-settings-connect-cancel",
            Some(IconName::Close),
            "Cancel",
            cx.listener(|this, _, window, cx| this.cancel_connect(window, cx)),
        )
        .into_any_element(),
        primary_button_if(
            "app-settings-connect-start",
            None,
            "Connect",
            picked && named,
            "Pick a provider and a flow, and name the connection.",
            cx.listener(|this, _, _, cx| this.start_connect(cx)),
        )
        .into_any_element(),
    ])
}

/// The certificate a connect flow stopped on, to read rather than click through. Every field is
/// public. Back declines: the flow stays stopped.
fn certificate_detail(app: &AppState, cx: &mut Context<AppState>) -> AnyElement {
    let Some(prompt) = app.workbench.settings.cert.clone() else {
        return div().into_any_element();
    };
    let view = cx.entity();
    let cert = prompt.cert.clone();
    let copy = fingerprint(&cert.sha256);
    let reason = match cert.reason {
        CertReason::UnknownIssuer if cert.self_signed => {
            "The certificate signs for itself. Nothing vouches for it but the server."
        }
        CertReason::UnknownIssuer => "Nothing this machine trusts vouches for the certificate.",
        CertReason::HostnameMismatch => {
            "The certificate is for a different name than the one being connected to."
        }
        CertReason::Expired => "The certificate has expired.",
        CertReason::NotYetValid => "The certificate is not valid yet.",
    };
    let detail = |label: &str, value: String| {
        div()
            .flex()
            .gap_2()
            .child(
                div()
                    .w(px(120.))
                    .flex_none()
                    .text_size(theme::font(Family::Chrome, Role::Meta))
                    .text_color(theme::text_faint())
                    .child(SharedString::from(label.to_string())),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .text_size(theme::font(Family::Chrome, Role::Meta))
                    .text_color(theme::text())
                    .child(SharedString::from(value)),
            )
            .into_any_element()
    };
    let body = vec![
        status_line(Status::Warning, reason),
        note(
            &format!(
                "It belongs to {}. Every connection to this server shares the answer.",
                prompt.origin
            ),
            theme::text_muted(),
        ),
        form_group(
            "Certificate",
            vec![
                detail("Subject", cert.subject.clone()),
                detail(
                    "Alternative names",
                    if cert.sans.is_empty() {
                        "none".to_string()
                    } else {
                        cert.sans.join(", ")
                    },
                ),
                detail("Issuer", cert.issuer.clone()),
                detail("Valid from", on_day(cert.not_before)),
                detail("Valid to", on_day(cert.not_after)),
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        slab(theme::warning())
                            .flex_1()
                            .min_w(px(0.))
                            .px_2()
                            .py_2()
                            .child(
                                mono(copy.clone(), theme::text())
                                    .text_size(theme::font(Family::Chrome, Role::Meta)),
                            ),
                    )
                    .child(icon_button(
                        "app-settings-cert-copy",
                        IconName::Copy,
                        "Copy fingerprint",
                        false,
                        cx.listener(move |_, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                        }),
                    ))
                    .into_any_element(),
            ],
        ),
    ];
    detail_page(
        "app-settings-cert",
        &["Connectors", "Check this certificate"],
        move |_, _, cx| view.update(cx, |this, cx| this.cancel_certificate(cx)),
        connectors_banner(app, cx),
        body,
        page_footer(vec![
            ghost_button(
                "app-settings-cert-cancel",
                Some(IconName::Close),
                "Cancel",
                cx.listener(|this, _, _, cx| this.cancel_certificate(cx)),
            )
            .into_any_element(),
            primary_button(
                "app-settings-cert-trust",
                None,
                "Trust this certificate",
                cx.listener(|this, _, _, cx| this.trust_certificate(cx)),
            )
            .into_any_element(),
        ]),
    )
}
