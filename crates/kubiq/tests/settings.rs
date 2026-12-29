//! The interface-owned settings blob: the interface versions it, so a schema it does not know is
//! discarded rather than half-applied.
//!
//! The Host layer is a different animal — the host owns its schema, not this file — so its round
//! trip is asserted over the bus rather than over `decode`/`encode`: a toggle writes `SetSettings`
//! on the Host layer, and the checkbox shows whatever the host answers, not a local default.

#[cfg(feature = "gpui-fast")]
extern crate gpui_fast as gpui;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use chrono::Utc;
use gpui::{AppContext as _, Entity, TestAppContext, WindowHandle};
use gpui_component::input::InputEvent;
use kubiq::app::{AppState, BusHub};
use kubiq::state::editor::{OpenFile, ViewLayout, ViewerKind};
use kubiq::state::layout::Algo;
use kubiq::state::nav::{Destination, Locus, View};
use kubiq::state::new_agent::Target;
use kubiq::state::prefs;
use kubiq::state::settings::{self, MarkdownOpen, TabClose, UiSettings};
use kubiq::state::{HarnessChoice, WindowRegistry};
use kubiq::ui::new_agent::target_control;
use kubiq_proto::assist::{
    AiProvider, AiProviderInfo, AiProviderKind, AssistProvider, ModelRole, SuggestSubject,
};
use kubiq_proto::bus::{self, FromClient, To};
use kubiq_proto::ids::{AiProviderId, ProjectId, SuggestId};
use kubiq_proto::messages::Message;
use kubiq_proto::projects::{ProjectHealth, ProjectRecord, ProjectSnapshot, Scope};
use kubiq_proto::settings::{HOST_SETTINGS_SCHEMA, HostSettings, SettingsLayer};

#[test]
fn a_blob_survives_the_round_trip() {
    let settings = UiSettings {
        schema: settings::SCHEMA,
        search_engine: kubiq::state::browser::SearchEngine::default(),
        browser_persist: true,
        explorer_preview: false,
        explorer_hidden: true,
        explorer_sections: [(
            kubiq::state::node::RootKind::Data,
            kubiq::state::explorer::sections::SectionShow::Show,
        )]
        .into(),
        capture_enabled: false,
        rail_projects: false,
        hidden_modes: vec![kubiq::state::workbench::RailMode::GIT],
        markdown_open: MarkdownOpen::Source,
        terminal_close: TabClose::Hide,
        agent_terminal_close: TabClose::Hide,
        agent_chat_close: TabClose::Close,
        vim_mode: true,
        show_cache_ring: true,
        last_connection: Some("01J0".to_string()),
        teams_algo: Algo::default(),
        md_minimap: false,
        md_minimap_side: kubiq::theme::MdMinimapSide::Right,
        md_width: kubiq::theme::MdWidth::Wide,
        md_density: kubiq::theme::MdDensity::Compact,
        md_char_scale_default: 1.25,
        md_text_shade_default: kubiq::state::editor::TextShade::Strong,
        md_line_spacing_default: 1.2,
        md_paragraph_spacing_default: 1.5,
        hidden_harnesses: [("codex".to_string(), "work".to_string())]
            .into_iter()
            .collect(),
        acp_enabled: ["claude-code-acp".to_string()].into_iter().collect(),
        excalidraw_theme: kubiq::state::web_panel::WebTheme::Light,
        drawio_theme: kubiq::state::web_panel::WebTheme::Dark,
        archify: Default::default(),
        cells: Default::default(),
        devtools_clipboard: false,
        settings_size: Some((1000.0, 700.0)),
        experimental: true,
        dev_settings: true,
    };
    let back = settings::decode(&settings::encode(&settings)).expect("decodes");
    assert_eq!(back, settings);
}

#[test]
fn missing_fields_open_on_defaults() {
    let blob = r#"{"schema":1}"#;
    let back = settings::decode(blob).expect("decodes");
    assert!(back.explorer_preview);
    // A blob written before the dotfile switch existed opens with dotfiles hidden.
    assert!(!back.explorer_hidden);
    assert!(back.capture_enabled);
    assert!(back.rail_projects);
    assert_eq!(back.markdown_open, MarkdownOpen::Preview);
    // A blob written before the × had a setting opens on the defaults: a terminal's × ends the
    // pane, a chat tab's only puts the view away.
    assert_eq!(back.terminal_close, TabClose::Close);
    assert_eq!(back.agent_terminal_close, TabClose::Close);
    assert_eq!(back.agent_chat_close, TabClose::Hide);
    // A blob written before vim mode existed opens with it off, rather than being discarded.
    assert!(!back.vim_mode);
    assert!(!back.show_cache_ring);
    // A blob written before the markdown minimap existed opens with it shown, on the left.
    assert!(back.md_minimap);
    assert_eq!(back.md_minimap_side, kubiq::theme::MdMinimapSide::Left);
    // A blob written before the width/density popover existed opens on Readable/Comfortable.
    assert_eq!(back.md_width, kubiq::theme::MdWidth::Readable);
    assert_eq!(back.md_density, kubiq::theme::MdDensity::Comfortable);
    // A blob written before the ACP switches existed opens with every one of them off — the
    // native wire is the better one (`D95`), so the second id for a tool is opt-in and an absent
    // field is the same answer as an unticked box.
    assert!(back.acp_enabled.is_empty());
    // A blob written before the Experimental section existed opens with both switches off.
    assert!(!back.experimental);
    assert!(!back.dev_settings);
}

#[test]
fn a_newer_schema_is_discarded() {
    let blob = r#"{"schema":99,"explorer_preview":false}"#;
    assert!(settings::decode(blob).is_none());
}

#[test]
fn unreadable_is_discarded() {
    assert!(settings::decode("not json").is_none());
}

#[test]
fn markdown_open_picks_the_layout_a_new_tab_starts_in() {
    let preview = OpenFile::opening(
        "README.md",
        kubiq::state::editor::Subject::File,
        ViewLayout::Preview,
    );
    assert_eq!(preview.viewer, ViewerKind::Markdown);
    assert_eq!(preview.layout, ViewLayout::Preview);

    let source = OpenFile::opening(
        "README.md",
        kubiq::state::editor::Subject::File,
        ViewLayout::Source,
    );
    assert_eq!(source.layout, ViewLayout::Source);

    // A mermaid file still opens in preview: the setting is markdown's.
    let mermaid = OpenFile::opening(
        "flow.mmd",
        kubiq::state::editor::Subject::File,
        ViewLayout::Source,
    );
    assert_eq!(mermaid.layout, ViewLayout::Preview);

    // Plain text has no preview.
    let rust = OpenFile::opening(
        "main.rs",
        kubiq::state::editor::Subject::File,
        ViewLayout::Preview,
    );
    assert_eq!(rust.layout, ViewLayout::Source);
}

/// Long enough for a message to cross a channel in the same process.
const PATIENCE: Duration = Duration::from_millis(500);

/// A window on one project, with the host end kept so a test can both answer it and read what the
/// window said. Mirrors `new_pane`'s fixture.
struct Fixture {
    state: Entity<AppState>,
    window: WindowHandle<gpui_component::Root>,
    host: bus::HostEnd,
}

impl Fixture {
    fn open(cx: &mut TestAppContext) -> Self {
        let snapshot = a_project();
        let project = snapshot.record.id;
        let (hub, host) = bus::hub();

        cx.update(|cx| {
            gpui_component::init(cx);
            kubiq::theme::set_mode(kubiq::app::boot_theme(), cx);
            BusHub::install(hub, cx);
            WindowRegistry::install(cx);
            cx.global_mut::<WindowRegistry>().apply(snapshot);
        });

        let held: Rc<RefCell<Option<Entity<AppState>>>> = Rc::default();
        let taken = held.clone();
        let window = cx.add_window(move |window, cx| {
            let state = cx.new(|cx| AppState::for_project(Some(project), 'A', window, cx));
            *taken.borrow_mut() = Some(state.clone());
            gpui_component::Root::new(state, window, cx)
        });
        cx.run_until_parked();

        let state = held
            .borrow_mut()
            .take()
            .expect("the window built its state");
        Self {
            state,
            window,
            host,
        }
    }

    /// Run `f` against the window's own state, with a `Window` in hand.
    fn with<R>(
        &self,
        cx: &mut TestAppContext,
        f: impl FnOnce(&mut AppState, &mut gpui::Window, &mut gpui::Context<AppState>) -> R,
    ) -> R {
        let out = self
            .window
            .update(cx, |_, window, cx| {
                self.state.update(cx, |state, cx| f(state, window, cx))
            })
            .expect("the window is open");
        cx.run_until_parked();
        out
    }

    /// Everything the window has said so far, in order.
    fn said(&self) -> Vec<Message> {
        let mut said = Vec::new();
        while let Ok(event) = self.host.recv_timeout(PATIENCE) {
            if let FromClient::Said { message, .. } = event {
                said.push(message);
            }
        }
        said
    }
}

fn a_project() -> ProjectSnapshot {
    ProjectSnapshot {
        record: ProjectRecord {
            id: ProjectId::generate(),
            name: "kubiq".to_string(),
            path: "/tmp/kubiq".to_string(),
            colour: 0,
            custom_colour: None,
            storage: Default::default(),
            temporary: false,
            system: false,
            created_at: Utc::now(),
            last_opened_at: None,
            search_excludes: Vec::new(),
            hidden: Vec::new(),
            index: None,
            mission_term: None,
            tools: Vec::new(),
            managed_repos: Vec::new(),
            lanes: Vec::new(),
            runs_on: None,
            initials: String::new(),
            definitions_use_global: true,
            tools_terminal_env: true,
            tools_shell: None,
            definitions_allowed: Vec::new(),
            harness_agents: Default::default(),
            workspaces: Vec::new(),
        },
        health: ProjectHealth::Ok,
        open_panes: 0,
        ephemeral: false,
        workarea: "/tmp/kubiq-workarea".to_string(),
    }
}

/// The overlay's first write to the Host layer: flipping the checkbox does not touch `UiSettings`
/// at all, because the host is forbidden to parse that blob (`D46`). It writes `SetSettings` on
/// the Host layer instead, carrying the flag it just flipped.
#[gpui::test]
fn flipping_the_isolation_toggle_writes_the_host_layer(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    // Drain the startup `GetSettings` asks before watching for the toggle's own write.
    let _ = fixture.said();

    assert!(
        fixture
            .state
            .read_with(cx, |state, _| state.workbench.settings.host.isolate_agents),
        "isolation defaults to on"
    );

    fixture
        .state
        .update(cx, |state, cx| state.toggle_isolate_agents(cx));
    cx.run_until_parked();

    let written = fixture
        .said()
        .into_iter()
        .find_map(|message| match message {
            Message::SetSettings {
                layer: SettingsLayer::Host,
                value,
            } => Some(value),
            _ => None,
        })
        .expect("the toggle wrote the host layer");
    let sent: HostSettings = serde_json::from_str(&written).expect("a readable blob");
    assert!(
        !sent.isolate_agents,
        "the toggle flipped the flag it sent, not just the flag it holds"
    );
    assert_eq!(
        sent.schema, HOST_SETTINGS_SCHEMA,
        "the write is stamped with this build's host schema"
    );

    assert!(
        !fixture
            .state
            .read_with(cx, |state, _| state.workbench.settings.host.isolate_agents),
        "the toggle's own state matches what it just sent"
    );
}

/// Every Appearance control persists as it is flipped: there is no apply button, so each of the
/// four theme axes writes the interface blob on the click that changed it.
#[gpui::test]
fn flipping_an_appearance_control_writes_the_interface_blob(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let _ = fixture.said();

    fixture.state.update(cx, |state, cx| {
        state.set_palette(kubiq::theme::ThemeId("ember-dark"), cx);
        state.set_accent(Some(kubiq::theme::AccentId("teal")), cx);
        state.set_ui_scale(0.9, cx);
        state.set_text_ratio(1.1, cx);
        state.set_trim(kubiq::theme::Family::Conversation, 1.2, cx);
    });
    // A size change settles before it is written: re-dressing every emulator emits a
    // `TerminalResize` per pane, so a slider drag must not send two hundred of them. The clock has
    // to be walked past the debounce for the blob to land.
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    cx.run_until_parked();

    let written = fixture
        .said()
        .into_iter()
        .filter_map(|message| match message {
            Message::SetPreferences {
                scope: Scope::Interface,
                value,
            } => Some(value),
            _ => None,
        })
        .next_back()
        .expect("the flips wrote the interface blob");
    let sent: prefs::InterfacePrefs = prefs::decode(&written).expect("a readable blob");

    assert_eq!(sent.theme.slug(), "ember-dark");
    assert_eq!(sent.accent, Some(kubiq::theme::AccentId("teal")));
    assert_eq!(sent.ui_scale, 0.9);
    assert_eq!(sent.text_ratio, 1.1);
    assert_eq!(sent.conversation_trim, 1.2);
}

/// Naming is on by default and that default costs nothing, because it runs through the provider
/// setting — which is off until somebody picks one. The pair is what makes an upgrade silent.
#[gpui::test]
fn the_naming_toggle_defaults_on_and_writes_the_host_layer(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let _ = fixture.said();

    let (naming, assist) = fixture.state.read_with(cx, |state, _| {
        (
            state.workbench.settings.host.auto_name_conversations,
            state.workbench.settings.host.assist.clone(),
        )
    });
    assert!(naming, "naming defaults to on");
    assert_eq!(
        assist,
        AssistProvider::Off,
        "and calls nothing, because no provider is picked until a user picks one",
    );

    fixture
        .state
        .update(cx, |state, cx| state.toggle_auto_name_conversations(cx));
    cx.run_until_parked();

    let written = fixture
        .said()
        .into_iter()
        .find_map(|message| match message {
            Message::SetSettings {
                layer: SettingsLayer::Host,
                value,
            } => Some(value),
            _ => None,
        })
        .expect("the toggle wrote the host layer");
    let sent: HostSettings = serde_json::from_str(&written).expect("a readable blob");
    assert!(
        !sent.auto_name_conversations,
        "the toggle flipped the flag it sent, not just the flag it holds"
    );
    assert_eq!(sent.schema, HOST_SETTINGS_SCHEMA);
}

/// The checkbox shows what the host actually has stored, not this build's default: a `Message::
/// Settings` for the Host layer decodes into the same state the toggle reads.
#[gpui::test]
fn the_hosts_answer_is_what_the_checkbox_shows(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let _ = fixture.said();

    let stored = HostSettings {
        schema: HOST_SETTINGS_SCHEMA,
        isolate_agents: false,
        ..HostSettings::default()
    };
    fixture.host.send(
        To::Everyone,
        Message::Settings {
            layer: SettingsLayer::Host,
            value: Some(serde_json::to_string(&stored).expect("HostSettings serialises")),
        },
    );
    cx.run_until_parked();

    assert!(
        !fixture
            .state
            .read_with(cx, |state, _| state.workbench.settings.host.isolate_agents),
        "the host's answer is what the checkbox shows, not the default it opened on"
    );
}

/// The two search lists are text fields holding a comma-separated line. They commit on Enter —
/// and on blur — rather than on a keystroke, because every commit makes the host write a file.
/// The excludes field adds what is typed to the list, each glob once. The fallbacks field
/// replaces its list.
#[gpui::test]
fn committing_the_search_lists_writes_the_parsed_lists(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let _ = fixture.said();

    fixture.type_into(
        |state| state.search_excludes_input.clone(),
        "vendor, dist ,,",
        cx,
    );
    fixture.type_into(
        |state| state.search_fallbacks_input.clone(),
        " grep ,ag,",
        cx,
    );

    let sent = fixture
        .said()
        .into_iter()
        .filter_map(|message| match message {
            Message::SetSettings {
                layer: SettingsLayer::Host,
                value,
            } => serde_json::from_str::<HostSettings>(&value).ok(),
            _ => None,
        })
        .next_back()
        .expect("both commits wrote the host layer");

    for glob in ["vendor", "dist"] {
        assert_eq!(
            sent.search_excludes.iter().filter(|it| *it == glob).count(),
            1,
            "{glob} is in the list once"
        );
    }
    assert_eq!(sent.search_fallbacks, vec!["grep", "ag"]);
    assert_eq!(sent.schema, HOST_SETTINGS_SCHEMA);

    assert_eq!(
        fixture
            .state
            .read_with(cx, |state, _| state.workbench.settings.host.clone())
            .search_excludes,
        sent.search_excludes,
        "the window holds what it sent"
    );
}

impl Fixture {
    /// Type into one of the window's fields and commit it, which is what Enter does.
    fn type_into(
        &self,
        pick: impl Fn(&AppState) -> Entity<gpui_component::input::InputState>,
        text: &str,
        cx: &mut TestAppContext,
    ) {
        self.window
            .update(cx, |_, window, cx| {
                self.state.update(cx, |state, cx| {
                    let input = pick(state);
                    input.update(cx, |field, cx| {
                        field.set_value(text, window, cx);
                        cx.emit(InputEvent::PressEnter {
                            shift: false,
                            secondary: false,
                        });
                    });
                });
            })
            .expect("the window is open");
        cx.run_until_parked();
    }

    /// The layout a markdown tab is showing, `None` if it is not open at all.
    fn layout_of(&self, key: &str, cx: &mut TestAppContext) -> Option<ViewLayout> {
        self.state.read_with(cx, |state, cx| {
            state
                .editor(cx)
                .and_then(|editor| editor.open.get(editor.index_of_key(key)?))
                .map(|file| file.layout)
        })
    }
}

/// A destination that names a line is a fact about the bytes, which a preview draws none of: it
/// turns a markdown tab's source half on no matter the open-as setting. An anchor is left alone,
/// because a heading slug is exactly what the preview does draw.
#[gpui::test]
fn a_line_locus_turns_a_preview_markdown_tab_to_source(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let project = fixture
        .state
        .read_with(cx, |state, cx| state.project(cx))
        .expect("the fixture opens on a project");

    fixture.state.update(cx, |state, cx| {
        state.select_file("README.md".to_string(), cx)
    });
    cx.run_until_parked();
    assert_eq!(
        fixture.layout_of("README.md", cx),
        Some(ViewLayout::Preview),
        "markdown opens on the default open-as setting"
    );

    fixture.state.update(cx, |state, cx| {
        state.navigate(
            Destination {
                project,
                view: View::Ide {
                    key: "README.md".to_string(),
                },
                lens: None,
                workspace: None,
                locus: Some(Locus::Line { line: 3 }),
            },
            cx,
        );
    });
    cx.run_until_parked();
    assert_eq!(
        fixture.layout_of("README.md", cx),
        Some(ViewLayout::Source),
        "a line names bytes the preview draws none of, so the source half turns on regardless \
         of the open-as setting"
    );

    // Back to preview, then an anchor — a heading slug the preview draws itself — leaves it be.
    fixture.state.update(cx, |state, cx| {
        state.set_view_layout("README.md", ViewLayout::Preview, cx)
    });
    fixture.state.update(cx, |state, cx| {
        state.navigate(
            Destination {
                project,
                view: View::Ide {
                    key: "README.md".to_string(),
                },
                lens: None,
                workspace: None,
                locus: Some(Locus::Anchor {
                    slug: "intro".to_string(),
                }),
            },
            cx,
        );
    });
    cx.run_until_parked();
    assert_eq!(
        fixture.layout_of("README.md", cx),
        Some(ViewLayout::Preview),
        "an anchor is drawn by the preview itself, so it is left alone"
    );
}

// ── API providers ───────────────────────────────────────────────────
//
// Providers are the one part of the host record the interface never writes through `SetSettings`:
// a record and the key filed under its id go together, and only the host can write the key. So
// what these assert is the four provider messages and the list the host broadcasts back.

/// One configured provider, as the host would say it holds one. `has_key` is true because the host
/// writes no record whose key it could not file — a row on screen always has a key behind it.
fn a_provider(id: AiProviderId) -> AiProviderInfo {
    AiProviderInfo {
        provider: AiProvider {
            id,
            kind: AiProviderKind::OpenAiCompatible,
            name: "local".to_string(),
            base_url: Some("http://127.0.0.1:11434/v1".to_string()),
            fast_model: "qwen3:4b".to_string(),
            smart_model: None,
        },
        has_key: true,
    }
}

impl Fixture {
    /// Tell the window the host holds one provider, which is the only way a row or a pill for it
    /// exists: the interface reads no disk and invents no record.
    fn with_a_provider(&self, cx: &mut TestAppContext) -> AiProviderId {
        let provider_id = AiProviderId::generate();
        self.host.send(
            To::Everyone,
            Message::AiProviders {
                providers: vec![a_provider(provider_id)],
            },
        );
        cx.run_until_parked();
        provider_id
    }

    /// Run something that needs the window's own `Window` — every dialog that seeds a text field
    /// does. The same shape [`Fixture::type_into`] uses.
    fn in_window(
        &self,
        f: impl FnOnce(&mut AppState, &mut gpui::Window, &mut gpui::Context<AppState>),
        cx: &mut TestAppContext,
    ) {
        self.window
            .update(cx, |_, window, cx| {
                self.state.update(cx, |state, cx| f(state, window, cx));
            })
            .expect("the window is open");
        cx.run_until_parked();
    }

    /// What the test modal is showing, if one is up.
    fn test_answer(&self, cx: &mut TestAppContext) -> Option<String> {
        self.state.read_with(cx, |state, _| {
            state
                .workbench
                .settings
                .ai_test
                .as_ref()
                .map(|test| test.answer.clone())
        })
    }
}

/// A configured provider is a backend pill beside Off and On-device, and the pill that lights is
/// the one matching `host.assist` — which is the comparison `assist_provider_choice` makes.
#[gpui::test]
fn a_configured_provider_joins_the_backend_pills(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let _ = fixture.said();
    let provider_id = fixture.with_a_provider(cx);

    let held = fixture
        .state
        .read_with(cx, |state, _| state.workbench.settings.ai_providers.clone());
    assert_eq!(
        held.len(),
        1,
        "the pills are drawn from the host's own list"
    );
    assert_eq!(held[0].provider.name, "local");
    assert!(held[0].has_key);

    // Picking that pill is the existing provider-choice path with the provider's id.
    fixture.state.update(cx, |state, cx| {
        state.set_assist_provider(AssistProvider::Api { provider_id }, cx)
    });
    cx.run_until_parked();

    assert_eq!(
        fixture
            .state
            .read_with(cx, |state, _| state.workbench.settings.host.assist.clone()),
        AssistProvider::Api { provider_id },
        "the lit pill is the one the setting names"
    );

    let said = fixture.said();
    let written = said
        .iter()
        .find_map(|message| match message {
            Message::SetSettings {
                layer: SettingsLayer::Host,
                value,
            } => serde_json::from_str::<HostSettings>(value).ok(),
            _ => None,
        })
        .expect("the choice wrote the host layer");
    assert_eq!(written.assist, AssistProvider::Api { provider_id });
    assert!(
        said.iter()
            .any(|message| matches!(message, Message::GetAssist)),
        "which backend is behind assistance is the host's answer, and it has just changed"
    );
}

/// The test modal draws the answer as it arrives: every chunk for the id it is holding is
/// appended, and a chunk for any other id has nowhere to be put.
#[gpui::test]
fn a_chunk_appends_to_the_test_and_a_stranger_is_discarded(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let _ = fixture.said();
    let provider_id = fixture.with_a_provider(cx);

    fixture
        .state
        .update(cx, |state, cx| state.open_ai_test(provider_id, cx));
    fixture.state.update(cx, |state, cx| state.run_ai_test(cx));
    cx.run_until_parked();

    let suggest_id = fixture
        .state
        .read_with(cx, |state, _| {
            state
                .workbench
                .settings
                .ai_test
                .as_ref()
                .and_then(|test| test.suggest_id)
        })
        .expect("the run minted an id and kept it");

    // The subject names the provider and the role and carries no prompt: the prompt is the
    // host's, for this subject as for every other.
    let asked = fixture
        .said()
        .into_iter()
        .find_map(|message| match message {
            Message::Suggest {
                suggest_id,
                subject,
            } => Some((suggest_id, subject)),
            _ => None,
        })
        .expect("the run asked for a suggestion");
    assert_eq!(asked.0, suggest_id);
    assert_eq!(
        asked.1,
        SuggestSubject::ProviderCheck {
            provider_id,
            role: ModelRole::Fast
        }
    );

    for text in ["It ", "works"] {
        fixture.host.send(
            To::Everyone,
            Message::SuggestChunk {
                suggest_id,
                text: text.to_string(),
            },
        );
    }
    fixture.host.send(
        To::Everyone,
        Message::SuggestChunk {
            suggest_id: SuggestId::generate(),
            text: " not this".to_string(),
        },
    );
    cx.run_until_parked();

    assert_eq!(
        fixture.test_answer(cx).as_deref(),
        Some("It works"),
        "the chunks for the id in flight are drawn, and nothing else is"
    );

    // The whole answer ends the run. It is the chunks concatenated, so nothing on screen moves.
    fixture.host.send(
        To::Everyone,
        Message::Suggestion {
            suggest_id,
            text: "It works".to_string(),
        },
    );
    cx.run_until_parked();

    assert_eq!(fixture.test_answer(cx).as_deref(), Some("It works"));
    assert!(
        fixture.state.read_with(cx, |state, _| {
            state
                .workbench
                .settings
                .ai_test
                .as_ref()
                .is_some_and(|test| test.done && test.suggest_id.is_none())
        }),
        "the run is over, so there is nothing left to cancel"
    );
}

/// An edit asks for the cached model list, and saving it with the key box untouched sends
/// `key: None` — the only way to say "keep the key you already have", since the interface is
/// never sent one and so cannot send one back.
#[gpui::test]
fn an_edit_with_a_blank_key_keeps_the_stored_one(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let _ = fixture.said();
    let provider_id = fixture.with_a_provider(cx);

    fixture.in_window(
        |state, window, cx| state.open_ai_form(Some(provider_id), window, cx),
        cx,
    );

    let asked = fixture.said();
    assert!(
        asked.iter().any(|message| matches!(
            message,
            Message::ListAiModels {
                provider_id: id,
                refresh: false
            } if *id == provider_id
        )),
        "an edit takes the host's cache, which costs no network"
    );

    fixture.in_window(|state, window, cx| state.save_ai_form(window, cx), cx);

    let (draft, key) = fixture
        .said()
        .into_iter()
        .find_map(|message| match message {
            Message::UpdateAiProvider {
                provider_id: id,
                draft,
                key,
            } if id == provider_id => Some((draft, key)),
            _ => None,
        })
        .expect("the save wrote the provider");
    assert!(
        key.is_none(),
        "a blank key box keeps the key the host already filed"
    );
    assert_eq!(draft.name, "local");
    assert_eq!(draft.kind, AiProviderKind::OpenAiCompatible);
    assert_eq!(draft.fast_model, "qwen3:4b");
    assert_eq!(draft.base_url.as_deref(), Some("http://127.0.0.1:11434/v1"));
    assert_eq!(draft.smart_model, None);

    assert!(
        fixture
            .state
            .read_with(cx, |state, _| state.workbench.settings.ai_form.is_none()),
        "the form closes optimistically; a refusal comes back as a banner"
    );
}

/// An add asks no model question at all, so Save is enabled on a name and a key alone and the
/// draft that goes out carries no model. That is a real record: the host writes it and then lists
/// what the provider can run, which is what fills the pickers Edit shows — so the interface asks
/// for no list of its own here.
#[gpui::test]
fn an_add_needs_only_a_name_and_a_key(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let _ = fixture.said();

    fixture.in_window(|state, window, cx| state.open_ai_form(None, window, cx), cx);
    fixture.type_into(|state| state.ai_name_input.clone(), "local", cx);
    fixture.type_into(|state| state.ai_key_input.clone(), "sk-not-a-real-key", cx);
    let _ = fixture.said();

    fixture.in_window(|state, window, cx| state.save_ai_form(window, cx), cx);
    let said = fixture.said();

    let draft = said
        .iter()
        .find_map(|message| match message {
            Message::AddAiProvider { draft, .. } => Some(draft.clone()),
            _ => None,
        })
        .expect("a name and a key are enough to write a provider");
    assert_eq!(draft.name, "local");
    assert_eq!(draft.kind, AiProviderKind::OpenAiCompatible);
    assert!(
        draft.fast_model.is_empty(),
        "the add branch asks for no model, so it sends none"
    );
    assert_eq!(draft.smart_model, None);
    assert!(
        !said
            .iter()
            .any(|message| matches!(message, Message::ListAiModels { .. })),
        "the host lists a new provider's models itself; asking again would be a second call"
    );

    assert!(
        fixture
            .state
            .read_with(cx, |state, _| state.workbench.settings.ai_form.is_none()),
        "the form closes optimistically; a refusal comes back as a banner"
    );
}

/// A provider whose models cannot be listed is still configurable, because the model is a field
/// and the picker only fills it. `GET {base}/models` is near-universal and not universal — Azure
/// OpenAI addresses deployments and wants an `api-version`, and a listing can fail at a proxy or
/// on a key scoped to inference — so a typed id has to reach the host with no cached list behind
/// it at all.
#[gpui::test]
fn a_typed_model_reaches_the_host_with_no_list_to_pick_from(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let _ = fixture.said();

    // The model-less record the host now writes: a key is filed, nothing answered `ListAiModels`.
    let provider_id = AiProviderId::generate();
    let mut info = a_provider(provider_id);
    info.provider.fast_model = String::new();
    fixture.host.send(
        To::Everyone,
        Message::AiProviders {
            providers: vec![info],
        },
    );
    cx.run_until_parked();

    fixture.in_window(
        |state, window, cx| state.open_ai_form(Some(provider_id), window, cx),
        cx,
    );
    assert!(
        fixture
            .state
            .read_with(cx, |state, _| state.workbench.settings.ai_models.is_empty()),
        "no list was ever answered, so the picker has no row to offer"
    );

    fixture.type_into(|state| state.ai_fast_model_input.clone(), "gpt-4o-mine", cx);
    let _ = fixture.said();

    fixture.in_window(|state, window, cx| state.save_ai_form(window, cx), cx);

    let draft = fixture
        .said()
        .into_iter()
        .find_map(|message| match message {
            Message::UpdateAiProvider {
                provider_id: id,
                draft,
                ..
            } if id == provider_id => Some(draft),
            _ => None,
        })
        .expect("the typed model was sent");
    assert_eq!(
        draft.fast_model, "gpt-4o-mine",
        "the field is the store, so what was typed is what travels"
    );
    assert_eq!(
        draft.smart_model, None,
        "an empty smart box is no smart model, not an empty one"
    );
}

/// The Drones row's uptime is read at the granularity a person reads a process's age at, not
/// formatted to the second.
#[test]
fn drone_uptime_reads_at_the_right_granularity() {
    assert_eq!(settings::drone_uptime(100, 130), "30s");
    assert_eq!(settings::drone_uptime(0, 125), "2m");
    assert_eq!(settings::drone_uptime(0, 3 * 3600 + 61 * 60), "4h 1m");
    assert_eq!(settings::drone_uptime(0, 2 * 86_400 + 3600), "2d 1h");
    // A clock skew or a stale `started_at` must not underflow and panic.
    assert_eq!(settings::drone_uptime(500, 100), "0s");
}

/// The one fact a version-skew row needs: whether the listed drone's own version matches this
/// build's. A managed drone outliving the Kubiq that deployed it is the expected case, not an
/// error — the row says so and names the remedy, this function only says whether to.
#[test]
fn drone_version_skew_compares_against_this_build() {
    assert!(!settings::drone_version_skew(env!("CARGO_PKG_VERSION")));
    assert!(settings::drone_version_skew(
        "0.0.1-definitely-not-this-build"
    ));
}

/// A definition the host answered with, in the scope it was found in.
fn a_definition(id: &str, project: Option<ProjectId>) -> kubiq_proto::messages::AgentDefinition {
    kubiq_proto::messages::AgentDefinition {
        may_create_workspace: false,
        reach: Default::default(),
        delegates: Default::default(),
        token_budget: None,
        override_system_prompt: false,
        id: id.to_string(),
        description: None,
        agent_type: "claude-code".to_string(),
        account: None,
        model: None,
        mode: None,
        thinking: None,
        max_subagents: None,
        prompt: None,
        mcps: Vec::new(),
        skills: Vec::new(),
        mission_assistant: None,
        tags: Vec::new(),
        disabled: false,
        project,
        grants: Vec::new(),
        policies: Vec::new(),
        local: None,
    }
}

/// A project's own definitions are offered in that project and listed nowhere else.
///
/// The two scopes ride in one `AgentDefinitions`, and the window splits them on arrival: the app-wide
/// settings screen draws `settings.definitions`, which stays global, and anything that means "what
/// can start here" asks `definitions_in`. A definition of another project is never on offer, and a
/// project definition of the same name as a global one shadows it — the rule the host resolves the
/// launch by, so the picker and the launch cannot disagree.
#[gpui::test]
fn project_definitions_are_offered_in_their_project_and_not_globally(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let project = fixture
        .state
        .read_with(cx, |state, cx| state.project(cx))
        .expect("the window holds a project");
    let elsewhere = ProjectId::generate();

    fixture.host.send(
        To::Everyone,
        Message::AgentDefinitions {
            definitions: vec![
                a_definition("standard", None),
                a_definition("shared", None),
                a_definition("reviewer", Some(project)),
                a_definition("shared", Some(project)),
                a_definition("theirs", Some(elsewhere)),
            ],
        },
    );
    cx.run_until_parked();

    let (global, offered, outside, other) = fixture.state.read_with(cx, |state, _| {
        let settings = &state.workbench.settings;
        let ids = |list: Vec<kubiq_proto::messages::AgentDefinition>| {
            list.into_iter().map(|it| it.id).collect::<Vec<_>>()
        };
        (
            ids(settings.definitions.clone()),
            ids(settings.definitions_in(Some(project))),
            ids(settings.definitions_in(None)),
            ids(settings.definitions_in(Some(elsewhere))),
        )
    });

    assert_eq!(
        global,
        vec!["standard".to_string(), "shared".to_string()],
        "the global list is global: no project's definition is in it"
    );
    assert_eq!(
        offered,
        vec![
            "reviewer".to_string(),
            "shared".to_string(),
            "standard".to_string()
        ],
        "inside the project: its own, then the global ones it does not shadow"
    );
    assert_eq!(
        outside,
        vec!["standard".to_string(), "shared".to_string()],
        "with no project in hand, only the global ones"
    );
    assert!(
        !other.contains(&"reviewer".to_string()),
        "another project is offered none of this one's setups"
    );
}

/// A switched-off definition stays on the settings screens and is offered nowhere a run begins,
/// and `Clone` names the copy itself rather than sending one the host would refuse.
#[gpui::test]
fn a_disabled_definition_is_listed_and_not_offered(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let project = fixture
        .state
        .read_with(cx, |state, cx| state.project(cx))
        .expect("the window holds a project");

    let mut off = a_definition("retired", None);
    off.disabled = true;
    fixture.host.send(
        To::Everyone,
        Message::AgentDefinitions {
            definitions: vec![a_definition("standard", None), off, {
                let mut copy = a_definition("standard copy", None);
                copy.account = Some("work".to_string());
                copy
            }],
        },
    );
    cx.run_until_parked();

    let (listed, startable, free) = fixture.state.read_with(cx, |state, _| {
        let settings = &state.workbench.settings;
        (
            settings.definitions.len(),
            settings
                .startable_definitions_in(Some(project))
                .into_iter()
                .map(|it| it.id)
                .collect::<Vec<_>>(),
            settings.free_definition_name("standard", None),
        )
    });

    assert_eq!(listed, 3, "every definition is still listed");
    assert_eq!(
        startable,
        vec!["standard".to_string(), "standard copy".to_string()],
        "the switched-off one is offered nowhere a run begins"
    );
    assert_eq!(
        free, "standard copy 2",
        "a clone never overwrites, so the interface picks a name that is free"
    );
}

/// A definition carrying `tags`, in the scope it was found in.
fn a_tagged_definition(
    id: &str,
    project: Option<ProjectId>,
    tags: &[&str],
) -> kubiq_proto::messages::AgentDefinition {
    kubiq_proto::messages::AgentDefinition {
        may_create_workspace: false,
        reach: Default::default(),
        delegates: Default::default(),
        token_budget: None,
        override_system_prompt: false,
        tags: tags.iter().map(|it| it.to_string()).collect(),
        ..a_definition(id, project)
    }
}

/// The Agents tab lists the project's own setups, a hairline, then the global ones — each under a
/// heading when both are there — and a start opened narrowed to tags offers only the definitions
/// carrying one, with no Harness tab to fall back to.
#[gpui::test]
fn the_agents_list_is_grouped_by_scope_and_narrowed_by_tags(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let project = fixture
        .state
        .read_with(cx, |state, cx| state.project(cx))
        .expect("the window holds a project");
    fixture.host.send(
        To::Everyone,
        Message::AgentDefinitions {
            definitions: vec![
                a_tagged_definition("standard", None, &[]),
                a_tagged_definition("runner", None, &["worker"]),
                a_tagged_definition("reviewer", Some(project), &["planner"]),
            ],
        },
    );
    cx.run_until_parked();

    fixture.with(cx, |state, window, cx| {
        state.open_new_agent(Default::default(), window, cx)
    });
    let labels = |cx: &mut TestAppContext| {
        fixture.state.read_with(cx, |state, cx| {
            let form = state.new_agent_form().expect("the form is up");
            target_control(state, form, cx)
                .0
                .into_iter()
                .map(|(label, _)| label.split(" \u{2014} ").next().unwrap_or("").to_string())
                .collect::<Vec<_>>()
        })
    };
    assert_eq!(
        labels(cx),
        vec![
            "This project",
            "reviewer",
            "",
            "Global",
            "standard",
            "runner"
        ],
        "the project's own first, then the global ones"
    );

    fixture.with(cx, |state, window, cx| {
        state.open_new_agent(
            kubiq::state::new_agent::NewAgentOpen {
                tags: Some(vec!["worker".to_string()]),
                ..Default::default()
            },
            window,
            cx,
        )
    });
    assert_eq!(
        labels(cx),
        vec!["runner"],
        "only what carries the tag, and no heading over a single group"
    );
    fixture.with(cx, |state, window, cx| {
        state.set_new_agent_tab(kubiq::state::new_agent::NewAgentTab::Harness, window, cx)
    });
    fixture.state.read_with(cx, |state, _| {
        let form = state.new_agent_form().expect("the form is up");
        assert_eq!(
            form.tab,
            kubiq::state::new_agent::NewAgentTab::Agents,
            "a narrowed start has no Harness tab"
        );
        assert_eq!(
            form.target,
            Some(Target::AgentDefinition("runner".to_string())),
            "and opens on the first definition that passes the filter"
        );
    });
}

/// The last start is remembered per project, scope included, and `autostart` starts it without
/// the dialog. A project with no start of its own falls back to the machine-wide one; with nothing
/// that resolves, the dialog is what the user gets.
#[gpui::test]
fn autostart_starts_this_projects_last_definition_without_the_dialog(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let project = fixture
        .state
        .read_with(cx, |state, cx| state.project(cx))
        .expect("the window holds a project");
    fixture.host.send(
        To::Everyone,
        Message::AgentTypes {
            agent_types: vec![a_shared_home_harness("claude-code", "Claude Code")],
        },
    );
    fixture.host.send(
        To::Everyone,
        Message::AgentDefinitions {
            definitions: vec![
                a_tagged_definition("standard", None, &[]),
                a_tagged_definition("reviewer", Some(project), &["worker"]),
            ],
        },
    );
    cx.run_until_parked();

    // The machine-wide start names a global definition; this project's names its own.
    fixture.state.update(cx, |state, _| {
        state.workbench.last_start = Some(prefs::LastStart {
            agent_type: "claude-code".to_string(),
            definition: Some("standard".to_string()),
            ..Default::default()
        });
        state.workbench.last_start_by_project.insert(
            project.to_string(),
            prefs::LastStart {
                agent_type: "claude-code".to_string(),
                definition: Some("reviewer".to_string()),
                definition_project: Some(project),
                ..Default::default()
            },
        );
    });
    let _ = fixture.said();

    fixture.with(cx, |state, window, cx| {
        state.open_new_agent(
            kubiq::state::new_agent::NewAgentOpen {
                autostart: true,
                ..Default::default()
            },
            window,
            cx,
        )
    });
    assert!(
        fixture
            .state
            .read_with(cx, |state, _| state.new_agent_form().is_none()),
        "a target resolved, so no dialog was left up"
    );
    let started: Vec<Option<String>> = fixture
        .said()
        .into_iter()
        .filter_map(|message| match message {
            Message::StartConversation { definition, .. } => Some(definition),
            _ => None,
        })
        .collect();
    assert_eq!(
        started,
        vec![Some("reviewer".to_string())],
        "this project's last start, not the machine-wide one"
    );

    // Narrowed to a tag nothing carries: nothing resolves, and the dialog is shown instead.
    fixture.with(cx, |state, window, cx| {
        state.open_new_agent(
            kubiq::state::new_agent::NewAgentOpen {
                tags: Some(vec!["coordinator".to_string()]),
                autostart: true,
                ..Default::default()
            },
            window,
            cx,
        )
    });
    assert!(
        fixture
            .state
            .read_with(cx, |state, _| state.new_agent_form().is_some()),
        "nothing resolved, so the dialog is up"
    );
    assert!(
        !fixture
            .said()
            .iter()
            .any(|message| matches!(message, Message::StartConversation { .. })),
        "and nothing was started"
    );
}

/// Add definition inside a project writes a project definition; the settings screen's own writes a
/// global one. The scope is the surface the form was opened from, never a pick inside it — and
/// an edit keeps the scope its definition was found in.
#[gpui::test]
fn the_definition_form_carries_the_scope_it_was_opened_from(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let project = fixture
        .state
        .read_with(cx, |state, cx| state.project(cx))
        .expect("the window holds a project");

    fixture.with(cx, |state, window, cx| {
        state.open_definition_form(None, Some(project), window, cx)
    });
    let scoped = fixture.state.read_with(cx, |state, _| {
        let form = state
            .workbench
            .settings
            .definition_form
            .as_ref()
            .expect("the form is up");
        form.as_definition("reviewer".to_string()).project
    });
    assert_eq!(
        scoped,
        Some(project),
        "a project's form writes a project definition"
    );

    fixture.with(cx, |state, window, cx| {
        state.open_definition_form(None, None, window, cx)
    });
    let global = fixture.state.read_with(cx, |state, _| {
        state
            .workbench
            .settings
            .definition_form
            .as_ref()
            .expect("the form is up")
            .as_definition("standard".to_string())
            .project
    });
    assert_eq!(
        global, None,
        "the settings screen writes a global definition"
    );

    // Editing keeps the scope the definition was found in, whatever the surface passes.
    fixture.with(cx, |state, window, cx| {
        state.open_definition_form(
            Some(a_definition("reviewer", Some(project))),
            None,
            window,
            cx,
        )
    });
    let edited = fixture.state.read_with(cx, |state, _| {
        state
            .workbench
            .settings
            .definition_form
            .as_ref()
            .expect("the form is up")
            .as_definition("reviewer".to_string())
            .project
    });
    assert_eq!(
        edited,
        Some(project),
        "an edit saves the definition back where it came from"
    );
}

/// The harness agents flag is the project's: it is sent as it is ticked and mirrored at once; the
/// form's Local agent tick only takes while the project shows its harness agents, and a local
/// agent the host lists is offered where a run begins while the flag is on — one with no harness
/// to run on drawn but not pickable, with the reason — and hidden once it is off (`D233`).
#[gpui::test]
fn the_harness_agents_flag_gates_local_agents(cx: &mut TestAppContext) {
    use kubiq_proto::projects::HarnessAgents;

    let fixture = Fixture::open(cx);
    let project = fixture
        .state
        .read_with(cx, |state, cx| state.project(cx))
        .expect("the window holds a project");
    let _ = fixture.said();

    // Off: the form's tick does not take.
    fixture.with(cx, |state, window, cx| {
        state.open_definition_form(None, Some(project), window, cx);
        state.toggle_new_agent_local(cx);
    });
    let local = fixture.state.read_with(cx, |state, _| {
        state
            .workbench
            .settings
            .definition_form
            .as_ref()
            .unwrap()
            .local
    });
    assert!(
        !local,
        "a project that lists no harness agents takes no local agent"
    );

    let on = HarnessAgents {
        show: true,
        sync: false,
    };
    fixture.with(cx, |state, _, cx| {
        state.set_project_harness_agents(project, on, cx)
    });
    let sent = fixture
        .said()
        .into_iter()
        .find_map(|message| match message {
            Message::SetProjectHarnessAgents {
                project_id,
                harness_agents,
            } if project_id == project => Some(harness_agents),
            _ => None,
        });
    assert_eq!(sent, Some(on), "the tick reached the host");
    let mirrored = fixture.state.read_with(cx, |state, _| {
        state
            .workbench
            .settings
            .definition_scope(project)
            .harness_agents
    });
    assert_eq!(mirrored, on, "and is mirrored before the host answers");

    fixture.with(cx, |state, _, cx| state.toggle_new_agent_local(cx));
    let written = fixture.state.read_with(cx, |state, _| {
        state
            .workbench
            .settings
            .definition_form
            .as_ref()
            .unwrap()
            .as_definition("helper".to_string())
    });
    assert!(written.local.is_some(), "now the form saves a local agent");

    let mut helper = a_definition("helper", Some(project));
    helper.local = Some(kubiq_proto::messages::LocalAgent {
        folders: vec!["one".to_string()],
    });
    let mut orphan = a_definition("orphan", Some(project));
    orphan.agent_type = String::new();
    orphan.local = Some(kubiq_proto::messages::LocalAgent::default());
    fixture.host.send(
        To::Everyone,
        Message::AgentDefinitions {
            definitions: vec![a_definition("standard", None), helper, orphan.clone()],
        },
    );
    cx.run_until_parked();
    let ids = |list: Vec<kubiq_proto::messages::AgentDefinition>| {
        list.into_iter().map(|it| it.id).collect::<Vec<_>>()
    };
    let (listed, startable, why) = fixture.state.read_with(cx, |state, _| {
        let settings = &state.workbench.settings;
        (
            ids(settings.definitions_in(Some(project))),
            ids(settings.startable_definitions_in(Some(project))),
            state.workbench.local_agent_unstartable(&orphan),
        )
    });
    assert_eq!(listed, vec!["helper", "orphan", "standard"]);
    assert_eq!(
        startable,
        vec!["helper", "orphan", "standard"],
        "a listed harness agent is something a run starts from"
    );
    assert_eq!(
        why.as_deref(),
        Some("orphan not startable: no kubiq-harness set and no default agent"),
        "one with no harness says why it cannot be picked"
    );

    fixture.with(cx, |state, _, cx| {
        state.set_project_harness_agents(project, HarnessAgents::default(), cx)
    });
    let startable = fixture.state.read_with(cx, |state, _| {
        let settings = &state.workbench.settings;
        ids(settings.startable_definitions_in(Some(project)))
    });
    assert_eq!(
        startable,
        vec!["standard"],
        "with the flag off no harness agent is offered"
    );
}

/// A harness that signs into an account's own config home (`D194`).
fn a_shared_home_harness(id: &str, label: &str) -> kubiq_proto::messages::AgentTypeInfo {
    kubiq_proto::messages::AgentTypeInfo {
        id: id.to_string(),
        label: label.to_string(),
        command: id.to_string(),
        available: true,
        chat: true,
        acp: false,
        modes: Vec::new(),
        unattended_mode: None,
        keeps_sessions: true,
        quota: Default::default(),
        shares_home: true,
        steers: false,
        device_login: false,
        native_logout: false,
        system_prompt: Default::default(),
    }
}

/// The whole of the restored sign-in, end to end: the modal names the identity, the send carries
/// the harness and that name, and the account the host answers with is the one the block draws.
///
/// The point of the assertion on `Accounts`: under `D194` the account is *made* by a sign-in that
/// ends cleanly, so a flow that reported success and left nothing listed would be the bug.
#[gpui::test]
fn a_sign_in_that_ends_cleanly_leaves_the_account_listed(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    fixture.host.send(
        To::Everyone,
        Message::AgentTypes {
            agent_types: vec![a_shared_home_harness("claude-code", "Claude Code")],
        },
    );
    cx.run_until_parked();
    let _ = fixture.said();

    fixture.with(cx, |state, window, cx| {
        state.open_harness_add(window, cx);
        state
            .login_account_input
            .update(cx, |field, cx| field.set_value("work", window, cx));
        state.pick_login_harness("claude-code".to_string(), window, cx);
        state.start_harness_login(cx);
    });

    let begun = fixture
        .said()
        .into_iter()
        .find_map(|message| match message {
            Message::BeginHarnessLogin {
                agent_type,
                account,
            } => Some((agent_type, account)),
            _ => None,
        })
        .expect("the sign-in was sent");
    assert_eq!(
        begun,
        ("claude-code".to_string(), "work".to_string()),
        "the send carries the harness picked and the name typed, and the name is never empty"
    );

    fixture.host.send(
        To::Everyone,
        Message::HarnessHomeSignedIn {
            agent_type: "claude-code".to_string(),
            account: "work".to_string(),
        },
    );
    fixture.host.send(
        To::Everyone,
        Message::Accounts {
            accounts: vec![kubiq_proto::messages::AccountInfo {
                id: "work".to_string(),
                logged_in: vec!["claude-code".to_string()],
                harnesses: vec!["claude-code".to_string()],
            }],
        },
    );
    cx.run_until_parked();

    fixture.state.read_with(cx, |state, _| {
        let login = state
            .workbench
            .settings
            .login
            .as_ref()
            .expect("the modal stays up to say how it went");
        assert!(
            matches!(
                login.step,
                kubiq::state::settings::LoginStep::Done {
                    signed_in: true,
                    ..
                }
            ),
            "a clean end draws the signed-in outcome"
        );
        assert_eq!(
            state.workbench.settings.accounts_for("claude-code")[0].id,
            "work",
            "the account exists from that moment, and can start the harness it signed in to"
        );
    });
}

/// A sign-in by code: the send is `BeginDeviceLogin`, the page and code the host answers with are
/// what the modal draws, and the outcome ends it the way a pane sign-in's does.
#[gpui::test]
fn a_sign_in_by_code_draws_the_code_then_the_outcome(cx: &mut TestAppContext) {
    use kubiq::state::settings::LoginStep;
    let fixture = Fixture::open(cx);
    let mut codex = a_shared_home_harness("codex", "Codex");
    codex.device_login = true;
    fixture.host.send(
        To::Everyone,
        Message::AgentTypes {
            agent_types: vec![codex],
        },
    );
    cx.run_until_parked();
    let _ = fixture.said();

    fixture.with(cx, |state, window, cx| {
        state.open_harness_add(window, cx);
        state
            .login_account_input
            .update(cx, |field, cx| field.set_value("work", window, cx));
        state.pick_login_harness("codex".to_string(), window, cx);
        state.start_device_login(cx);
    });
    assert!(
        fixture.said().into_iter().any(|message| matches!(
            message,
            Message::BeginDeviceLogin { ref agent_type, ref account }
                if agent_type == "codex" && account == "work"
        )),
        "the sign-in by code was sent"
    );

    fixture.host.send(
        To::Everyone,
        Message::HarnessDeviceCode {
            agent_type: "codex".to_string(),
            account: "work".to_string(),
            verification_url: "https://auth.example/device".to_string(),
            user_code: "ABCD-1234".to_string(),
        },
    );
    cx.run_until_parked();
    fixture.state.read_with(cx, |state, _| {
        let step = &state.workbench.settings.login.as_ref().unwrap().step;
        assert!(
            matches!(step, LoginStep::DeviceCode { user_code, .. } if user_code == "ABCD-1234"),
            "the code is drawn: {step:?}"
        );
    });

    fixture.host.send(
        To::Everyone,
        Message::HarnessHomeSignedIn {
            agent_type: "codex".to_string(),
            account: "work".to_string(),
        },
    );
    cx.run_until_parked();
    fixture.state.read_with(cx, |state, _| {
        let step = &state.workbench.settings.login.as_ref().unwrap().step;
        assert!(matches!(
            step,
            LoginStep::Done {
                signed_in: true,
                ..
            }
        ));
    });
}

/// Signing one entry out keeps it in the list and takes it out of the pickers. The entries of other
/// harnesses with the same name do not change.
#[gpui::test]
fn signing_out_keeps_the_entry(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    fixture.host.send(
        To::Everyone,
        Message::Accounts {
            accounts: vec![kubiq_proto::messages::AccountInfo {
                id: "work".to_string(),
                logged_in: vec!["claude-code".to_string(), "codex".to_string()],
                harnesses: vec!["claude-code".to_string(), "codex".to_string()],
            }],
        },
    );
    cx.run_until_parked();
    let _ = fixture.said();

    fixture.with(cx, |state, _, cx| {
        state.sign_out("codex".to_string(), "work".to_string(), cx);
    });

    let signed_out = fixture
        .said()
        .into_iter()
        .find_map(|message| match message {
            Message::SignOutHarness {
                agent_type,
                account,
            } => Some((agent_type, account)),
            _ => None,
        })
        .expect("the sign-out was sent");
    assert_eq!(
        signed_out,
        ("codex".to_string(), "work".to_string()),
        "the send names the one entry to sign out"
    );

    fixture.host.send(
        To::Everyone,
        Message::Accounts {
            accounts: vec![kubiq_proto::messages::AccountInfo {
                id: "work".to_string(),
                logged_in: vec!["claude-code".to_string()],
                harnesses: vec!["claude-code".to_string(), "codex".to_string()],
            }],
        },
    );
    cx.run_until_parked();

    fixture.state.read_with(cx, |state, _| {
        assert_eq!(
            state.workbench.settings.accounts[0].logged_in,
            vec!["claude-code".to_string()],
            "one sign-in shorter"
        );
        assert!(
            state.workbench.settings.is_entry("codex", "work"),
            "the entry stays"
        );
        assert!(
            state.workbench.settings.accounts_for("codex").is_empty(),
            "and no picker offers it for the harness it signed out of"
        );
    });
}

/// The status of an entry goes to the window that asked. A window that did not ask sees the change
/// in the account list, and drops what it held.
#[gpui::test]
fn a_status_that_disagrees_with_the_account_list_goes(cx: &mut TestAppContext) {
    use kubiq_proto::messages::{AccountInfo, LoginStatus};
    let fixture = Fixture::open(cx);
    let list = |logged_in: &[&str]| Message::Accounts {
        accounts: vec![AccountInfo {
            id: "work".to_string(),
            logged_in: logged_in.iter().map(|id| id.to_string()).collect(),
            harnesses: vec!["claude-code".to_string()],
        }],
    };
    let status = |account: &str, status| Message::HarnessLoginStatus {
        agent_type: "claude-code".to_string(),
        account: account.to_string(),
        status,
    };
    let key = |account: &str| ("claude-code".to_string(), account.to_string());

    fixture.host.send(To::Everyone, list(&["claude-code"]));
    fixture
        .host
        .send(To::Everyone, status("work", LoginStatus::Unknown));
    fixture
        .host
        .send(To::Everyone, status("", LoginStatus::Unknown));
    fixture.host.send(To::Everyone, list(&["claude-code"]));
    cx.run_until_parked();
    fixture.state.read_with(cx, |state, _| {
        assert!(state.workbench.settings.statuses.contains_key(&key("work")));
    });

    // Signed out in another window, then in again.
    fixture.host.send(To::Everyone, list(&[]));
    cx.run_until_parked();
    fixture.state.read_with(cx, |state, _| {
        let statuses = &state.workbench.settings.statuses;
        assert!(!statuses.contains_key(&key("work")));
        assert!(statuses.contains_key(&key("")), "the default entry stays");
    });
    fixture
        .host
        .send(To::Everyone, status("work", LoginStatus::Missing));
    fixture.host.send(To::Everyone, list(&["claude-code"]));
    cx.run_until_parked();
    fixture.state.read_with(cx, |state, _| {
        assert!(!state.workbench.settings.statuses.contains_key(&key("work")));
    });
}

/// A harness that is installed but that nobody has signed an account into is still offered — on
/// its own default configuration, which is what it runs on and the only answer it has.
///
/// `claude-code` has a named entry too, and keeps its default one: running a harness on the user's
/// own configuration is an answer it has whether or not named entries exist for it.
#[gpui::test]
fn an_installed_harness_with_no_account_is_offered(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    fixture.host.send(
        To::Everyone,
        Message::AgentTypes {
            agent_types: vec![
                a_shared_home_harness("claude-code", "Claude Code"),
                a_shared_home_harness("codex", "Codex"),
            ],
        },
    );
    fixture.host.send(
        To::Everyone,
        Message::Accounts {
            accounts: vec![kubiq_proto::messages::AccountInfo {
                id: "work".to_string(),
                logged_in: vec!["claude-code".to_string()],
                harnesses: vec!["claude-code".to_string()],
            }],
        },
    );
    cx.run_until_parked();

    fixture.state.read_with(cx, |state, _| {
        let accounts = state.workbench.settings.accounts.clone();
        assert_eq!(
            state.workbench.harness_choices(&accounts, &[], None),
            vec![
                HarnessChoice::Harness(0),
                HarnessChoice::Pair {
                    harness: 0,
                    account: "work".to_string(),
                },
                HarnessChoice::Harness(1),
            ],
            "each harness's default entry, then its named ones"
        );
    });
}

/// An ACP harness that is a second wire onto a tool with a native one is offered nowhere while its
/// switch is off, and offered like any other harness once it is on — and the switch is persisted
/// on the interface's own layer, the way every other UI setting is.
///
/// The gate is one question (`WorkbenchState::harness_offered`) asked by every surface that offers
/// a harness to run, so the list a frame draws and the list a pick resolves against cannot
/// disagree. The harness's **row on the Harnesses settings list is gated too** — reversing the
/// earlier call to keep it: `ui::settings::harness_list` draws only where
/// `!acp_sibling_gated`, so a gated sibling disappears from Installed as well and only its
/// `Enable <tool> ACP` switch still names it — see
/// [`installed_hides_a_gated_acp_sibling_and_shows_it_once_enabled`].
///
/// The surfaces are `harness_choices` (the target picker, and `ui::new_agent::pair_rows` behind
/// `Customize`, both of which read nothing else), `last_start_target` and `can_write_definition`,
/// all over `offered_entries`, and the add form's pills, which filter on `harness_offered`. The two
/// UI row builders are render functions and are asserted through the one list they are built from; what
/// `Add agent` does about all this is
/// [`a_definition_is_still_writable_beside_a_gated_sibling`] and
/// [`add_agent_is_unavailable_where_the_only_harness_is_gated`].
#[gpui::test]
fn an_acp_sibling_is_gated_out_of_every_selection_surface(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    fixture.host.send(
        To::Everyone,
        Message::AgentTypes {
            agent_types: vec![a_shared_home_harness("claude-code", "Claude Code"), {
                let mut it = a_shared_home_harness("claude-code-acp", "Claude Code (ACP)");
                it.acp = true;
                it
            }],
        },
    );
    cx.run_until_parked();
    let _ = fixture.said();

    fixture.state.read_with(cx, |state, _| {
        assert!(
            state.workbench.settings.ui.acp_enabled.is_empty(),
            "off is the default, with no settings file having said so"
        );
        assert_eq!(
            state.workbench.harness_choices(&[], &[], None),
            vec![HarnessChoice::Harness(0),],
            "the native wire is the only row; the ACP one is not even drawn disabled"
        );
        // The sign-in pill picker's own filter, and the one `last_start_target` asks before it
        // reopens a remembered start on a harness.
        assert!(
            !state
                .workbench
                .harness_offered(&state.workbench.agent_types[1]),
            "nothing that offers a harness to run may list it"
        );
        assert!(
            state
                .workbench
                .harness_offered(&state.workbench.agent_types[0]),
            "the native wire is offered everywhere"
        );
        assert_eq!(
            state
                .workbench
                .acp_siblings()
                .iter()
                .map(|it| it.id.clone())
                .collect::<Vec<_>>(),
            vec!["claude-code-acp".to_string()],
            "but it still has a row on the Harnesses list, which is where its switch is"
        );
    });

    fixture.state.update(cx, |state, cx| {
        state.toggle_acp_harness("claude-code-acp".to_string(), cx)
    });
    cx.run_until_parked();

    let written = fixture
        .said()
        .into_iter()
        .find_map(|message| match message {
            Message::SetSettings {
                layer: SettingsLayer::Ui,
                value,
            } => Some(value),
            _ => None,
        })
        .expect("the switch wrote the interface layer");
    let sent = settings::decode(&written).expect("a readable blob");
    assert!(
        sent.acp_enabled.contains("claude-code-acp"),
        "the switch persisted the harness it turned on, not just the flag it holds"
    );

    fixture.state.read_with(cx, |state, _| {
        assert_eq!(
            state.workbench.harness_choices(&[], &[], None),
            vec![HarnessChoice::Harness(0), HarnessChoice::Harness(1),],
            "on, it is a harness like any other"
        );
        assert!(
            state
                .workbench
                .harness_offered(&state.workbench.agent_types[1]),
            "and the pill picker and the remembered start see it too"
        );
    });
}

/// The Harnesses settings page's `Installed` list draws no row for an ACP sibling whose switch is
/// off, and the row comes back the moment the switch is turned on.
///
/// `ui::settings::harness_list` is a private render function, so this asserts the exact predicate
/// it filters on (`!WorkbenchState::acp_sibling_gated`) rather than the rendered tree — the same
/// level every other test in this file works at, and the one the `kubiq-ui` skill asks for. The
/// switch itself is on the native tool's edit page, whatever it says
/// (`WorkbenchState::acp_siblings`, asserted above), so that turning one back on stays possible.
#[gpui::test]
fn installed_hides_a_gated_acp_sibling_and_shows_it_once_enabled(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    fixture.host.send(
        To::Everyone,
        Message::AgentTypes {
            agent_types: vec![a_shared_home_harness("claude-code", "Claude Code"), {
                let mut it = a_shared_home_harness("claude-code-acp", "Claude Code (ACP)");
                it.acp = true;
                it
            }],
        },
    );
    cx.run_until_parked();
    let _ = fixture.said();

    let installed_rows = |state: &AppState| {
        state
            .workbench
            .agent_types
            .iter()
            .filter(|info| !state.workbench.acp_sibling_gated(info))
            .map(|info| info.id.clone())
            .collect::<Vec<_>>()
    };

    fixture.state.read_with(cx, |state, _| {
        assert_eq!(
            installed_rows(state),
            vec!["claude-code".to_string()],
            "off, the ACP sibling draws no row under Installed"
        );
        // Its switch still draws, whatever the row above does.
        assert_eq!(
            state
                .workbench
                .acp_siblings()
                .iter()
                .map(|it| it.id.clone())
                .collect::<Vec<_>>(),
            vec!["claude-code-acp".to_string()],
            "the Enable ... ACP switch keeps drawing so turning it back on stays possible"
        );
    });

    fixture.state.update(cx, |state, cx| {
        state.toggle_acp_harness("claude-code-acp".to_string(), cx)
    });
    cx.run_until_parked();
    let _ = fixture.said();

    fixture.state.read_with(cx, |state, _| {
        assert_eq!(
            installed_rows(state),
            vec!["claude-code".to_string(), "claude-code-acp".to_string()],
            "on, the row is back under Installed"
        );
    });
}

/// A definition already written against a gated ACP harness opens its form **on that harness**,
/// not on the placeholder.
///
/// Gating removes the harness from the list a new answer is chosen from, and keeping such a
/// definition working is the deliberate half of that. But the form's trigger is resolved by
/// finding its value among the rows it drew, so a value no row carried fell back to "Choose a
/// harness…" — the form reporting itself empty while `agent_type` still held the harness, and a
/// user filling the apparently-empty row silently re-targeting the definition. `harness_choices`
/// pins what the form holds under `Already chosen`, so draw and pick stay one list.
///
/// Asserted where the form stands: `ui::new_agent::target_control` is what the definition form's
/// harness control is drawn from — `pair_rows` is the *second* control, drawn only behind
/// `Customize` on a start — and what it says on the trigger is the thing that was wrong.
#[gpui::test]
fn a_definition_on_a_gated_harness_opens_on_it(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    fixture.host.send(
        To::Everyone,
        Message::AgentTypes {
            agent_types: vec![a_shared_home_harness("claude-code", "Claude Code"), {
                let mut it = a_shared_home_harness("claude-code-acp", "Claude Code (ACP)");
                it.acp = true;
                it
            }],
        },
    );
    cx.run_until_parked();

    let mut definition = a_definition("reviewer", None);
    definition.agent_type = "claude-code-acp".to_string();
    fixture.with(cx, |state, window, cx| {
        state.open_definition_form(Some(definition), None, window, cx)
    });

    fixture.state.read_with(cx, |state, cx| {
        let form = state
            .workbench
            .settings
            .definition_form
            .as_ref()
            .expect("the form is up");
        assert_eq!(
            form.agent_type, "claude-code-acp",
            "the form still holds what the definition named"
        );
        let (rows, trigger) = target_control(state, form, cx);
        assert_eq!(
            rows.iter()
                .map(|(label, _)| label.as_str())
                .collect::<Vec<_>>(),
            vec!["Claude Code", "", "Already chosen", "Claude Code (ACP)"],
            "the gated harness is a row again, under a heading that says it is not on offer"
        );
        assert_eq!(
            trigger, "Claude Code (ACP)",
            "and the control names it instead of falling back to the placeholder"
        );
    });

    // Nothing is pinned twice: with the switch on, the harness is an ordinary row and the
    // `Already chosen` group does not appear beside it.
    fixture.state.update(cx, |state, cx| {
        state.toggle_acp_harness("claude-code-acp".to_string(), cx)
    });
    cx.run_until_parked();
    fixture.state.read_with(cx, |state, _| {
        assert_eq!(
            state
                .workbench
                .harness_choices(&[], &[], Some(("claude-code-acp", None))),
            vec![HarnessChoice::Harness(0), HarnessChoice::Harness(1),],
            "a held answer the list already offers is not pinned a second time"
        );
    });
}

/// `Add agent` is drawn unavailable where the only installed harness is one no picker offers.
///
/// The predicate behind it answered "any harness is available", which a gated ACP sibling
/// satisfies — so the button stayed live and opened a form with an empty harness picker and
/// nothing saying why. It asks `harness_offered` now, the same question the pickers ask, and the
/// tooltip names the switch that is one section up on the screen the button is on.
#[gpui::test]
fn add_agent_is_unavailable_where_the_only_harness_is_gated(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    fixture.host.send(
        To::Everyone,
        Message::AgentTypes {
            agent_types: vec![
                {
                    // Listed, so the ACP one is a *sibling* and gated, but not installed here.
                    let mut it = a_shared_home_harness("claude-code", "Claude Code");
                    it.available = false;
                    it
                },
                {
                    let mut it = a_shared_home_harness("claude-code-acp", "Claude Code (ACP)");
                    it.acp = true;
                    it
                },
            ],
        },
    );
    cx.run_until_parked();

    fixture.state.read_with(cx, |state, _| {
        assert!(
            !state.can_write_definition(),
            "the one installed harness is offered nowhere, so the form has nothing to name"
        );
    });

    fixture.state.update(cx, |state, cx| {
        state.toggle_acp_harness("claude-code-acp".to_string(), cx)
    });
    cx.run_until_parked();

    fixture.state.read_with(cx, |state, _| {
        assert!(
            state.can_write_definition(),
            "switched on, it is a harness a definition may name"
        );
    });
}

/// A definition naming a harness this machine has **not installed** opens on it too, and says so
/// on the control rather than on the placeholder (`G386`).
///
/// The row stays unpickable — "not installed" is what a disabled row says, and writing the
/// definition back onto a harness that is not there is not an answer worth offering — so the value
/// behind it is `None` and no amount of searching the rows' values will find it. The trigger is
/// resolved from what the *form* holds instead, which is the only thing that knows.
#[gpui::test]
fn a_definition_on_an_uninstalled_harness_names_it_on_the_trigger(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    fixture.host.send(
        To::Everyone,
        Message::AgentTypes {
            agent_types: vec![a_shared_home_harness("codex", "Codex"), {
                let mut it = a_shared_home_harness("claude-code", "Claude Code");
                it.available = false;
                it
            }],
        },
    );
    cx.run_until_parked();

    fixture.with(cx, |state, window, cx| {
        state.open_definition_form(Some(a_definition("reviewer", None)), None, window, cx)
    });

    fixture.state.read_with(cx, |state, cx| {
        let form = state
            .workbench
            .settings
            .definition_form
            .as_ref()
            .expect("the form is up");
        let (rows, trigger) = target_control(state, form, cx);
        assert_eq!(
            rows,
            vec![
                (
                    "Codex".to_string(),
                    Some(Target::Harness {
                        agent_type: "codex".to_string(),
                        account: None,
                    })
                ),
                ("Claude Code".to_string(), None),
            ],
            "the uninstalled harness is drawn, disabled, in its place in the list"
        );
        assert_eq!(
            trigger, "Claude Code",
            "and the control names what the form holds, unpickable row and all"
        );
    });
}

/// Picking the harness the form already holds changes nothing else.
///
/// It reads as a harmless click — the `Already chosen` row exists to be the one you already hold —
/// and it rebuilt the form from defaults: the model, the level, the mode, the subagent cap, the
/// MCPs, the skills, the prompt, the description, the scope and the switched-off flag all went,
/// and a definition form then saved that over the definition being edited. Picking a *different*
/// harness still drops them, which is the other half of the same guard.
#[gpui::test]
fn picking_the_harness_the_form_holds_leaves_every_other_answer_alone(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    fixture.host.send(
        To::Everyone,
        Message::AgentTypes {
            agent_types: vec![
                a_shared_home_harness("claude-code", "Claude Code"),
                a_shared_home_harness("codex", "Codex"),
            ],
        },
    );
    cx.run_until_parked();

    let mut definition = a_definition("reviewer", None);
    definition.model = Some("opus".to_string());
    definition.thinking = Some("high".to_string());
    definition.mode = Some("plan".to_string());
    definition.max_subagents = Some(3);
    definition.mcps = vec!["files".to_string()];
    definition.skills = vec!["review".to_string()];
    definition.prompt = Some("Review the diff.".to_string());
    definition.description = Some("The reviewer.".to_string());
    definition.disabled = true;
    fixture.with(cx, |state, window, cx| {
        state.open_definition_form(Some(definition), None, window, cx)
    });

    let held = Target::Harness {
        agent_type: "claude-code".to_string(),
        account: None,
    };
    fixture.with(cx, |state, window, cx| {
        state.pick_new_agent_target(held.clone(), window, cx)
    });

    fixture.state.read_with(cx, |state, _| {
        let form = state
            .workbench
            .settings
            .definition_form
            .as_ref()
            .expect("the form is still up");
        assert_eq!(
            form.target.as_ref(),
            Some(&held),
            "still on the same answer"
        );
        assert_eq!(form.model.as_deref(), Some("opus"));
        assert_eq!(form.thinking.as_deref(), Some("high"));
        assert_eq!(form.mode.as_deref(), Some("plan"));
        assert_eq!(form.max_subagents, Some(3));
        assert_eq!(form.mcps, vec!["files".to_string()]);
        assert_eq!(form.skills, vec!["review".to_string()]);
        assert_eq!(form.prompt, "Review the diff.");
        assert_eq!(form.description, "The reviewer.");
        assert!(form.disabled, "and it is still switched off");
    });

    // The other half: a different harness owns none of those answers, so they go.
    fixture.with(cx, |state, window, cx| {
        state.pick_new_agent_target(
            Target::Harness {
                agent_type: "codex".to_string(),
                account: None,
            },
            window,
            cx,
        )
    });
    fixture.state.read_with(cx, |state, _| {
        let form = state
            .workbench
            .settings
            .definition_form
            .as_ref()
            .expect("the form is still up");
        assert_eq!(form.agent_type, "codex");
        assert_eq!(
            form.model, None,
            "a model belongs to the harness that offered it"
        );
        assert_eq!(
            form.prompt, "Review the diff.",
            "while the agent prompt is not the harness's, so it stays"
        );
    });
}

/// The enable/disable toggle flips `disabled` and nothing else: the workspace grant stays.
#[gpui::test]
fn toggling_a_definition_keeps_its_workspace_grant(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    fixture.said();
    let mut definition = a_definition("reviewer", None);
    definition.may_create_workspace = true;
    definition.reach = kubiq_proto::messages::AgentReach::Kubiq;
    fixture.with(cx, |state, _, cx| {
        state.toggle_definition_disabled(definition, cx)
    });
    let saved = fixture.said().into_iter().find_map(|m| match m {
        Message::SaveAgentDefinition { definition, .. } => Some(definition),
        _ => None,
    });
    let saved = saved.expect("the toggle saves the definition");
    assert!(saved.disabled, "it is switched off");
    assert!(saved.may_create_workspace, "and keeps its workspace grant");
    assert_eq!(saved.reach, kubiq_proto::messages::AgentReach::Kubiq);
}

/// A gated ACP sibling beside an installed native wire takes nothing away from `Add agent`.
///
/// The companion to [`add_agent_is_unavailable_where_the_only_harness_is_gated`]: gating is about
/// which harness may be *named*, and one that may be is enough.
#[gpui::test]
fn a_definition_is_still_writable_beside_a_gated_sibling(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    fixture.host.send(
        To::Everyone,
        Message::AgentTypes {
            agent_types: vec![a_shared_home_harness("claude-code", "Claude Code"), {
                let mut it = a_shared_home_harness("claude-code-acp", "Claude Code (ACP)");
                it.acp = true;
                it
            }],
        },
    );
    cx.run_until_parked();

    fixture.state.read_with(cx, |state, _| {
        assert!(
            !state
                .workbench
                .harness_offered(&state.workbench.agent_types[1]),
            "the ACP wire is gated"
        );
        assert!(
            state.can_write_definition(),
            "a definition can still be written \u{2014} the native wire is installed"
        );
    });
}

/// `Add agent` is drawn unavailable where the only installed harness cannot hold a conversation,
/// and the sentence on it says that rather than naming a fix that does not exist.
///
/// `harness_offered` answers only the ACP question, so the predicate that asked it alone still
/// said yes for a harness with no structured bridge — `harness_choices` drops those, so the form
/// opened on an empty picker under a note telling the user to install a harness or switch on an
/// ACP wire, both impossible: it *is* installed and it has no ACP wire. The predicate is the
/// list's own now, terms and all.
#[gpui::test]
fn add_agent_is_unavailable_where_the_only_harness_cannot_converse(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    fixture.host.send(
        To::Everyone,
        Message::AgentTypes {
            agent_types: vec![{
                let mut it = a_shared_home_harness("grok", "Grok");
                it.chat = false;
                it
            }],
        },
    );
    cx.run_until_parked();

    fixture.state.read_with(cx, |state, _| {
        assert!(
            state.workbench.harness_choices(&[], &[], None).is_empty(),
            "nothing is on offer, which is what the button has to agree with"
        );
        assert!(
            !state.can_write_definition(),
            "so the form would open on an empty picker"
        );
        assert!(
            state.no_harness_reason().contains("need a chat harness"),
            "and the sentence says a chat harness is missing, not just any harness: {}",
            state.no_harness_reason()
        );
    });
}

/// The Dashboard shows the plan of every entry on offer, so it asks for each with no agent running:
/// not for a hidden one, nor for a harness that states no limit.
#[gpui::test]
fn the_dashboard_asks_the_plan_of_every_entry_on_offer_once(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let probed = |id: &str| {
        let mut info = a_shared_home_harness(id, id);
        info.quota = kubiq_proto::quota::QuotaSource::Probe;
        info
    };
    fixture.host.send(
        To::Everyone,
        Message::AgentTypes {
            agent_types: vec![
                probed("codex"),
                probed("copilot"),
                a_shared_home_harness("opencode", "OpenCode"),
            ],
        },
    );
    fixture.host.send(
        To::Everyone,
        Message::Accounts {
            accounts: vec![kubiq_proto::messages::AccountInfo {
                id: "work".to_string(),
                logged_in: vec!["codex".to_string()],
                harnesses: vec!["codex".to_string()],
            }],
        },
    );
    cx.run_until_parked();
    fixture.state.update(cx, |state, cx| {
        state.toggle_harness_hidden("copilot".to_string(), String::new(), cx)
    });
    let _ = fixture.said();

    fixture.state.update(cx, |state, cx| {
        state.set_rail_mode(kubiq::state::RailMode::CONTROL, cx)
    });
    cx.run_until_parked();
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(5));
    cx.run_until_parked();
    let asked: Vec<(String, String)> = fixture
        .said()
        .into_iter()
        .filter_map(|it| match it {
            Message::QueryQuota {
                account, harness, ..
            } => Some((harness, account)),
            _ => None,
        })
        .collect();
    let pair = |harness: &str, account: &str| (harness.to_string(), account.to_string());
    assert_eq!(asked, vec![pair("codex", ""), pair("codex", "work")]);
}

/// The page asks the host to read each harness, and keeps why one could not be read until a later
/// read works.
#[gpui::test]
fn a_harness_that_cannot_be_read_says_why_until_it_can(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    fixture.host.send(
        To::Everyone,
        Message::AgentTypes {
            agent_types: vec![a_shared_home_harness("codex", "Codex")],
        },
    );
    cx.run_until_parked();
    let _ = fixture.said();
    let asked = |said: Vec<Message>| {
        said.iter()
            .filter(|it| {
                matches!(it, Message::ListHarnessCatalogue { agent_type, account: None } if agent_type == "codex")
            })
            .count()
    };
    fixture.state.update(cx, |state, cx| {
        state.toggle_settings(cx);
        state.set_settings_nav(
            kubiq::state::settings::SettingsSection(kubiq::ext::ids::HARNESSES),
            cx,
        );
        // A second question while the first is out would run the harness twice.
        state.refresh_harness("codex".to_string(), String::new(), cx);
    });
    assert_eq!(asked(fixture.said()), 1);

    let answer = |error: Option<&str>| Message::HarnessCatalogue {
        agent_type: "codex".to_string(),
        account: None,
        models: Vec::new(),
        last_model: String::new(),
        last_thinking: String::new(),
        error: error.map(str::to_string),
    };
    fixture
        .host
        .send(To::Everyone, answer(Some("`codex --version` failed")));
    cx.run_until_parked();
    fixture.state.read_with(cx, |state, _| {
        assert_eq!(
            state.workbench.settings.harness_errors["codex"],
            "`codex --version` failed"
        );
    });

    fixture.state.update(cx, |state, cx| {
        state.refresh_harness("codex".to_string(), String::new(), cx)
    });
    assert_eq!(asked(fixture.said()), 1, "Refresh reads the harness again");
    fixture.host.send(To::Everyone, answer(None));
    cx.run_until_parked();
    fixture.state.read_with(cx, |state, _| {
        assert!(state.workbench.settings.harness_errors.is_empty());
    });
}

/// Hiding an entry takes it out of the agent dialogs and is written on the interface layer. The
/// one entry left hidden is what `Add agent` then blames.
#[gpui::test]
fn hiding_an_entry_is_persisted_and_leaves_the_agent_dialogs(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    fixture.host.send(
        To::Everyone,
        Message::AgentTypes {
            agent_types: vec![a_shared_home_harness("claude-code", "Claude Code")],
        },
    );
    cx.run_until_parked();
    let _ = fixture.said();

    fixture.state.update(cx, |state, cx| {
        state.toggle_harness_hidden("claude-code".to_string(), String::new(), cx)
    });
    let written = fixture
        .said()
        .into_iter()
        .find_map(|message| match message {
            Message::SetSettings {
                layer: SettingsLayer::Ui,
                value,
            } => Some(value),
            _ => None,
        })
        .expect("the switch wrote the interface layer");
    let sent = settings::decode(&written).expect("a readable blob");
    assert!(
        sent.hidden_harnesses
            .contains(&("claude-code".to_string(), String::new()))
    );
    fixture.state.read_with(cx, |state, _| {
        assert!(state.workbench.harness_choices(&[], &[], None).is_empty());
        assert!(!state.can_write_definition());
        assert_eq!(
            state.no_harness_reason(),
            "Every harness is hidden. Show one in Harnesses."
        );
    });

    fixture.state.update(cx, |state, cx| {
        state.toggle_harness_hidden("claude-code".to_string(), String::new(), cx)
    });
    fixture.state.read_with(cx, |state, _| {
        assert!(state.can_write_definition(), "shown again");
    });
}

/// The default entry has the named one's commands: it signs in, reports, refreshes and signs out
/// under an empty name, and its status survives the next `Accounts` answer.
#[gpui::test]
fn the_default_entry_signs_in_and_out_like_a_named_one(cx: &mut TestAppContext) {
    use kubiq_proto::messages::LoginStatus;
    let fixture = Fixture::open(cx);
    fixture.host.send(
        To::Everyone,
        Message::AgentTypes {
            agent_types: vec![a_shared_home_harness("claude-code", "Claude Code")],
        },
    );
    cx.run_until_parked();
    let _ = fixture.said();

    fixture.state.update(cx, |state, cx| {
        state.sign_in_harness("claude-code".to_string(), String::new(), false, cx)
    });
    assert!(fixture.said().iter().any(|message| matches!(
        message,
        Message::BeginHarnessLogin { agent_type, account }
            if agent_type == "claude-code" && account.is_empty()
    )));
    fixture.host.send(
        To::Everyone,
        Message::HarnessHomeSignedIn {
            agent_type: "claude-code".to_string(),
            account: String::new(),
        },
    );
    cx.run_until_parked();
    assert!(
        fixture.said().iter().any(|message| matches!(
            message,
            Message::CheckHarnessLogin { account, .. } if account.is_empty()
        )),
        "the status on screen is from before the sign-in, so it is asked again"
    );
    fixture.host.send(
        To::Everyone,
        Message::HarnessLoginStatus {
            agent_type: "claude-code".to_string(),
            account: String::new(),
            status: LoginStatus::Unknown,
        },
    );
    fixture.host.send(
        To::Everyone,
        Message::Accounts {
            accounts: Vec::new(),
        },
    );
    cx.run_until_parked();
    fixture.state.read_with(cx, |state, _| {
        let key = ("claude-code".to_string(), String::new());
        let settings = &state.workbench.settings;
        assert_eq!(settings.statuses.get(&key), Some(&LoginStatus::Unknown));
        assert!(settings.harness_refreshing.is_empty(), "the refresh ended");
    });

    fixture.state.update(cx, |state, cx| {
        state.sign_out("claude-code".to_string(), String::new(), cx)
    });
    assert!(fixture.said().iter().any(|message| matches!(
        message,
        Message::SignOutHarness { account, .. } if account.is_empty()
    )));
}

/// One default entry per harness, and no two entries of one name: the add form says which rule
/// stops it. A harness that is not installed gets its default entry from a command.
#[gpui::test]
fn the_add_form_makes_one_default_entry_and_no_twin(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    fixture.host.send(
        To::Everyone,
        Message::AgentTypes {
            agent_types: vec![a_shared_home_harness("claude-code", "Claude Code"), {
                let mut it = a_shared_home_harness("codex", "Codex");
                it.available = false;
                it
            }],
        },
    );
    fixture.host.send(
        To::Everyone,
        Message::Accounts {
            accounts: vec![kubiq_proto::messages::AccountInfo {
                id: "work".to_string(),
                logged_in: Vec::new(),
                harnesses: vec!["claude-code".to_string()],
            }],
        },
    );
    cx.run_until_parked();

    fixture.with(cx, |state, window, cx| {
        state.open_harness_add(window, cx);
        assert_eq!(
            state.harness_form_problem(cx).as_deref(),
            Some("Pick a harness first.")
        );
        state.pick_login_harness("claude-code".to_string(), window, cx);
        state
            .login_account_input
            .update(cx, |field, cx| field.set_value("work", window, cx));
        assert_eq!(
            state.harness_form_problem(cx).as_deref(),
            Some("Claude Code already has an entry named work.")
        );
        state.set_harness_named(false, cx);
        assert_eq!(
            state.harness_form_problem(cx).as_deref(),
            Some("Claude Code already has its default entry.")
        );

        state.pick_login_harness("codex".to_string(), window, cx);
        assert_eq!(
            state.harness_form_problem(cx).as_deref(),
            Some("Set the command that starts Codex."),
            "the missing default entry is what is offered first"
        );
        state
            .login_command_input
            .update(cx, |field, cx| field.set_value("/opt/codex", window, cx));
        state.save_harness_entry(cx);
        assert!(state.workbench.settings.login.is_none());
        assert!(
            state
                .workbench
                .harness_entries()
                .contains(&(1, String::new())),
            "and it is in the list from then on"
        );
    });
}

/// A rename names the one entry, and a hidden one stays hidden under its new name. A delete names
/// the one entry too, and the default entry has none.
#[gpui::test]
fn an_entry_is_renamed_and_deleted_on_its_own(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    fixture.host.send(
        To::Everyone,
        Message::AgentTypes {
            agent_types: vec![a_shared_home_harness("codex", "Codex")],
        },
    );
    cx.run_until_parked();
    let _ = fixture.said();

    fixture.with(cx, |state, window, cx| {
        state.toggle_harness_hidden("codex".to_string(), "work".to_string(), cx);
        state.open_harness_entry("codex".to_string(), "work".to_string(), window, cx);
        state
            .login_account_input
            .update(cx, |field, cx| field.set_value("office", window, cx));
        state.save_harness_entry(cx);
        assert!(state.workbench.entry_hidden("codex", "office"));
    });
    assert!(fixture.said().iter().any(|message| matches!(
        message,
        Message::RenameHarness { agent_type, account, new_account }
            if agent_type == "codex" && account == "work" && new_account == "office"
    )));

    fixture.with(cx, |state, window, cx| {
        state.open_harness_entry("codex".to_string(), "office".to_string(), window, cx);
        state.delete_harness_entry(cx);
        assert!(!state.workbench.entry_hidden("codex", "office"));
        state.open_harness_entry("codex".to_string(), String::new(), window, cx);
        state.delete_harness_entry(cx);
    });
    let deleted: Vec<_> = fixture
        .said()
        .into_iter()
        .filter_map(|message| match message {
            Message::DeleteHarness {
                agent_type,
                account,
            } => Some((agent_type, account)),
            _ => None,
        })
        .collect();
    assert_eq!(deleted, [("codex".to_string(), "office".to_string())]);
}

/// A registry agent that was not found is made findable from its own row: `Locate…` opens the
/// command editor on its id, and saving writes `agent_commands[id]`, adds the id to `acp_agents`
/// and asks for the registry again — all through the settings messages.
#[gpui::test]
fn locating_a_registry_agent_writes_its_command_and_adds_it(cx: &mut TestAppContext) {
    use kubiq_proto::messages::{AcpRegistryAgent, AcpRegistryStatus};

    let fixture = Fixture::open(cx);
    fixture.host.send(
        To::Everyone,
        Message::AcpRegistryChecked {
            agents: vec![AcpRegistryAgent {
                id: "gemini".to_string(),
                name: "Gemini".to_string(),
                version: "1.0.0".to_string(),
                description: String::new(),
                status: AcpRegistryStatus::NotInstalled,
                detail: String::new(),
                builtin: None,
                verified: false,
                update: None,
                runner: None,
            }],
            note: None,
        },
    );
    cx.run_until_parked();
    let _ = fixture.said();

    fixture.with(cx, |state, window, cx| {
        state.open_harness_entry("gemini".to_string(), String::new(), window, cx);
        state.login_command_input.update(cx, |field, cx| {
            field.set_value("/opt/gemini-acp", window, cx)
        });
        state.save_harness_entry(cx);
    });

    let said = fixture.said();
    let written = said
        .iter()
        .rev()
        .find_map(|message| match message {
            Message::SetSettings {
                layer: SettingsLayer::Host,
                value,
            } => Some(value.clone()),
            _ => None,
        })
        .expect("the save wrote the host layer");
    let sent: HostSettings = serde_json::from_str(&written).expect("a readable blob");
    assert_eq!(
        sent.agent_commands.get("gemini").map(String::as_str),
        Some("/opt/gemini-acp")
    );
    assert!(sent.acp_agents.iter().any(|id| id == "gemini"));
    assert!(
        said.iter()
            .any(|message| matches!(message, Message::CheckAcpRegistry)),
        "the registry is asked again so the row reflects the new command"
    );
}

#[test]
fn a_cloned_ssh_profile_gets_a_new_id_and_no_secret() {
    use kubiq_proto::ids::SshProfileId;
    use kubiq_proto::settings::{SshAuth, SshProfile};
    let original = SshProfile {
        id: SshProfileId::generate(),
        name: "box".into(),
        host: "h".into(),
        port: 22,
        user: "u".into(),
        auth: SshAuth::KeyFile {
            path: "~/.ssh/k".into(),
            has_passphrase: true,
        },
        initial_command: Some("tmux a".into()),
        terminal_enabled: true,
        features: Default::default(),
    };
    let copy = original.cloned();
    assert_ne!(copy.id, original.id);
    assert_eq!(copy.name, "box copy");
    assert_eq!(copy.initial_command, original.initial_command);
    assert!(copy.terminal_enabled);
    assert!(!copy.auth.has_secret());
    assert!(original.auth.has_secret());
}

// ── The leave guard ─────────────────────────────────────────────────

fn section(id: kubiq::ext::SlotId) -> settings::SettingsSection {
    settings::SettingsSection(id)
}

/// Put `text` in `input`, the way typing would.
fn type_into(
    fixture: &Fixture,
    cx: &mut TestAppContext,
    input: impl FnOnce(&AppState) -> Entity<gpui_component::input::InputState>,
    text: &'static str,
) {
    fixture.with(cx, |state, window, cx| {
        input(state).update(cx, |field, cx| field.set_value(text, window, cx));
    });
}

/// Draw a frame, so a drill-in page registers its Back for this window.
fn draw(fixture: &Fixture, cx: &mut TestAppContext) {
    fixture
        .window
        .update(cx, |_, window, _| window.refresh())
        .expect("the window is open");
    cx.run_until_parked();
}

/// A nav switch over a drill-in that holds changes waits: the page's own Back raises the discard
/// question, and the switch happens only once the page is gone. Keep editing leaves the page.
#[gpui::test]
fn a_nav_switch_over_a_dirty_drill_in_asks_first(cx: &mut TestAppContext) {
    use kubiq::ext::ids;
    let fixture = Fixture::open(cx);
    fixture.with(cx, |state, window, cx| {
        state.toggle_settings(cx);
        state.set_settings_nav(section(ids::AGENT_DEFINITIONS), cx);
        state.open_definition_form(None, None, window, cx);
    });
    type_into(&fixture, cx, |s| s.definition_id_input.clone(), "reviewer");
    draw(&fixture, cx);
    assert!(
        fixture.with(cx, |_, window, _| kubiq::ui::kit::detail_back(window)
            .is_some()),
        "the editor registered its Back for this window"
    );

    let switch =
        |state: &mut AppState, window: &mut gpui::Window, cx: &mut gpui::Context<AppState>| {
            state.settings_detail_may_go(window, cx, |state, _, cx| {
                state.set_settings_nav(section(ids::SEARCH), cx)
            });
        };
    fixture.with(cx, switch);
    fixture.state.read_with(cx, |state, _| {
        let settings = &state.workbench.settings;
        assert_eq!(
            settings.nav,
            section(ids::AGENT_DEFINITIONS),
            "the switch waits"
        );
        assert!(settings.detail.confirm_back, "the question is up");
        assert!(settings.definition_form.is_some(), "the editor stays");
    });

    // Keep editing: the question goes, the page stays.
    fixture.with(cx, |state, _, cx| state.detail_keep(cx));
    fixture.state.read_with(cx, |state, _| {
        assert!(!state.workbench.settings.detail.confirm_back);
        assert!(state.workbench.settings.definition_form.is_some());
    });

    // Discard: the page goes, and the next switch is not held.
    fixture.with(cx, |state, _, cx| state.close_definition_form(cx));
    draw(&fixture, cx);
    fixture.with(cx, switch);
    fixture.state.read_with(cx, |state, _| {
        assert_eq!(state.workbench.settings.nav, section(ids::SEARCH));
    });
}

/// A typed key in a secret's edit holds a nav switch the same way. Discarding it lets the switch
/// through.
#[gpui::test]
fn a_typed_secret_holds_a_nav_switch_until_discarded(cx: &mut TestAppContext) {
    use kubiq::ext::ids;
    let fixture = Fixture::open(cx);
    fixture.with(cx, |state, window, cx| {
        state.toggle_settings(cx);
        state.set_settings_nav(section(ids::FEEDBACK), cx);
        state.set_secret_edit(Some(settings::FIELD_FEEDBACK_KEY), window, cx);
    });
    type_into(&fixture, cx, |s| s.feedback_key_input.clone(), "secret");
    let switch =
        |state: &mut AppState, window: &mut gpui::Window, cx: &mut gpui::Context<AppState>| {
            state.settings_detail_may_go(window, cx, |state, _, cx| {
                state.set_settings_nav(section(ids::SEARCH), cx)
            });
        };
    fixture.with(cx, switch);
    fixture.state.read_with(cx, |state, _| {
        let settings = &state.workbench.settings;
        assert_eq!(settings.nav, section(ids::FEEDBACK), "the switch waits");
        assert!(settings.detail.confirm_back, "the question is up");
        assert!(settings.secret_edit.is_some(), "the edit stays");
    });

    // Discard: the edit closes and empties its field.
    fixture.with(cx, |state, window, cx| {
        state.set_secret_edit(None, window, cx)
    });
    fixture.with(cx, switch);
    fixture.state.read_with(cx, |state, cx| {
        assert_eq!(state.workbench.settings.nav, section(ids::SEARCH));
        assert!(state.feedback_key_input.read(cx).value().is_empty());
    });
}

/// The project dialog's close over a changed General draft asks first, and Discard closes it.
#[gpui::test]
fn closing_the_project_dialog_over_a_changed_draft_asks_first(cx: &mut TestAppContext) {
    use kubiq::state::workbench::ProjectLeave;
    let fixture = Fixture::open(cx);
    fixture.with(cx, |state, _, cx| state.open_edit_project(cx));
    // The first frame fills the form and takes the drafts' snapshot.
    draw(&fixture, cx);
    type_into(&fixture, cx, |s| s.rename_input.clone(), "Renamed");

    fixture.with(cx, |state, window, cx| {
        state.leave_project_settings(ProjectLeave::Close, window, cx)
    });
    fixture.state.read_with(cx, |state, _| {
        let dialog = state
            .workbench
            .project_settings
            .as_ref()
            .expect("the dialog stays up");
        assert_eq!(dialog.confirm_discard, Some(ProjectLeave::Close));
    });

    fixture.with(cx, |state, window, cx| {
        state.discard_project_drafts(window, cx)
    });
    fixture.state.read_with(cx, |state, _| {
        assert!(state.workbench.project_settings.is_none(), "Discard closes");
    });
}

/// An in-place question asked in the project dialog goes with the dialog, so it never comes back
/// on the next project the dialog opens on.
#[gpui::test]
fn a_row_question_goes_with_the_project_dialog(cx: &mut TestAppContext) {
    use kubiq::state::workbench::ProjectLeave;
    let fixture = Fixture::open(cx);
    fixture.with(cx, |state, _, cx| state.open_edit_project(cx));
    draw(&fixture, cx);
    fixture.with(cx, |state, _, cx| {
        state.ask_row_delete("project-board-sprint".to_string(), cx)
    });
    fixture.with(cx, |state, window, cx| {
        state.leave_project_settings(ProjectLeave::Close, window, cx)
    });
    fixture.state.read_with(cx, |state, _| {
        assert!(state.workbench.project_settings.is_none());
        assert_eq!(state.workbench.settings.row_confirm, None);
    });
}

/// A nav that stands on a section whose tier is switched off draws the first section still
/// offered, so the body is never blank.
#[gpui::test]
fn a_hidden_dev_section_falls_back_to_the_first_offered(cx: &mut TestAppContext) {
    use kubiq::ext::ids;
    let fixture = Fixture::open(cx);
    fixture.with(cx, |state, _, cx| {
        if !state.workbench.settings.ui.dev_settings {
            state.toggle_dev_settings(cx);
        }
        state.set_settings_nav(section(ids::EXT_DEMO_SETTINGS), cx);
    });
    fixture.state.read_with(cx, |state, _| {
        let shown = kubiq::ui::settings::shown_section(state).expect("a section is drawn");
        assert_eq!(shown.id, ids::EXT_DEMO_SETTINGS);
    });

    fixture.with(cx, |state, _, cx| state.toggle_dev_settings(cx));
    fixture.state.read_with(cx, |state, _| {
        assert_eq!(state.workbench.settings.nav, section(ids::EXT_DEMO_SETTINGS));
        let shown = kubiq::ui::settings::shown_section(state).expect("a section is drawn");
        assert_ne!(shown.id, ids::EXT_DEMO_SETTINGS, "the hidden section is not drawn");
        assert!(state.workbench.settings.ui.offers(shown.tier));
    });
}

/// The definition form writes the definitions whose agents its runs may start. It offers the others
/// in scope, and an id that no definition has any more keeps its row and its place in the save.
#[gpui::test]
fn the_definition_form_keeps_its_delegates(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let mut boss = a_definition("boss", None);
    boss.delegates = vec!["gone".to_string()];
    boss.token_budget = Some(7_000);
    fixture.with(cx, |state, window, cx| {
        state.workbench.settings.definitions = vec![boss.clone(), a_definition("reviewer", None)];
        state.open_definition_form(Some(boss), None, window, cx);
        state.toggle_new_agent_list(kubiq::state::new_agent::OpenList::Delegates, window, cx);
    });
    let (rows, saved) = fixture.with(cx, |state, _, cx| {
        state.toggle_new_agent_delegate("reviewer".to_string(), cx);
        let form = state.workbench.settings.definition_form.as_ref().unwrap();
        assert_eq!(form.as_definition("boss".to_string()).token_budget, Some(7_000));
        let rows: Vec<(String, bool)> = form
            .delegate_rows(state.workbench.settings.definitions_in(None))
            .into_iter()
            .map(|(id, held)| (id, held.is_some()))
            .collect();
        (rows, form.as_definition("boss".to_string()).delegates)
    });
    assert_eq!(
        rows,
        [("reviewer".to_string(), true), ("gone".to_string(), false)],
        "the form does not offer itself, and the missing one says so"
    );
    assert_eq!(saved, ["gone", "reviewer"]);
}

/// The page of the Kubiq agent edits the global definition `Kubiq`, and needs no start of the agent
/// (`D345`).
#[gpui::test]
fn the_kubiq_agent_page_edits_and_resets_its_definition(cx: &mut TestAppContext) {
    use kubiq::ext::ids;
    use kubiq_proto::messages::KUBIQ_DEFINITION;
    let fixture = Fixture::open(cx);
    fixture.said();
    fixture
        .state
        .update(cx, |state, cx| state.open_kubiq_settings(cx));
    cx.run_until_parked();
    let resets = |said: &[Message]| -> Vec<bool> {
        said.iter()
            .filter_map(|message| match message {
                Message::EnsureKubiqDefinition { reset } => Some(*reset),
                _ => None,
            })
            .collect()
    };
    let said = fixture.said();
    assert_eq!(resets(&said), [false], "the page needs a definition");
    assert!(
        !said
            .iter()
            .any(|message| matches!(message, Message::OpenKubiqAgent { .. })),
        "and no agent"
    );
    let answer = |cx: &mut TestAppContext, definition: &kubiq_proto::messages::AgentDefinition| {
        let definitions = vec![a_definition("Worker", None), definition.clone()];
        fixture
            .host
            .send(To::Everyone, Message::AgentDefinitions { definitions });
        cx.run_until_parked();
        draw(&fixture, cx);
    };
    let mut built_in = a_definition(KUBIQ_DEFINITION, None);
    built_in.prompt = Some("Coordinate.".to_string());
    built_in.mcps = vec!["kubiq-agents".to_string()];
    answer(cx, &built_in);
    let prompt = |cx: &mut TestAppContext| {
        fixture.state.read_with(cx, |state, cx| {
            assert_eq!(state.workbench.settings.nav, section(ids::KUBIQ_AGENT));
            assert!(state.workbench.settings.definition_form.is_some());
            state.new_agent_prompt.read(cx).value().to_string()
        })
    };
    assert_eq!(prompt(cx), "Coordinate.");

    fixture.with(cx, |state, window, cx| {
        state
            .new_agent_prompt
            .update(cx, |field, cx| field.set_value("Be brief.", window, cx));
        let form = state.workbench.settings.definition_form.as_mut().unwrap();
        form.model = Some("opus".to_string());
        form.mcps.clear();
    });
    // A list that arrives for another reason does not take the changes.
    answer(cx, &built_in);
    assert_eq!(prompt(cx), "Be brief.");

    fixture.said();
    fixture.with(cx, |state, _, cx| state.save_new_agent_definition(cx));
    let saved = fixture
        .said()
        .into_iter()
        .find_map(|message| match message {
            Message::SaveAgentDefinition {
                definition,
                replaces: None,
            } => Some(definition),
            _ => None,
        })
        .expect("the page saves the definition");
    assert_eq!(saved.id, KUBIQ_DEFINITION);
    assert_eq!(saved.project, None);
    assert_eq!(saved.prompt.as_deref(), Some("Be brief."));
    assert_eq!(saved.model.as_deref(), Some("opus"));
    assert!(saved.mcps.is_empty());
    answer(cx, &saved);
    assert_eq!(prompt(cx), "Be brief.", "the page stays after a save");

    fixture.with(cx, |state, _, cx| state.reset_kubiq_definition(cx));
    assert_eq!(resets(&fixture.said()), [true]);
    answer(cx, &built_in);
    assert_eq!(prompt(cx), "Coordinate.");

    // The list of the definitions does not draw the form of this page.
    fixture.with(cx, |state, _, cx| {
        state.set_settings_nav(section(ids::AGENT_DEFINITIONS), cx);
        assert!(state.workbench.settings.definition_form.is_none());
    });
}
