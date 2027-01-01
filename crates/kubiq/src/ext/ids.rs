//! Every container and item id the base declares, as a `const` `SlotId` (`D178`).
//!
//! A string-literal container or item id anywhere else in base code is a lint violation —
//! `just slots-check` finds it, wired into `verify` beside the icon recipes. A second edition has
//! no equivalent module: it registers by string literal and gets `D177`'s boot assertion in place
//! of the compile error a base rename produces here.
//!
//! Two naming conventions, and they mean different things. A **container** and its **groups** are
//! base-owned paths with slashes (`settings/app`, `settings/app/interface`); an **item** carries
//! its owner first, dotted (`kubiq.settings.editor`), so a second edition's own items read as its
//! own at a glance.

use super::SlotId;

// ── The settings containers (`D180`) ────────────────────────────────

/// The application settings overlay.
pub const SETTINGS_APP: SlotId = SlotId::new("settings/app");
/// The project settings dialog — the live one and the sink's fixture are one container.
pub const SETTINGS_PROJECT: SlotId = SlotId::new("settings/project");

// ── The application overlay's groups, in drawn order ────────────────
//
// No separator is drawn between them today: they exist because ordering is by declared group and
// never by integer (`D177`), and they are where a contributed section lands. They name the
// clusters the nav already reads as.

/// Appearance, Size, File explorer, Editor, Search.
pub const SETTINGS_APP_INTERFACE: SlotId = SlotId::new("settings/app/interface");
/// Harnesses, Agent definitions, Isolation, Policies, Assistance.
pub const SETTINGS_APP_AGENTS: SlotId = SlotId::new("settings/app/agents");
/// Connectors, Remote.
pub const SETTINGS_APP_CONNECTIVITY: SlotId = SlotId::new("settings/app/connectivity");
/// Tools, Command line, and Shell integration on Windows.
pub const SETTINGS_APP_SYSTEM: SlotId = SlotId::new("settings/app/system");

// ── The project dialog's groups, in drawn order ─────────────────────

/// General, Tools, Agent definitions, Tasks, Remote — what the project *is* and what runs in it.
pub const SETTINGS_PROJECT_CORE: SlotId = SlotId::new("settings/project/core");
/// Knowledge base, Documentation, Integrations — what the project is wired to.
pub const SETTINGS_PROJECT_CONTENT: SlotId = SlotId::new("settings/project/content");

// ── The application overlay's own sections ──────────────────────────

pub const APPEARANCE: SlotId = SlotId::new("kubiq.settings.appearance");
pub const SIZE: SlotId = SlotId::new("kubiq.settings.size");
pub const FILE_EXPLORER: SlotId = SlotId::new("kubiq.settings.file-explorer");
pub const EDITOR: SlotId = SlotId::new("kubiq.settings.editor");
pub const SEARCH: SlotId = SlotId::new("kubiq.settings.search");
pub const DATABASES: SlotId = SlotId::new("kubiq.settings.databases");
pub const HARNESSES: SlotId = SlotId::new("kubiq.settings.harnesses");
pub const AGENT_DEFINITIONS: SlotId = SlotId::new("kubiq.settings.agent-definitions");
/// The definition of the Kubiq agent, as a page of its own (`D345`).
pub const KUBIQ_AGENT: SlotId = SlotId::new("kubiq.settings.kubiq-agent");
pub const SKILLS: SlotId = SlotId::new("kubiq.settings.skills");
pub const MCP_SERVERS: SlotId = SlotId::new("kubiq.settings.mcp-servers");
pub const ISOLATION: SlotId = SlotId::new("kubiq.settings.isolation");
pub const POLICIES: SlotId = SlotId::new("kubiq.settings.policies");
pub const ASSIST: SlotId = SlotId::new("kubiq.settings.assist");
pub const CONNECTORS: SlotId = SlotId::new("kubiq.settings.connectors");
/// Remote: what used to be Hosts, SSH profiles and Drones, as three tabs (`ext::remote`).
pub const REMOTE: SlotId = SlotId::new("kubiq.settings.remote");
/// The live HTTP publishes, grouped by project.
pub const PUBLISHES: SlotId = SlotId::new("kubiq.settings.publishes");
pub const TOOLS: SlotId = SlotId::new("kubiq.settings.tools");
/// Where a feedback report goes: the compiled default and the user's override of it.
pub const FEEDBACK: SlotId = SlotId::new("kubiq.settings.feedback");
/// Kubiq updating itself: version, channel, check and install.
pub const UPDATES: SlotId = SlotId::new("kubiq.settings.updates");
pub const COMMAND_LINE: SlotId = SlotId::new("kubiq.settings.command-line");
/// Registered on Windows only — the one platform whose context menu Kubiq knows how to join.
pub const SHELL_INTEGRATION: SlotId = SlotId::new("kubiq.settings.shell-integration");
/// The two switches every `Tier` asks: experimental features and dev furniture.
pub const EXPERIMENTAL: SlotId = SlotId::new("kubiq.settings.experimental");

// ── The project dialog's own sections ───────────────────────────────

pub const PROJECT_GENERAL: SlotId = SlotId::new("kubiq.project.general");
pub const PROJECT_TOOLS: SlotId = SlotId::new("kubiq.project.tools");
pub const PROJECT_AGENT_DEFINITIONS: SlotId = SlotId::new("kubiq.project.agent-definitions");
pub const PROJECT_SKILLS: SlotId = SlotId::new("kubiq.project.skills");
pub const PROJECT_MCP_SERVERS: SlotId = SlotId::new("kubiq.project.mcp-servers");
pub const PROJECT_TASKS: SlotId = SlotId::new("kubiq.project.tasks");
pub const PROJECT_REMOTE: SlotId = SlotId::new("kubiq.project.remote");
pub const PROJECT_KB: SlotId = SlotId::new("kubiq.project.kb");
pub const PROJECT_DB: SlotId = SlotId::new("kubiq.project.db");
pub const PROJECT_STORAGE: SlotId = SlotId::new("kubiq.project.storage");
pub const PROJECT_API: SlotId = SlotId::new("kubiq.project.api");
pub const PROJECT_DOCUMENTATION: SlotId = SlotId::new("kubiq.project.documentation");
pub const PROJECT_INTEGRATIONS: SlotId = SlotId::new("kubiq.project.integrations");
/// The project providers of a project: the list, and the page of each one. Registered from
/// `ui::providers`.
pub const PROJECT_PROVIDERS: SlotId = SlotId::new("kubiq.project.providers");
/// How the project works with the items of its providers, and whether copies are kept in step.
pub const PROJECT_WAYS: SlotId = SlotId::new("kubiq.project.ways");

/// The internal browser's application page: default search engine, common profile.
pub const BROWSER_APP: SlotId = SlotId::new("kubiq.app.browser");

/// The internal browser's project page: history, private profile.
pub const PROJECT_BROWSER: SlotId = SlotId::new("kubiq.project.browser");

// ── The rail container (`D184`) ─────────────────────────────────────

/// The activity rail. One container; its groups are the two headings the rail draws.
pub const RAIL: SlotId = SlotId::new("rail");

/// What the window is, rather than what one project is: Control, All Teams, Sink.
pub const RAIL_APP: SlotId = SlotId::new("rail/app");
/// The views onto the one project the window is pointed at.
pub const RAIL_PROJECT: SlotId = SlotId::new("rail/project");

// ── The rail's own modes ────────────────────────────────────────────
//
// The item id is what a saved layout is keyed by on disk (`D184`), so renaming one here renames
// the key and needs an alias beside it in `state::prefs` — the same trade `D178` already takes.

pub const RAIL_CONTROL: SlotId = SlotId::new("kubiq.rail.control");
pub const RAIL_EXPLORER: SlotId = SlotId::new("kubiq.rail.explorer");
pub const RAIL_IDE: SlotId = SlotId::new("kubiq.rail.ide");
pub const RAIL_GIT: SlotId = SlotId::new("kubiq.rail.git");
pub const RAIL_AGENTS: SlotId = SlotId::new("kubiq.rail.agents");
pub const RAIL_TEAMS: SlotId = SlotId::new("kubiq.rail.teams");
pub const RAIL_TEAMS_ALL: SlotId = SlotId::new("kubiq.rail.teams-all");
pub const RAIL_AGENTS_ALL: SlotId = SlotId::new("kubiq.rail.agents-all");
pub const RAIL_KB: SlotId = SlotId::new("kubiq.rail.kb");
pub const RAIL_DB: SlotId = SlotId::new("kubiq.rail.db");
pub const RAIL_STORAGE: SlotId = SlotId::new("kubiq.rail.storage");
pub const RAIL_API: SlotId = SlotId::new("kubiq.rail.api");
pub const RAIL_TASKS: SlotId = SlotId::new("kubiq.rail.tasks");
pub const RAIL_SPACES: SlotId = SlotId::new("kubiq.rail.spaces");
pub const RAIL_SINK: SlotId = SlotId::new("kubiq.rail.sink");

// ── The bar-menu container (`T-267`) ────────────────────────────────

/// The top bar's menus. One container; its groups are the menus themselves, because a menu's own
/// rows are one flat column with nothing to order them against.
pub const MENU: SlotId = SlotId::new("menu");

/// The titlebar's new-project chevron, beside the `+` next to the project picker.
pub const MENU_NEW_PROJECT: SlotId = SlotId::new("menu/new-project");
/// The new-pane chevron, in the titlebar and on the terminal region's tab bar.
pub const MENU_NEW_PANE: SlotId = SlotId::new("menu/new-pane");
/// The titlebar's overflow chevron.
pub const MENU_OVERFLOW: SlotId = SlotId::new("menu/overflow");
/// The titlebar's remote-host chevron, beside the connect button.
pub const MENU_REMOTE: SlotId = SlotId::new("menu/remote");
/// The chevron beside New agent: the agent panes a tab's `Hide` took off the screen.
pub const MENU_HIDDEN_AGENTS: SlotId = SlotId::new("menu/hidden-agents");

// ── The base's own blocks, one per menu ─────────────────────────────

pub const MENU_NEW_PROJECT_BASE: SlotId = SlotId::new("kubiq.menu.new-project");
pub const MENU_NEW_PANE_BASE: SlotId = SlotId::new("kubiq.menu.new-pane");
pub const MENU_OVERFLOW_BASE: SlotId = SlotId::new("kubiq.menu.overflow");
pub const MENU_REMOTE_BASE: SlotId = SlotId::new("kubiq.menu.remote");
pub const MENU_HIDDEN_AGENTS_BASE: SlotId = SlotId::new("kubiq.menu.hidden-agents");

// ── The runner-kind container ───────────────────────────────────────

/// The kinds of runner a discovered tool can come from — one group, since a kind has nothing to
/// be ordered against.
pub const RUNNER_KIND: SlotId = SlotId::new("runner-kind");

pub const RUNNER_MAKE: SlotId = SlotId::new("kubiq.runner.make");
pub const RUNNER_JUST: SlotId = SlotId::new("kubiq.runner.just");
pub const RUNNER_MISE: SlotId = SlotId::new("kubiq.runner.mise");

// ── The origin-carrier container ────────────────────────────────────

/// The carriers a drone-served project can be reached through besides the base's own SSH — one
/// group, and empty in the base. See `ext::origin`.
pub const ORIGIN_CARRIER: SlotId = SlotId::new("origin-carrier");

// ── The viewer container (`D204`) ───────────────────────────────────

/// The IDE editor's contributed viewers — one group, since a viewer is ordered by registration
/// alone. The base registers one, Archify's (`ARCHIFY_VIEWER`); its other viewers are
/// `ViewerKind`'s built-in variants.
pub const VIEWER: SlotId = SlotId::new("viewer");
/// The Archify diagram viewer (`ui::archify::viewer`): what a tab's `ViewerKind::Contributed`
/// names.
pub const ARCHIFY_VIEWER: SlotId = SlotId::new("viewer.archify");
/// The notebook viewer (`ui::notebook`): a `.ipynb` drawn from the host's document, not the tab's
/// buffer.
pub const NOTEBOOK_VIEWER: SlotId = SlotId::new("viewer.notebook");
/// The runbook viewer (`ui::runbook`): `*.runbook.md`, claimed over the Markdown view.
pub const RUNBOOK_VIEWER: SlotId = SlotId::new("viewer.runbook");
/// The plan document viewer (`ui::db::plan_doc`): `*.pgplan.md`, claimed over the Markdown view.
pub const PGPLAN_VIEWER: SlotId = SlotId::new("viewer.pgplan");
/// The form over the manifest of a space (`ui::spaces::manifest`): a file named `space.toml`.
pub const SPACE_MANIFEST_VIEWER: SlotId = SlotId::new("viewer.space-manifest");

// ── The facet container (`inbox-unified-explorer` §4) ───────────────

/// The facets of an item tab — one group, ordered by registration: the first facet that claims a
/// node is its default subtab.
pub const FACET: SlotId = SlotId::new("facet");
/// The `Content` facet: a file or a document drawn by its viewer (`ext::viewer`).
pub const FACET_CONTENT: SlotId = SlotId::new("kubiq.content");
/// The `Query` facet: a query file's editor, connection picker, Run and results (`ui::db::sql`).
pub const FACET_QUERY: SlotId = SlotId::new("kubiq.query");
/// The Archify "Diagrams" section of the app settings (`ui::archify::settings`).
pub const ARCHIFY_SETTINGS: SlotId = SlotId::new("kubiq.app.archify");
/// The "Cells" section of the app settings: notebooks and runbooks (`ui::cells::settings`).
pub const CELLS_SETTINGS: SlotId = SlotId::new("kubiq.app.cells");
/// The "Execution" section of the app settings: execution model instances and channel defaults
/// (`ui::exec`).
pub const EXECUTION: SlotId = SlotId::new("kubiq.app.execution");
/// The "Spaces" sections of the app settings and of the project settings (`ui::spaces::settings`).
pub const SPACES_APP: SlotId = SlotId::new("kubiq.app.spaces");
pub const PROJECT_SPACES: SlotId = SlotId::new("kubiq.project.spaces");

// ── The kitchen sink's own demo registrations (`X11`, invariant 9, M4) ──────
//
// Not a conversion of anything that used to be a closed enum's variant — the first item on either
// container that arrived as a genuine contribution, registered exactly the way a second edition
// would register its own, through `ext::settings::register`/`ext::rail::register`, with nothing
// in either container's own module touched to add it. See `crate::ui::sink::ext_demo`.

/// The demo settings section, in the application overlay.
pub const EXT_DEMO_SETTINGS: SlotId = SlotId::new("kubiq.settings.ext-demo");
/// The demo rail mode, gated by `Availability::When` reading the switch the section above draws.
pub const EXT_DEMO_RAIL: SlotId = SlotId::new("kubiq.rail.ext-demo");
/// The demo extension panel (`ext::panel`), in the bottom dock: a panel whose home is not the
/// centre.
pub const EXT_DEMO_PANEL: SlotId = SlotId::new("kubiq.ext-demo-panel");
/// The demo receiver (`ext::message`): the extension id the demo's `Message::Ext` carries. No
/// host handler serves it, so the host answers with a refusal, and this receiver takes it.
pub const EXT_DEMO_RECEIVER: SlotId = SlotId::new("kubiq.ext-demo");

// ── The drone-mode-kind container ───────────────────────────────────

/// The kinds of drone mode an edition adds to the base's `http` one — one group, since a kind has
/// nothing to be ordered against.
pub const DRONE_KIND: SlotId = SlotId::new("drone-kind");

// ── The remote-block container (`ext::remote`) ──────────────────────

/// The blocks the application settings' Remote section draws. One container; its groups are the
/// section's three tabs, in strip order.
pub const REMOTE_BLOCK: SlotId = SlotId::new("remote-block");
/// Remotes: every connection this machine dials.
pub const REMOTE_REMOTES: SlotId = SlotId::new("remote-block/remotes");
/// Host mode: this instance serving others.
pub const REMOTE_HOST_MODE: SlotId = SlotId::new("remote-block/host-mode");
/// Settings: section-wide settings.
pub const REMOTE_SETTINGS: SlotId = SlotId::new("remote-block/settings");

pub const REMOTE_HOSTS: SlotId = SlotId::new("kubiq.remote.hosts");
pub const REMOTE_SSH: SlotId = SlotId::new("kubiq.remote.ssh");
pub const REMOTE_DRONES: SlotId = SlotId::new("kubiq.remote.drones");
pub const REMOTE_DRONE_MODES: SlotId = SlotId::new("kubiq.remote.drone-modes");
pub const REMOTE_DRONE_LIST: SlotId = SlotId::new("kubiq.remote.drone-list");

// ── The titlebar-item container (`ext::titlebar`) ───────────────────

/// Controls an edition adds to the titlebar's left group, after the remote-host split button —
/// one group, and empty in the base.
pub const TITLEBAR_ITEM: SlotId = SlotId::new("titlebar-item");

// ── The extension panel container (`ext::panel`, `D265`) ────────────

/// The panels an edition draws (`PanelKind::Extension`) — one group. The base holds
/// the figure tab, the canvas tab, the chart tab and the kitchen sink's demo panel.
pub const EXT_PANEL: SlotId = SlotId::new("ext-panel");
/// The tab of a figure that an agent in a terminal pane drew.
pub const FIGURE_PANEL: SlotId = SlotId::new("kubiq.figure");
/// The tab of an agent's canvas.
pub const CANVAS_PANEL: SlotId = SlotId::new("kubiq.canvas");
/// The tab of a notebook's interactive chart.
pub const CHART_PANEL: SlotId = SlotId::new("kubiq.chart");
/// The panels that a space puts in the docks, one spec for each side of the window.
pub const SPACE_LEFT: SlotId = SlotId::new("kubiq.space-left");
pub const SPACE_RIGHT: SlotId = SlotId::new("kubiq.space-right");
pub const SPACE_BOTTOM: SlotId = SlotId::new("kubiq.space-bottom");
pub const SPACE_CENTRE: SlotId = SlotId::new("kubiq.space-centre");
/// The tab of a space that runs, one spec for each side of the window that its manifest can name.
pub const SPACE_AREA: SlotId = SlotId::new("kubiq.space-area");
pub const SPACE_AREA_LEFT: SlotId = SlotId::new("kubiq.space-area-left");
pub const SPACE_AREA_RIGHT: SlotId = SlotId::new("kubiq.space-area-right");
pub const SPACE_AREA_BOTTOM: SlotId = SlotId::new("kubiq.space-area-bottom");
/// The developer tools of the space in front.
pub const SPACE_TOOL: SlotId = SlotId::new("kubiq.space-tool");

// ── The extension receiver container (`ext::message`, `D265`) ───────

/// What a window does with an inbound `Message::Ext`, by extension id — one group. The base holds
/// only the kitchen sink's demo receiver.
pub const EXT_RECEIVER: SlotId = SlotId::new("ext-receiver");

// ── The connector container (`ext::connector`, `D308`) ─────────────

/// The ways to sign a connection in that an edition adds to Settings › Connectors — one group,
/// empty in the base.
pub const CONNECTOR_FLOW: SlotId = SlotId::new("connector-flow");

// ── The database admin container (`ext::db_admin`, `D265`) ──────────

/// The rows of the explorer's Admin group under an advanced connection. Each row names the
/// engines it is drawn for (`ext::db_admin::DbAdminPlace`).
pub const DB_ADMIN_GROUP: SlotId = SlotId::new("db-admin/group");
/// The right-click entries an edition adds to an advanced PostgreSQL connection's rows, after the
/// base's own.
pub const DB_ADMIN_MENU: SlotId = SlotId::new("db-admin/menu");

pub const DB_ADMIN_ACTIVITY: SlotId = SlotId::new("kubiq.db.admin.activity");
pub const DB_ADMIN_ROLES: SlotId = SlotId::new("kubiq.db.admin.roles");
/// SQL Server's principals panel row ("Logins and users"): the same panel as `DB_ADMIN_ROLES`.
pub const DB_ADMIN_LOGINS: SlotId = SlotId::new("kubiq.db.admin.logins");
pub const DB_ADMIN_TABLESPACES: SlotId = SlotId::new("kubiq.db.admin.tablespaces");
pub const DB_ADMIN_SETTINGS: SlotId = SlotId::new("kubiq.db.admin.settings");
