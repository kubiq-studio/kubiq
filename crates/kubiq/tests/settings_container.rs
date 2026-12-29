//! The settings container, and the one thing its conversion had to buy: nothing moved.
//!
//! `SettingsSection` and `ProjectNav` were closed enums matched for a label, an icon, a body, a
//! count, an on-arrival refresh and an enabled test; they are now `SlotId` newtypes over one
//! registry (`D180`). The gate on that conversion is that the base's own screens draw exactly what
//! they drew before, so the rows and their order are pinned here rather than left to be noticed.

use kubiq::ext::ids;
use kubiq::ext::settings::{SectionGate, SettingsContainer, Tier, app_sections, project_sections};
use kubiq::state::settings::UiSettings;
use kubiq::ui::sink::project::Form;

#[test]
fn the_overlay_draws_the_same_rows_in_the_same_order() {
    // M4 appends the kitchen sink's own demo section (`X11`) after the base's own seventeen —
    // the container's first genuine contribution, not a conversion, registered through
    // `ext::settings::register` with nothing here touched to add it. Skills and MCP servers
    // follow Agent definitions: the catalog an agent definition ticks from. On Windows the base
    // has eighteen: Shell integration closes the System group, ahead of the demo.
    let rows: Vec<&str> = app_sections().iter().map(|spec| spec.label).collect();
    let mut expected = vec![
        "Appearance",
        "Size",
        "File explorer",
        "Editor",
        "Search",
        "Databases",
        "Browser",
        "Harnesses",
        "Agent definitions",
        "Kubiq agent",
        "Skills",
        "MCP servers",
        "Isolation",
        "Policies",
        "Assistance",
        "Connectors",
        "Remote",
        "HTTP publish",
        "Tools",
        "Command line",
        "Feedback",
        "Updates",
    ];
    if cfg!(windows) {
        expected.push("Shell integration");
    }
    expected.push("Experimental");
    expected.push("Extensions demo");
    expected.push("Diagrams");
    expected.push("Cells");
    expected.push("Execution");
    expected.push("Spaces");
    assert_eq!(rows, expected);
}

#[test]
fn the_project_dialog_draws_the_same_rows_in_the_same_order() {
    // Project providers and Ways to work are contributions, in through `ext::settings::register`
    // from `ui::providers`. The base's original eight are untouched and still in order, which is
    // what this test was written to hold.
    let rows: Vec<&str> = project_sections().iter().map(|spec| spec.label).collect();
    assert_eq!(
        rows,
        [
            "General",
            "Tools",
            "Agent definitions",
            "Skills",
            "MCP servers",
            "Tasks",
            "Remote",
            "Project providers",
            "Ways to work",
            "Knowledge base",
            "Databases",
            "Storage",
            "APIs",
            "Documentation",
            "Integrations",
            "Browser",
            "Spaces",
        ]
    );
}

/// Every section lands in a group its own container declared, and in the right container.
#[test]
fn every_section_is_in_a_group_its_container_declares() {
    for spec in app_sections() {
        assert_eq!(spec.container, SettingsContainer::App, "{}", spec.id);
        assert!(
            SettingsContainer::App.groups().contains(&spec.group),
            "{} is in {}",
            spec.id,
            spec.group
        );
    }
    for spec in project_sections() {
        assert_eq!(spec.container, SettingsContainer::Project, "{}", spec.id);
        assert!(
            SettingsContainer::Project.groups().contains(&spec.group),
            "{} is in {}",
            spec.id,
            spec.group
        );
    }
}

/// The enablement rule the two call sites used to write out separately: the sink's fixture answers
/// to everything, and the live dialog answers to General always, to the record-backed
/// sections once there is a record, and never to the two fixture-only pages.
#[test]
fn the_live_dialog_offers_general_always_and_the_record_backed_only_with_a_record() {
    let gate = |id| {
        project_sections()
            .iter()
            .find(|spec| spec.id == id)
            .expect("registered")
            .gate
    };

    let with_record = [
        ids::PROJECT_TOOLS,
        ids::PROJECT_AGENT_DEFINITIONS,
        ids::PROJECT_SKILLS,
        ids::PROJECT_MCP_SERVERS,
        ids::PROJECT_TASKS,
        ids::PROJECT_REMOTE,
        ids::PROJECT_KB,
        ids::PROJECT_DB,
        ids::PROJECT_SPACES,
    ];
    let sink_only = [ids::PROJECT_DOCUMENTATION, ids::PROJECT_INTEGRATIONS];

    assert_eq!(gate(ids::PROJECT_GENERAL), SectionGate::Always);
    for id in with_record {
        assert_eq!(gate(id), SectionGate::WithRecord, "{id}");
    }
    for id in sink_only {
        assert_eq!(gate(id), SectionGate::SinkOnly, "{id}");
    }

    // The fixture page is a fixture: every row is reachable on it.
    for spec in project_sections() {
        assert!(spec.gate.enabled(Form::Sink), "{}", spec.id);
    }
    // The live dialog: everything but the two fixture-only pages, with a record or without.
    for spec in project_sections() {
        assert_eq!(
            spec.gate.enabled(Form::Live),
            !sink_only.contains(&spec.id),
            "{}",
            spec.id
        );
    }
    // Creating a folder that is not in the catalogue yet: every section but General draws
    // `requires_record`. Editing, none does.
    for spec in project_sections() {
        assert_eq!(
            spec.gate.wants_record(Form::Live, false),
            spec.gate == SectionGate::WithRecord,
            "{}",
            spec.id
        );
        assert!(!spec.gate.wants_record(Form::Live, true), "{}", spec.id);
        assert!(!spec.gate.wants_record(Form::Sink, false), "{}", spec.id);
    }
}

/// The sections that ask the host something on arrival, and only those — fourteen, and fifteen on
/// Windows, where Shell integration asks the same way Command line does. The chain of
/// `if nav == …` this replaced is what a contributed section could not have joined.
#[test]
fn fourteen_overlay_sections_ask_something_on_arrival() {
    let asking: Vec<&str> = app_sections()
        .iter()
        .filter(|spec| spec.on_show.is_some())
        .map(|spec| spec.id.0)
        .collect();
    let mut expected = vec![
        ids::HARNESSES.0,
        ids::KUBIQ_AGENT.0,
        ids::SKILLS.0,
        ids::MCP_SERVERS.0,
        ids::POLICIES.0,
        ids::ASSIST.0,
        ids::CONNECTORS.0,
        ids::REMOTE.0,
        ids::PUBLISHES.0,
        ids::TOOLS.0,
        ids::COMMAND_LINE.0,
        ids::FEEDBACK.0,
    ];
    if cfg!(windows) {
        expected.push(ids::SHELL_INTEGRATION.0);
    }
    expected.push(ids::EXECUTION.0);
    expected.push(ids::SPACES_APP.0);
    assert_eq!(asking, expected);
}

/// Every section declares search keywords, and the search box finds a section by its label or by
/// any of them, case-insensitively; a blank query finds everything.
#[test]
fn every_section_has_keywords_and_the_search_finds_by_them() {
    for spec in app_sections().iter().chain(project_sections()) {
        assert!(
            !spec.keywords.is_empty(),
            "`{}` declares no keywords",
            spec.label
        );
        assert!(
            spec.matches(""),
            "`{}`: a blank query finds everything",
            spec.label
        );
        assert!(
            spec.matches(&spec.label.to_uppercase()),
            "`{}` by its label",
            spec.label
        );
        assert!(
            spec.matches(spec.keywords[0]),
            "`{}` by a keyword",
            spec.label
        );
    }
    let found: Vec<&str> = app_sections()
        .iter()
        .filter(|spec| spec.matches("VIM"))
        .map(|spec| spec.label)
        .collect();
    assert_eq!(found, ["Editor"]);
}

/// With both switches off — the default — the experimental and dev sections leave the nav; each
/// switch brings back its own tier and no other.
#[test]
fn the_tier_switches_decide_which_sections_are_listed() {
    let listed = |ui: &UiSettings| -> Vec<&str> {
        app_sections()
            .iter()
            .chain(project_sections())
            .filter(|spec| spec.listed(ui, ""))
            .map(|spec| spec.label)
            .collect()
    };
    // "Remote" here is the project dialog's; the application's Remote section is stable (its SSH
    // profiles block is), and its experimental blocks are gated one by one (`ext::remote`).
    let gated = ["Extensions demo"];
    let mut ui = UiSettings::default();
    assert!(!ui.experimental && !ui.dev_settings);
    let off = listed(&ui);
    for label in gated {
        assert!(
            !off.contains(&label),
            "`{label}` is listed with both switches off"
        );
    }
    // Project providers need a connection, so the connectors are never hidden.
    assert!(off.contains(&"Connectors"));
    // The switches themselves are never hidden.
    assert!(off.contains(&"Experimental"));
    assert_eq!(
        off.iter().filter(|label| **label == "Remote").count(),
        1,
        "only the application's Remote is listed with both switches off"
    );

    ui.experimental = true;
    let on = listed(&ui);
    assert_eq!(
        on.iter().filter(|label| **label == "Remote").count(),
        2,
        "the project's Remote comes back with experimental on"
    );
    assert!(!on.contains(&"Extensions demo"));

    ui.experimental = false;
    ui.dev_settings = true;
    let dev = listed(&ui);
    assert!(dev.contains(&"Extensions demo"));
    assert!(ui.offers(Tier::Dev) && !ui.offers(Tier::Experimental) && ui.offers(Tier::Stable));
}

/// The former Hosts, SSH profiles and Drones sections are one Remote section now, still found by
/// their old names, and its three tabs hold the base's own blocks.
#[test]
fn remote_replaces_hosts_ssh_and_drones_and_keeps_their_names_searchable() {
    use kubiq::ext::remote::{RemoteTab, tab_blocks};
    let remote = kubiq::ext::settings::spec(kubiq::ext::ids::REMOTE).expect("registered");
    for old in ["hosts", "ssh profiles", "drones", "host mode"] {
        assert!(remote.matches(old), "`{old}` does not find Remote");
    }
    let ids = |tab| tab_blocks(tab).map(|block| block.id).collect::<Vec<_>>();
    assert_eq!(
        ids(RemoteTab::Remotes),
        [
            kubiq::ext::ids::REMOTE_HOSTS,
            kubiq::ext::ids::REMOTE_SSH,
            kubiq::ext::ids::REMOTE_DRONES
        ]
    );
    assert_eq!(
        ids(RemoteTab::HostMode),
        [kubiq::ext::ids::REMOTE_DRONE_MODES]
    );
    assert_eq!(
        ids(RemoteTab::Settings),
        [kubiq::ext::ids::REMOTE_DRONE_LIST]
    );
}
