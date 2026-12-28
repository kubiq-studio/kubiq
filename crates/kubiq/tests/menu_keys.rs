//! An open dropdown owns the mouse and the list keys: what a click does under and beside the list,
//! and what the arrow keys, Enter and ⌘⏎ do in it.
//!
//! The lists are drawn over a surface that counts its clicks, and under a parent that counts the
//! Enter and ⌘⏎ it receives, as a form does.

use gpui::{
    Context, FocusHandle, InteractiveElement as _, IntoElement, Modifiers, MouseButton,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, TestAppContext,
    VisualTestContext, Window, div, point, px,
};
use kubiq::app::{DialogConfirm, SubmitSearch};
use kubiq::ui::kit::menu::step_cursor;
use kubiq::ui::kit::{MultiPicker, Picker};

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Single,
    Multi,
}

struct Host {
    kind: Kind,
    searchable: bool,
    open: bool,
    picked: Vec<usize>,
    /// Mouse events and form keys that reached what is behind the list.
    under: usize,
    form: usize,
    focus: FocusHandle,
}

const ITEMS: [&str; 5] = ["Alpha", "Heading", "Beta", "Gamma", "Delta"];

impl Render for Host {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        let (toggle, pick, dismiss) = (view.clone(), view.clone(), view);
        let kind = self.kind;
        let toggle = move |_: &mut Window, cx: &mut gpui::App| {
            toggle.update(cx, |this, cx| {
                this.open = true;
                cx.notify();
            })
        };
        let pick = move |ix: usize, _: &mut Window, cx: &mut gpui::App| {
            pick.update(cx, |this, cx| {
                match this.picked.iter().position(|p| *p == ix) {
                    Some(at) if kind == Kind::Multi => drop(this.picked.remove(at)),
                    _ => this.picked.push(ix),
                }
                this.open = kind == Kind::Multi;
                cx.notify();
            })
        };
        let dismiss = move |_: &mut Window, cx: &mut gpui::App| {
            dismiss.update(cx, |this, cx| {
                this.open = false;
                cx.notify();
            })
        };
        let menu = match kind {
            Kind::Single => {
                let mut picker = Picker::new("menu", "Pick")
                    .items(ITEMS)
                    .disabled([1])
                    .open(self.open)
                    .on_toggle(toggle)
                    .on_pick(pick)
                    .on_dismiss(dismiss);
                if self.searchable {
                    picker = picker.searchable();
                }
                picker.into_any_element()
            }
            Kind::Multi => {
                let mut picker = MultiPicker::new("menu", "Pick")
                    .items(ITEMS)
                    .selected(self.picked.clone())
                    .open(self.open)
                    .on_toggle(toggle)
                    .on_pick(pick)
                    .on_dismiss(dismiss);
                if self.searchable {
                    picker = picker.searchable();
                }
                picker.into_any_element()
            }
        };
        let count = |this: &mut Self| this.under += 1;
        div()
            .key_context("Workbench")
            .track_focus(&self.focus)
            .size_full()
            .on_action(cx.listener(|this, _: &DialogConfirm, _, _| this.form += 1))
            .on_action(cx.listener(|this, _: &SubmitSearch, _, _| this.form += 1))
            .child(
                div()
                    .id("under")
                    .absolute()
                    .size_full()
                    .on_mouse_down(MouseButton::Left, cx.listener(move |t, _, _, _| count(t)))
                    .on_mouse_down(MouseButton::Right, cx.listener(move |t, _, _, _| count(t)))
                    .on_mouse_up(MouseButton::Left, cx.listener(move |t, _, _, _| count(t)))
                    .on_click(cx.listener(move |t, _, _, _| count(t)))
                    .on_scroll_wheel(cx.listener(move |t, _, _, _| count(t))),
            )
            .child(div().absolute().top_0().left_0().child(menu))
    }
}

fn host(
    cx: &mut TestAppContext,
    kind: Kind,
    searchable: bool,
) -> (gpui::Entity<Host>, &mut VisualTestContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        kubiq::app::install_key_bindings(cx);
    });
    let (view, cx) = cx.add_window_view(|window, cx| {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        Host {
            kind,
            searchable,
            open: true,
            picked: Vec::new(),
            under: 0,
            form: 0,
            focus,
        }
    });
    cx.run_until_parked();
    (view, cx)
}

fn keys(cx: &mut VisualTestContext, keys: &str) {
    cx.simulate_keystrokes(keys);
    cx.run_until_parked();
}

#[test]
fn the_cursor_passes_over_dead_rows_and_stops_at_each_end() {
    let live = [false, true, false, true];
    assert_eq!(step_cursor(&live, None, true), Some(1));
    assert_eq!(step_cursor(&live, Some(1), true), Some(3));
    assert_eq!(step_cursor(&live, Some(3), true), Some(3));
    assert_eq!(step_cursor(&live, Some(3), false), Some(1));
    assert_eq!(step_cursor(&live, Some(1), false), Some(1));
    assert_eq!(step_cursor(&[false], None, true), None);
    assert_eq!(step_cursor(&[], None, false), None);
}

#[gpui::test]
fn a_click_on_a_row_stays_in_the_list(cx: &mut TestAppContext) {
    let (view, cx) = host(cx, Kind::Single, true);
    let row = cx.debug_bounds("menu-row-2").expect("the row is drawn");
    cx.simulate_mouse_down(row.center(), MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(row.center(), MouseButton::Right, Modifiers::none());
    cx.simulate_click(row.center(), Modifiers::none());
    cx.run_until_parked();
    view.read_with(cx, |host, _| {
        assert_eq!(host.picked, vec![2]);
        assert!(!host.open);
        assert_eq!(host.under, 0, "nothing behind the list saw the mouse");
    });
}

#[gpui::test]
fn a_click_outside_only_closes_the_list(cx: &mut TestAppContext) {
    let (view, cx) = host(cx, Kind::Multi, true);
    let away = point(px(700.), px(500.));
    cx.simulate_mouse_down(away, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    view.read_with(cx, |host, _| {
        assert!(!host.open);
        assert_eq!(host.under, 0, "the click that closes the list does no more");
    });
    // The surface is live again.
    cx.simulate_mouse_up(away, MouseButton::Left, Modifiers::none());
    let before = view.read_with(cx, |host, _| host.under);
    cx.simulate_click(away, Modifiers::none());
    view.read_with(cx, |host, _| assert!(host.under > before));
}

#[gpui::test]
fn enter_picks_the_row_the_arrows_reached(cx: &mut TestAppContext) {
    for searchable in [true, false] {
        let (view, cx) = host(cx, Kind::Single, searchable);
        // Alpha, then past the disabled heading to Beta, Gamma, and back.
        keys(cx, "down down up enter");
        view.read_with(cx, |host, _| {
            assert_eq!(host.picked, vec![2], "searchable: {searchable}");
            assert!(!host.open);
            assert_eq!(host.form, 0, "the form under the list saw no Enter");
        });
        // The keyboard is back where it was. A test draws at the end of an update, so what the
        // frame dropped is released by the next one.
        cx.update(|_, _| {});
        cx.update(|window, cx| assert!(view.read(cx).focus.is_focused(window)));
        keys(cx, "enter");
        view.read_with(cx, |host, _| assert_eq!(host.form, 1));
    }
}

#[gpui::test]
fn escape_closes_the_list_and_picks_nothing(cx: &mut TestAppContext) {
    for searchable in [true, false] {
        let (view, cx) = host(cx, Kind::Single, searchable);
        keys(cx, "down escape");
        view.read_with(cx, |host, _| {
            assert!(!host.open, "searchable: {searchable}");
            assert!(host.picked.is_empty());
        });
    }
}

#[gpui::test]
fn typing_filters_and_puts_the_cursor_on_the_first_match(cx: &mut TestAppContext) {
    let (view, cx) = host(cx, Kind::Single, true);
    cx.simulate_input("mm");
    cx.run_until_parked();
    keys(cx, "enter");
    view.read_with(cx, |host, _| assert_eq!(host.picked, vec![3]));
}

#[gpui::test]
fn enter_toggles_and_cmd_enter_closes_a_multi_select(cx: &mut TestAppContext) {
    let (view, cx) = host(cx, Kind::Multi, true);
    keys(cx, "down down enter down enter");
    view.read_with(cx, |host, _| {
        assert_eq!(host.picked, vec![2, 3], "a tick does not move the rows");
        assert!(host.open, "Enter leaves the list down");
    });
    keys(cx, "enter");
    view.read_with(cx, |host, _| assert_eq!(host.picked, vec![2]));
    keys(cx, "cmd-enter");
    view.read_with(cx, |host, _| {
        assert!(!host.open);
        assert_eq!(host.picked, vec![2]);
        assert_eq!(host.form, 0, "the form under the list saw neither key");
    });
}
