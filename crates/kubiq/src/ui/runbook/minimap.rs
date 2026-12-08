//! The minimap: a strip down the body's right edge, off by default and switched from the tab's
//! `⋯` (*Show minimap*, per tab). It draws one block per row, as tall as the list measured it —
//! prose light, a cell in its state's colour — over the whole document, and the viewport as a
//! band. A press or a drag on the strip scrolls the list there. The Markdown view's own minimap
//! draws a Markdown document's blocks, and the runbook's rows are not those, so this is its own.

use std::cell::RefCell;

use gpui::{Bounds, ListOffset, ListState, MouseButton, Pixels, canvas, fill, point, size};

use super::*;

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
pub(super) fn shown(file_key: &str, cx: &gpui::App) -> bool {
    cx.try_global::<Shown>()
        .is_some_and(|s| s.0.contains(file_key))
}

/// The `⋯` row: *Show minimap* or *Hide minimap*.
pub(super) fn menu(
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
pub(super) struct Mini {
    heights: Vec<f32>,
    bounds: Option<Bounds<Pixels>>,
    pub(super) dragging: bool,
}

/// The rows' heights: measured where the list has measured them, the last known or an estimate
/// elsewhere.
fn heights(mini: &mut Mini, list: &ListState, rows: usize) -> Vec<f32> {
    mini.heights.resize(rows, ESTIMATE);
    for (ix, h) in mini.heights.iter_mut().enumerate() {
        if let Some(b) = list.bounds_for_item(ix) {
            *h = f32::from(b.size.height);
        }
    }
    mini.heights.clone()
}

/// Scroll the list so the document point under `y` (a window coordinate on the strip) is in the
/// middle of the viewport.
pub(super) fn scrub(mini: &Rc<RefCell<Mini>>, list: &ListState, y: Pixels) {
    let mut m = mini.borrow_mut();
    let Some(bounds) = m.bounds else {
        return;
    };
    let rows = list.item_count();
    let hs = heights(&mut m, list, rows);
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
pub(super) fn strip(
    key: &Key,
    mini: Rc<RefCell<Mini>>,
    list: ListState,
    tones: Vec<gpui::Rgba>,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let (paint_mini, paint_list) = (mini.clone(), list.clone());
    let (entity, down_list) = (cx.entity(), list);
    div()
        .id(eid("rb-minimap", &key.1))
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
                    let hs = heights(&mut m, &paint_list, tones.len());
                    paint(&hs, &tones, &paint_list, bounds, window);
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

/// Each row's colour on the strip: prose and an example light, a cell its state's colour, the
/// open editor the accent.
pub(super) fn tones(
    layout: &Layout,
    book: &Runbook,
    snap: Option<&kubiq_proto::runbook::Snapshot>,
) -> Vec<gpui::Rgba> {
    layout
        .rows
        .iter()
        .map(|row| match row {
            Row::Prose { .. } => theme::border(),
            Row::Cell { cell, .. } => book
                .cells
                .get(*cell)
                .map_or(theme::text_faint(), |c| cell_tone(c, snap)),
            Row::Run { .. } => theme::text_muted(),
            Row::Editor => theme::accent(),
            Row::First => theme::transparent(),
        })
        .collect()
}

fn cell_tone(
    cell: &kubiq_runbook::model::Cell,
    snap: Option<&kubiq_proto::runbook::Snapshot>,
) -> gpui::Rgba {
    match snap.and_then(|s| s.states.step(&cell.id)).map(|s| s.state) {
        Some(state) if !cell.prelude => state_chip(state).0,
        _ if cell.prelude => theme::accent(),
        _ => theme::text_faint(),
    }
}
