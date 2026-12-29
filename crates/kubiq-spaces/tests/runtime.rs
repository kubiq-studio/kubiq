//! The runtime as a script sees it: globals, modules, errors with the author's positions, surfaces.

mod common;

use common::*;
use kubiq_spaces::host::Policy;
use kubiq_spaces::html::{HtmlMessage, Sent};
use kubiq_spaces::proto::{Dialog, Event, LayoutChange, Level, Request};
use serde_json::json;

/// The check of a name that is not declared has a list of the names that are there.
#[test]
fn the_check_knows_each_global() {
    let dir = space(&[(
        "src/main.ts",
        "console.log(Object.getOwnPropertyNames(globalThis).sort().join(\" \"));",
    )]);
    let mut h = Harness::new(Policy::AllowAll);
    h.open(1, dir.path());
    let line = h.line("structuredClone").text;
    let mut known = kubiq_spaces::runtime::lint::GLOBALS.to_vec();
    known.sort();
    assert_eq!(line.split_whitespace().collect::<Vec<_>>(), known);
}

#[test]
fn the_standard_globals_work() {
    let dir = space(&[(
        "src/main.ts",
        r##"
const out: string[] = [];
const check = (name: string, ok: boolean) => { if (!ok) out.push(name); };

const order: number[] = [];
setTimeout(() => order.push(2), 20);
setTimeout(() => order.push(1), 1);
const never = setTimeout(() => order.push(99), 5);
clearTimeout(never);
let ticks = 0;
const every = setInterval(() => { if (++ticks === 3) clearInterval(every); }, 1);
queueMicrotask(() => order.push(0));
await new Promise<void>((done) => setTimeout(done, 60, "extra"));
check("timer order " + order, order.join() === "0,1,2");
check("interval " + ticks, ticks === 3);

const cyc: any = { when: new Date(5), map: new Map([["k", new Set([1])]]), list: [1, { deep: true }] };
cyc.self = cyc;
const copy = structuredClone(cyc);
check("clone", copy !== cyc && copy.self === copy && copy.when.getTime() === 5 && copy.map.get("k").has(1) && copy.list[1] !== cyc.list[1]);
let threw = false;
try { structuredClone(() => 1); } catch { threw = true; }
check("clone of a function", threw);

const u = new URL("../b/c?x=1&y=a%20b#frag", "https://user:pw@Example.com:8443/a/d/e");
check("url " + u.href, u.href === "https://example.com:8443/a/b/c?x=1&y=a%20b#frag");
check("url parts", u.host === "example.com:8443" && u.pathname === "/a/b/c" && u.searchParams.get("y") === "a b" && u.origin === "https://example.com:8443" && u.hash === "#frag");
u.searchParams.append("z", "1 2");
check("url write " + u.search, u.search === "?x=1&y=a+b&z=1+2");
check("default port", new URL("https://a.b:443/").port === "" && new URL("http://a.b").pathname === "/");
check("canParse", !URL.canParse("nope") && URL.canParse("/x", "http://a"));
const p = new URLSearchParams({ a: "1", b: "x y" });
check("params " + p, p.toString() === "a=1&b=x+y" && [...p].length === 2);

const bytes = new TextEncoder().encode("héllo €😀");
check("utf8 " + bytes.length, bytes.length === 14 && new TextDecoder().decode(bytes) === "héllo €😀");
check("utf8 bad", new TextDecoder().decode(new Uint8Array([0xff, 0x41])) === "\ufffdA");

const t0 = performance.now();
check("performance", typeof t0 === "number" && performance.now() >= t0);
check("uuid", /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(crypto.randomUUID()) && crypto.randomUUID() !== crypto.randomUUID());

console.time("t");
console.timeEnd("t");
console.table([{ a: 1, b: "x" }, { a: 2 }]);
console.debug("dbg", { nested: { deep: [1, 2, 3] } }, new Map([[1, 2]]));
console.warn("careful");
console.log(out.length ? "FAILED " + out.join("; ") : "all good");
"##,
    )]);
    let mut h = Harness::new(Policy::AllowAll);
    h.run(1, dir.path());
    assert!(
        h.seen
            .iter()
            .any(|e| matches!(e, Event::Console { line, .. } if line.text == "all good")),
        "{}",
        h.dump()
    );
    assert!(h.seen.iter().any(|e| matches!(e, Event::Console { line, .. } if line.text.contains("│ 0       │ 1 │ \"x\" │"))), "{}", h.dump());
    assert!(h.seen.iter().any(|e| matches!(e, Event::Console { line, .. } if line.level == Level::Debug && line.text == "dbg { nested: { deep: [1, 2, 3] } } Map(1) { 1 => 2 }")));
    assert!(h.seen.iter().any(|e| matches!(e, Event::Console { line, .. } if line.level == Level::Warn && line.origin.as_deref().is_some_and(|o| o.starts_with("src/main.ts:47:")))), "{}", h.dump());
    assert!(h.seen.iter().any(|e| matches!(e, Event::Console { line, .. } if line.text.starts_with("t: ") && line.text.ends_with(" ms"))));
    assert!(h.errors().is_empty(), "{:?}", h.errors());
}

#[test]
fn modules_resolve_inside_the_bundle_only() {
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(
        outside.path().join("secret.ts"),
        "export const secret = 42;",
    )
    .unwrap();
    let lib = "export default function twice(n) { return n * 2; }\nexport const name = 'lib';";
    let sha = kubiq_spaces::grants::sha256_hex(lib.as_bytes());
    let dir = space(&[
        (
            "space.toml",
            &manifest(&format!(
                "[libs]\ntwice = {{ path = \"vendor/twice.mjs\", version = \"1.0.0\", sha256 = \"{sha}\" }}\n"
            )),
        ),
        ("vendor/twice.mjs", lib),
        (
            "src/main.ts",
            r##"
import twice, { name } from "twice";
import data from "./data.json";
import { helper } from "./util";
import { viaJs } from "./typed.js";
import * as dir from "./dir";
console.log("static", twice(data.n), name, helper(), viaJs, dir.where);
const tries = ["../../secret", "/etc/passwd", "./link", "./linkdir/secret", "kubiq:internal/host.ts", "./host", "https://example.com/x.js", "left-pad", "../space.toml", "node:fs"];
for (const spec of tries) {
  try { await import(spec); console.log("LEAK", spec); } catch (e: any) { console.log("refused", spec, "|", e.message); }
}
const lazy = await import("./lazy");
console.log("dynamic", lazy.value);
"##,
        ),
        ("src/data.json", r##"{"n": 21}"##),
        (
            "src/util.ts",
            "export const helper = (): string => 'helped';",
        ),
        ("src/typed.ts", "export const viaJs: number = 7;"),
        ("src/dir/index.ts", "export const where = 'index';"),
        ("src/lazy.ts", "export const value = 'lazy';"),
    ]);
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(
            outside.path().join("secret.ts"),
            dir.path().join("src/link.ts"),
        )
        .unwrap();
        std::os::unix::fs::symlink(outside.path(), dir.path().join("src/linkdir")).unwrap();
    }
    let mut h = Harness::new(Policy::AllowAll);
    h.run(1, dir.path());
    let text: Vec<String> = h
        .seen
        .iter()
        .filter_map(|e| match e {
            Event::Console { line, .. } => Some(line.text.clone()),
            _ => None,
        })
        .collect();
    assert!(
        text.contains(&"static 42 lib helped 7 index".to_string()),
        "{text:#?}"
    );
    assert!(text.contains(&"dynamic lazy".to_string()), "{text:#?}");
    assert!(!text.iter().any(|t| t.starts_with("LEAK")), "{text:#?}");
    assert_eq!(
        text.iter().filter(|t| t.starts_with("refused")).count(),
        10,
        "{text:#?}"
    );
    assert!(
        text.iter()
            .any(|t| t.contains("left-pad") && t.contains("[libs]"))
    );
}

#[test]
fn a_library_that_changed_is_not_loaded() {
    let dir = space(&[
        (
            "space.toml",
            &manifest(&format!(
                "[libs]\nx = {{ path = \"vendor/x.mjs\", sha256 = \"{}\" }}\n",
                "ab".repeat(32)
            )),
        ),
        ("vendor/x.mjs", "export default 1;"),
        ("src/main.ts", "import x from 'x'; console.log(x);"),
    ]);
    let mut h = Harness::new(Policy::AllowAll);
    h.open(1, dir.path());
    let reason = h.crashed(1);
    assert!(reason.contains("does not match its sha256"), "{reason}");
}

#[test]
fn errors_name_the_authors_line() {
    let dir = space(&[
        (
            "src/main.ts",
            r##"import { explode, later } from "./lib";
import { ui } from "kubiq";

interface Unused { a: number }
type Alias = Unused | null;

const s = ui.a2ui("s");
s.on("boom", () => explode("handler"));
setTimeout(function tick() {
  explode("timer");
}, 1);
later();
console.error("with an error", new RangeError("bad range"));
"##,
        ),
        (
            "src/lib.ts",
            r##"export interface Shape {
  kind: "circle" | "square";
  size: number;
}

export function explode(where: string): never {
  const shape: Shape = { kind: "circle", size: 1 };
  throw new TypeError(`exploded in ${where} ${shape.kind}`);
}

export async function later(): Promise<void> {
  await Promise.resolve();
  throw new Error("nobody catches this");
}
"##,
        ),
    ]);
    let mut h = Harness::new(Policy::AllowAll);
    h.run(1, dir.path());
    let line = h.line("TypeError: exploded in timer");
    assert_eq!(line.level, Level::Error);
    assert!(
        line.origin.as_deref().unwrap().starts_with("src/lib.ts:8:"),
        "{line:?}"
    );
    let stack = line.stack.unwrap();
    let frames: Vec<&str> = stack.lines().collect();
    assert!(
        frames[0].starts_with("    at explode (src/lib.ts:8:"),
        "{stack}"
    );
    assert!(
        frames[1].starts_with("    at tick (src/main.ts:10:"),
        "{stack}"
    );
    assert!(!stack.contains("kubiq:internal"), "{stack}");

    h.send(Request::Action {
        instance: 1,
        surface: "s".into(),
        component: "root".into(),
        name: "boom".into(),
        context: json!({}),
    });
    let line = h.line("exploded in handler");
    assert!(line.stack.unwrap().contains("src/main.ts:8:"));

    let rejected = h.seen.iter().find_map(|e| match e {
        Event::Console { line, .. } if line.text.contains("nobody catches this") => {
            Some(line.clone())
        }
        _ => None,
    });
    let rejected = rejected.unwrap_or_else(|| panic!("{}", h.dump()));
    assert_eq!(
        rejected.text,
        "Unhandled rejection: Error: nobody catches this"
    );
    assert!(
        rejected
            .origin
            .as_deref()
            .unwrap()
            .starts_with("src/lib.ts:13:"),
        "{rejected:?}"
    );

    let logged = h.seen.iter().find_map(|e| match e {
        Event::Console { line, .. } if line.text.contains("bad range") => Some(line.clone()),
        _ => None,
    });
    let logged = logged.unwrap();
    assert_eq!(logged.text, "with an error RangeError: bad range");
    assert!(logged.origin.unwrap().starts_with("src/main.ts:13:"));
}

#[test]
fn a_syntax_error_and_a_thrown_entry_stop_the_load_with_a_position() {
    let dir = space(&[("src/main.ts", "const a: number = 1;\nconst b = ;\n")]);
    let mut h = Harness::new(Policy::AllowAll);
    h.open(1, dir.path());
    let reason = h.crashed(1);
    assert!(reason.contains("src/main.ts:2:11"), "{reason}");

    let dir = space(&[("src/main.ts", "import './missing';")]);
    h.open(2, dir.path());
    let reason = h.crashed(2);
    assert!(
        reason.contains("Cannot find `./missing`, imported from `src/main.ts`"),
        "{reason}"
    );

    let dir = space(&[(
        "src/main.ts",
        "type T = 1;\n\nawait Promise.resolve();\nthrow new Error('at the top');\n",
    )]);
    h.open(3, dir.path());
    let reason = h.crashed(3);
    assert_eq!(reason, "Error: at the top");
    let line = h.seen.iter().find_map(|e| match e {
        Event::Console { instance: 3, line } if line.text == "Error: at the top" => {
            Some(line.clone())
        }
        _ => None,
    });
    assert!(line.unwrap().origin.unwrap().starts_with("src/main.ts:4:"));

    let dir = space(&[(
        "space.toml",
        "manifest = 1\n[space]\nid = \"Bad Id\"\nname = \"x\"\nversion = \"1\"\nunknown = 1\n",
    )]);
    h.open(4, dir.path());
    let reason = h.crashed(4);
    assert!(reason.contains("unknown field"), "{reason}");
}

#[test]
fn surfaces_send_differences_and_keep_ids() {
    let dir = space(&[(
        "src/main.tsx",
        r##"
import { ui, layout, batch, bind } from "kubiq";
import { Column, Row, Text, Card, Button, Surface, Tabs, h } from "kubiq/a2ui";

let items = ["a", "b", "c"];
let show = true;
const inner = ui.a2ui("inner");
inner.render(<Text text="inside" />);
const s = ui.a2ui("list");
s.render(() => (
  <Column>
    {show && <Text text="header" />}
    <>
      {items.map((i) => <Card key={i}><Text text={i} /><Text text="second" /></Card>)}
    </>
    <Button onClick={() => {}}>Label</Button>
    <Tabs tabs={[{ title: "One", child: <Text text="tab one" /> }]} />
    <Surface surface={inner} height={100} />
    {h(Row, null, "via h", 7)}
  </Column>
));
s.on("reverse", () => { items = [...items].reverse(); });
s.on("drop", () => { items = items.filter((i) => i !== "b"); show = false; });
s.on("twice", () => { batch(() => { s.set("/a", 1); s.set("/b/c", [1]); }); s.set("/b/c/0", 2); });
s.on("raw", () => s.load({ components: [{ id: "root", component: "Text", text: "raw" }], dataModel: { x: 1 } }));
s.on("close", () => { inner.close(); s.close(); });
const other = ui.canvas("free");
other.node({ id: "n", title: "embedded", surface: inner });
"##,
    )]);
    let mut h = Harness::new(Policy::AllowAll);
    h.open(1, dir.path());
    let created = h.a2ui("list", "createSurface");
    h.ready(1);
    assert!(h.errors().is_empty(), "{}", h.dump());
    let ids: Vec<&str> = created["components"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap())
        .collect();
    for id in [
        "root",
        "root.0",
        "root.a",
        "root.a.box",
        "root.a.0",
        "root.b.1",
        "root.2",
        "root.2.0",
        "root.3",
        "root.3.tabs.0.child",
        "root.4",
        "root.5",
        "root.5.0",
        "root.5.1",
    ] {
        assert!(ids.contains(&id), "{id} not in {ids:?}");
    }
    let get = |id: &str| {
        created["components"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == id)
            .unwrap()
            .clone()
    };
    assert_eq!(get("root.a")["child"], "root.a.box");
    assert_eq!(get("root.2")["child"], "root.2.0");
    assert_eq!(get("root.2.0")["text"], "Label");
    assert_eq!(get("root.3")["tabs"][0]["child"], "root.3.tabs.0.child");
    assert_eq!(get("root.4")["surface"], "inner");
    assert_eq!(get("root.5.1")["text"], "7");
    assert_eq!(
        created["catalogId"],
        "https://kubiq.app/a2ui/v1_0/catalog.json"
    );

    // No layout was set: the top surfaces are the centre, and the embedded one is not a panel.
    let Event::Layout { layout, .. } = h
        .seen
        .iter()
        .find(|e| matches!(e, Event::Layout { .. }))
        .unwrap()
        .clone()
    else {
        unreachable!()
    };
    let panels: Vec<String> = layout
        .centre
        .unwrap()
        .panels
        .into_iter()
        .map(|p| p.id)
        .collect();
    assert_eq!(panels, vec!["list", "free"]);

    let act = |h: &Harness, name: &str| {
        h.send(Request::Action {
            instance: 1,
            surface: "list".into(),
            component: "root".into(),
            name: name.into(),
            context: json!({}),
        })
    };
    // A reorder of keyed items changes the parent only.
    act(&h, "reverse");
    let update = h.a2ui("list", "updateComponents");
    assert_eq!(update["components"].as_array().unwrap().len(), 1);
    assert_eq!(
        update["components"][0]["children"],
        json!([
            "root.0", "root.c", "root.b", "root.a", "root.2", "root.3", "root.4", "root.5"
        ])
    );
    // A removal names the ids that went.
    act(&h, "drop");
    let update = h.a2ui("list", "updateComponents");
    let mut removed: Vec<&str> = update["removed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    removed.sort();
    assert_eq!(
        removed,
        vec!["root.0", "root.b", "root.b.0", "root.b.1", "root.b.box"]
    );
    assert_eq!(update["components"].as_array().unwrap().len(), 1);

    act(&h, "twice");
    assert_eq!(
        h.a2ui("list", "updateDataModel"),
        json!({"surfaceId": "list", "path": "/a", "value": 1})
    );
    assert_eq!(h.a2ui("list", "updateDataModel")["path"], "/b/c");
    assert_eq!(
        h.a2ui("list", "updateDataModel"),
        json!({"surfaceId": "list", "path": "/b/c/0", "value": 2})
    );
    assert_eq!(h.eval(1, "s.model"), "{ a: 1, b: { c: [2] } }");

    act(&h, "raw");
    h.a2ui("list", "deleteSurface");
    let created = h.a2ui("list", "createSurface");
    assert_eq!(created["components"][0]["text"], "raw");
    assert_eq!(created["surfaceId"], "list");

    act(&h, "close");
    h.wait(|e| matches!(e, Event::SurfaceClosed { surface, .. } if surface == "list"));
    assert!(
        h.seen
            .iter()
            .any(|e| matches!(e, Event::SurfaceClosed { surface, .. } if surface == "inner"))
    );
}

#[test]
fn layout_dialogs_theme_and_pages() {
    let dir = space(&[
        ("web/index.html", "<h1>page</h1>"),
        (
            "src/main.ts",
            r##"
import { ui, layout, space } from "kubiq";
const a = ui.a2ui("a");
const b = ui.a2ui("b");
layout.set({ left: { size: 240, panels: [{ id: "pa", title: "A", surface: a, closable: true }, { id: "pb", surface: b }], active: "pa" } });
layout.on("close", (p) => console.log("closed", p));
layout.on("activate", (p) => console.log("activated", p));
ui.onTheme(() => console.log("theme", ui.theme.dark, ui.theme.tokens.accent));
space.onClose(() => console.log("closing"));

const page = ui.html("page", "web/index.html", { data: { n: 1 } });
page.on("hello", (d) => { console.log("page says", d.who); page.emit("welcome", { to: d.who }); });
page.expose("add", (x: number, y: number) => x + y);
page.expose("fail", async () => { throw new Error("no"); });
try { ui.html("bad", "../outside.html"); } catch (e: any) { console.log("bad page:", e.message); }
try { ui.html("gone", "web/none.html"); } catch (e: any) { console.log("no page:", e.message); }

(async () => {
  console.log("confirm", await ui.confirm({ title: "Sure?", danger: true }));
  console.log("prompt", await ui.prompt("Name?"));
  layout.open("centre", { id: "pc", title: "Page", surface: page });
  layout.update("pb", { badge: "3" });
})();
"##,
        ),
    ]);
    let mut h = Harness::new(Policy::AllowAll);
    h.open(1, dir.path());
    let Event::Dialog { dialog, spec, .. } = h.wait(|e| matches!(e, Event::Dialog { .. })) else {
        unreachable!()
    };
    assert_eq!(
        spec,
        Dialog::Confirm {
            title: "Sure?".into(),
            text: String::new(),
            ok: None,
            danger: true
        }
    );
    h.send(Request::Answer {
        instance: 1,
        dialog,
        value: Some(json!(true)),
    });
    h.line("confirm true");
    let Event::Dialog { dialog, .. } = h.wait(|e| matches!(e, Event::Dialog { .. })) else {
        unreachable!()
    };
    h.send(Request::Answer {
        instance: 1,
        dialog,
        value: None,
    });
    h.line("prompt null");
    let Event::Layout { layout, .. } =
        h.wait(|e| matches!(e, Event::Layout { layout, .. } if layout.centre.is_some()))
    else {
        unreachable!()
    };
    let left = layout.left.unwrap();
    assert_eq!(
        (left.size, left.active.as_deref(), left.panels.len()),
        (Some(240.), Some("pa"), 2)
    );
    assert_eq!(left.panels[1].badge.as_deref(), Some("3"));
    assert_eq!(layout.centre.unwrap().panels[0].surface, "page");
    assert!(h.seen.iter().any(|e| matches!(e, Event::Html { surface, url, .. } if surface == "page" && url.ends_with("/page/web/index.html"))));
    assert!(
        h.seen.iter().any(
            |e| matches!(e, Event::Console { line, .. } if line.text.starts_with("bad page:"))
        )
    );
    assert!(h.seen.iter().any(|e| matches!(e, Event::Console { line, .. } if line.text.starts_with("no page: The page `web/none.html` is not in the space"))));

    h.send(Request::Layout {
        instance: 1,
        change: LayoutChange::Activate { panel: "pb".into() },
    });
    h.line("activated pb");
    h.send(Request::Layout {
        instance: 1,
        change: LayoutChange::Close { panel: "pa".into() },
    });
    h.line("closed pa");
    assert_eq!(h.eval(1, "1 + 1"), "2");

    h.send(Request::Theme {
        dark: true,
        tokens: [("accent".to_string(), "#112233".to_string())].into(),
    });
    h.line("theme true #112233");

    // The page talks through the seam, and the answers go back through it.
    h.html.from_page(HtmlMessage::Emit {
        instance: 1,
        surface: "page".into(),
        name: "hello".into(),
        data: json!({"who": "page"}),
    });
    h.line("page says page");
    h.html.from_page(HtmlMessage::Call {
        instance: 1,
        surface: "page".into(),
        call: 7,
        name: "add".into(),
        args: vec![json!(2), json!(3)],
    });
    h.html.from_page(HtmlMessage::Call {
        instance: 1,
        surface: "page".into(),
        call: 8,
        name: "fail".into(),
        args: vec![],
    });
    h.html.from_page(HtmlMessage::Call {
        instance: 1,
        surface: "page".into(),
        call: 9,
        name: "nothing".into(),
        args: vec![],
    });
    h.line("Error: no");
    // The answers leave on the page side, so no event marks the last one. Poll with a deadline.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while h
        .html
        .sent
        .lock()
        .unwrap()
        .iter()
        .filter(|s| matches!(s, Sent::Answer { .. }))
        .count()
        < 3
    {
        assert!(
            std::time::Instant::now() < deadline,
            "the page calls got no answer"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    h.send(Request::Close { instance: 1 });
    h.wait(|e| matches!(e, Event::Closed { .. }));
    assert!(
        h.seen
            .iter()
            .any(|e| matches!(e, Event::Console { line, .. } if line.text == "closing"))
    );
    let sent = h.html.sent.lock().unwrap().clone();
    assert!(
        matches!(&sent[0], Sent::Open { page, data, .. } if page == "web/index.html" && data["n"] == 1)
    );
    assert!(sent.contains(&Sent::Emit {
        instance: 1,
        surface: "page".into(),
        name: "welcome".into(),
        data: json!({"to": "page"})
    }));
    assert!(sent.contains(&Sent::Answer {
        instance: 1,
        surface: "page".into(),
        call: 7,
        result: Ok(json!(5))
    }));
    assert!(sent.contains(&Sent::Answer {
        instance: 1,
        surface: "page".into(),
        call: 8,
        result: Err("Error: no".into())
    }));
    assert!(sent.iter().any(|s| matches!(s, Sent::Answer { call: 9, result: Err(e), .. } if e.contains("no exposed function"))));
    assert!(matches!(sent.last(), Some(Sent::Close { .. })));
}

#[test]
fn bundled_npm_libraries_load() {
    // `vendor/` of this fixture is what `_tools/vendor-lib.mjs` wrote for dagre and d3-shape.
    let mut h = Harness::new(Policy::AllowAll);
    h.run(1, &fixture("libs"));
    assert!(h.errors().is_empty(), "{:?}", h.errors());
    assert!(h.seen.iter().any(|e| matches!(e, Event::Console { line, .. } if line.text == "dagre a:50,65 b:200,110 c:200,20")), "{}", h.dump());
    assert!(h.seen.iter().any(|e| matches!(e, Event::Console { line, .. } if line.text.starts_with("d3 M0,0L1.667,3.333C"))));
}

/// What the types of the components promise and the renderer reads in another way.
#[test]
fn a_component_sends_what_the_renderer_reads() {
    let dir = space(&[(
        "src/main.tsx",
        r#"
import { ui, bind } from "kubiq";
import { Column, Text, Slider, Stat, TextField, Row } from "kubiq/a2ui";
const s = ui.a2ui("s", { name: "ab", level: 5 });
const n = 3;
s.render(
  <Column>
    <Text id="words">{n} files{null} of {"x"}</Text>
    <Text id="bound">{bind("/name")}</Text>
    <Text id="given" text="a">b</Text>
    <Slider id="slide" value={bind("/level")} min={20} max={100} step={5} onChange={(e) => console.log("slide", e.context.value)} />
    <Stat id="of" label="L" value={8} unit="of 11" />
    <Stat id="percent" label="L" value={8} unit="%" />
    <TextField id="field" value={bind("/name")} onChange="named" />
    <Row id="row" wrap gap={2} />
  </Column>,
);
s.on("named", (e) => console.log("named", e.component, e.context.value));
"#,
    )]);
    let mut h = Harness::new(Policy::AllowAll);
    h.open(1, dir.path());
    let created = h.a2ui("s", "createSurface");
    let of = |id: &str| {
        let all = created["components"].as_array().unwrap();
        let mut c = all.iter().find(|c| c["id"] == id).unwrap().clone();
        let map = c.as_object_mut().unwrap();
        map.remove("id");
        map.remove("component");
        c
    };
    assert_eq!(of("words"), json!({"text": "3 files of x"}));
    assert_eq!(of("bound"), json!({"text": {"path": "/name"}}));
    assert_eq!(of("given"), json!({"text": "a"}));
    assert_eq!(
        of("slide"),
        json!({"value": {"path": "/level"}, "min": 20, "max": 100, "steps": 16})
    );
    assert_eq!(of("of"), json!({"label": "L", "value": 8, "unit": "of 11"}));
    assert_eq!(
        of("percent"),
        json!({"label": "L", "value": 8, "unit": "%"})
    );
    assert_eq!(of("field"), json!({"value": {"path": "/name"}}));
    h.ready(1);
    for (pointer, value) in [("/level", json!(40)), ("/name", json!("abc"))] {
        h.send(Request::Input {
            instance: 1,
            surface: "s".into(),
            pointer: pointer.into(),
            value,
        });
    }
    h.line("slide 40");
    h.line("named field abc");
}
