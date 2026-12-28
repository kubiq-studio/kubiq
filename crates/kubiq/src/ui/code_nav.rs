//! In-file code navigation, as the buffer draws it: the keys, the `secondary`+`shift`+click, and
//! the popover of definitions or occurrences. The state is `AppState::code_nav`, and
//! `app/code_nav.rs` fills it.
//!
//! Only a buffer whose extension [`navigable`] accepts gets the wrapper, and only such a buffer
//! gets the definition provider (`app/editor.rs`). A text, JSON or Markdown buffer gets neither.
//!
//! Keys: `f12` (and `cmd-alt-b`, `ctrl-alt-b`) and `shift-f12` are bound for `CodeBuffer > Input`, and `CodeBuffer` is on the
//! wrapper only. The popover's `escape`, `up`, `down`, `enter` and `alt-enter` (show all in the
//! References panel) are bound for `CodeNav > Input`.
//! `CodeNav` is on the wrapper only while the popover is drawn for that tab, which
//! `AppState::code_nav_live` decides on each frame, and has a row to pick. A popover with none
//! binds no key, and the next key closes it and goes on to the buffer. Both are registered after the component
//! library's own `Input` bindings (`app::install_key_bindings`), so ours win the tie.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, InteractiveElement as _, IntoElement as _,
    KeyBinding, ModifiersChangedEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    ParentElement as _, PlatformInput, StatefulInteractiveElement as _, Styled as _, Window,
    actions, div, px,
};
use kubiq_code::Role as Occurs;
use kubiq_proto::nav::NavRole;

use crate::app::AppState;
use crate::state::OpenFile;
use crate::state::editor::{NAV_POPOVER_ROWS, NavList};
use crate::state::references::sigil;
use crate::theme::{self, Family, Role};
use crate::ui::editor::SymbolMarks;
use crate::ui::kit::popover_at;

/// Whether in-file navigation can answer for a file with this extension: a grammar with a
/// definitions query. Markdown has a grammar for its outline, and its headings are not names a
/// reference can point at.
pub fn navigable(ext: &str) -> bool {
    !matches!(ext, "md" | "markdown") && kubiq_code::grammar(ext).is_some()
}

actions!(
    code_nav,
    [
        FindOccurrences,
        ReferencesNext,
        ReferencesPrev,
        CodeNavClose,
        CodeNavUp,
        CodeNavDown,
        CodeNavPick,
        CodeNavShowAll
    ]
);

const BUFFER_CONTEXT: &str = "CodeBuffer";
const OPEN_CONTEXT: &str = "CodeBuffer CodeNav";

/// The keys, for `app::install_key_bindings` to register after the library's own.
pub fn key_bindings() -> [KeyBinding; 11] {
    [
        // F12 is the component's own go to definition. It ships the action but binds no key.
        KeyBinding::new(
            "f12",
            gpui_component::input::GoToDefinition,
            Some("CodeBuffer > Input"),
        ),
        // The same action by name, as the other editors bind it. `secondary` is `cmd` on macOS
        // and `ctrl` elsewhere, and this crate spells both out.
        KeyBinding::new(
            "cmd-alt-b",
            gpui_component::input::GoToDefinition,
            Some("CodeBuffer > Input"),
        ),
        KeyBinding::new(
            "ctrl-alt-b",
            gpui_component::input::GoToDefinition,
            Some("CodeBuffer > Input"),
        ),
        KeyBinding::new("shift-f12", FindOccurrences, Some("CodeBuffer > Input")),
        // Step through the References panel's hits from wherever the keyboard is.
        KeyBinding::new("f4", ReferencesNext, Some("Workbench")),
        KeyBinding::new("shift-f4", ReferencesPrev, Some("Workbench")),
        KeyBinding::new("escape", CodeNavClose, Some("CodeNav > Input")),
        KeyBinding::new("up", CodeNavUp, Some("CodeNav > Input")),
        KeyBinding::new("down", CodeNavDown, Some("CodeNav > Input")),
        KeyBinding::new("enter", CodeNavPick, Some("CodeNav > Input")),
        KeyBinding::new("alt-enter", CodeNavShowAll, Some("CodeNav > Input")),
    ]
}

/// A code buffer with its navigation around it: the key context, the action handlers, the
/// `secondary`+`shift`+click and, when it is up for this tab, the popover. A buffer that is not
/// [`navigable`] comes back as it is.
///
/// The click is caught in the capture phase, and it is stopped there only when it opened the
/// popover. The component's own click handler reads `secondary` and ignores `shift`, so it would
/// otherwise jump as well. A click that opened nothing goes on to the buffer, where `shift` extends
/// the selection. `alt` is the component's multi-cursor modifier, and is left to it.
pub fn wrap(
    app: &AppState,
    file: &OpenFile,
    buffer: AnyElement,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let Some(state) = file
        .buffer()
        .filter(|_| navigable(&kubiq_code::extension(&file.path)))
    else {
        return buffer;
    };
    let key = file.key();
    // Hung below the word, or at the buffer's top left for a word that is not on screen. No wider
    // than the buffer.
    let open = {
        let state = state.read(cx);
        app.code_nav_live(&key, state, cx).map(|nav| {
            let edge = state.input_bounds();
            let at = state
                .range_to_bounds(&nav.word)
                .map_or(edge.origin, |word| word.bottom_left());
            (nav, at, edge.size.width)
        })
    };
    let tab = key.clone();
    let caret = key.clone();
    let marked = state.clone();
    // The popover takes the keys only when it has a row to pick. A note with nothing under it
    // (no definition found, a search with no hit yet) takes none: the next key closes it and goes
    // on to the buffer.
    let picks = open.as_ref().map(|(nav, ..)| nav.list.picks());
    div()
        .id(gpui::ElementId::Name(key.clone().into()))
        .flex()
        .flex_col()
        .flex_1()
        .min_w(px(0.))
        .min_h(px(0.))
        .key_context(match picks {
            Some(picks) if picks > 0 => OPEN_CONTEXT,
            _ => BUFFER_CONTEXT,
        })
        .when(picks == Some(0), |this| {
            this.capture_key_down(
                cx.listener(|this, _: &gpui::KeyDownEvent, _, cx| this.close_code_nav(cx)),
            )
        })
        .capture_any_mouse_down(
            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                if event.button == MouseButton::Left
                    && event.modifiers.secondary(cx)
                    && event.modifiers.shift
                    && !event.modifiers.alt
                    && this.code_nav_click(&tab, event.position, window, cx)
                {
                    cx.stop_propagation();
                }
            }),
        )
        // The component clears its own hover when the pointer leaves, and tells no provider.
        .on_hover(cx.listener(move |this, hovered: &bool, window, cx| {
            this.code_nav_hovered = *hovered;
            if !*hovered {
                SymbolMarks::pointer_left(&marked, window, cx);
            }
        }))
        .on_action(
            cx.listener(move |this, _: &FindOccurrences, _, cx| this.code_nav_at_caret(&caret, cx)),
        )
        .on_action(cx.listener(|this, _: &CodeNavClose, _, cx| this.close_code_nav(cx)))
        .on_action(cx.listener(|this, _: &CodeNavUp, _, cx| this.code_nav_move(false, cx)))
        .on_action(cx.listener(|this, _: &CodeNavDown, _, cx| this.code_nav_move(true, cx)))
        .on_action(cx.listener(|this, _: &CodeNavPick, window, cx| {
            let index = this.code_nav.as_ref().map_or(0, |nav| nav.selected);
            this.code_nav_pick(index, window, cx)
        }))
        .on_action(
            cx.listener(|this, _: &CodeNavShowAll, window, cx| this.code_nav_show_all(window, cx)),
        )
        .child(buffer)
        .when_some(open, |this, (nav, at, width)| {
            this.child(popover(nav, at, width, cx))
        })
        .into_any_element()
}

/// A modifier went down or up. The component underlines the name under the pointer only when the
/// pointer moves, and its click jumps only from an underlined name. So with the pointer at rest on
/// a code buffer, the same position is sent again with the new modifiers: `secondary` down
/// underlines the name at once, and `secondary` up takes the underline away.
///
/// The workbench root calls this, because a modifier goes to the focused element's ancestors only,
/// and the pointer can rest on a buffer that has no focus.
pub fn modifiers_changed(
    app: &AppState,
    event: &ModifiersChangedEvent,
    window: &mut Window,
    cx: &mut Context<AppState>,
) {
    if !app.code_nav_hovered {
        return;
    }
    let modifiers = event.modifiers;
    window.defer(cx, move |window, cx| {
        let position = window.mouse_position();
        window.dispatch_event(
            PlatformInput::MouseMove(MouseMoveEvent {
                position,
                pressed_button: None,
                modifiers,
            }),
            cx,
        );
    });
}

/// One line of the popover: the text before the mark, the mark, the text after it.
struct Line<'a> {
    number: u32,
    marker: &'static str,
    text: &'a str,
    mark: std::ops::Range<usize>,
}

fn popover(
    nav: &crate::state::editor::CodeNav,
    at: gpui::Point<gpui::Pixels>,
    width: gpui::Pixels,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let mut rows = vec![note(nav.title.clone())];
    match &nav.list {
        NavList::Local(lines) => {
            for (index, line) in lines.iter().enumerate() {
                let marker = match (line.role, line.kind) {
                    (Occurs::Definition, Some(kind)) => kind.sigil(),
                    (Occurs::Definition, None) => "def",
                    (Occurs::Reference | Occurs::Text, _) => "",
                };
                let line = Line {
                    number: line.line,
                    marker,
                    text: &line.text,
                    mark: line.mark.clone(),
                };
                rows.push(row(index, &line, index == nav.selected, cx));
            }
        }
        // A candidate is its kind, its name, what holds it, and where it is.
        NavList::Definitions(targets) => {
            for (index, target) in targets.iter().take(NAV_POPOVER_ROWS).enumerate() {
                let text = match &target.container {
                    Some(container) => format!("{}  {container}", target.name),
                    None => target.name.clone(),
                };
                let place = format!("{}:{}", target.path, target.line);
                rows.push(candidate(
                    index,
                    sigil(target.kind),
                    &text,
                    target.name.len(),
                    &place,
                    index == nav.selected,
                    cx,
                ));
            }
        }
        // Grouped by file: a faint path, then that file's lines.
        NavList::Occurrences(hits) => {
            let mut path = None;
            for (index, hit) in hits.shown(NAV_POPOVER_ROWS).enumerate() {
                if path != Some(hit.path.as_str()) {
                    path = Some(hit.path.as_str());
                    rows.push(file_row(index, &hit.path));
                }
                let (text, mark) = hit_text(hit);
                let line = Line {
                    number: hit.line,
                    marker: role_marker(hit.role),
                    text: &text,
                    mark,
                };
                rows.push(row(index, &line, index == nav.selected, cx));
            }
            rows.push(
                div()
                    .id("code-nav-show-all")
                    .px_2()
                    .py_0p5()
                    .border_t_1()
                    .border_color(theme::border())
                    .text_size(theme::font(Family::Chrome, Role::Meta))
                    .text_color(theme::accent())
                    .hover(|style| style.bg(theme::hover()))
                    .child("Show all in References  (alt-enter)")
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.code_nav_show_all(window, cx)
                    }))
                    .into_any_element(),
            );
        }
    }
    let dismiss = crate::ui::handler(&cx.entity(), |this, _, cx| this.close_code_nav(cx));
    popover_at(
        at,
        "code-nav".into(),
        px(280.).min(width),
        width,
        Some(std::rc::Rc::new(dismiss)),
        rows,
    )
}

/// The popover's title line.
fn note(text: String) -> AnyElement {
    div()
        .px_2()
        .py_0p5()
        .text_size(theme::font(Family::Chrome, Role::Meta))
        .text_color(theme::text_faint())
        .child(text)
        .into_any_element()
}

/// The path heading a file's lines in the occurrences popover.
fn file_row(index: usize, path: &str) -> AnyElement {
    div()
        .id(("code-nav-file", index))
        .px_2()
        .pt_1()
        .whitespace_nowrap()
        .overflow_hidden()
        .font_family(theme::MONO_FONT)
        .text_size(theme::font(Family::Content, Role::Meta))
        .text_color(theme::accent())
        .child(path.to_string())
        .into_any_element()
}

/// What an occurrence is, as the popover and the References panel mark it. A plain reference is
/// the common case and goes unmarked.
pub fn role_marker(role: NavRole) -> &'static str {
    match role {
        NavRole::Definition => "def",
        NavRole::Reference => "",
        NavRole::Text => "txt",
    }
}

/// A host occurrence's line, ready for [`row`].
fn hit_text(hit: &kubiq_proto::nav::NavHit) -> (String, std::ops::Range<usize>) {
    crate::ui::search::nav_hit_line(hit)
}

/// The base of every pickable row: selection, hover and the click that picks it.
fn pickable(index: usize, selected: bool, cx: &mut Context<AppState>) -> gpui::Stateful<gpui::Div> {
    div()
        .id(("code-nav-row", index))
        .flex()
        .items_center()
        .gap_2()
        .px_2()
        .py_0p5()
        .max_w(px(640.))
        .overflow_hidden()
        .whitespace_nowrap()
        .font_family(theme::MONO_FONT)
        .text_size(theme::font(Family::Content, Role::Label))
        .text_color(theme::text_muted())
        .when(selected, |this| {
            this.bg(theme::selected()).text_color(theme::text())
        })
        .hover(|style| style.bg(theme::hover()))
        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
            this.code_nav_pick(index, window, cx)
        }))
}

/// The text with its mark drawn stronger.
fn marked(text: &str, mark: std::ops::Range<usize>) -> AnyElement {
    let mark = mark.start.min(text.len())..mark.end.min(text.len());
    let ok = text.is_char_boundary(mark.start) && text.is_char_boundary(mark.end);
    let mark = if ok { mark } else { 0..0 };
    let (before, rest) = text.split_at(mark.start);
    let (word, after) = rest.split_at(mark.end - mark.start);
    div()
        .flex()
        .min_w(px(0.))
        .overflow_hidden()
        .child(before.to_string())
        .child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::link_underline())
                .child(word.to_string()),
        )
        .child(after.to_string())
        .into_any_element()
}

/// One place: line number, marker, the line with the name marked.
fn row(index: usize, line: &Line, selected: bool, cx: &mut Context<AppState>) -> AnyElement {
    pickable(index, selected, cx)
        .child(
            div()
                .w(px(36.))
                .flex_none()
                .text_color(theme::text_faint())
                .child(line.number.to_string()),
        )
        .child(
            div()
                .w(px(24.))
                .flex_none()
                .text_color(theme::accent())
                .child(line.marker),
        )
        .child(marked(line.text, line.mark.clone()))
        .into_any_element()
}

/// One definition candidate: kind sigil, name and container, and `path:line` at the far end.
fn candidate(
    index: usize,
    sigil: &'static str,
    text: &str,
    name_len: usize,
    place: &str,
    selected: bool,
    cx: &mut Context<AppState>,
) -> AnyElement {
    pickable(index, selected, cx)
        .child(
            div()
                .w(px(24.))
                .flex_none()
                .text_color(theme::accent())
                .child(sigil),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .child(marked(text, 0..name_len)),
        )
        .child(
            div()
                .flex_none()
                .text_color(theme::text_faint())
                .child(place.to_string()),
        )
        .into_any_element()
}
