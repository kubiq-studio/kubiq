//! The numbers of real pages: `HtmlHost::watch_stats` and `HtmlHost::stats`.
//! Each test that needs a browser says so and passes when the machine has none.
#![cfg(unix)]

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use common::*;
use kubiq_spaces::host::Policy;
use kubiq_spaces::html::HtmlHost;
use kubiq_spaces::html::frames::Frames;
use kubiq_spaces::html::stats::{HtmlStats, PageStats};
use kubiq_spaces::proto::{Event, HtmlInput, Request};

fn browser() -> bool {
    match Frames::find() {
        Ok(_) => true,
        Err(why) => {
            println!("SKIPPED, no browser: {why}");
            false
        }
    }
}

fn host() -> (Harness, Arc<Frames>) {
    let frames = Arc::new(Frames::new());
    let given = frames.clone();
    let h = Harness::with(Policy::AllowAll, |o| {
        o.html_host = Some(given);
        o.watch = false;
    });
    (h, frames)
}

fn show(h: &mut Harness, surface: &str) {
    h.send(Request::HtmlSize {
        instance: 1,
        surface: surface.into(),
        w: 300,
        h: 200,
        scale: 1.,
    });
    h.wait(|e| matches!(e, Event::HtmlFrame { surface: s, .. } if s == surface));
}

/// A page `a` with this script, and a quiet page `b` that shows the count of its clicks.
fn two_pages(script: &str) -> tempfile::TempDir {
    space(&[
        (
            "src/main.ts",
            r#"import { ui } from "kubiq";
const a = ui.html("a", "web/a.html");
const b = ui.html("b", "web/b.html");
a.on("say", (v: any) => console.log("a said", v));
"#,
        ),
        (
            "web/a.html",
            "<!doctype html><body>a<script type=module src=a.js></script>",
        ),
        (
            "web/b.html",
            "<!doctype html><body><h1 id=n>0</h1><script type=module src=b.js></script>",
        ),
        ("web/a.js", script),
        (
            "web/b.js",
            "let c = 0; addEventListener('mousedown', () => { n.textContent = ++c; });",
        ),
    ])
}

/// Wait for a console line, also when it came while something else was waited for.
fn said(h: &mut Harness, text: &str) {
    let has = |e: &Event| matches!(e, Event::Console { line, .. } if line.text.contains(text));
    if !h.seen.iter().any(has) {
        h.wait(has);
    }
}

fn down(h: &Harness, surface: &str) {
    h.send(Request::HtmlInput {
        instance: 1,
        surface: surface.into(),
        input: HtmlInput::Down {
            x: 20.,
            y: 20.,
            count: 1,
        },
    });
}

/// Read until `want` gives something. Reading itself must come back at once, whatever a page does.
#[track_caller]
fn until<T>(frames: &Frames, mut want: impl FnMut(&HtmlStats) -> Option<T>) -> T {
    let deadline = Instant::now() + 3 * WAIT;
    loop {
        let began = Instant::now();
        let stats = frames.stats().expect("the switch is on");
        assert!(began.elapsed() < Duration::from_secs(1), "a reader waited");
        if let Some(found) = want(&stats) {
            return found;
        }
        assert!(
            Instant::now() < deadline,
            "no such numbers. Last: {stats:#?}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn page<'a>(stats: &'a HtmlStats, surface: &str) -> &'a PageStats {
    let mut found = stats.pages.iter().filter(|p| p.surface == surface);
    let page = found.next().expect("the page is open");
    assert!(found.next().is_none() && page.instance == 1);
    page
}

#[test]
fn a_page_that_leaks_nodes() {
    if !browser() {
        return;
    }
    let dir = two_pages(
        "const kept = []; setInterval(() => { for (let i = 0; i < 100; i++) { const e = document.createElement('p'); e.onclick = () => i; kept.push(e); } }, 20);",
    );
    let (mut h, frames) = host();
    frames.watch_stats(true);
    h.run(1, dir.path());
    // A page that nobody looked at does not run.
    let stats = frames.stats().unwrap();
    assert_eq!(page(&stats, "a").nodes, None);
    assert_eq!(page(&stats, "a").age_ms, None);
    show(&mut h, "a");
    show(&mut h, "b");
    until(&frames, |s| {
        let (a, b) = (page(s, "a"), page(s, "b"));
        let grows = |t: Option<kubiq_spaces::html::stats::Tally>| t?.change.filter(|c| *c >= 100);
        grows(a.nodes)?;
        grows(a.listeners)?;
        (a.nodes?.total > 2_000 && a.heap_used?.total > 0 && a.heap_total?.total > 0)
            .then_some(())?;
        // The other page has its own process, and does not get the nodes of this one.
        (b.nodes?.total < 500).then_some(())
    });
}

#[test]
fn a_page_that_burns_the_processor_and_a_quiet_one() {
    if !browser() {
        return;
    }
    let dir = two_pages(
        "const burn = () => { const end = performance.now() + 80; while (performance.now() < end); setTimeout(burn, 5); }; burn();",
    );
    let (mut h, frames) = host();
    frames.watch_stats(true);
    h.run(1, dir.path());
    show(&mut h, "a");
    show(&mut h, "b");
    until(&frames, |s| {
        let (a, b) = (page(s, "a"), page(s, "b"));
        // Only the relation, because a busy machine gives both of them less.
        (a.cpu_percent? > 5. && a.cpu_percent? > 5. * b.cpu_percent?).then_some(())?;
        (a.script_us?.change? > 5 * b.script_us?.change?.max(1)).then_some(())?;
        (a.task_us?.total >= a.script_us?.total).then_some(())?;
        // The browser as a whole did at least a part of it.
        let whole = s.browser.as_ref()?;
        assert_eq!((Some(whole.pid), whole.pages), (frames.pid(), 2));
        if cfg!(target_os = "linux") {
            assert!(whole.processes? > 2 && whole.memory? > 10 << 20);
            (whole.cpu_percent? > 5. && whole.cpu_us?.change? > 0).then_some(())?;
        }
        Some(())
    });
    // A page that paints nothing new sends no picture.
    until(&frames, |s| {
        (page(s, "b").frames_per_second? == 0. && page(s, "b").frames?.total > 0).then_some(())
    });
}

#[test]
fn a_script_that_never_ends_is_still_measured() {
    if !browser() {
        return;
    }
    let dir = two_pages("addEventListener('mousedown', () => { for (;;); });");
    let (mut h, frames) = host();
    frames.watch_stats(true);
    h.run(1, dir.path());
    show(&mut h, "a");
    show(&mut h, "b");
    down(&h, "a");
    // The browser interrupts a script to answer, so the numbers say who burns the processor.
    until(&frames, |s| {
        let (a, b) = (page(s, "a"), page(s, "b"));
        let long = a.script_us?.total > 3_000_000 && a.script_us?.change? > 300_000;
        (long && a.cpu_percent? > 5. * b.cpu_percent?).then_some(())
    });
    draws(&mut h, "b");
}

/// The page hears a click and draws the answer.
fn draws(h: &mut Harness, surface: &str) {
    h.client.rx.drain();
    down(h, surface);
    h.wait(|e| matches!(e, Event::HtmlFrame { surface: s, .. } if s == surface));
}

#[test]
fn a_page_that_hangs_keeps_its_numbers_and_holds_up_nobody() {
    if !browser() {
        return;
    }
    // No script runs while the page waits, so the browser cannot interrupt one.
    // Somebody who takes a connection and never says a word.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let dir = two_pages(&format!(
        "addEventListener('mousedown', () => {{ const x = new XMLHttpRequest(); x.open('GET', 'http://127.0.0.1:{port}/', false); x.send(); }}, {{ once: true }});"
    ));
    let web = manifest(&format!("[web]\nconnect = [\"http://127.0.0.1:{port}\"]\n"));
    write(dir.path(), &[("space.toml", &web)]);
    let (mut h, frames) = host();
    frames.watch_stats(true);
    h.run(1, dir.path());
    show(&mut h, "a");
    show(&mut h, "b");
    until(&frames, |s| page(s, "a").nodes.and(page(s, "b").nodes));
    down(&h, "a");
    // The age grows, and the numbers stay. The other page has new ones all the time.
    let nodes = until(&frames, |s| {
        let (a, b) = (page(s, "a"), page(s, "b"));
        assert!(a.nodes.is_some() && a.heap_used.is_some());
        (a.age_ms? > 4_000 && b.age_ms? < 2_000).then_some(a.nodes)
    });
    draws(&mut h, "b");
    // What the host counts stays fresh.
    until(&frames, |s| {
        let a = page(s, "a");
        assert_eq!(a.nodes, nodes);
        (a.frames_per_second? == 0. && a.age_ms? > 5_000).then_some(())
    });
    assert_eq!(h.eval(1, "1 + 1"), "2");
    // Without the connection the page goes on, and answers again.
    drop(listener);
    until(&frames, |s| (page(s, "a").age_ms? < 2_000).then_some(()));
}

const ASKS: &str = r#"
await fetch("one.json"); await fetch("one.json?again");
const quiet = (f) => { try { return Promise.resolve(f()).catch(() => 0); } catch { return 0; } };
// The policy stops both. The browser announces only the picture as a request.
await quiet(() => fetch("http://127.0.0.1:9/x"));
await new Promise((ok) => { const i = new Image(); i.onerror = ok; i.src = "http://127.0.0.1:9/i.png"; });
// The host stops this one.
location.href = "http://127.0.0.1:9/away";
const own = new Image(); own.src = "data:image/gif;base64,R0lGODlhAQABAAAAACH5BAEKAAEALAAAAAABAAEAAAICTAEAOw==";
setTimeout(() => space.emit("say", "asked"), 200);
"#;

#[test]
fn requests_are_counted_and_blocked_ones_apart() {
    if !browser() {
        return;
    }
    let dir = two_pages(ASKS);
    let body = format!("[{}0]", "0,".repeat(5_000));
    write(dir.path(), &[("web/one.json", &body)]);
    let (mut h, frames) = host();
    frames.watch_stats(true);
    h.run(1, dir.path());
    show(&mut h, "a");
    show(&mut h, "b");
    said(&mut h, "a said asked");
    until(&frames, |s| {
        let a = page(s, "a");
        (a.blocked_requests?.total == 3 && a.bridge_requests?.total >= 2).then_some(())?;
        // The document, page.css, page.js, a.js and two times one.json. The browser can ask for
        // an icon too, and announces the navigation that the host stops.
        let requests = a.requests?.total;
        (6..=8).contains(&requests).then_some(())?;
        (a.answer_bytes?.total > 2 * body.len() as u64).then_some(())?;
        let b = page(s, "b");
        assert_eq!(b.blocked_requests?.total, 0);
        assert!(!a.flooded && !b.flooded);
        Some(())
    });
}

#[test]
fn nothing_is_collected_while_the_switch_is_off() {
    if !browser() {
        return;
    }
    let dir = two_pages("await fetch('b.js'); space.emit('say', 'loaded');");
    let (mut h, frames) = host();
    h.run(1, dir.path());
    show(&mut h, "a");
    show(&mut h, "b");
    said(&mut h, "a said loaded");
    assert_eq!(frames.stats(), None);
    // Twice, because the second time must not keep something of the first.
    for _ in 0..2 {
        frames.watch_stats(true);
        until(&frames, |s| {
            let a = page(s, "a");
            // The page has loaded all its files, and nobody counted.
            assert_eq!(a.requests.map_or(0, |r| r.total), 0);
            assert_eq!(a.answer_bytes.map_or(0, |r| r.total), 0);
            // The pictures are the one thing that always counts.
            (a.frames?.total > 0 && a.nodes?.total > 0).then_some(())
        });
        frames.watch_stats(false);
        assert_eq!(frames.stats(), None);
    }
    h.close(1);
    frames.watch_stats(true);
    until(&frames, |s| {
        assert!(s.pages.is_empty());
        (s.browser.as_ref()?.pages == 0).then_some(())
    });
}

#[test]
fn a_flood_of_requests_is_not_counted_to_the_end() {
    if !browser() {
        return;
    }
    let dir = two_pages(
        "let n = 0; const go = () => { for (let i = 0; i < 300; i++) new Image().src = `data:image/gif;x=${n++};base64,R0lGODlhAQABAAAAACH5BAEKAAEALAAAAAABAAEAAAICTAEAOw==`; setTimeout(go, 0); }; go();",
    );
    let (mut h, frames) = host();
    frames.watch_stats(true);
    h.run(1, dir.path());
    show(&mut h, "a");
    show(&mut h, "b");
    until(&frames, |s| page(s, "a").flooded.then_some(()));
    until(&frames, |s| {
        let b = page(s, "b");
        assert!(!b.flooded);
        (b.age_ms? < 2_000).then_some(())
    });
}

/// The numbers of the pages of a space, for the folder in `SPACE`:
/// `SPACE=… cargo test -p kubiq-spaces --test page_stats -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement"]
fn numbers_of_a_space() {
    let Some(space) = std::env::var_os("SPACE") else {
        return;
    };
    let (mut h, frames) = host();
    frames.watch_stats(true);
    h.run(1, space.as_ref());
    let mut sized = Vec::new();
    for round in 0..10 {
        std::thread::sleep(Duration::from_secs(1));
        h.seen.extend(h.client.rx.drain());
        for event in &h.seen {
            if let Event::Html { surface, .. } = event
                && !sized.contains(surface)
            {
                sized.push(surface.clone());
                h.send(Request::HtmlSize {
                    instance: 1,
                    surface: surface.clone(),
                    w: 1280,
                    h: 800,
                    scale: 1.,
                });
            }
        }
        let began = Instant::now();
        let stats = frames.stats().unwrap();
        let took = began.elapsed();
        if round % 3 == 0 {
            println!("{}", serde_json::to_string_pretty(&stats).unwrap());
        }
        println!("round {round}: one read took {took:?}");
    }
    // Nanoseconds on a processor, of the thread that collects.
    for task in std::fs::read_dir("/proc/self/task")
        .into_iter()
        .flatten()
        .flatten()
    {
        let read = |name: &str| std::fs::read_to_string(task.path().join(name)).unwrap_or_default();
        if read("comm").trim() == "spaces-meter" {
            println!(
                "the collector after about 10 rounds: {}",
                read("schedstat").trim()
            );
        }
    }
    println!(
        "processes of the machine: {}",
        std::fs::read_dir("/proc").unwrap().count()
    );
}
