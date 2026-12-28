//! The icons a payload may name.
//!
//! Three sets answer, in this order: the names of the basic catalog that have an equivalent here,
//! the rows of Kubiq's own registry (`db-index`, `git-branch`), and the names of the Lucide set in
//! kebab case (`box`, `server`, `database`).
//!
//! The application serves only the Lucide icons the component library draws itself. The rest are
//! read from the whole set in the binary and handed to the element as bytes, so a name draws
//! without the application's asset source knowing it.

use gpui_component::{Icon, IconName};

/// The icon of a name, or `None` for a name no set has.
pub fn icon(name: &str) -> Option<Icon> {
    if let Some(icon) = icon_for(name) {
        return Some(Icon::new(icon));
    }
    // A name is one path segment. Anything else is not a name.
    let named = !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-');
    if !named {
        return None;
    }
    let path = format!("icons/{name}.svg");
    if crate::ui::kit::icons::bytes(&path).is_some() {
        return Some(Icon::default().path(path));
    }
    library_icon(name, &path)
}

/// An icon of the component library, under the name it has now.
#[cfg(not(target_family = "wasm"))]
fn library_icon(name: &str, path: &str) -> Option<Icon> {
    let file = gpui_kit_assets::AllAssets::get(path)
        .or_else(|| gpui_kit_assets::AllAssets::get(&format!("icons/{}.svg", renamed(name)?)))?;
    Some(Icon::default().data(&file.data))
}

/// The library does not embed its icons in a browser build. The path is drawn when the page serves it.
#[cfg(target_family = "wasm")]
fn library_icon(name: &str, path: &str) -> Option<Icon> {
    let path = renamed(name).map_or_else(|| path.to_string(), |name| format!("icons/{name}.svg"));
    Some(Icon::default().path(path))
}

/// The name an icon has now, for one the Lucide set renamed. Programs and models still write the
/// old names.
fn renamed(name: &str) -> Option<&str> {
    Some(match name {
        "alert-circle" => "circle-alert",
        "alert-triangle" => "triangle-alert",
        "bar-chart" => "chart-column",
        "check-circle" => "circle-check",
        "edit" => "pencil",
        "filter" => "funnel",
        "help-circle" => "circle-question-mark",
        "home" => "house",
        "line-chart" => "chart-line",
        "more-horizontal" => "ellipsis",
        "more-vertical" => "ellipsis-vertical",
        "pie-chart" => "chart-pie",
        "terminal-square" => "square-terminal",
        "unlock" => "lock-open",
        "x-circle" => "circle-x",
        // `trash-2`: a second drawing of an icon that has one now.
        _ => name
            .trim_end_matches(|c: char| c.is_ascii_digit())
            .strip_suffix('-')?,
    })
}

/// The catalog's icon name, where Kubiq's set has one that means the same thing.
///
/// A2UI names 59 Material-flavoured icons and Kubiq draws a smaller, differently-shaped set. Only
/// the honest matches are here — a name with no equivalent is drawn as the name, because a glyph
/// that nearly means the right thing is worse than none.
pub fn icon_for(name: &str) -> Option<IconName> {
    Some(match name {
        "accountCircle" => IconName::CircleUser,
        "add" => IconName::Plus,
        "arrowBack" => IconName::ArrowLeft,
        "arrowForward" => IconName::ArrowRight,
        "calendarToday" | "event" => IconName::Calendar,
        "check" => IconName::Check,
        "close" => IconName::Close,
        "delete" => IconName::Delete,
        "download" => IconName::ArrowDown,
        "error" => IconName::CircleX,
        "favorite" => IconName::Heart,
        "favoriteOff" => IconName::HeartOff,
        "folder" => IconName::Folder,
        "info" => IconName::Info,
        "locationOn" => IconName::Map,
        "mail" => IconName::Inbox,
        "menu" => IconName::Menu,
        "moreHoriz" => IconName::Ellipsis,
        "moreVert" => IconName::EllipsisVertical,
        "notifications" => IconName::Bell,
        "pause" => IconName::Pause,
        "person" => IconName::User,
        "play" => IconName::Play,
        "refresh" => IconName::RotateCw,
        "search" => IconName::Search,
        "settings" => IconName::Settings,
        "share" => IconName::ExternalLink,
        "star" => IconName::Star,
        "starOff" => IconName::StarOff,
        "upload" => IconName::ArrowUp,
        "visibility" => IconName::Eye,
        "visibilityOff" => IconName::EyeOff,
        "warning" => IconName::TriangleAlert,
        _ => return None,
    })
}
