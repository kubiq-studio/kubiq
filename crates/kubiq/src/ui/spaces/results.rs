//! What the tests of a space said, under its problems.

use std::collections::HashSet;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, px,
};
use gpui_component::{Icon, IconName, Sizable as _};
use kubiq_spaces::work::{TestCase, TestReport};

use crate::theme::{self, Family, Role};
use crate::ui::kit::{self, Status, icon_button, mono};
use crate::ui::spaces::checks::Checks;

/// The last run of the tests.
#[derive(Default)]
pub struct Tests {
    pub state: State,
    /// The cases that the user opened or shut, against [`starts_open`].
    turned: HashSet<usize>,
}

#[derive(Default)]
pub enum State {
    /// No run, or its panel was closed.
    #[default]
    None,
    Running,
    Done(TestReport),
    /// The run itself did not work.
    Failed(String),
}

impl Tests {
    pub fn runs(&self) -> bool {
        matches!(self.state, State::Running)
    }

    pub fn set(&mut self, state: State) {
        *self = Tests {
            state,
            turned: HashSet::new(),
        };
    }
}

/// A case that failed shows why.
fn starts_open(case: &TestCase) -> bool {
    !case.passed
}

/// The line over the cases.
pub fn summary(report: &TestReport) -> String {
    let (all, failed) = (report.cases.len(), report.failed());
    match (all, failed) {
        (0, _) => "The space has no tests.".into(),
        (1, 0) => "The test passed.".into(),
        (n, 0) => format!("All {n} tests passed."),
        (n, f) => format!("{f} of {n} tests failed."),
    }
}

/// Without a `tests` folder the host runs one case of its own, which only starts the space.
fn only_starts(report: &TestReport) -> bool {
    !report.cases.is_empty() && report.cases.iter().all(|c| c.file.is_empty())
}

pub fn panel(this: &Checks, cx: &mut Context<Checks>) -> Option<AnyElement> {
    let tests = &this.tests;
    let head = match &tests.state {
        State::None => return None,
        State::Running => {
            kit::loading("space-tests-run", Some("Running the tests")).into_any_element()
        }
        State::Done(report) => kit::status_line(
            match report.failed() {
                0 => Status::Ok,
                _ => Status::Error,
            },
            &summary(report),
        ),
        State::Failed(why) => {
            kit::status_line(Status::Error, &format!("The tests did not run: {why}"))
        }
    };
    let cases = match &tests.state {
        State::Done(report) => &report.cases[..],
        _ => &[],
    };
    let rows: Vec<AnyElement> = cases
        .iter()
        .enumerate()
        .map(|(ix, case)| row(ix, case, tests.turned.contains(&ix), cx))
        .collect();
    Some(
        div()
            .flex_none()
            .flex()
            .flex_col()
            .border_t_1()
            .border_color(theme::border())
            .child(
                div()
                    .pl_3()
                    .pr_1()
                    .py_0p5()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().min_w(px(0.)).child(head))
                    .when(!tests.runs(), |head| {
                        head.child(icon_button(
                            "space-tests-close",
                            IconName::Close,
                            "Close the results",
                            false,
                            cx.listener(|this, _, _, cx| {
                                this.tests.set(State::None);
                                cx.notify();
                            }),
                        ))
                    }),
            )
            .when(this.test_report().is_some_and(only_starts), |panel| {
                let words = "The space has no `tests` folder. The run only started the space.";
                panel.child(div().px_3().pb_1().child(kit::section_note(words)))
            })
            .when(!rows.is_empty(), |panel| {
                panel.child(div().pb_1().children(rows))
            })
            .into_any_element(),
    )
}

/// The file of a case. That of a failed one opens on a click.
fn file(ix: usize, case: &TestCase, cx: &mut Context<Checks>) -> AnyElement {
    let words =
        |ink| mono(case.file.clone(), ink).text_size(theme::font(Family::Content, Role::Meta));
    if case.passed || case.file.is_empty() {
        return words(theme::text_faint()).flex_none().into_any_element();
    }
    let path = case.file.clone();
    words(theme::accent())
        .id(("space-test-file", ix))
        .flex_none()
        .cursor_pointer()
        .hover(|this| this.underline())
        .on_click(cx.listener(move |this, _, _, cx| {
            cx.stop_propagation();
            this.go(&path, 1, 1, cx);
        }))
        .into_any_element()
}

fn row(ix: usize, case: &TestCase, turned: bool, cx: &mut Context<Checks>) -> AnyElement {
    let more = !case.failures.is_empty() || !case.console.is_empty();
    let open = more && starts_open(case) != turned;
    let meta = theme::font(Family::Content, Role::Meta);
    let (icon, ink) = match case.passed {
        true => (IconName::CircleCheck, theme::success()),
        false => (IconName::CircleX, theme::danger()),
    };
    let line = |text: &String, ink| mono(text.clone(), ink).text_size(meta);
    div()
        .child(
            div()
                .id(("space-test", ix))
                .px_3()
                .py_0p5()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    Icon::new(icon)
                        .with_size(theme::icon_md())
                        .flex_none()
                        .text_color(ink),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .truncate()
                        .text_size(theme::font(Family::Chrome, Role::Body))
                        .text_color(theme::text())
                        .child(case.name.clone()),
                )
                .child(file(ix, case, cx))
                .child(line(&format!("{} ms", case.ms), theme::text_muted()).flex_none())
                .when(more, |row| {
                    row.cursor_pointer()
                        .hover(|this| this.bg(theme::hover()))
                        .child(
                            Icon::new(match open {
                                true => IconName::ChevronDown,
                                false => IconName::ChevronRight,
                            })
                            .with_size(theme::icon_sm())
                            .text_color(theme::text_faint()),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !this.tests.turned.remove(&ix) {
                                this.tests.turned.insert(ix);
                            }
                            cx.notify();
                        }))
                }),
        )
        .when(open, |this| {
            this.child(
                div()
                    .pl_8()
                    .pr_3()
                    .pb_1()
                    .flex()
                    .flex_col()
                    .children(case.failures.iter().map(|f| line(f, theme::danger())))
                    .children(case.console.iter().map(|c| line(c, theme::text_muted()))),
            )
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_summary_counts_the_failures() {
        let case = |passed| TestCase {
            passed,
            ..TestCase::default()
        };
        let of = |all: &[bool]| {
            summary(&TestReport {
                cases: all.iter().map(|p| case(*p)).collect(),
            })
        };
        assert_eq!(of(&[]), "The space has no tests.");
        assert_eq!(of(&[true]), "The test passed.");
        assert_eq!(of(&[true, true]), "All 2 tests passed.");
        assert_eq!(of(&[true, false, false]), "2 of 3 tests failed.");
    }
}
