//! Links to files of the project and to web pages, from a script and from a page.

mod common;

use common::{Harness, manifest, space};
use kubiq_spaces::host::Policy;
use kubiq_spaces::html::HtmlMessage;
use kubiq_spaces::proto::{Event, HtmlInput, Request};
use serde_json::json;

const SCRIPT: &str = r##"
import { commands, editor, ui } from "kubiq";
(globalThis as any).editor = editor;
const page = ui.html("page", "web/index.html");
page.on("kubiq:open", () => console.log("the script heard it"));
commands.add({ id: "open", title: "Open", run: () => editor.open("$project/src/a b.ts", 12) });
commands.add({ id: "late", title: "Late", run: () => {
  setTimeout(() => { try { editor.open("a.ts"); } catch (e: any) { console.log("late:", e.message); } }, 1);
} });
"##;

fn started() -> (tempfile::TempDir, Harness) {
    let toml = manifest("").replace("api = \"0.1\"", "api = \"0.6\"");
    let dir = space(&[
        ("space.toml", &toml),
        ("src/main.ts", SCRIPT),
        ("web/index.html", "<h1>page</h1>"),
    ]);
    let mut h = Harness::new(Policy::AllowAll);
    h.run(1, dir.path());
    (dir, h)
}

fn command(h: &Harness, id: &str) {
    h.send(Request::Command {
        instance: 1,
        id: id.into(),
    });
}

#[track_caller]
fn opened(h: &mut Harness) -> (String, Option<u32>) {
    match h.wait(|e| matches!(e, Event::OpenFile { .. })) {
        Event::OpenFile { path, line, .. } => (path, line),
        _ => unreachable!(),
    }
}

#[test]
fn a_link_reads_back_as_its_path() {
    let (_dir, mut h) = started();
    for (call, path, line) in [
        ("editor.link('src/main.ts')", "src/main.ts", None),
        (
            "editor.link('$project/./a (1)/b#c%.ts', 12)",
            "a (1)/b#c%.ts",
            Some(12),
        ),
        ("editor.link('è/ü.md', 1)", "è/ü.md", Some(1)),
    ] {
        let link = h.eval(1, call);
        assert!(!link.contains(['(', ')', ' ']), "{link}");
        let read = kubiq_spaces::editor::parse(&link);
        assert_eq!(read, Some((path.to_string(), line)), "{link}");
    }
    for bad in [
        "'/etc/passwd'",
        "'../a'",
        "'a/../../b'",
        "''",
        "'a\\\\b'",
        "'a', 0",
        "'a', 1.5",
    ] {
        let why = h.eval(1, &format!("editor.link({bad})"));
        assert!(why.contains("TypeError"), "{bad}: {why}");
    }
}

#[test]
fn a_file_opens_only_in_an_action_of_the_user() {
    let (_dir, mut h) = started();
    command(&h, "open");
    assert_eq!(opened(&mut h), ("src/a b.ts".into(), Some(12)));
    command(&h, "late");
    h.line("late: editor.open works only in the handler");
}

#[test]
fn a_page_opens_a_file_and_the_script_does_not_hear_it() {
    let (_dir, mut h) = started();
    let click = |h: &Harness, link: &str| {
        h.html.from_page(HtmlMessage::Emit {
            instance: 1,
            surface: "page".into(),
            name: "kubiq:open".into(),
            data: json!(link),
        });
    };
    click(&h, "kubiq://./files/../secret");
    h.line("names no web address and no file of the project");
    click(&h, "kubiq://./files/src/a.ts#L3");
    assert_eq!(opened(&mut h), ("src/a.ts".into(), Some(3)));
    // A script of the page can send as many as it wants. One in a second counts.
    for _ in 0..20 {
        click(&h, "kubiq://./files/src/b.ts");
    }
    h.eval(1, "1");
    let files = h
        .seen
        .iter()
        .filter(|e| matches!(e, Event::OpenFile { .. }));
    assert_eq!(files.count(), 1);
    assert!(!h.dump().contains("the script heard it"));
}

#[test]
fn a_web_page_opens_only_in_an_action_of_the_user() {
    let script = r##"
import { commands, links, ui } from "kubiq";
ui.html("page", "web/index.html");
const go = (id: string, url: any) => commands.add({ id, title: id, run: () => {
  try { links.open(url); } catch (e: any) { console.log(`${id}: ${e.message}`); }
} });
go("good", "https://a.com/x?y=1");
go("bad", "file:///etc/passwd");
go("name", "https://a.com@b.com");
commands.add({ id: "two", title: "two", run: () => {
  links.open("https://a.com/1");
  try { links.open("https://a.com/2"); } catch (e: any) { console.log("two:", e.message); }
} });
try { links.open("https://a.com/early"); } catch (e: any) { console.log("early:", e.message); }
"##;
    let toml = manifest("").replace("api = \"0.1\"", "api = \"0.9\"");
    let dir = space(&[
        ("space.toml", &toml),
        ("src/main.ts", script),
        ("web/index.html", "<h1>page</h1>"),
    ]);
    let mut h = Harness::new(Policy::AllowAll);
    h.run(1, dir.path());
    assert!(h.dump().contains("early: links.open works only in the"));
    command(&h, "bad");
    h.line("bad: links.open takes a full http or https address");
    command(&h, "name");
    h.line("name: links.open takes a full http or https address");
    let went = |h: &mut Harness| match h.wait(|e| matches!(e, Event::OpenLink { .. })) {
        Event::OpenLink { url, .. } => url,
        _ => unreachable!(),
    };
    command(&h, "good");
    assert_eq!(went(&mut h), "https://a.com/x?y=1");
    // One action opens one page.
    command(&h, "two");
    assert_eq!(went(&mut h), "https://a.com/1");
    h.line("two: links.open opens one page for each action");

    // A page sends the address of the link, and the host checks it again.
    let link = |h: &Harness, link: &str| {
        h.html.from_page(HtmlMessage::Emit {
            instance: 1,
            surface: "page".into(),
            name: "kubiq:open".into(),
            data: json!(link),
        });
    };
    // The host answers this one with a line, so all links before it are done then.
    let bad = |h: &mut Harness| {
        link(h, "javascript:alert(1)");
        h.line("names no web address and no file");
    };
    bad(&mut h);
    // Nobody pressed.
    link(&h, "https://b.com/?no=press");
    bad(&mut h);
    let press = |h: &Harness| {
        h.send(Request::HtmlInput {
            instance: 1,
            surface: "page".into(),
            input: HtmlInput::Up { x: 1.0, y: 1.0 },
        });
    };
    press(&h);
    // The page hears of a press after the host.
    h.eval(1, "1");
    link(&h, "https://b.com/");
    assert_eq!(went(&mut h), "https://b.com/");
    // One press opens one page, also when the second has gone by.
    std::thread::sleep(std::time::Duration::from_millis(1100));
    link(&h, "https://b.com/?no=second");
    bad(&mut h);
    let no_press = |e: &Event| matches!(e, Event::OpenLink { url, .. } if url.contains("no="));
    assert!(!h.seen.iter().any(no_press));
}
