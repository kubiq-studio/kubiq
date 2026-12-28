//! The tool strip's split: which controls stay on a strip that is too short, which move into its
//! More panel, and where the separators go.
//!
//! `kit::ToolStrip` is a `RenderOnce`. The decision worth asserting is the free function behind
//! it, `kit::strip::fit`: widths and a budget in, the shown and the hidden slots out. The drawing
//! is render-checked by `sink.rs`, which draws the style reference with the specimen on it.
//!
//! The last tests open a window and touch nothing. A strip and a scrolling body are laid out from
//! the measurements of the frame before, so each has to ask for the frame that uses them.

#[cfg(feature = "gpui-fast")]
extern crate gpui_fast as gpui;

use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, Render, StatefulInteractiveElement,
    Styled, TestAppContext, Window, div, px,
};
use kubiq::ui::kit::scroll_area;
use kubiq::ui::kit::strip::{Fit, Slot, StripItem, ToolStrip, fit, open_more};

const B: Slot = Slot::Item {
    width: 30.,
    pinned: false,
};
const PIN: Slot = Slot::Item {
    width: 30.,
    pinned: true,
};
const RULE: Slot = Slot::Sep {
    width: 9.,
    group: true,
};
const DECOR: Slot = Slot::Sep {
    width: 9.,
    group: false,
};

#[test]
fn everything_shows_when_everything_fits() {
    let slots = [B, B, RULE, B];
    // 30 + 30 + 9 + 30, no gap.
    let got = fit(&slots, 99., 0., 30., false);
    assert_eq!(
        got,
        Fit {
            shown: vec![0, 1, 2, 3],
            hidden: vec![],
            more: false
        }
    );
}

#[test]
fn controls_drop_from_the_end_and_the_more_button_takes_their_place() {
    let slots = [B, B, B, B];
    // Room for two controls and the More button.
    let got = fit(&slots, 90., 0., 30., false);
    assert_eq!(got.shown, vec![0, 1]);
    assert_eq!(got.hidden, vec![2, 3]);
    assert!(got.more);
}

#[test]
fn the_gap_counts_between_every_drawn_slot() {
    let slots = [B, B, B];
    // Three controls with two 4px gaps is 98: one short of fitting in 97.
    let got = fit(&slots, 97., 4., 30., false);
    // Two controls, the More button, two gaps: 98 again, so only one control stays.
    assert_eq!(got.shown, vec![0]);
    assert_eq!(got.hidden, vec![1, 2]);
}

#[test]
fn a_narrow_control_after_a_wide_one_that_did_not_fit_drops_too() {
    let wide = Slot::Item {
        width: 100.,
        pinned: false,
    };
    let slots = [B, wide, B];
    let got = fit(&slots, 100., 0., 30., false);
    // The third would fit after the first, but the order on the strip never changes.
    assert_eq!(got.shown, vec![0]);
    assert_eq!(got.hidden, vec![1, 2]);
}

#[test]
fn a_pinned_control_stays_and_its_width_is_reserved() {
    let slots = [B, B, B, PIN];
    // The pin and the More button take 60, so one control fits beside them.
    let got = fit(&slots, 90., 0., 30., false);
    assert_eq!(got.shown, vec![0, 3]);
    assert_eq!(got.hidden, vec![1, 2]);
}

#[test]
fn no_separator_dangles_on_the_strip() {
    let slots = [B, RULE, B, B];
    // Room for one control and the More button: the rule after it has nothing beyond it.
    let got = fit(&slots, 60., 0., 30., false);
    assert_eq!(got.shown, vec![0]);
    // The rule falls before the first hidden control, so the panel does not start with it.
    assert_eq!(got.hidden, vec![2, 3]);
}

#[test]
fn a_group_boundary_becomes_a_rule_in_the_panel_and_decoration_is_dropped() {
    let slots = [B, B, RULE, B, DECOR, B];
    let got = fit(&slots, 30., 0., 30., false);
    assert_eq!(got.shown, Vec::<usize>::new());
    assert_eq!(got.hidden, vec![0, 1, 2, 3, 5]);
}

#[test]
fn two_separators_in_a_row_show_once() {
    let slots = [B, RULE, RULE, B];
    let got = fit(&slots, 1000., 0., 30., false);
    assert_eq!(got.shown, vec![0, 1, 3]);
    let got = fit(&slots, 0., 0., 30., false);
    assert_eq!(got.hidden, vec![0, 1, 3]);
}

#[test]
fn a_strip_with_rows_of_its_own_always_shows_the_more_button() {
    let slots = [B, PIN];
    let got = fit(&slots, 1000., 0., 15., true);
    assert_eq!(
        got,
        Fit {
            shown: vec![0, 1],
            hidden: vec![],
            more: true
        }
    );
}

#[test]
fn a_strip_too_narrow_for_its_pins_moves_them_too() {
    let slots = [B, PIN, PIN];
    // Room for one pin and the More button: the last pin goes first.
    let got = fit(&slots, 60., 0., 30., false);
    assert_eq!(got.shown, vec![1]);
    assert_eq!(got.hidden, vec![0, 2]);
}

// ── the second frame ────────────────────────────────────────────────

/// How many times the window drew, and what it draws.
struct Page {
    frames: usize,
    content: fn() -> gpui::AnyElement,
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.frames += 1;
        div().w(px(300.)).h(px(200.)).child((self.content)())
    }
}

/// Open a window on `content` with bars that always show, and leave it alone.
fn opened(
    cx: &mut TestAppContext,
    content: fn() -> gpui::AnyElement,
) -> (gpui::Entity<Page>, &mut gpui::VisualTestContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        gpui_component::Theme::global_mut(cx).scrollbar_mode =
            gpui_component::scroll::ScrollbarMode::Always;
    });
    let (page, cx) = cx.add_window_view(|_, _| Page { frames: 0, content });
    cx.run_until_parked();
    (page, cx)
}

/// Whether the page is at rest: more turns of the event loop draw nothing.
fn at_rest(page: &gpui::Entity<Page>, cx: &mut gpui::VisualTestContext) -> bool {
    let before = page.read_with(cx, |page, _| page.frames);
    for _ in 0..5 {
        cx.run_until_parked();
    }
    before < 6 && before == page.read_with(cx, |page, _| page.frames)
}

fn strip_of(count: usize) -> gpui::AnyElement {
    let items = (0..count).map(|ix| {
        // The estimate is too small on purpose: only the measured width shows what fits.
        StripItem::element(format!("item-{ix}"), 1., div().w(px(80.)).h(px(20.)))
    });
    ToolStrip::new("strip").items(items).into_any_element()
}

#[gpui::test]
fn a_strip_hides_what_does_not_fit_with_nothing_else_to_draw(cx: &mut TestAppContext) {
    let (page, cx) = opened(cx, || strip_of(6));
    assert!(at_rest(&page, cx));
    assert!(cx.update(|window, _| open_more(window, "strip")));
}

#[gpui::test]
fn a_strip_that_fits_has_no_more_button(cx: &mut TestAppContext) {
    let (page, cx) = opened(cx, || strip_of(3));
    assert!(at_rest(&page, cx));
    assert!(!cx.update(|window, _| open_more(window, "strip")));
}

fn body(height: f32) -> gpui::AnyElement {
    scroll_area(div().id("body").size_full().overflow_y_scroll())
        .child(
            div()
                .debug_selector(|| "row".into())
                .w_full()
                .h(px(height))
                .flex_none(),
        )
        .into_any_element()
}

#[gpui::test]
fn a_body_that_overflows_keeps_room_for_its_bar(cx: &mut TestAppContext) {
    let (page, cx) = opened(cx, || body(900.));
    assert!(at_rest(&page, cx));
    assert_eq!(cx.debug_bounds("row").unwrap().size.width, px(286.));
}

#[gpui::test]
fn a_body_that_fits_keeps_its_full_width_and_draws_once(cx: &mut TestAppContext) {
    let (page, cx) = opened(cx, || body(90.));
    let frames = page.read_with(cx, |page, _| page.frames);
    assert!(at_rest(&page, cx));
    assert_eq!(cx.debug_bounds("row").unwrap().size.width, px(300.));
    assert!(frames <= 2, "{frames} frames");
}

/// A picture as tall as it is wide overflows without the gutter and fits with it.
#[gpui::test]
fn a_body_that_fits_only_with_the_gutter_does_not_draw_for_ever(cx: &mut TestAppContext) {
    let (page, cx) = opened(cx, || {
        scroll_area(div().id("body").w_full().h(px(290.)).overflow_y_scroll())
            .child(div().w_full().aspect_square().flex_none())
            .into_any_element()
    });
    assert!(at_rest(&page, cx));
}
