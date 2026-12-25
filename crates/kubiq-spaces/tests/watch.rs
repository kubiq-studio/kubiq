//! Who wants the numbers: `Request::Watch`, the switch of the pages, and the step that runs now.

mod common;

use std::sync::{Arc, Mutex};

use common::*;
use kubiq_spaces::host::Policy;
use kubiq_spaces::html::stats::{BrowserStats, HtmlStats, PageStats};
use kubiq_spaces::html::{HtmlHost, HtmlOpen};
use kubiq_spaces::proto::{Event, InstanceId, Request, Stats};
use serde_json::Value;

/// Pages with numbers and no browser. It keeps each turn of the switch.
#[derive(Default)]
struct Counted(Mutex<Vec<bool>>);

impl HtmlHost for Counted {
    fn open(&self, open: HtmlOpen) -> Result<String, String> {
        Ok(format!("test://{}", open.surface))
    }
    fn emit(&self, _: InstanceId, _: u64, _: &str, _: &str, _: &Value) {}
    fn answer(&self, _: InstanceId, _: u64, _: &str, _: u64, _: Result<Value, String>) {}
    fn close(&self, _: InstanceId, _: u64, _: &str) {}
    fn watch_stats(&self, on: bool) {
        self.0.lock().unwrap().push(on);
    }
    fn stats(&self) -> Option<HtmlStats> {
        let page = |instance| PageStats {
            instance,
            surface: format!("page of {instance}"),
            ..PageStats::default()
        };
        (self.0.lock().unwrap().last() == Some(&true)).then(|| HtmlStats {
            pages: vec![page(1), page(2)],
            browser: Some(BrowserStats::default()),
        })
    }
}

fn watch(h: &Harness, instance: InstanceId, on: bool) {
    h.send(Request::Watch {
        instance,
        on,
        heap: false,
    });
}

fn report(h: &mut Harness, instance: InstanceId, want: impl Fn(&Stats) -> bool) -> Stats {
    match h
        .wait(|e| matches!(e, Event::Stats { instance: i, stats } if *i == instance && want(stats)))
    {
        Event::Stats { stats, .. } => stats,
        _ => unreachable!(),
    }
}

#[test]
fn the_pages_are_counted_while_somebody_looks() {
    let pages = Arc::new(Counted::default());
    let given = pages.clone();
    let mut h = Harness::with(Policy::AllowAll, |o| {
        o.html_host = Some(given);
        o.watch = false;
    });
    let dir = space(&[("src/main.ts", "setInterval(() => {}, 100);")]);
    h.run(1, dir.path());
    h.run(2, dir.path());
    let turns = || pages.0.lock().unwrap().clone();
    assert_eq!(turns(), Vec::<bool>::new(), "nobody looks yet");

    watch(&h, 1, true);
    watch(&h, 2, true);
    // Each space hears of its own pages only, and of the browser that all share.
    for instance in [1, 2] {
        let html = report(&mut h, instance, |s| s.html.is_some()).html.unwrap();
        let names: Vec<_> = html.pages.iter().map(|p| p.surface.clone()).collect();
        assert_eq!(names, [format!("page of {instance}")]);
        assert!(html.browser.is_some());
    }
    // One of two stops to look, and the numbers go on. A space that closes looks no more.
    watch(&h, 1, false);
    h.close(1);
    assert_eq!(turns(), [true]);
    h.close(2);
    assert_eq!(turns(), [true, false]);
}

#[test]
fn a_space_that_hangs_shows_how_long_and_closes() {
    let mut h = Harness::with(Policy::AllowAll, |o| o.watch = false);
    let toml = manifest("[limits]\nstep_ms = 30000\n");
    let dir = space(&[
        ("space.toml", &toml),
        ("src/main.ts", "setTimeout(() => { for (;;) {} }, 300);"),
    ]);
    h.run(1, dir.path());
    watch(&h, 1, true);
    let stats = report(&mut h, 1, |s| s.host.step_ms.is_some_and(|ms| ms > 1_500));
    if cfg!(target_os = "linux") {
        assert_eq!(stats.host.cpu_limit, Some(50.));
        assert!(stats.host.cpu_percent.unwrap() > 10., "{stats:?}");
    }
    h.close(1);
}
