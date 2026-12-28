//! The text of a confirm: what a tool runs or changes next, whole.
//!
//! The text is not from Kubiq, so nothing of it may stay out of sight without a word. A long line
//! wraps, the head says how many lines there are, and the footer says that there is more until the
//! user saw the end.

use std::rc::Rc;

use gpui::{
    AnyElement, App, Context, InteractiveElement as _, IntoElement, ListAlignment, ListState,
    ParentElement, SharedString, Styled, Window, canvas, div, list, px,
};

use crate::theme::{self, Family, Role};
use crate::ui::kit::{self, section_label};
use crate::ui::spaces::view::SpaceView;

/// The most characters of one row of the list. A longer line goes on in the next row.
const ROW: usize = 240;
/// The most lines that are on screen at once.
const LINES: usize = 16;
/// About how many characters fit on a line. It is only for the height of a short text.
const COLUMNS: usize = 120;

pub struct Step {
    lines: usize,
    rows: Rc<Vec<SharedString>>,
    /// How high the text is, in lines of the screen, and [`LINES`] for all that is longer.
    high: usize,
    list: ListState,
    /// The user had the last row on screen.
    seen: bool,
}

impl Step {
    pub fn new(text: &str) -> Self {
        let mut rows = Vec::new();
        let mut lines = 0;
        for line in text.lines() {
            lines += 1;
            let line: Vec<char> = line.replace('\t', "    ").chars().collect();
            if line.is_empty() {
                // An empty row has no height.
                rows.push(SharedString::from(" "));
            }
            rows.extend(
                line.chunks(ROW)
                    .map(|c| c.iter().collect::<String>().into()),
            );
        }
        let high = rows.iter().take(LINES);
        let high = high.map(|r| r.chars().count().div_ceil(COLUMNS)).sum();
        Step {
            lines,
            high: LINES.min(high).max(1),
            list: ListState::new(rows.len(), ListAlignment::Top, px(0.)),
            rows: Rc::new(rows),
            seen: false,
        }
    }

    pub fn lines(&self) -> usize {
        self.lines
    }

    /// Did the user have the end on screen?
    pub fn seen(&self) -> bool {
        self.seen
    }

    /// Go to the end, as a scroll of the user does.
    pub fn to_end(&self) {
        self.list.scroll_to_end();
    }

    fn at_end(&self) -> bool {
        let view = self.list.viewport_bounds();
        let last = self.rows.len().checked_sub(1);
        last.is_none_or(|ix| {
            let row = self.list.bounds_for_item(ix);
            row.is_some_and(|row| row.bottom() <= view.bottom() + px(1.))
        })
    }
}

/// The head and the text. The caller gives the note of [`Step::seen`] a place that never scrolls.
pub fn text(step: &Step, window: &Window, cx: &mut Context<SpaceView>) -> AnyElement {
    let count = match step.lines {
        1 => "1 line".to_string(),
        n => format!("{n} lines"),
    };
    let font = theme::font(Family::Chrome, Role::Label);
    let line = (font * 1.5).round();
    let most = window.viewport_size().height * 0.4;
    // The padding and the border take the rest.
    let height = (line * step.high as f32).min(most) + px(18.);
    let rows = step.rows.clone();
    let space = cx.entity().downgrade();
    let look = canvas(
        // The list is laid out by now.
        move |_, _, cx: &mut App| {
            cx.defer(move |cx| {
                let _ = space.update(cx, |s, cx| {
                    if let Some(step) = &mut s.step
                        && !step.seen
                        && step.at_end()
                    {
                        step.seen = true;
                        cx.notify();
                    }
                });
            });
        },
        |_, _, _, _| {},
    );
    let body = div()
        .id("space-step")
        .relative()
        .w_full()
        .h(height)
        .p_2()
        .pr(kit::list_gutter(&step.list, cx).max(px(8.)))
        .flex()
        .flex_col()
        .bg(theme::pane_bg())
        .border_1()
        .border_color(theme::border())
        .font_family(theme::MONO_FONT)
        .text_size(font)
        .line_height(line)
        .text_color(theme::text())
        .child(
            list(step.list.clone(), move |ix, _, _| {
                let row = rows.get(ix).cloned().unwrap_or_default();
                div().w_full().child(row).into_any_element()
            })
            .flex_1()
            .min_h(px(0.)),
        )
        .child(kit::list_scrollbar("space-step-bar", &step.list))
        .child(look.absolute().size_0());
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(section_label(&count))
        .child(body)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_character_of_a_step_is_lost() {
        let long = "x".repeat(ROW * 2 + 5);
        let step = Step::new(&format!("one\n\n{long}\n  end"));
        assert_eq!(step.lines(), 4);
        let rows: Vec<&str> = step.rows.iter().map(|r| r.as_ref()).collect();
        assert_eq!(rows.len(), 6);
        assert_eq!(rows[2..5].concat(), long);
        assert_eq!((rows[0], rows[1], rows[5]), ("one", " ", "  end"));
        assert!(!step.seen());
        // A text of empty lines is as high as it is.
        assert_eq!(Step::new(&"\n".repeat(400)).high, LINES);
    }
}
