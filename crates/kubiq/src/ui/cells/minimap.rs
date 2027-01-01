//! The minimap of a cell document: a strip down the body's right edge, off by default and switched
//! from the tab's `⋯` (*Show minimap*, per tab). It draws one block per row, as tall as the list
//! measured it — prose light, a cell in its state's colour — over the whole document, and the
//! viewport as a band. A press or a drag on the strip scrolls the list there. The Markdown view's
//! own minimap draws a Markdown document's blocks, and a cell document's rows are not those.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    AnyElement, Bounds, Context, InteractiveElement as _, IntoElement, ListOffset, ListState,
    MouseButton, ParentElement as _, Pixels, Stateful, Styled as _, Window, canvas, div, fill,
    point, px, size,
};

use super::page::{Key, page};
use crate::app::AppState;
use crate::theme;
use crate::ui::{eid, handler};

/// How wide the strip is.
const WIDTH: f32 = 56.;
/// The height a row is drawn at before the list has measured it.
const ESTIMATE: f32 = 60.;
/// The strip's inner padding.
const PAD: f32 = 6.;

/// The tabs whose minimap is on, by tab key. View state: not saved.
#[derive(Default)]
struct Shown(std::collections::HashSet<String>);

impl gpui::Global for Shown {}

/// Whether the tab `file_key` shows its minimap.
pub fn shown(file_key: &str, cx: &gpui::App) -> bool {
    cx.try_global::<Shown>()
        .is_some_and(|s| s.0.contains(file_key))
}

/// The `⋯` row: *Show minimap* or *Hide minimap*.
pub fn menu(
    _app: &AppState,
    file: &crate::state::editor::OpenFile,
    cx: &gpui::App,
) -> Vec<crate::ext::viewer::ViewerAction> {
    vec![crate::ext::viewer::ViewerAction {
        label: if shown(&file.key(), cx) {
            "Hide minimap".into()
        } else {
            "Show minimap".into()
        },
        enabled: true,
        run: |_this, file_key, _window, cx| {
            let set = &mut cx.default_global::<Shown>().0;
            if !set.remove(file_key) {
                set.insert(file_key.to_string());
            }
            cx.notify();
        },
    }]
}

/// The strip's state: each row's last measured height, where the strip was painted, and a drag.
#[derive(Default)]
pub struct Mini {
    heights: Vec<f32>,
    /// The layout `heights` is counted for (its serial).
    serial: Option<u64>,
    /// Each row's colour, and what they were taken from.
    tones: Rc<Vec<gpui::Rgba>>,
    tones_of: Option<(u64, u64)>,
    bounds: Option<Bounds<Pixels>>,
    pub(super) dragging: bool,
}

/// Bring the rows' heights up to date: every row once for each layout, then only the rows the
/// list can have measured again since — those on screen and in its overdraw.
fn heights(mini: &mut Mini, list: &ListState) {
    let rows = list.item_count();
    let fresh = mini.heights.len() != rows;
    mini.heights.resize(rows, ESTIMATE);
    let measure = |ix: usize| list.bounds_for_item(ix).map(|b| f32::from(b.size.height));
    if fresh {
        for ix in 0..rows {
            if let Some(h) = measure(ix) {
                mini.heights[ix] = h;
            }
        }
        return;
    }
    let reach = f32::from(list.viewport_bounds().size.height) * 2. + 600.;
    let mut seen = 0.;
    for ix in list.logical_scroll_top().item_ix..rows {
        if let Some(h) = measure(ix) {
            mini.heights[ix] = h;
        }
        seen += mini.heights[ix];
        if seen > reach {
            break;
        }
    }
}

/// The rows' colours, taken again only when the layout (`serial`) or the state the colours show
/// (`stamp`) changed.
pub fn tones_for(
    mini: &Rc<RefCell<Mini>>,
    serial: u64,
    stamp: u64,
    tones: impl FnOnce() -> Vec<gpui::Rgba>,
) -> Rc<Vec<gpui::Rgba>> {
    let key = (serial, stamp);
    let mut m = mini.borrow_mut();
    if m.tones_of != Some(key) {
        m.tones = Rc::new(tones());
        m.tones_of = Some(key);
    }
    follow(&mut m, serial);
    m.tones.clone()
}

/// A new layout: the row indices moved, so every row is counted again.
fn follow(m: &mut Mini, serial: u64) {
    if m.serial != Some(serial) {
        m.serial = Some(serial);
        m.heights.clear();
    }
}

/// What the tab's scrollbar measures the document by: the same heights the strip draws.
pub fn bar(
    mini: &Rc<RefCell<Mini>>,
    serial: u64,
    list: &ListState,
) -> crate::ui::kit::EstimatedList {
    let mut m = mini.borrow_mut();
    follow(&mut m, serial);
    heights(&mut m, list);
    let mut height = 0.;
    let tops = m
        .heights
        .iter()
        .map(|h| {
            let top = height;
            height += h;
            top
        })
        .collect();
    crate::ui::kit::EstimatedList::new(list.clone(), tops, height)
}

/// Scroll the list so the document point under `y` (a window coordinate on the strip) is in the
/// middle of the viewport.
pub fn scrub(mini: &Rc<RefCell<Mini>>, list: &ListState, y: Pixels) {
    let mut m = mini.borrow_mut();
    let Some(bounds) = m.bounds else {
        return;
    };
    heights(&mut m, list);
    let hs = &m.heights;
    let total: f32 = hs.iter().sum();
    let inner = f32::from(bounds.size.height) - 2. * PAD;
    if total <= 0. || inner <= 0. {
        return;
    }
    let at = ((f32::from(y) - f32::from(bounds.origin.y) - PAD) / inner).clamp(0., 1.) * total;
    let view = f32::from(list.viewport_bounds().size.height);
    let mut want = (at - view / 2.).max(0.);
    for (ix, h) in hs.iter().enumerate() {
        if want < *h || ix + 1 == hs.len() {
            list.scroll_to(ListOffset {
                item_ix: ix,
                offset_in_item: px(want.min(*h)),
            });
            return;
        }
        want -= h;
    }
}

/// The strip. `tones` is each row's colour.
pub fn strip(
    key: &Key,
    mini: Rc<RefCell<Mini>>,
    list: ListState,
    tones: Rc<Vec<gpui::Rgba>>,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let (paint_mini, paint_list) = (mini.clone(), list.clone());
    let (entity, down_list) = (cx.entity(), list);
    div()
        .id(eid("cells-minimap", &key.1))
        .flex_none()
        .w(px(WIDTH))
        .h_full()
        .border_l_1()
        .border_color(theme::border())
        .cursor_pointer()
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, (), window, _| {
                    let mut m = paint_mini.borrow_mut();
                    m.bounds = Some(bounds);
                    heights(&mut m, &paint_list);
                    paint(&m.heights, &tones, &paint_list, bounds, window);
                },
            )
            .size_full(),
        )
        .on_mouse_down(MouseButton::Left, move |event, window, cx| {
            cx.stop_propagation();
            mini.borrow_mut().dragging = true;
            scrub(&mini, &down_list, event.position.y);
            handler(&entity, |_this, _w, cx| cx.notify())(window, cx);
        })
        .into_any_element()
}

fn paint(
    hs: &[f32],
    tones: &[gpui::Rgba],
    list: &ListState,
    bounds: Bounds<Pixels>,
    window: &mut Window,
) {
    let total: f32 = hs.iter().sum();
    let inner = f32::from(bounds.size.height) - 2. * PAD;
    if total <= 0. || inner <= 0. {
        return;
    }
    let scale = inner / total;
    let left = f32::from(bounds.origin.x) + PAD;
    let width = f32::from(bounds.size.width) - 2. * PAD;
    let top = f32::from(bounds.origin.y) + PAD;
    let mut y = 0.;
    for (h, tone) in hs.iter().zip(tones) {
        // A gap of one pixel between rows, where a row is tall enough to keep one.
        let drawn = (h * scale - 1.).max(1.);
        window.paint_quad(fill(
            Bounds::new(
                point(px(left), px(top + y * scale)),
                size(px(width), px(drawn)),
            ),
            *tone,
        ));
        y += h;
    }
    // The viewport, as a band over the rows.
    let at = list.logical_scroll_top();
    let above: f32 = hs.iter().take(at.item_ix).sum::<f32>() + f32::from(at.offset_in_item);
    let view = f32::from(list.viewport_bounds().size.height);
    window.paint_quad(fill(
        Bounds::new(
            point(px(left - PAD / 2.), px(top + above * scale)),
            size(px(width + PAD), px((view * scale).max(4.))),
        ),
        theme::accent_soft(),
    ));
}

/// The strip's drag, tracked on the whole tab: its first pixel is usually off the strip.
pub(super) fn track(
    root: Stateful<gpui::Div>,
    key: &Key,
    cx: &mut Context<AppState>,
) -> Stateful<gpui::Div> {
    root.on_mouse_move({
        let k = key.clone();
        cx.listener(move |_this, event: &gpui::MouseMoveEvent, _w, cx| {
            let tab = page(cx, &k);
            let mini = tab.mini.clone();
            if !mini.borrow().dragging {
                return;
            }
            if event.pressed_button != Some(MouseButton::Left) {
                mini.borrow_mut().dragging = false;
                return;
            }
            if let Some(list) = tab.list.clone() {
                scrub(&mini, &list, event.position.y);
                cx.notify();
            }
        })
    })
    .on_mouse_up(MouseButton::Left, {
        let k = key.clone();
        cx.listener(move |_this, _: &gpui::MouseUpEvent, _w, cx| {
            page(cx, &k).mini.borrow_mut().dragging = false;
        })
    })
}
