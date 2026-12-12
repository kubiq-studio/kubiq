//! The "Diagrams" settings section (App > System, `settings.md`): the quality override, the palette
//! and a motion placeholder. The values are the interface's copy of `proto::Settings`; the host
//! keeps them in //! nothing lands in a base-parsed struct.
//!
//! The quality override is read by whoever compiles a document (`compile::Options::quality`, D15);
//! the palette is the visual preset, one for every diagram or each file's own (D11, D38); motion off is the reduced-motion
//! state: the camera is instant (`motion.rs`, P7.2) and so are the fades, and the comets are static
//! (`animate.rs`, P7.3).

use crate::app::AppState;
use crate::ext::settings::{SectionCtx, SectionGate, SettingsContainer, SettingsSectionSpec};
use crate::ext::{Registry, ids};
use crate::ui::indexed;
use crate::ui::kit::{check_box, choice_group, section_bar, section_page, setting_row};
use gpui::{AnyElement, Context, IntoElement, Window};
use gpui_component::{Icon, IconName};

use crate::state::archify::ui;

/// The override choices: label, and the profile it names (`None` follows the document).
pub const QUALITY: [(&str, Option<&str>); 4] = [
    ("Document", None),
    ("Advisory", Some("advisory")),
    ("Standard", Some("standard")),
    ("Showcase", Some("showcase")),
];

/// The palettes there are (D11, D38): the preset each file names, or one for every diagram. The
/// values are `Preset::as_str`, and `document` for the first.
pub const PALETTES: [(&str, &str); 5] = [
    ("Document", "document"),
    ("Classic", "classic"),
    ("Signal flow", "signal-flow"),
    ("Blueprint", "blueprint"),
    ("Editorial", "editorial"),
];

pub fn register(reg: &mut Registry<SettingsSectionSpec>) {
    crate::ext::settings::register(
        reg,
        SettingsSectionSpec {
            id: ids::ARCHIFY_SETTINGS,
            container: SettingsContainer::App,
            group: ids::SETTINGS_APP_SYSTEM,
            label: "Diagrams",
            icon: || Icon::new(IconName::LayoutDashboard),
            gate: SectionGate::Always,
            tier: crate::ext::settings::Tier::Stable,
            keywords: &[
                "diagrams",
                "archify",
                "quality",
                "palette",
                "motion",
                "chart theme",
            ],
            on_show: None,
            render,
        },
    );
}

fn render(_ctx: &SectionCtx<'_>, _window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    let settings = ui(cx).settings.clone();
    let view = cx.entity();

    let quality_labels = QUALITY.map(|(label, _)| (label, None));
    let quality_at = QUALITY
        .iter()
        .position(|(_, value)| *value == settings.quality.as_deref())
        .unwrap_or(0);
    let quality = choice_group(
        "archify-quality",
        &quality_labels,
        quality_at,
        true,
        indexed(&view, |app, ix, _, cx| {
            let value = QUALITY[ix].1;
            app.update_archify_settings(|s| s.quality = value.map(str::to_string), cx);
            cx.refresh_windows();
        }),
    );
    let palette_labels = PALETTES.map(|(label, _)| (label, None));
    let palette_at = PALETTES
        .iter()
        .position(|(_, value)| *value == settings.palette)
        .unwrap_or(0);
    let palette = choice_group(
        "archify-palette",
        &palette_labels,
        palette_at,
        true,
        indexed(&view, |app, ix, _, cx| {
            let value = PALETTES[ix].1;
            app.update_archify_settings(|s| s.palette = value.to_string(), cx);
            cx.refresh_windows();
        }),
    );

    section_page(
        "archify",
        section_bar("archify", "Diagrams", None, None, None, None),
        vec![
            setting_row(
                "Quality profile",
                "Overrides the layout gates for every diagram. Document follows each file's own \
                 quality profile.",
                quality.into_any_element(),
            ),
            setting_row(
                "Palette",
                "The visual preset. Document follows each file's own preset. Classic keeps the \
                 Kubiq chrome. The others take the whole picture.",
                palette.into_any_element(),
            ),
            setting_row(
                "Motion",
                "Off: the camera jumps to a node, fades are instant and trace comets stand still.",
                check_box(
                    "archify-motion",
                    settings.motion,
                    cx.listener(|app, _, _window, cx| {
                        app.update_archify_settings(|s| s.motion = !s.motion, cx);
                        cx.refresh_windows();
                    }),
                )
                .into_any_element(),
            ),
        ],
    )
}
