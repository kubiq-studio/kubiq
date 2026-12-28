//! The floating panel: a list that hangs above the element that asked for it.
//!
//! **It is drawn where it is asked for, at the asker's top edge, and painted over everything.** The
//! layer goes through `deferred` and `anchored`, exactly like the modal and the dropdown, so a panel
//! asked for at the bottom of a conversation is not clipped to that surface — it covers whatever is
//! under it, upward over the transcript. `Anchor::BottomLeft` puts its bottom edge on the trigger's
//! top edge: flush, no gap, so the row of labels it hangs from doubles as its frame.
//!
//! The shape is the shape everything else is: square, filled, a coloured left edge saying what it
//! is. The caller owns the rows; the panel owns the chrome. One open panel per asker, chosen with
//! the same toggle discipline the menus follow.

use gpui::{
    AnyElement, Div, ElementId, InteractiveElement, IntoElement, MouseButton, ParentElement as _,
    Pixels, Point, Stateful, Styled as _, anchored, deferred, div, px,
};

use crate::theme;
use crate::ui::kit::Action;
use crate::ui::kit::menu::{MENU_ANCHOR_UP, MENU_LAYER};

/// A list in a floating panel above its trigger. `id` names the deferred layer this element sits
/// on, so outside-click and `cancel_dialog` can tell one panel from the next; `min_width` is the
/// narrowest the panel will draw; `children` are the rows, already laid out in the order they go.
/// `debug` is the `debug_selector` the panel answers to, when the caller wants its tests to find
/// it by name — the dropdowns this panel mirrors do without, the tests of a conversation screen
/// name their own. `on_dismiss` is what an outside click calls, for a panel whose trigger is not
/// itself the thing clicked away from; `None` leaves the panel up until its own state is cleared,
/// which is what a panel drawn *inside* its trigger wants.
#[allow(clippy::too_many_arguments)]
pub fn popover(
    id: ElementId,
    min_width: Pixels,
    debug: Option<&'static str>,
    on_dismiss: Option<Action>,
    children: impl IntoIterator<Item = AnyElement>,
) -> AnyElement {
    super::overlay::raise();
    deferred(
        anchored()
            .anchor(MENU_ANCHOR_UP)
            .snap_to_window_with_margin(px(8.))
            .child(panel(id, min_width, debug, on_dismiss, children)),
    )
    .priority(MENU_LAYER)
    .into_any_element()
}

/// The same panel, hung below a point in window coordinates rather than above its trigger. For a
/// panel asked for at a spot inside a surface, such as a word in a buffer. `max_width` keeps it
/// inside that surface's width, and a row wider than that is cut. The window edges move it back
/// on screen.
pub fn popover_at(
    at: Point<Pixels>,
    id: ElementId,
    min_width: Pixels,
    max_width: Pixels,
    on_dismiss: Option<Action>,
    children: impl IntoIterator<Item = AnyElement>,
) -> AnyElement {
    super::overlay::raise();
    deferred(
        anchored()
            .position(at)
            .snap_to_window_with_margin(px(8.))
            .child(
                panel(id, min_width, None, on_dismiss, children)
                    .max_w(max_width)
                    .overflow_hidden(),
            ),
    )
    .priority(MENU_LAYER)
    .into_any_element()
}

fn panel(
    id: ElementId,
    min_width: Pixels,
    debug: Option<&'static str>,
    on_dismiss: Option<Action>,
    children: impl IntoIterator<Item = AnyElement>,
) -> Stateful<Div> {
    let mut panel = div()
        .id(id)
        .min_w(min_width)
        .p_1()
        .flex()
        .flex_col()
        .flex_none()
        .gap_1()
        .bg(theme::surface_raised())
        .border_l(px(theme::accent_edge()))
        .border_color(theme::accent())
        .shadow_lg()
        .occlude();
    if let Some(name) = debug {
        panel = panel.debug_selector(move || name.into());
    }
    if let Some(dismiss) = on_dismiss {
        // Same contract the context panel's: this layer is painted above whatever raised it, so a
        // click inside it must not also reach the control underneath.
        panel = panel
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down_out(move |_, window, cx| dismiss(window, cx));
    }
    panel.children(children)
}
