//! A scrolling body with its scrollbar.
//!
//! GPUI scrolls a body and draws nothing for it. [`scroll_area`] adds the bar and owns the handle;
//! [`scroll_area_with`] takes the handle a caller already holds. [`scrollbar`] is the bar alone,
//! for a body that lays itself out.
//!
//! The bar is a sibling over the body, never a child: a child would scroll away with the content.

use std::rc::Rc;

use gpui::{
    App, Bounds, Div, ElementId, IntoElement, ListOffset, ListState, ParentElement, Pixels, Point,
    RenderOnce, ScrollHandle, Size, Stateful, StatefulInteractiveElement, Styled, UniformList,
    UniformListScrollHandle, Window, div, point, prelude::FluentBuilder, px, size,
};
use gpui_component::scroll::{Scrollbar, ScrollbarHandle, ScrollbarMode};

/// The room an always-drawn bar takes beside the content, so it covers no control at a row's end.
const GUTTER: f32 = 14.;

/// A body that scrolls under a handle.
pub trait Scrolls: IntoElement + 'static {
    type Handle: ScrollbarHandle + Clone;
    fn fresh() -> Self::Handle;
    fn tracked(self, handle: &Self::Handle) -> Self;
}

impl Scrolls for Stateful<Div> {
    type Handle = ScrollHandle;
    fn fresh() -> ScrollHandle {
        ScrollHandle::new()
    }
    fn tracked(self, handle: &ScrollHandle) -> Self {
        self.track_scroll(handle)
    }
}

impl Scrolls for UniformList {
    type Handle = UniformListScrollHandle;
    fn fresh() -> UniformListScrollHandle {
        UniformListScrollHandle::new()
    }
    fn tracked(self, handle: &UniformListScrollHandle) -> Self {
        self.track_scroll(handle)
    }
}

/// A `list()` whose rows' heights the caller estimates.
///
/// The list counts a row it has not drawn as empty, so its own total makes the thumb far too long
/// and moves it as the reader scrolls. This handle answers from the caller's heights instead.
#[derive(Clone)]
pub struct EstimatedList {
    list: ListState,
    /// Where each row starts, ascending, in pixels.
    tops: Rc<Vec<f32>>,
    height: f32,
}

impl EstimatedList {
    pub fn new(list: ListState, tops: Vec<f32>, height: f32) -> Self {
        Self {
            list,
            tops: Rc::new(tops),
            height,
        }
    }
}

impl ScrollbarHandle for EstimatedList {
    fn viewport_bounds(&self) -> Bounds<Pixels> {
        self.list.viewport_bounds()
    }

    fn offset(&self) -> Point<Pixels> {
        let at = self.list.logical_scroll_top();
        let top = self.tops.get(at.item_ix).copied().unwrap_or(self.height);
        let most = (px(self.height) - self.list.viewport_bounds().size.height).max(px(0.));
        point(px(0.), -(px(top) + at.offset_in_item).min(most))
    }

    fn set_offset(&self, offset: Point<Pixels>) {
        let want = f32::from(-offset.y).max(0.);
        let ix = self
            .tops
            .partition_point(|top| *top <= want)
            .saturating_sub(1);
        self.list.scroll_to(ListOffset {
            item_ix: ix,
            offset_in_item: px(want - self.tops.get(ix).copied().unwrap_or(0.)),
        });
    }

    fn content_size(&self) -> Size<Pixels> {
        let view = self.list.viewport_bounds().size;
        size(view.width, px(self.height))
    }
}

/// The bar alone, over the nearest `relative` ancestor.
pub fn scrollbar<H: ScrollbarHandle + Clone>(id: impl Into<ElementId>, handle: &H) -> Div {
    div()
        .absolute()
        .inset_0()
        .child(Scrollbar::vertical(handle).id(id).viewport_from_layout())
}

/// `body` with a scrollbar, filling its flex parent. `body` still sets its own overflow.
pub fn scroll_area<B: Scrolls>(id: impl Into<ElementId>, body: B) -> ScrollArea<B> {
    ScrollArea {
        id: id.into(),
        body,
        handle: None,
        max_height: None,
        both: false,
    }
}

/// [`scroll_area`] on a handle the caller holds.
pub fn scroll_area_with<B: Scrolls>(
    id: impl Into<ElementId>,
    handle: &B::Handle,
    body: B,
) -> ScrollArea<B> {
    scroll_area(id, body).handle(Some(handle))
}

#[derive(IntoElement)]
pub struct ScrollArea<B: Scrolls> {
    id: ElementId,
    body: B,
    handle: Option<B::Handle>,
    max_height: Option<Pixels>,
    both: bool,
}

impl<B: Scrolls> ScrollArea<B> {
    /// Take the content's height up to `height`, rather than fill the parent. The body carries the
    /// same `max_h`.
    pub fn max_height(mut self, height: Pixels) -> Self {
        self.max_height = Some(height);
        self
    }

    /// Scroll on `handle` when there is one, so the caller can move the body.
    pub fn handle(mut self, handle: Option<&B::Handle>) -> Self {
        self.handle = handle.cloned();
        self
    }

    /// A horizontal bar as well. Such a body gets no gutter: its content is wider than its box.
    pub fn both(mut self) -> Self {
        self.both = true;
        self
    }
}

impl<B: Scrolls> RenderOnce for ScrollArea<B> {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let handle = match self.handle {
            Some(handle) => handle,
            None => window
                .use_keyed_state(self.id.clone(), cx, |_, _| B::fresh())
                .read(cx)
                .clone(),
        };
        // Last frame's measure. It cannot flicker: the gutter only narrows the content, so a body
        // that overflows without it overflows with it.
        let overflows =
            handle.content_size().height > handle.viewport_bounds().size.height + px(1.);
        let always = gpui_component::Theme::global(cx).scrollbar_mode == ScrollbarMode::Always;
        let bar = if self.both {
            Scrollbar::new(&handle)
        } else {
            Scrollbar::vertical(&handle)
        };
        div()
            .relative()
            .flex()
            .flex_col()
            .min_w(px(0.))
            .map(|this| match self.max_height {
                Some(height) => this.flex_none().max_h(height),
                None => this.flex_1().min_h(px(0.)),
            })
            .when(always && overflows && !self.both, |this| {
                this.pr(px(GUTTER))
            })
            .child(self.body.tracked(&handle))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .child(bar.id(self.id).viewport_from_layout()),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::ListAlignment;

    #[test]
    fn an_estimated_list_goes_where_the_bar_puts_it() {
        let list = ListState::new(3, ListAlignment::Top, px(0.));
        let bar = EstimatedList::new(list.clone(), vec![0., 100., 250.], 400.);
        assert_eq!(bar.content_size().height, px(400.));

        for (y, row, into) in [(0., 0, 0.), (99., 0, 99.), (100., 1, 0.), (300., 2, 50.)] {
            bar.set_offset(point(px(0.), px(-y)));
            let at = list.logical_scroll_top();
            assert_eq!((at.item_ix, at.offset_in_item), (row, px(into)));
            assert_eq!(bar.offset().y, px(-y));
        }
    }
}
