//! Reload: by request and by the watch, with the state kept and a broken edit survived.

mod common;

use std::time::{Duration, Instant};

use common::*;
use kubiq_spaces::host::Policy;
use kubiq_spaces::proto::{Event, Request};
use serde_json::json;

fn main(version: u32, extra: &str) -> String {
    format!(
        r##"
import {{ ui, state, space }} from "kubiq";
import {{ Text }} from "kubiq/a2ui";
const runs = (state.get<number>("runs") ?? 0) + 1;
state.set("runs", runs);
const s = ui.a2ui("s");
s.render(Text({{ text: "version {version} run " + runs }}));
ui.canvas("c").node({{ id: "n", title: "v{version}" }});
space.onClose(() => console.log("closing {version}"));
console.log("up {version}", runs, space.reloaded);
{extra}
"##
    )
}

fn text_of(h: &mut Harness) -> String {
    h.a2ui("s", "createSurface")["components"][0]["text"]
        .as_str()
        .unwrap()
        .to_string()
}

#[test]
fn reload_keeps_state_and_draws_again() {
    let dir = space(&[("src/main.ts", &main(1, ""))]);
    let data = tempfile::tempdir().unwrap();
    let root = data.path().to_path_buf();
    let mut h = Harness::with(Policy::AllowAll, |o| {
        o.data_root = root;
        o.watch = false;
    });
    h.open(1, dir.path());
    assert_eq!(text_of(&mut h), "version 1 run 1");
    h.ready(1);

    write(dir.path(), &[("src/main.ts", &main(2, ""))]);
    h.send(Request::Reload { instance: 1 });
    // The old surfaces close, then the new ones come, then `Ready` says it was a reload.
    h.wait(|e| matches!(e, Event::SurfaceClosed { surface, .. } if surface == "s"));
    assert_eq!(text_of(&mut h), "version 2 run 2");
    h.wait(|e| matches!(e, Event::Ready { reload: true, .. }));
    let lines: Vec<String> = h
        .seen
        .iter()
        .filter_map(|e| match e {
            Event::Console { line, .. } => Some(line.text.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(lines, vec!["up 1 1 false", "closing 1", "up 2 2 true"]);
    assert!(
        h.seen
            .iter()
            .any(|e| matches!(e, Event::Canvas { surface, .. } if surface == "c"))
    );

    // A reload that does not load leaves the running one alone.
    write(
        dir.path(),
        &[(
            "src/main.ts",
            "import { ui } from 'kubiq';\nconst broken = ;\n",
        )],
    );
    h.send(Request::Reload { instance: 1 });
    let line = h.line("src/main.ts:2:");
    assert!(
        line.text.contains("The reload failed") || line.text.contains("SyntaxError"),
        "{}",
        line.text
    );
    write(
        dir.path(),
        &[("src/main.ts", "throw new Error('thrown at load');\n")],
    );
    h.send(Request::Reload { instance: 1 });
    h.line("thrown at load");
    assert_eq!(h.eval(1, "runs"), "2");
    assert!(!h.seen.iter().any(|e| matches!(e, Event::Crashed { .. })));
    // The failed tries did not touch the state. The next good one counts from it.
    write(dir.path(), &[("src/main.ts", &main(3, ""))]);
    h.send(Request::Reload { instance: 1 });
    h.line("up 3 3 true");
    h.wait(|e| matches!(e, Event::Ready { reload: true, .. }));

    // The state outlives the instance, in the data folder of the space.
    h.send(Request::Close { instance: 1 });
    h.wait(|e| matches!(e, Event::Closed { .. }));
    let stored: serde_json::Value = serde_json::from_slice(
        &std::fs::read(data_of(data.path(), "test.space", dir.path()).join("state.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(stored, json!({"runs": 3}));
    h.open(2, dir.path());
    h.line("up 3 4 false");
}

#[test]
fn a_saved_file_reloads_the_space() {
    let dir = space(&[
        (
            "src/main.ts",
            &main(1, "import { label } from './part';\nconsole.log(label);"),
        ),
        ("src/part.ts", "export const label = 'part one';\n"),
    ]);
    let mut h = Harness::new(Policy::AllowAll);
    h.run(1, dir.path());
    // The watch needs a moment to be in place. A write before that is lost, so write until seen.
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut seen = false;
    while !seen && Instant::now() < deadline {
        write(
            dir.path(),
            &[("src/part.ts", "export const label = 'part two';\n")],
        );
        let until = Instant::now() + Duration::from_millis(700);
        while let Ok(event) = h.client.rx.recv_deadline(until) {
            seen |= matches!(&event, Event::Console { line, .. } if line.text == "part two");
            h.seen.push(event);
        }
    }
    assert!(seen, "{}", h.dump());

    // A burst of saves is one reload, or a few. It is not one for each write.
    let before = h
        .seen
        .iter()
        .filter(|e| matches!(e, Event::Ready { reload: true, .. }))
        .count();
    for i in 0..30 {
        write(
            dir.path(),
            &[(
                "src/part.ts",
                &format!("export const label = 'burst {i}';\n"),
            )],
        );
    }
    h.line("burst 29");
    h.wait(|e| matches!(e, Event::Ready { reload: true, .. }));
    let after = h
        .seen
        .iter()
        .filter(|e| matches!(e, Event::Ready { reload: true, .. }))
        .count();
    assert!(
        after - before <= 5,
        "{} reloads for one burst",
        after - before
    );
}

#[test]
fn a_crashed_instance_loads_again_on_reload() {
    let dir = space(&[("src/main.ts", "throw new Error('first try');\n")]);
    let mut h = Harness::new(Policy::AllowAll);
    h.open(1, dir.path());
    assert_eq!(h.crashed(1), "Error: first try");
    write(
        dir.path(),
        &[("src/main.ts", "console.log('second try');\n")],
    );
    h.send(Request::Reload { instance: 1 });
    h.line("second try");
    h.ready(1);
}

/// A space can run under two projects at once. Both have one file for their state.
#[test]
fn two_that_run_from_one_folder_do_not_lose_the_state_of_each_other() {
    let dir = space(&[(
        "src/main.ts",
        "import { state } from 'kubiq';\n(globalThis as any).put = (k: string) => state.set(k, 1);\n",
    )]);
    let data = tempfile::tempdir().unwrap();
    let root = data.path().to_path_buf();
    let mut h = Harness::with(Policy::AllowAll, |o| {
        o.data_root = root;
        o.watch = false;
    });
    for id in [1, 2] {
        h.run(id, dir.path());
    }
    h.eval(1, "put('one')");
    h.eval(2, "put('two')");
    for instance in [1, 2] {
        h.send(Request::Close { instance });
        h.wait(|e| matches!(e, Event::Closed { instance: i } if *i == instance));
    }
    let stored: serde_json::Value = serde_json::from_slice(
        &std::fs::read(data_of(data.path(), "test.space", dir.path()).join("state.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(stored, json!({"one": 1, "two": 1}));
}

/// Each worker counts its own copy, so only the store sees that two do not fit.
#[test]
fn a_write_that_the_shared_state_has_no_room_for_is_said() {
    let dir = space(&[(
        "src/main.ts",
        "import { state } from 'kubiq';\n(globalThis as any).put = (k: string) => state.set(k, 'x'.repeat(600 * 1024));\n",
    )]);
    let mut h = Harness::new(Policy::AllowAll);
    for id in [1, 2] {
        h.run(id, dir.path());
    }
    h.eval(1, "put('one')");
    h.send(Request::Eval {
        instance: 2,
        source: "put('two')".into(),
        ask: None,
    });
    h.wait(|e| {
        matches!(e, Event::Console { instance: 2, line } if line.text.contains("`two` was not saved"))
    });
}
