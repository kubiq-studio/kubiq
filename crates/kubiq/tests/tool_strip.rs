//! The tool strip's split: which controls stay on a strip that is too short, which move into its
//! More panel, and where the separators go.
//!
//! `kit::ToolStrip` is a `RenderOnce`. The decision worth asserting is the free function behind
//! it, `kit::strip::fit`: widths and a budget in, the shown and the hidden slots out. The drawing
//! is render-checked by `sink.rs`, which draws the style reference with the specimen on it.

use kubiq::ui::kit::strip::{Fit, Slot, fit};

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
