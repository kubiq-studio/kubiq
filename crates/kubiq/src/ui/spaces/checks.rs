//! What is wrong with one open space: the check, what the space itself said, and its tests.
//!
//! The host reads the files from the disk, so nothing here needs a text that is not saved. The panel
//! edits nothing. A click on a place says [`Go`], and the window opens the file in its editor.

use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, InteractiveElement, IntoElement, ParentElement,
    Render, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName, Sizable as _};
use kubiq_proto::ids::ProjectId;
use kubiq_spaces::proto::Level;
use kubiq_spaces::work::{Problem, Report, Severity, TestReport, WorkOp, WorkReply};

use crate::theme::{self, Family, Role};
use crate::ui::kit::{self, Status, StripItem, ToolStrip, mono, section_note, status_line};
use crate::ui::spaces::code::{ask, odd};
use crate::ui::spaces::hub::Hub;
use crate::ui::spaces::results::{self, State, Tests};
use crate::ui::spaces::tone;
use crate::ui::spaces::view::{Phase, SpaceView};

/// Show this place of a file of the space.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Go {
    /// Relative to the folder of the space.
    pub path: String,
    /// From 1, also when no line is to blame.
    pub line: u32,
    pub col: u32,
}

pub struct Checks {
    hub: Entity<Hub>,
    space: Entity<SpaceView>,
    path: String,
    /// The project that the space runs under.
    project: Option<ProjectId>,
    /// Can the files of the space change? `None` until the host said it.
    editable: Option<bool>,
    report: Option<Report>,
    /// The checks that were asked for. Only the answer to the last one counts.
    asked: u32,
    checking: bool,
    /// Why the last check did not run.
    broken: Option<String>,
    /// What the space itself said on its last load.
    fault: Option<Problem>,
    loads: u32,
    pinning: bool,
    /// What the last pin of the libraries said.
    pinned: Option<Result<(), String>>,
    /// The last run of the tests.
    pub(super) tests: Tests,
}

impl EventEmitter<Go> for Checks {}

/// The first place such as `src/main.ts:12:5` in a text of the host.
pub fn place_in(text: &str) -> Option<(String, u32, u32)> {
    let edge = |c: char| c.is_whitespace() || "()`'\",".contains(c);
    text.split(edge).find_map(|word| {
        let word = word.trim_end_matches(':');
        let mut parts = word.rsplitn(3, ':');
        let (col, line) = (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?);
        let file = parts.next()?;
        let known = file.contains('.') && !file.contains("://") && !file.starts_with('/');
        (known && line > 0).then(|| (file.to_string(), line, col))
    })
}

/// Why the last load of a space failed, or why the space stopped.
fn fault_of(space: &SpaceView) -> Option<Problem> {
    let text = match (&space.load_error, &space.phase) {
        (Some(why), _) | (None, Phase::Crashed(why)) => why.clone(),
        _ => return None,
    };
    // A run says in its console where it stopped, and in the reason only why.
    let last = space.console.iter().rev().find(|l| l.level == Level::Error);
    let more = last.into_iter().flat_map(|l| [&l.origin, &l.stack]);
    let (file, line, col) = place_in(&text)
        .or_else(|| more.flatten().find_map(|t| place_in(t)))
        .unwrap_or_default();
    Some(Problem {
        level: Severity::Error,
        file,
        line,
        col,
        text,
    })
}

/// `n` things, in words.
fn count(n: usize, one: &str) -> String {
    match n {
        1 => format!("1 {one}"),
        n => format!("{n} {one}s"),
    }
}

impl Checks {
    /// The panel of an open space. It checks the space at once.
    pub fn new(
        hub: Entity<Hub>,
        space: Entity<SpaceView>,
        _window: &mut Window,
        cx: &mut Context<Checks>,
    ) -> Checks {
        cx.observe(&space, |this, _, cx| this.heed(cx)).detach();
        let seen = space.read(cx);
        let mut this = Checks {
            path: seen.path.clone(),
            project: seen.project,
            fault: fault_of(seen),
            loads: seen.loads,
            hub,
            space,
            editable: None,
            report: None,
            asked: 0,
            checking: false,
            broken: None,
            pinning: false,
            pinned: None,
            tests: Tests::default(),
        };
        let path = this.path.clone();
        this.ask(WorkOp::Files { path }, cx, |this, result, cx| {
            // Without an answer the check says what is wrong with the folder.
            if let Ok(WorkReply::Files(files)) = result {
                this.editable = Some(files.editable);
                cx.notify();
            }
        });
        this.check(cx);
        this
    }

    fn ask(
        &self,
        op: WorkOp,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Result<WorkReply, String>, &mut Context<Self>) + 'static,
    ) {
        ask(&self.hub, self.project, op, cx, |this, result, _, cx| {
            then(this, result, cx)
        });
    }

    /// Hear what the space says about its load. Each new load, good or bad, asks for a check.
    fn heed(&mut self, cx: &mut Context<Self>) {
        let space = self.space.read(cx);
        let (loads, fault) = (space.loads, fault_of(space));
        let why = |fault: &Option<Problem>| fault.as_ref().map(|f| f.text.clone());
        // The console may tell the place after the reason. That is not one more load.
        let failed = fault.is_some() && why(&fault) != why(&self.fault);
        if fault != self.fault {
            self.fault = fault;
            cx.notify();
        }
        if std::mem::replace(&mut self.loads, loads) != loads || failed {
            self.check(cx);
        }
    }

    pub fn check(&mut self, cx: &mut Context<Self>) {
        self.checking = true;
        self.asked += 1;
        let (path, asked) = (self.path.clone(), self.asked);
        self.ask(WorkOp::Check { path }, cx, move |this, result, cx| {
            if this.asked != asked {
                return;
            }
            this.checking = false;
            this.broken = match result {
                Ok(WorkReply::Checked(report)) => {
                    this.report = Some(report);
                    None
                }
                Ok(_) => Some(odd()),
                Err(why) => Some(why),
            };
            cx.notify();
        });
        cx.notify();
    }

    /// Run every test. An answer may take a minute for each, and the window works meanwhile.
    pub fn run_tests(&mut self, cx: &mut Context<Self>) {
        if self.tests.runs() {
            return;
        }
        self.tests.set(State::Running);
        let op = WorkOp::Test {
            path: self.path.clone(),
            file: None,
        };
        self.ask(op, cx, |this, result, cx| {
            this.tests.set(match result {
                Ok(WorkReply::Tested(report)) => State::Done(report),
                Ok(_) => State::Failed(odd()),
                Err(why) => State::Failed(why),
            });
            cx.notify();
        });
        cx.notify();
    }

    /// Write the hash of each library into the manifest on the disk, and check the space again.
    pub fn pin(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.pinning, true) {
            return;
        }
        self.pinned = None;
        let path = self.path.clone();
        self.ask(WorkOp::PinLibs { path }, cx, |this, result, cx| {
            this.pinning = false;
            this.pinned = Some(result.map(|_| ()));
            if matches!(this.pinned, Some(Ok(()))) {
                this.check(cx);
            }
            cx.notify();
        });
        cx.notify();
    }

    /// Every problem: what the space said and the check did not, then those of the check.
    pub fn problems(&self) -> Vec<Problem> {
        let report = self.report.as_ref();
        let mut all = report.map(|r| r.problems.clone()).unwrap_or_default();
        if let Some(fault) = &self.fault
            && !all.iter().any(|p| {
                p.level == Severity::Error && (p.file == fault.file || fault.text.contains(&p.text))
            })
        {
            all.insert(0, fault.clone());
        }
        all
    }

    /// What the last run of the tests said.
    pub fn test_report(&self) -> Option<&TestReport> {
        match &self.tests.state {
            State::Done(report) => Some(report),
            _ => None,
        }
    }

    pub fn space(&self) -> &Entity<SpaceView> {
        &self.space
    }

    /// The user wants to see a place. A problem without a file has none.
    pub fn go(&mut self, path: &str, line: u32, col: u32, cx: &mut Context<Self>) {
        if !path.is_empty() {
            cx.emit(Go {
                path: path.to_string(),
                line: line.max(1),
                col: col.max(1),
            });
        }
    }

    /// The manifest of the last load names libraries, and the host can write into it.
    pub fn can_pin(&self, cx: &App) -> bool {
        let manifest = self.space.read(cx).manifest.as_ref();
        self.editable == Some(true) && manifest.is_some_and(|m| !m.libs.is_empty())
    }
}

impl Render for Checks {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let problems = self.problems();
        let bar = toolbar(self, &problems, cx);
        let mut body: Vec<AnyElement> = Vec::new();
        if self.editable == Some(false) {
            body.push(section_note(
                "This space is read-only. Clone it to change its files.",
            ));
        }
        if let Some(why) = &self.broken {
            let words = format!("The check did not run: {why}");
            body.push(status_line(Status::Error, &words));
        }
        match &self.pinned {
            Some(Ok(())) => {
                let words = "The manifest has the hash of each library.";
                body.push(status_line(Status::Ok, words));
            }
            Some(Err(why)) => {
                let words = format!("The libraries are not pinned: {why}");
                body.push(status_line(Status::Error, &words));
            }
            None => {}
        }
        if problems.is_empty() && self.report.is_some() && self.broken.is_none() {
            body.push(status_line(Status::Ok, "No problems."));
        }
        let rows = problems.into_iter().enumerate();
        let rows: Vec<AnyElement> = rows.map(|(ix, p)| row(ix, p, cx)).collect();
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme::pane_bg())
            .child(bar)
            .child(
                div()
                    .id("space-checks")
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_y_scroll()
                    .when(!body.is_empty(), |this| {
                        let notes = div().px_3().py_1().flex().flex_col().gap_1();
                        this.child(notes.children(body))
                    })
                    .children(rows)
                    .children(results::panel(self, cx)),
            )
    }
}

fn toolbar(this: &Checks, problems: &[Problem], cx: &mut Context<Checks>) -> AnyElement {
    let icon = |name: &str| tone::icon(name).unwrap_or_else(|| Icon::new(IconName::File));
    let (runs, checking, pinning) = (this.tests.runs(), this.checking, this.pinning);
    let mut strip = ToolStrip::new("space-checks-tools")
        .gap(2.)
        .item(StripItem::button(
            "checks-check",
            icon("list-checks"),
            "Check",
            false,
            cx.listener(|this, _, _, cx| this.check(cx)),
        ))
        .item(
            StripItem::button(
                "checks-test",
                icon("flask-conical"),
                if runs { "The tests run" } else { "Run tests" },
                false,
                cx.listener(|this, _, _, cx| this.run_tests(cx)),
            )
            .label("Run tests")
            .enabled(!runs),
        );
    if this.can_pin(cx) {
        strip = strip.item(
            StripItem::button(
                "checks-pin",
                icon("pin"),
                "Pin the libraries",
                false,
                cx.listener(|this, _, _, cx| this.pin(cx)),
            )
            .enabled(!pinning),
        );
    }
    let meta = theme::font(Family::Chrome, Role::Meta);
    let errors = problems.iter().filter(|p| p.level == Severity::Error);
    let errors = errors.count();
    let counts = [
        (Severity::Error, errors, "error"),
        (Severity::Warning, problems.len() - errors, "warning"),
    ];
    let counts = counts.into_iter().filter(|(_, n, _)| *n > 0);
    let counts = counts.map(|(level, n, one)| {
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap_1()
            .text_size(meta)
            .text_color(theme::text())
            .child(mark(level))
            .child(count(n, one))
    });
    let mut facts = Vec::new();
    if let Some(report) = &this.report {
        facts.extend(report.api.as_ref().map(|api| format!("API {api}")));
        if report.modules > 0 {
            facts.push(count(report.modules, "module"));
        }
        facts.push(match report.permissions.len() {
            0 => "No permissions".into(),
            n => count(n, "permission"),
        });
    }
    let facts = facts.join(" \u{b7} ");
    div()
        .h(px(32.))
        .flex_none()
        .pl_1()
        .pr_3()
        .flex()
        .items_center()
        .gap_3()
        .border_b_1()
        .border_color(theme::border())
        .child(div().flex_1().min_w(px(0.)).child(strip))
        .when(checking, |bar| {
            bar.child(kit::loading("space-checks-run", Some("Checking")).flex_none())
        })
        .children(counts)
        .when(!facts.is_empty(), |bar| {
            let size = theme::font(Family::Chrome, Role::Meta);
            bar.child(kit::elided("checks-facts", facts, theme::text_faint(), size).min_w(px(0.)))
        })
        .into_any_element()
}

/// The icon of a severity, in the colour of its status.
fn mark(level: Severity) -> Icon {
    let (icon, status) = match level {
        Severity::Error => (IconName::CircleX, Status::Error),
        Severity::Warning => (IconName::TriangleAlert, Status::Warning),
    };
    Icon::new(icon)
        .with_size(theme::icon_md())
        .flex_none()
        .text_color(kit::status_colour(status))
}

fn row(ix: usize, p: Problem, cx: &mut Context<Checks>) -> AnyElement {
    let place = match (p.file.is_empty(), p.line) {
        (true, _) => String::new(),
        (false, 0) => p.file.clone(),
        (false, line) => format!("{}:{line}:{}", p.file, p.col),
    };
    let known = !p.file.is_empty();
    let (file, line, col) = (p.file, p.line, p.col);
    div()
        .id(("space-problem", ix))
        .px_3()
        .py_0p5()
        .flex()
        .items_start()
        .gap_2()
        .child(div().pt_0p5().flex_none().child(mark(p.level)))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .text_size(theme::font(Family::Chrome, Role::Body))
                .text_color(theme::text())
                .child(p.text),
        )
        .child(
            mono(place, theme::text_muted())
                .flex_none()
                .text_size(theme::font(Family::Content, Role::Meta)),
        )
        .when(known, |row| {
            row.cursor_pointer()
                .hover(|this| this.bg(theme::hover()))
                .on_click(cx.listener(move |this, _, _, cx| this.go(&file, line, col, cx)))
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_is_found_in_what_the_host_says() {
        let at = |text: &str| place_in(text);
        let place = |f: &str, l, c| Some((f.to_string(), l, c));
        assert_eq!(
            at("The reload failed: src/main.tsx:12:5: Unexpected token"),
            place("src/main.tsx", 12, 5)
        );
        assert_eq!(
            at("at draw (src/view.ts:3:14)"),
            place("src/view.ts", 3, 14)
        );
        assert_eq!(at("`src/a.ts` imports `b`"), None);
        assert_eq!(at("no answer from http://localhost:80:1"), None);
        assert_eq!(at("it took 10:20:30"), None);
        assert_eq!(at(""), None);
    }
}
