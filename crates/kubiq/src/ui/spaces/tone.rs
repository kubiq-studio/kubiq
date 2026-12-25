//! A tone and an icon name to what the theme draws. The only place where a script's words become
//! colours, so a script cannot put a colour of its own on screen.

use crate::theme;
use gpui::Rgba;
use gpui_component::Icon;
use kubiq_spaces::canvas::Tone;

/// The full colour of a tone: an edge, a dot, a bar. `Default` is `fallback`.
pub fn ink_or(tone: Tone, fallback: Rgba) -> Rgba {
    match tone {
        Tone::Default => fallback,
        Tone::Accent => theme::accent(),
        Tone::Success => theme::success(),
        Tone::Warning => theme::warning(),
        Tone::Danger => theme::danger(),
        Tone::Info => theme::info(),
        Tone::Muted => theme::text_faint(),
        Tone::Chart1 => theme::db_chart(1),
        Tone::Chart2 => theme::db_chart(2),
        Tone::Chart3 => theme::db_chart(3),
        Tone::Chart4 => theme::db_chart(4),
    }
}

pub fn ink(tone: Tone) -> Rgba {
    ink_or(tone, theme::text_muted())
}

/// The fill behind something in that tone. It lets the ground through: put it over an opaque one.
pub fn soft(tone: Tone) -> Rgba {
    match tone {
        Tone::Default => theme::hover(),
        Tone::Accent => theme::accent_soft(),
        Tone::Success => theme::success_soft(),
        Tone::Warning => theme::warning_soft(),
        Tone::Danger => theme::danger_soft(),
        Tone::Info => theme::info_soft(),
        Tone::Muted => theme::fade(theme::text_faint(), 0.12),
        other => theme::fade(ink(other), 0.16),
    }
}

/// An icon by the name a script gave. The A2UI registry answers for it, so a canvas and a form have one set.
pub fn icon(name: &str) -> Option<Icon> {
    crate::ui::a2ui::icon(name)
}
