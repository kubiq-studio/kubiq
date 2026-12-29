//! A scrolling body with its scrollbar.
//!
//! GPUI scrolls a body and draws nothing for it. [`scroll_area`] adds the bar and owns the handle;
//! [`scroll_area_with`] takes the handle a caller already holds. [`list_scrollbar`] is the bar of a
//! `list()`, and [`scrollbar`] the bar alone, for a body that measures itself.
//!
//! The bar is a sibling over the body, never a child: a child would scroll away with the content.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    AbsoluteLength, AnyElement, App, Bounds, DefiniteLength, Div, ElementId, InteractiveElement,
    IntoElement, Length, ListOffset, ListState, ParentElement, Pixels, Point, RenderOnce,
    ScrollHandle, Size, Stateful, StatefulInteractiveElement, StyleRefinement, Styled, UniformList,
    UniformListScrollHandle, Window, canvas, div, point, prelude::FluentBuilder, px, size,
};
use gpui_component::scroll::{Scrollbar, ScrollbarHandle, ScrollbarMode};

/// The room an always-drawn bar takes beside the content, so it covers no control at a row's end.
const GUTTER: f32 = 14.;

/// Redraw the window once this frame is over, because a measurement of the frame changes its layout.
///
/// A `refresh` or a `notify` during a frame marks nothing to draw, so the frame has to end first. Ask
/// only when the result changes: each call costs a frame.
pub fn settle(window: &Window, cx: &mut App) {
    window.defer(cx, |window, _| window.refresh());
}

/// An empty layer that asks for a second frame when `wants` says so. Place it after the body that it
/// asks about, because it runs once that body is laid out.
///
/// `wants` answers only for a gutter to add. A gutter that is not needed any more goes at the next
/// frame: a picture that grows with its width overflows without the gutter and fits with it, and a
/// request in both directions would then draw for ever.
fn gutter_check(wants: impl FnOnce() -> bool + 'static) -> impl IntoElement {
    canvas(
        move |_, window, cx| {
            if wants() {
                settle(window, cx);
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .size_0()
}

/// Whether `handle`'s content is taller than its view.
fn overflows(handle: &impl ScrollbarHandle) -> bool {
    handle.content_size().height > handle.viewport_bounds().size.height + px(1.)
}

/// A body that scrolls under a handle.
pub trait Scrolls: IntoElement + InteractiveElement + Styled + 'static {
    type Handle: ScrollbarHandle + Clone;
    fn fresh() -> Self::Handle;
    fn tracked(self, handle: &Self::Handle) -> Self;
    /// Keep `GUTTER` free on the right, inside the body's own border and ground.
    fn gutter(self) -> Self;
}

impl Scrolls for Stateful<Div> {
    type Handle = ScrollHandle;
    fn fresh() -> ScrollHandle {
        ScrollHandle::new()
    }
    fn tracked(self, handle: &ScrollHandle) -> Self {
        self.track_scroll(handle)
    }
    fn gutter(self) -> Self {
        self.scrollbar_width(px(GUTTER))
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
    fn gutter(self) -> Self {
        // The list lays its rows out inside its padding and reads no `scrollbar_width`.
        self.pr(px(GUTTER))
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

/// The right padding for the box that holds a `list()` and its bar, so the bar covers no row's end.
///
/// The padding goes on the box and not on the list: a list measures its rows again only when its own
/// width changes.
pub fn list_gutter(list: &ListState, cx: &App) -> Pixels {
    match always(cx) && list_overflows(list) {
        true => px(GUTTER),
        false => px(0.),
    }
}

fn always(cx: &App) -> bool {
    gpui_component::Theme::global(cx).scrollbar_mode == ScrollbarMode::Always
}

fn list_overflows(list: &ListState) -> bool {
    list.max_offset_for_scrollbar().y > px(1.)
}

/// The bar of a `list()` that nothing else measures, over the nearest `relative` ancestor. That
/// ancestor takes [`list_gutter`] as its right padding.
///
/// It keeps each row's height once the row was drawn, and counts the others at the average of those.
pub fn list_scrollbar(id: impl Into<ElementId>, list: &ListState) -> ListBar {
    ListBar {
        id: id.into(),
        list: list.clone(),
    }
}

#[derive(IntoElement)]
pub struct ListBar {
    id: ElementId,
    list: ListState,
}

/// A row nothing is known about yet: near a card or a line of prose.
const ROW_GUESS: f32 = 60.;

/// Where each row starts, and the height of them all, with the average standing in for a row that
/// was never drawn.
fn stacked(heights: &[Option<f32>]) -> (Vec<f32>, f32) {
    let known: Vec<f32> = heights.iter().flatten().copied().collect();
    let guess = match known.len() {
        0 => ROW_GUESS,
        n => known.iter().sum::<f32>() / n as f32,
    };
    let mut height = 0.;
    let tops = heights
        .iter()
        .map(|h| {
            let top = height;
            height += h.unwrap_or(guess);
            top
        })
        .collect();
    (tops, height)
}

impl RenderOnce for ListBar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let held = window
            .use_keyed_state(self.id.clone(), cx, |_, _| {
                Rc::new(RefCell::new(Vec::<Option<f32>>::new()))
            })
            .read(cx)
            .clone();
        let mut heights = held.borrow_mut();
        let rows = self.list.item_count();
        if heights.len() != rows {
            heights.clear();
            heights.resize(rows, None);
        }
        // The list answers for the rows from its top down to the last one it drew.
        for ix in self.list.logical_scroll_top().item_ix..rows {
            match self.list.bounds_for_item(ix) {
                Some(bounds) => heights[ix] = Some(f32::from(bounds.size.height)),
                None => break,
            }
        }
        let (tops, height) = stacked(&heights);
        let missing = always(cx) && !list_overflows(&self.list);
        let list = self.list.clone();
        scrollbar(self.id, &EstimatedList::new(self.list, tops, height))
            .child(gutter_check(move || missing && list_overflows(&list)))
    }
}

/// `body` with a scrollbar on each axis it scrolls.
///
/// The body keeps its look and its listeners. What places it among its siblings — its flex, size,
/// margin and position — moves to the box that holds both, so a call site only wraps what it had.
/// The body needs an `id`.
pub fn scroll_area<B: Scrolls>(body: B) -> ScrollArea<B> {
    ScrollArea { body, handle: None }
}

/// [`scroll_area`] on a handle the caller holds.
pub fn scroll_area_with<B: Scrolls>(handle: &B::Handle, body: B) -> ScrollArea<B> {
    scroll_area(body).handle(Some(handle))
}

#[derive(IntoElement)]
pub struct ScrollArea<B: Scrolls> {
    body: B,
    handle: Option<B::Handle>,
}

impl<B: Scrolls> ScrollArea<B> {
    /// Scroll on `handle` when there is one, so the caller can move the body.
    pub fn handle(mut self, handle: Option<&B::Handle>) -> Self {
        self.handle = handle.cloned();
        self
    }
}

// A child or a style given to the area goes to the body, so a helper can hand out an area to fill.
impl<B: Scrolls> Styled for ScrollArea<B> {
    fn style(&mut self) -> &mut StyleRefinement {
        self.body.style()
    }
}

impl<B: Scrolls + ParentElement> ParentElement for ScrollArea<B> {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.body.extend(elements);
    }
}

impl<B: Scrolls> RenderOnce for ScrollArea<B> {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let mut body = self.body;
        let own = body.interactivity().element_id.clone();
        debug_assert!(own.is_some(), "a body with no id does not scroll");
        let id = ElementId::from((own.unwrap_or_else(|| "scroll-area".into()), "bar"));
        let handle = match self.handle {
            Some(handle) => handle,
            None => window
                .use_keyed_state(id.clone(), cx, |_, _| B::fresh())
                .read(cx)
                .clone(),
        };

        let mut outer = div().relative().flex().flex_col();
        let place = outer.style();
        let style = body.style();
        place.flex_grow = style.flex_grow.take();
        place.flex_shrink = style.flex_shrink.take();
        place.flex_basis = style.flex_basis.take();
        place.align_self = style.align_self.take();
        place.size = std::mem::take(&mut style.size);
        place.min_size = std::mem::take(&mut style.min_size);
        place.max_size = std::mem::take(&mut style.max_size);
        place.margin = std::mem::take(&mut style.margin);
        place.inset = std::mem::take(&mut style.inset);
        if let Some(position) = style.position.take() {
            place.position = Some(position);
        }
        let both = style.overflow.x == Some(gpui::Overflow::Scroll);
        // A box as tall as its content up to a cap: the body needs the same cap to scroll in it.
        if let Some(cap @ Length::Definite(DefiniteLength::Absolute(AbsoluteLength::Pixels(_)))) =
            place.max_size.height
        {
            style.max_size.height = Some(cap);
        }
        let body = body.flex_auto().min_h(px(0.));

        // Last frame's measure. When this frame's differs, `gutter_check` asks for the next one.
        let gutter = always(cx) && overflows(&handle);
        let missing = always(cx) && !gutter;
        let laid_out = handle.clone();
        let bar = if both {
            Scrollbar::new(&handle)
        } else {
            Scrollbar::vertical(&handle)
        };
        outer
            .child(body.tracked(&handle).when(gutter, Scrolls::gutter))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .child(bar.id(id).viewport_from_layout())
                    .child(gutter_check(move || missing && overflows(&laid_out))),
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

    #[test]
    fn a_row_never_drawn_counts_as_the_average() {
        let (tops, height) = stacked(&[Some(20.), None, Some(40.), None]);
        assert_eq!(tops, [0., 20., 50., 90.]);
        assert_eq!(height, 120.);
        assert_eq!(stacked(&[None]).1, ROW_GUESS);
    }
}
