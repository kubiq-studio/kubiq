//! The explorer row and the explorer body every source draws (`inbox-unified-explorer` §6.1).
//!
//! **One renderer, many sources.** A KB source, a connection and, later, a bucket draw a line the
//! same way: the indent and the selection of [`file_row`], then the disclosure, the mark and the
//! name. What follows the name — a state word, a count, a retry — is the caller's, added as
//! children of the line this returns, and so are the press and the right-click.
//!
//! The project's own explorer keeps its own line for now: it has drag, drop, git colours and a
//! list arrangement this row does not carry.

use gpui::{
    App, ClickEvent, Div, ElementId, FocusHandle, InteractiveElement, IntoElement, ParentElement,
    ScrollHandle, Stateful, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder, px,
};

use crate::theme;
use crate::theme::{Family, Role};
use crate::ui::kit::files::{file_row, twisty};

/// The width the disclosure takes, so a leaf can keep its label under its parent's.
const DISCLOSURE: f32 = 16.;

/// A press handler, boxed so a row can carry one.
pub type OnPress = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// What a row draws before its mark.
pub enum Disclosure {
    /// Nothing: the mark sits where a twisty would. A file in a folder tree.
    Leaf,
    /// An empty slot the width of a twisty, so the label lines up with an expandable sibling's.
    Gap,
    /// A twisty, and what a press on it does. Its press does not reach the row.
    Twisty {
        id: ElementId,
        open: bool,
        on_toggle: OnPress,
    },
}

impl Disclosure {
    /// A twisty with its own press.
    pub fn twisty(
        id: impl Into<ElementId>,
        open: bool,
        on_toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        Disclosure::Twisty {
            id: id.into(),
            open,
            on_toggle: Box::new(on_toggle),
        }
    }
}

/// One explorer line: the indent, the selection, the disclosure, the mark and the name. The caller
/// adds what follows the name, the press and the right-click.
pub fn tree_line(
    id: impl Into<ElementId>,
    depth: usize,
    selected: bool,
    font_size: f32,
    disclosure: Disclosure,
    mark: impl IntoElement,
    name: impl IntoElement,
) -> Stateful<Div> {
    let line = file_row(id, depth, selected, false, false, font_size);
    let line = match disclosure {
        Disclosure::Leaf => line,
        Disclosure::Gap => line.child(div().size(px(DISCLOSURE)).flex_none()),
        Disclosure::Twisty {
            id,
            open,
            on_toggle,
        } => line.child(twisty(id, open, move |event, window, cx| {
            cx.stop_propagation();
            on_toggle(event, window, cx);
        })),
    };
    line.child(mark).child(name)
}

/// The scrolling column the rows sit in. `focus` is the tree's own focus, when it takes keys;
/// `nothing` says that a filter is on and no row matches, which is drawn rather than left blank.
pub fn tree_body(
    id: impl Into<ElementId>,
    scroll: &ScrollHandle,
    focus: Option<&FocusHandle>,
    nothing: bool,
    rows: Vec<gpui::AnyElement>,
) -> impl IntoElement {
    let id = id.into();
    let bar = ElementId::from((id.clone(), "bar"));
    let body = div()
        .id(id)
        .when_some(focus, |this, focus| this.track_focus(focus))
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.))
        .overflow_y_scroll()
        .children(nothing.then(|| {
            div()
                .px_3()
                .py_2()
                .text_size(theme::font(Family::Chrome, Role::Label))
                .text_color(theme::text_faint())
                .child("Nothing matches")
        }))
        .children(rows);
    crate::ui::kit::scroll_area_with(bar, scroll, body)
}
