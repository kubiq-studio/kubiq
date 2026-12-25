//! What a tone means here: the one place a payload's word becomes a colour.
//!
//! A payload names a meaning — `danger`, `muted`, `chart-2` — and never a colour. This maps the
//! word onto the theme's tokens, so a surface follows the palette and a payload cannot draw text
//! nobody can read.

use gpui::Rgba;

use crate::theme;

/// The three colours of one tone.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tone {
    /// A mark, a line or a word.
    pub ink: Rgba,
    /// The left edge of a surface.
    pub edge: Rgba,
    /// The fill behind a word.
    pub soft: Rgba,
}

/// The names a tone may have, for the catalog.
pub const NAMES: &[&str] = &[
    "default", "accent", "success", "warning", "danger", "info", "muted", "chart-1", "chart-2",
    "chart-3", "chart-4",
];

/// The tone of a name. An unknown name is `default`.
pub fn tone(name: &str) -> Tone {
    let of = |ink: Rgba, soft: Rgba| Tone {
        ink,
        edge: ink,
        soft,
    };
    let chart = |series: usize| {
        let ink = theme::db_chart(series);
        of(ink, theme::fade(ink, 0.16))
    };
    match name {
        "accent" => of(theme::accent(), theme::accent_soft()),
        "success" => of(theme::success(), theme::success_soft()),
        "warning" => of(theme::warning(), theme::warning_soft()),
        "danger" => of(theme::danger(), theme::danger_soft()),
        "info" => of(theme::info(), theme::info_soft()),
        "muted" => Tone {
            ink: theme::text_muted(),
            edge: theme::border(),
            soft: theme::surface(),
        },
        "chart-1" => chart(1),
        "chart-2" => chart(2),
        "chart-3" => chart(3),
        "chart-4" => chart(4),
        _ => Tone {
            ink: theme::text(),
            edge: theme::border(),
            soft: theme::surface(),
        },
    }
}

/// The colour of a series that names no tone, by its place in the chart.
///
/// The palette has four hues that are told apart. After those the same hues come back lighter, and
/// after eight everything is grey: a ninth hue would only look like one of the others. The legend
/// and the tooltip say the name in every case.
pub fn series(index: usize) -> Rgba {
    match index {
        0..=3 => theme::db_chart(index + 1),
        4..=7 => theme::fade(theme::db_chart(index - 3), 0.5),
        _ => theme::text_faint(),
    }
}
