//! In-file code navigation, as the buffer draws it: the keys, the `secondary`+`shift`+click, and
//! the popover of definitions or occurrences. The state is `AppState::code_nav`, and
//! `app/code_nav.rs` fills it.
//!
//! Keys: `shift-f12` is bound for `CodeBuffer > Input`, so it reaches a code buffer only. The
//! popover's `escape`, `up`, `down` and `enter` are bound for `CodeNav > Input`, and `CodeNav` is
//! on the buffer's wrapper only while the popover is up for that tab. Both are registered after the
//! component library's own `Input` bindings (`app::install_key_bindings`), so ours win the tie.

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
use crate::ui::kit::popover_at;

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
/// `secondary`+`shift`+click and, when it is up for this tab, the popover.
///
/// The click is caught in the capture phase and stopped there. The component's own click handler
/// reads `secondary` and ignores `shift`, so it would otherwise jump as well.
pub fn wrap(
    app: &AppState,
    file: &OpenFile,
    buffer: AnyElement,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let key = file.key();
    let open = app.code_nav.as_ref().filter(|nav| nav.key == key);
    let tab = key.clone();
    let caret = key.clone();
    div()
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
                {
                    cx.stop_propagation();
                    this.code_nav_click(&tab, event.position, window, cx);
                }
            }),
        )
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
        .when_some(open, |this, nav| this.child(popover(nav, cx)))
        .into_any_element()
}

fn popover(nav: &crate::state::editor::CodeNav, cx: &mut Context<AppState>) -> AnyElement {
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
            (Occurs::Reference, _) => "",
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
        nav.at,
        "code-nav".into(),
        px(280.),
        Some(std::rc::Rc::new(dismiss)),
        rows,
    )
}
