//! The Checks panel of a space: when it asks for a check, what it lists, the tests, and the pin of the
//! libraries. The test plays the host at the channel of the hub.

#[cfg(feature = "gpui-fast")]
extern crate gpui_fast as gpui;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{AppContext as _, Entity, TestAppContext};
use gpui_component::Root;
use kubiq::ui::spaces::checks::{Checks, Go};
use kubiq::ui::spaces::hub::Hub;
use kubiq_spaces::manifest_edit::diagnose;
use kubiq_spaces::proto::{ConsoleLine, Event, InstanceId, Level, Request, Source};
use kubiq_spaces::work::{
    Files, Kind, Problem, Report, Severity, TestCase, TestReport, WorkOp, WorkReply,
};

const PATH: &str = "/tmp/front/spaces/board";
const TOML: &str = r#"manifest = 1

[space]
id = "a.board"
name = "Board"
version = "0.1.0"
api = "0.3"

[libs.d3]
path = "vendor/d3.mjs"
"#;

struct Fixture {
    checks: Entity<Checks>,
    instance: InstanceId,
    asked: Rc<RefCell<Vec<Request>>>,
    events: flume::Sender<Event>,
    /// Each place that the panel asked the window to show.
    went: Rc<RefCell<Vec<Go>>>,
}

impl Fixture {
    fn open(cx: &mut TestAppContext) -> Self {
        cx.update(|cx| {
            gpui_component::init(cx);
            kubiq::theme::set_mode(kubiq::app::boot_theme(), cx);
        });
        let asked: Rc<RefCell<Vec<Request>>> = Rc::default();
        let (events, rx) = flume::unbounded();
        let sent = asked.clone();
        let held = Rc::new(RefCell::new(None));
        let taken = held.clone();
        cx.add_window(move |window, cx| {
            let send = Rc::new(move |request| sent.borrow_mut().push(request));
            let hub = cx.new(|cx| Hub::connected(send, rx, window, cx));
            let space = hub.update(cx, |hub, cx| hub.open(PATH.into(), None, window, cx));
            let checks = cx.new(|cx| Checks::new(hub, space, window, cx));
            *taken.borrow_mut() = Some(checks.clone());
            Root::new(checks, window, cx)
        });
        cx.run_until_parked();
        let checks = held.borrow_mut().take().expect("a panel");
        let went: Rc<RefCell<Vec<Go>>> = Rc::default();
        let heard = went.clone();
        cx.update(|cx| {
            cx.subscribe(&checks, move |_, go: &Go, _| {
                heard.borrow_mut().push(go.clone())
            })
            .detach()
        });
        let instance = checks.read_with(cx, |c, cx| c.space().read(cx).instance);
        Fixture {
            checks,
            instance,
            asked,
            events,
            went,
        }
    }

    fn send(&self, event: Event, cx: &mut TestAppContext) {
        self.events.send(event).expect("the hub hears");
        cx.run_until_parked();
        // The hub waits between two batches for as long as the last one took, which is real time.
        cx.executor().advance_clock(Duration::from_secs(10));
        cx.run_until_parked();
    }

    /// The questions about files since the last call.
    fn ops(&self) -> Vec<(u64, WorkOp)> {
        let asked = std::mem::take(&mut *self.asked.borrow_mut());
        let work = asked.into_iter().filter_map(|request| match request {
            Request::Work { ticket, op, .. } => Some((ticket, op)),
            _ => None,
        });
        work.collect()
    }

    fn answer(&self, ticket: u64, result: Result<WorkReply, String>, cx: &mut TestAppContext) {
        self.send(Event::Work { ticket, result }, cx);
    }

    /// Answer the checks and the lists of files, and say how many checks there were.
    fn serve(&self, report: Report, editable: bool, cx: &mut TestAppContext) -> usize {
        let mut checks = 0;
        for (ticket, op) in self.ops() {
            let reply = match op {
                WorkOp::Check { .. } => {
                    checks += 1;
                    WorkReply::Checked(report.clone())
                }
                WorkOp::Files { .. } => WorkReply::Files(Files {
                    kind: if editable {
                        Kind::Project
                    } else {
                        Kind::Package
                    },
                    editable,
                    entry: None,
                    files: Vec::new(),
                    more: false,
                }),
                other => panic!("the panel asked for {other:?}"),
            };
            self.answer(ticket, Ok(reply), cx);
        }
        checks
    }

    fn opened(&self, cx: &mut TestAppContext) {
        let manifest = diagnose(TOML).manifest.expect("the manifest reads");
        let event = Event::Opened {
            instance: self.instance,
            manifest: Box::new(manifest),
            source: Source::Folder,
            signer: None,
            keeps: false,
        };
        self.send(event, cx);
    }

    fn ready(&self, reload: bool, cx: &mut TestAppContext) {
        let instance = self.instance;
        let ms = 5;
        self.send(
            Event::Ready {
                instance,
                ms,
                reload,
            },
            cx,
        );
    }

    /// A reload that fails says so in the console.
    fn fails(&self, why: &str, cx: &mut TestAppContext) {
        let space = self.checks.read_with(cx, |c, _| c.space().clone());
        space.update(cx, |space, cx| space.reload(cx));
        cx.run_until_parked();
        let line = ConsoleLine {
            level: Level::Error,
            text: why.into(),
            at: 0,
            origin: None,
            stack: None,
        };
        let instance = self.instance;
        self.send(Event::Console { instance, line }, cx);
    }

    fn texts(&self, cx: &mut TestAppContext) -> Vec<String> {
        let problems = self.checks.read_with(cx, |c, _| c.problems());
        problems.into_iter().map(|p| p.text).collect()
    }

    fn can_pin(&self, cx: &mut TestAppContext) -> bool {
        self.checks.read_with(cx, |c, cx| c.can_pin(cx))
    }
}

fn problem(level: Severity, file: &str, line: u32, text: &str) -> Problem {
    Problem {
        level,
        file: file.into(),
        line,
        col: 1,
        text: text.into(),
    }
}

fn found(problems: Vec<Problem>) -> Report {
    Report {
        problems,
        ..Report::default()
    }
}

#[gpui::test]
fn each_new_load_asks_for_a_check(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    assert_eq!(f.serve(Report::default(), true, cx), 1, "at the start");
    f.ready(false, cx);
    assert_eq!(f.serve(Report::default(), true, cx), 1);
    f.ready(true, cx);
    assert_eq!(f.serve(Report::default(), true, cx), 1);
    f.fails("src/main.ts:2:3: Unexpected token", cx);
    assert_eq!(f.serve(Report::default(), true, cx), 1, "a load that fails");

    // Another change of the space is no load.
    let space = f.checks.read_with(cx, |c, _| c.space().clone());
    space.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    assert_eq!(f.serve(Report::default(), true, cx), 0);
}

#[gpui::test]
fn only_the_answer_to_the_last_check_counts(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    f.serve(Report::default(), true, cx);
    f.checks.update(cx, |c, cx| c.check(cx));
    f.checks.update(cx, |c, cx| c.check(cx));
    let tickets: Vec<u64> = f.ops().into_iter().map(|(ticket, _)| ticket).collect();
    let report = |text| found(vec![problem(Severity::Error, "a.ts", 1, text)]);
    f.answer(tickets[1], Ok(WorkReply::Checked(report("new"))), cx);
    f.answer(tickets[0], Ok(WorkReply::Checked(report("old"))), cx);
    assert_eq!(f.texts(cx), ["new"]);
}

#[gpui::test]
fn the_fault_of_the_space_is_first_and_not_there_twice(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    f.ready(false, cx);
    let unused = problem(Severity::Warning, "src/view.ts", 9, "`x` is not used");
    f.serve(found(vec![unused.clone()]), true, cx);
    f.fails("src/main.ts:2:3: Unexpected token", cx);
    f.serve(found(vec![unused.clone()]), true, cx);
    let all = f.checks.read_with(cx, |c, _| c.problems());
    assert_eq!(all.len(), 2);
    assert_eq!((all[0].file.as_str(), all[0].line), ("src/main.ts", 2));
    assert_eq!(all[0].level, Severity::Error);
    assert_eq!(all[1], unused);

    // The check finds the same fault.
    f.checks.update(cx, |c, cx| c.check(cx));
    let same = problem(Severity::Error, "src/main.ts", 2, "Unexpected token");
    f.serve(found(vec![unused, same]), true, cx);
    assert_eq!(f.texts(cx), ["`x` is not used", "Unexpected token"]);
}

#[gpui::test]
fn a_failed_test_is_in_the_report(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    f.serve(Report::default(), true, cx);
    f.checks.update(cx, |c, cx| {
        c.run_tests(cx);
        // The second one waits for nothing: the tests run already.
        c.run_tests(cx);
    });
    let ops = f.ops();
    assert_eq!(ops.len(), 1);
    assert!(matches!(&ops[0].1, WorkOp::Test { path, file: None } if path == PATH));
    let case = TestCase {
        name: "counts".into(),
        file: "tests/count.json".into(),
        failures: vec!["1 is not 2".into()],
        ..TestCase::default()
    };
    let report = TestReport { cases: vec![case] };
    f.answer(ops[0].0, Ok(WorkReply::Tested(report.clone())), cx);
    f.checks.read_with(cx, |c, _| {
        assert_eq!(c.test_report(), Some(&report));
        assert_eq!(c.test_report().map(TestReport::failed), Some(1));
    });
}

#[gpui::test]
fn a_problem_with_a_file_goes_to_its_place(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    f.checks.update(cx, |c, cx| {
        c.go("src/main.ts", 12, 5, cx);
        c.go("space.toml", 0, 0, cx);
        c.go("", 3, 1, cx);
    });
    cx.run_until_parked();
    let go = |path: &str, line, col| Go {
        path: path.into(),
        line,
        col,
    };
    let went = f.went.borrow().clone();
    assert_eq!(went, [go("src/main.ts", 12, 5), go("space.toml", 1, 1)]);
}

#[gpui::test]
fn the_libraries_are_pinned_and_the_space_is_checked_again(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    f.serve(Report::default(), true, cx);
    assert!(!f.can_pin(cx), "no manifest names a library");
    f.opened(cx);
    f.ready(false, cx);
    f.serve(Report::default(), true, cx);
    assert!(f.can_pin(cx));

    f.checks.update(cx, |c, cx| c.pin(cx));
    let ops = f.ops();
    assert!(matches!(&ops[..], [(_, WorkOp::PinLibs { path })] if path == PATH));
    f.answer(ops[0].0, Ok(WorkReply::Done), cx);
    assert_eq!(f.serve(Report::default(), true, cx), 1);

    // A pin that fails says why, and nothing changed that a check could find.
    f.checks.update(cx, |c, cx| c.pin(cx));
    let ops = f.ops();
    f.answer(ops[0].0, Err("vendor/d3.mjs is not there.".into()), cx);
    assert_eq!(f.serve(Report::default(), true, cx), 0);
}

#[gpui::test]
fn the_libraries_of_a_package_are_not_pinned_here(cx: &mut TestAppContext) {
    let f = Fixture::open(cx);
    f.opened(cx);
    f.ready(false, cx);
    f.serve(Report::default(), false, cx);
    assert!(!f.can_pin(cx));
}
