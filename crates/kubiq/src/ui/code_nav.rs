//! In-file code navigation, as the buffer draws it: the keys, the `secondary`+`shift`+click, and
//! the popover of definitions or occurrences. The state is `AppState::code_nav`, and
//! `app/code_nav.rs` fills it.
//!
//! Only a buffer whose extension [`navigable`] accepts gets the wrapper, and only such a buffer
//! gets the definition provider (`app/editor.rs`). A text, JSON or Markdown buffer gets neither.
//!
//! Keys: `f12` and `shift-f12` are bound for `CodeBuffer > Input`, and `CodeBuffer` is on the
//! wrapper only. The popover's `escape`, `up`, `down` and `enter` are bound for `CodeNav > Input`.
//! `CodeNav` is on the wrapper only while the popover is drawn for that tab, which
//! `AppState::code_nav_live` decides on each frame. Both are registered after the component
//! library's own `Input` bindings (`app::install_key_bindings`), so ours win the tie.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, InteractiveElement as _, IntoElement as _,
    KeyBinding, MouseButton, MouseDownEvent, ParentElement as _, StatefulInteractiveElement as _,
    Styled as _, actions, div, px,
};
use kubiq_code::Role as Occurs;

use crate::app::AppState;
use crate::state::OpenFile;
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
        CodeNavClose,
        CodeNavUp,
        CodeNavDown,
        CodeNavPick
    ]
);

const BUFFER_CONTEXT: &str = "CodeBuffer";
const OPEN_CONTEXT: &str = "CodeBuffer CodeNav";

/// The keys, for `app::install_key_bindings` to register after the library's own.
pub fn key_bindings() -> [KeyBinding; 6] {
    [
        // F12 is the component's own go to definition. It ships the action but binds no key.
        KeyBinding::new(
            "f12",
            gpui_component::input::GoToDefinition,
            Some("CodeBuffer > Input"),
        ),
        KeyBinding::new("shift-f12", FindOccurrences, Some("CodeBuffer > Input")),
        KeyBinding::new("escape", CodeNavClose, Some("CodeNav > Input")),
        KeyBinding::new("up", CodeNavUp, Some("CodeNav > Input")),
        KeyBinding::new("down", CodeNavDown, Some("CodeNav > Input")),
        KeyBinding::new("enter", CodeNavPick, Some("CodeNav > Input")),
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
    div()
        .id(gpui::ElementId::Name(key.clone().into()))
        .flex()
        .flex_col()
        .flex_1()
        .min_w(px(0.))
        .min_h(px(0.))
        .key_context(match open {
            Some(_) => OPEN_CONTEXT,
            None => BUFFER_CONTEXT,
        })
        .capture_any_mouse_down(
            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                if event.button == MouseButton::Left
                    && event.modifiers.secondary()
                    && event.modifiers.shift
                    && !event.modifiers.alt
                    && this.code_nav_click(&tab, event.position, window, cx)
                {
                    cx.stop_propagation();
                }
            }),
        )
        // The component clears its own hover when the pointer leaves, and tells no provider.
        .on_hover(move |hovered: &bool, window, cx| {
            if !*hovered {
                SymbolMarks::pointer_left(&marked, window, cx);
            }
        })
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
        .child(buffer)
        .when_some(open, |this, (nav, at, width)| {
            this.child(popover(nav, at, width, cx))
        })
        .into_any_element()
}

fn popover(
    nav: &crate::state::editor::CodeNav,
    at: gpui::Point<gpui::Pixels>,
    width: gpui::Pixels,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let mut rows = vec![
        div()
            .px_2()
            .py_0p5()
            .text_size(theme::font(Family::Chrome, Role::Meta))
            .text_color(theme::text_faint())
            .child(nav.title.clone())
            .into_any_element(),
    ];
    for (index, line) in nav.rows.iter().enumerate() {
        let (before, rest) = line.text.split_at(line.mark.start);
        let (word, after) = rest.split_at(line.mark.end - line.mark.start);
        let marker = match (line.role, line.kind) {
            (Occurs::Definition, Some(kind)) => kind.sigil(),
            (Occurs::Definition, None) => "def",
            (Occurs::Reference | Occurs::Text, _) => "",
        };
        rows.push(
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
                .when(index == nav.selected, |this| {
                    this.bg(theme::selected()).text_color(theme::text())
                })
                .hover(|style| style.bg(theme::hover()))
                .child(
                    div()
                        .w(px(36.))
                        .flex_none()
                        .text_color(theme::text_faint())
                        .child(line.line.to_string()),
                )
                .child(
                    div()
                        .w(px(24.))
                        .flex_none()
                        .text_color(theme::accent())
                        .child(marker),
                )
                .child(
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
                        .child(after.to_string()),
                )
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.code_nav_pick(index, window, cx)
                }))
                .into_any_element(),
        );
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
