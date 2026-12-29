//! `ui.nsh`: the host compiles the view of a surface, and the view and the program exchange messages.
//! The feature `nsh` has the compiler. `crates/kubiq/tests/spaces_nsh.rs` draws a view.

mod common;

use common::*;
use kubiq_spaces::host::Policy;
use kubiq_spaces::nsh::NEEDS;
use kubiq_spaces::proto::Event;

const NSH: &str = "[ui]\nnsh = true\n";

fn toml(rest: &str) -> String {
    manifest(rest).replace("api = \"0.1\"", "api = \"0.7\"")
}

const OPEN: &str = r#"
import { ui } from "kubiq";
try {
  const s = ui.nsh("main", "ui/App.tsx", { data: { a: 1 } });
  s.on("hi", (d) => { console.log("heard", d.n); s.emit("back", d.n + 1); });
  s.expose("add", (a: number, b: number) => a + b);
  s.expose("fail", () => { throw new Error("no luck"); });
  console.log("open", s.kind, ui.nsh("main", "ui/App.tsx") === s);
} catch (e: any) { console.log("failed", e.name, e.permission ?? "-", e.message); }
"#;

const VIEW: &str = r#"
import { mount, View, Text } from "nsh";
import { Button } from "nsh/base";
import { space } from "kubiq/nsh";
import { word } from "./lib/word";
import table from "./table.json";
function App() {
  return <View><Text>{word} {table.n}</Text><Button onPress={() => space.emit("hi", { n: 1 })}><Text>Go</Text></Button></View>;
}
mount(App);
"#;

fn view(toml: &str, app: &str) -> tempfile::TempDir {
    space(&[
        ("space.toml", toml),
        ("src/main.ts", OPEN),
        ("ui/App.tsx", app),
        ("ui/lib/word.ts", "export const word: string = \"Count\";"),
        ("ui/table.json", "{ \"n\": 3 }"),
    ])
}

#[test]
fn a_view_needs_its_key_its_api_and_the_permission() {
    let mut h = Harness::new(Policy::AllowAll);
    let dir = view(&toml(""), VIEW);
    h.open(1, dir.path());
    let line = h.line("failed").text;
    assert!(line.contains("`nsh = true` under `[ui]`"), "{line}");

    let dir = view(&toml(NSH).replace("0.7", "0.6"), VIEW);
    h.open(2, dir.path());
    let why = h.crashed(2);
    assert!(why.contains("ui.nsh needs API 0.7"), "{why}");

    let dir = view(&fast(&toml(NSH)).replace("0.7", "0.6"), VIEW);
    h.open(3, dir.path());
    let why = h.crashed(3);
    assert!(why.contains("space.requires needs API 0.7"), "{why}");

    let mut h = Harness::with(Policy::DenyAll, |o| o.needs = false);
    let dir = view(&toml(NSH), VIEW);
    h.open(1, dir.path());
    let line = h.line("failed").text;
    assert!(line.contains("PermissionError ui:nsh"), "{line}");
}

fn fast(toml: &str) -> String {
    toml.replace("[space]\n", "[space]\nrequires = [\"gpui-fast\"]\n")
}

#[cfg(not(feature = "nsh"))]
#[test]
fn a_build_without_nsh_does_not_load_the_space() {
    let mut h = Harness::new(Policy::AllowAll);
    for (id, toml) in [(1, toml(NSH)), (2, fast(&toml(""))), (3, fast(&toml(NSH)))] {
        let dir = view(&toml, VIEW);
        h.open(id, dir.path());
        let why = h.crashed(id);
        assert!(why.contains("requires"), "{why}");
        let ran =
            |e: &Event| matches!(e, Event::Console { line, .. } if line.text.contains("open"));
        assert!(!h.seen.iter().any(ran), "code of the space ran");
    }
    // A test of the space draws nothing, so it runs, and the call says what is missing.
    let mut h = Harness::with(Policy::AllowAll, |o| o.needs = false);
    let dir = view(&toml(NSH), VIEW);
    h.open(1, dir.path());
    let line = h.line("failed").text;
    assert!(line.contains(NEEDS), "{line}");
}

#[cfg(feature = "nsh")]
mod built {
    use super::*;
    use kubiq_spaces::nsh::{BRIDGE, KIT, Look, Said, Told};
    use kubiq_spaces::proto::Request;
    use serde_json::json;

    fn say(h: &Harness, said: Said) {
        h.send(Request::Nsh {
            instance: 1,
            surface: "main".into(),
            said,
        });
    }

    fn told(h: &mut Harness) -> Told {
        match h.wait(|e| matches!(e, Event::NshTold { .. })) {
            Event::NshTold { told, .. } => told,
            _ => unreachable!(),
        }
    }

    #[test]
    fn the_kit_comes_with_a_view_of_api_0_8() {
        let app = VIEW.replace(
            "import { Button } from \"nsh/base\";",
            "import { Button } from \"kubiq/nsh/kit\";",
        );
        let mut h = Harness::new(Policy::AllowAll);
        let dir = view(&toml(NSH).replace("0.7", "0.8"), &app);
        h.open(1, dir.path());
        let Event::Nsh { modules, look, .. } = h.wait(|e| matches!(e, Event::Nsh { .. })) else {
            unreachable!()
        };
        assert!(modules.iter().any(|m| m.name == KIT));
        assert_eq!(look, Look::Kubiq);

        let dir = view(&toml(NSH), VIEW);
        let main =
            |look: &str| OPEN.replace("{ data: { a: 1 } }", &format!("{{ look: \"{look}\" }}"));
        std::fs::write(dir.path().join("src/main.ts"), main("standard")).unwrap();
        h.open(3, dir.path());
        h.wait(|e| {
            matches!(
                e,
                Event::Nsh {
                    instance: 3,
                    look: Look::Standard,
                    ..
                }
            )
        });
        std::fs::write(dir.path().join("src/main.ts"), main("round")).unwrap();
        h.open(4, dir.path());
        let line = h.line("failed").text;
        assert!(line.contains("look is \"kubiq\" or \"standard\""), "{line}");

        let dir = view(&toml(NSH), &app);
        h.open(2, dir.path());
        let line = h.line("needs API 0.8").text;
        assert!(line.contains("failed"), "{line}");
    }

    #[test]
    fn the_view_comes_compiled_and_talks_to_the_program() {
        let _ = NEEDS;
        let mut h = Harness::new(Policy::AllowAll);
        let dir = view(&toml(NSH), VIEW);
        h.open(1, dir.path());
        let Event::Nsh { modules, data, .. } = h.wait(|e| matches!(e, Event::Nsh { .. })) else {
            unreachable!()
        };
        assert_eq!(data, json!({"a": 1}));
        let mut names: Vec<_> = modules.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names[0], "ui/App.tsx");
        names.sort();
        assert_eq!(names, ["ui/App.tsx", "ui/lib/word.ts", "ui/table.json"]);
        // Each import names a module of the list, and the rest is as the author wrote it.
        let app = &modules[0].code;
        for text in [
            "\"ui/lib/word.ts\"",
            "\"ui/table.json\"",
            BRIDGE,
            "nsh/base",
        ] {
            assert!(app.contains(text), "{text}: {app}");
        }
        assert!(!app.contains("./"), "{app}");
        h.line("open nsh true");

        let (name, data) = ("hi".to_string(), json!({"n": 4}));
        say(&h, Said::Emit { name, data });
        h.line("heard 4");
        let (name, data) = ("back".to_string(), json!(5));
        assert_eq!(told(&mut h), Told::Emit { name, data });

        let args = vec![json!(2), json!(3)];
        let name = "add".to_string();
        say(
            &h,
            Said::Call {
                call: 7,
                name,
                args,
            },
        );
        let data = json!(5);
        assert_eq!(
            told(&mut h),
            Told::Answer {
                call: 7,
                ok: true,
                data
            }
        );
        for (call, name, why) in [(8, "fail", "no luck"), (9, "none", "no exposed function")] {
            let (name, args) = (name.to_string(), Vec::new());
            say(&h, Said::Call { call, name, args });
            let Told::Answer {
                call: got,
                ok,
                data,
            } = told(&mut h)
            else {
                panic!("no answer")
            };
            assert_eq!((got, ok), (call, false));
            assert!(data.to_string().contains(why), "{data}");
        }
    }

    /// Each of these fails at `ui.nsh`, with the file and the reason.
    #[test]
    fn a_view_with_a_wrong_import_does_not_open() {
        let mut h = Harness::new(Policy::AllowAll);
        // A space that runs reads its folder, so each one stays until the end.
        let mut dirs = Vec::new();
        for (id, (app, why)) in [
            (
                "import { fs } from \"kubiq\"; fs;",
                "Cannot import `kubiq` in a view",
            ),
            ("import \"./gone\";", "gone"),
            ("import \"../../../etc/passwd\";", "passwd"),
            ("import \"/etc/passwd\";", "passwd"),
            ("import \"https://a.com/x.js\";", "https://a.com/x.js"),
            ("await import(\"./lib/word\");", "import()"),
            ("const a = <View;", "App.tsx"),
        ]
        .into_iter()
        .enumerate()
        {
            let dir = view(&toml(NSH), app);
            h.open(id as u64, dir.path());
            let line = h.line("failed").text;
            assert!(line.contains(why), "{app}: {line}");
            dirs.push(dir);
        }
    }

    /// The compiler can overflow its stack. That ends the process of this space, and nothing else.
    #[test]
    fn a_view_that_nests_too_deeply_ends_its_own_space_only() {
        let deep = 200_000;
        let app = format!("const a = {}1{};", "(".repeat(deep), ")".repeat(deep));
        let mut h = Harness::new(Policy::AllowAll);
        let dir = view(&toml(NSH), &app);
        h.open(1, dir.path());
        h.crashed(1);
        let dir = view(&toml(NSH), VIEW);
        h.open(2, dir.path());
        h.line("open nsh true");
    }

    #[test]
    fn a_call_that_no_program_takes_has_an_answer() {
        let mut h = Harness::new(Policy::AllowAll);
        let dir = view(&toml(NSH), "const a = (");
        std::fs::write(dir.path().join("src/main.ts"), "for (;;) {}").unwrap();
        h.open(1, dir.path());
        h.crashed(1);
        let (name, args) = ("add".to_string(), Vec::new());
        let call = 7;
        say(&h, Said::Call { call, name, args });
        let Told::Answer { call, ok, .. } = told(&mut h) else {
            panic!("no answer")
        };
        assert_eq!((call, ok), (7, false));
    }

    #[test]
    fn a_view_that_is_too_large_does_not_open() {
        let big = format!("export default \"{}\";", "x".repeat(5 << 20));
        let mut h = Harness::new(Policy::AllowAll);
        let dir = view(&toml(NSH), &big);
        h.open(1, dir.path());
        let line = h.line("failed").text;
        assert!(line.contains("too large") || line.contains("MiB"), "{line}");
    }
}
