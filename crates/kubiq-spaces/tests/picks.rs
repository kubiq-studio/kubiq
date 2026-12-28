//! The picker: what the user selects for a space, and what a space, a page and a forged message
//! cannot get out of it.

mod common;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use common::{Harness, space, write};
use kubiq_spaces::host::{HostOptions, Policy};
use kubiq_spaces::html::HtmlMessage;
use kubiq_spaces::proto::{
    Chosen, Event, FileSelect, PickAsk, PickWhat, Quoted, Request, Setup, Verb,
};
use kubiq_spaces::services::Services;
use kubiq_spaces::workbench::Fake;
use serde_json::json;

fn toml(rest: &str) -> String {
    common::manifest(rest).replace("api = \"0.1\"", "api = \"0.5\"")
}

/// A space that leaves its powers in the global object, for `eval`.
fn bare(permissions: &str) -> tempfile::TempDir {
    space(&[
        ("space.toml", &toml(permissions)),
        (
            "src/main.ts",
            r##"
import * as k from "kubiq";
const g = globalThis as any;
g.k = k;
// Say what a promise came to, so that a test can wait for it.
g.say = (name: string, p: Promise<any>) => {
  p.then((v) => { g.got = v; console.log(name, "gave", JSON.stringify(v)); },
         (e) => console.log(name, "threw", e.code, e.permission ?? "-", e.message));
};
"##,
        ),
    ])
}

fn kubiq() -> Fake {
    Fake::parse(
        &json!({
            "current": "p1",
            "projects": [{"id": "p1", "name": "One", "healthy": true, "openPanes": 0}, {"id": "p2", "name": "Two", "healthy": true, "openPanes": 0}, {"id": "p3", "name": "Three", "healthy": true, "openPanes": 0}],
            "work": {
                "p1": {"tasks": [], "agents": [{"id": "a1", "name": "Ada", "activity": "needs-you", "harness": "h"}]},
                "p2": {"tasks": [], "agents": [{"id": "a2", "name": "Bob", "activity": "needs-you", "harness": "h"}]},
            },
            "connections": {"list": [
                {"id": "c1", "provider": "github", "label": "Work", "account": "me"},
                {"id": "c2", "provider": "github", "label": "Home", "account": "me"},
                {"id": "c3", "provider": "gitlab", "label": "Other", "account": "me"},
            ], "answers": {"GET /user": {"headers": {"Set-Cookie": "s=1", "ETag": "e"}, "body": {"login": "me"}}}},
        })
        .to_string(),
    )
    .unwrap()
}

fn with_kubiq(options: &mut HostOptions) {
    let fake = Arc::new(kubiq());
    options.services = Services::fake(&fake);
    options.workbench = Some(fake);
}

fn harness(policy: Policy) -> Harness {
    Harness::with(policy, with_kubiq)
}

fn run(h: &Harness, instance: u64, source: &str) {
    h.send(Request::Eval {
        instance,
        source: source.into(),
        ask: None,
    });
}

#[track_caller]
fn asked(h: &mut Harness) -> (u64, PickAsk) {
    match h.wait(|e| matches!(e, Event::Pick { .. })) {
        Event::Pick { pick, ask, .. } => (pick, *ask),
        _ => unreachable!(),
    }
}

fn give(h: &Harness, instance: u64, pick: u64, chosen: &[&str]) {
    answer(h, instance, pick, chosen, false);
}

/// `remember` is the tick "Remember for this space".
fn answer(h: &Harness, instance: u64, pick: u64, chosen: &[&str], remember: bool) {
    h.send(Request::Picked {
        instance,
        pick,
        chosen: Chosen(chosen.iter().map(|s| s.to_string()).collect()),
        remember,
        setup: None,
    });
}

fn text(path: &Path) -> &str {
    path.to_str().unwrap()
}

const GITHUB: &str = "[[permissions.connections]]\nprovider = \"github\"\n";
const PICK: &str = "[permissions.pick]\n";

#[test]
fn a_connection_is_selected_kept_and_removed() {
    let mut h = harness(Policy::AllowAll);
    let dir = bare(GITHUB);
    h.run(1, dir.path());
    run(&h, 1, "say('list', k.connections.list())");
    h.line("list gave []");
    run(&h, 1, "say('fetch', k.connections.fetch('c1', '/user'))");
    h.line("fetch threw not-granted connections");

    run(
        &h,
        1,
        "say('pick', k.connections.pick({provider: 'github', reason: 'For\\nthe \u{202e}list'}))",
    );
    let (pick, ask) = asked(&mut h);
    let ids: Vec<&str> = ask.candidates.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(ids, ["c1", "c2"], "another provider is not in the list");
    assert_eq!(ask.reason.as_deref(), Some("For the list"));
    answer(&h, 1, pick, &["c2"], true);
    let line = h.line("pick gave");
    assert!(line.text.contains("\"label\":\"Home\""), "{}", line.text);
    run(&h, 1, "say('list', k.connections.list())");
    let line = h.line("list gave");
    assert!(line.text.contains("c2") && !line.text.contains("c1"));
    // The answer comes out of the scene, and a test that has none hears which one.
    run(
        &h,
        1,
        "say('fetch', k.connections.fetch('c2', '/user').then((r) => [r.status, r.json().login, r.headers]))",
    );
    h.line("fetch gave [200,\"me\",{\"etag\":\"e\"}]");
    run(&h, 1, "say('none', k.connections.fetch('c2', '/other'))");
    h.line("no answer for `GET /other`");
    run(
        &h,
        1,
        "say('post', k.connections.fetch('c2', '/user', {method: 'POST'}))",
    );
    h.line("post threw not-granted connections");
    run(
        &h,
        1,
        "say('climb', k.connections.fetch('c2', '/a/%2e%2e/b'))",
    );
    h.line("climb threw failed");
    run(
        &h,
        1,
        "say('head', k.connections.fetch('c2', '/a', {headers: {'PRIVATE-TOKEN': 'x'}}))",
    );
    h.line("head threw failed");
    // A header is one header, and none of those that the host sets.
    for header in [
        "'authorization': 'x'",
        "'Sudo': 'root'",
        "'X-HTTP-Method-Override': 'DELETE'",
        "'X-Forwarded-Host': 'evil.example'",
        "'Accept-Encoding': 'gzip'",
        "'Accept': 'a\\r\\nAuthorization: x'",
        "'Accept': 'a\\nb'",
        "'X\\r\\nAuthorization': 'x'",
        "'Authorization ': 'x'",
        "'Authorization:': 'x'",
        "'': 'x'",
    ] {
        run(
            &h,
            1,
            &format!("say('head', k.connections.fetch('c2', '/user', {{headers: {{{header}}}}}))"),
        );
        let line = h.line("head ");
        assert!(
            line.text.contains("threw failed") && line.text.contains("the header"),
            "{header}: {}",
            line.text
        );
    }

    // It is there for the next run of the same code, and the card has it with a way to take it back.
    h.close(1);
    h.run(2, dir.path());
    run(&h, 2, "say('list', k.connections.list())");
    assert!(h.line("list gave").text.contains("c2"));
    h.send(Request::Permissions {
        instance: 2,
        open: true,
    });
    let Event::Consent { held, .. } = h.wait(|e| matches!(e, Event::Consent { .. })) else {
        unreachable!()
    };
    assert_eq!(held.len(), 1);
    assert_eq!(
        (held[0].kind.as_str(), held[0].label.as_str()),
        ("Connection", "Home")
    );
    h.send(Request::Unpick {
        instance: 2,
        key: held[0].key.clone(),
    });
    h.send(Request::Permissions {
        instance: 2,
        open: false,
    });
    run(&h, 2, "say('list', k.connections.list())");
    h.line("list gave []");

    // Other code with the same id gets nothing of it.
    run(
        &h,
        2,
        "say('pick', k.connections.pick({provider: 'github'}))",
    );
    let (pick, _) = asked(&mut h);
    give(&h, 2, pick, &["c1"]);
    h.line("pick gave");
    let other = bare(GITHUB);
    h.run(3, other.path());
    run(&h, 3, "say('list', k.connections.list())");
    h.line("list gave []");
}

/// The answer counts for the ask that it was given to. A stronger one starts with nothing.
#[test]
fn a_selection_does_not_survive_a_changed_ask() {
    let mut h = harness(Policy::AllowAll);
    let dir = bare(GITHUB);
    h.run(1, dir.path());
    run(
        &h,
        1,
        "say('pick', k.connections.pick({provider: 'github'}))",
    );
    let (pick, _) = asked(&mut h);
    answer(&h, 1, pick, &["c1"], true);
    h.line("pick gave");
    h.close(1);
    let stronger = format!("{GITHUB}access = \"write\"\n");
    write(dir.path(), &[("space.toml", &toml(&stronger))]);
    h.run(2, dir.path());
    run(&h, 2, "say('list', k.connections.list())");
    h.line("list gave []");
    run(&h, 2, "say('fetch', k.connections.fetch('c1', '/user'))");
    h.line("fetch threw not-granted connections");
}

#[test]
fn an_answer_that_was_not_offered_opens_nothing() {
    let mut h = harness(Policy::AllowAll);
    let dir = bare(GITHUB);
    h.run(1, dir.path());
    // An answer with no question.
    give(&h, 1, 7, &["c1"]);
    for wrong in [&["c3"][..], &["nope"], &["c1", "c2"], &[""]] {
        run(
            &h,
            1,
            "say('pick', k.connections.pick({provider: 'github'}))",
        );
        let (pick, _) = asked(&mut h);
        // Another number does nothing, and the dialog stays open.
        give(&h, 1, pick + 1, &["c1"]);
        give(&h, 1, pick, wrong);
        h.line("pick threw failed");
        // The number was used.
        give(&h, 1, pick, &["c1"]);
        run(&h, 1, "say('list', k.connections.list())");
        h.line("list gave []");
    }
    run(
        &h,
        1,
        "say('pick', k.connections.pick({provider: 'github'}))",
    );
    let (pick, _) = asked(&mut h);
    give(&h, 1, pick, &[]);
    h.line("pick gave null");
}

/// `Request::Answer` is what a dialog of the script takes, and an agent can send more of those.
#[test]
fn the_answer_of_a_dialog_is_no_answer_of_the_picker() {
    let mut h = harness(Policy::AllowAll);
    let dir = bare(GITHUB);
    h.run(1, dir.path());
    run(
        &h,
        1,
        "say('pick', k.connections.pick({provider: 'github'}))",
    );
    let (pick, _) = asked(&mut h);
    h.send(Request::Answer {
        instance: 1,
        dialog: pick,
        value: Some(json!({"id": "c1"})),
    });
    run(
        &h,
        1,
        "say('second', k.connections.pick({provider: 'github'}))",
    );
    let line = h.line("second threw failed");
    assert!(
        line.text.contains("another dialog of Kubiq is open"),
        "{}",
        line.text
    );
    give(&h, 1, pick, &["c1"]);
    h.line("pick gave {");
    assert_eq!(
        h.seen
            .iter()
            .filter(|e| matches!(e, Event::Pick { .. }))
            .count(),
        1
    );
}

#[test]
fn a_denied_or_missing_row_opens_no_dialog() {
    let mut h = harness(Policy::DenyAll);
    let all = format!(
        "{GITHUB}{PICK}[permissions.http]\nhosts = [\"example.com\"]\n[permissions.kubiq]\nprojects = \"current\"\nagents = \"message\"\n[[permissions.secrets]]\nname = \"key\"\nhosts = [\"example.com\"]\n"
    );
    let dir = bare(&all);
    let none = bare("");
    h.run(1, dir.path());
    h.run(2, none.path());
    for (instance, code) in [(1, "denied"), (2, "not-granted")] {
        for (call, permission) in [
            ("k.connections.pick({provider: 'github'})", "connections"),
            ("k.projects.pick()", "kubiq"),
            ("k.agents.pick()", "kubiq"),
            ("k.fs.pick()", "pick"),
            ("k.secrets.ask('key')", "secrets"),
        ] {
            run(&h, instance, &format!("say('it', {call})"));
            let line = h.line("it threw");
            let want = format!("it threw {code} {permission} ");
            assert!(line.text.starts_with(&want), "{call}: {}", line.text);
        }
    }
    assert!(!h.seen.iter().any(|e| matches!(e, Event::Pick { .. })));
}

#[test]
fn a_selected_project_is_seen_beside_the_current_one() {
    let mut h = harness(Policy::AllowAll);
    let dir = bare("[permissions.kubiq]\nprojects = \"current\"\nagents = \"message\"\n");
    h.run(1, dir.path());
    run(&h, 1, "say('two', k.agents.list('p2'))");
    h.line("two threw");
    run(&h, 1, "say('pick', k.agents.pick())");
    let (pick, ask) = asked(&mut h);
    let ids: Vec<&str> = ask.candidates.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(
        ids,
        ["a1"],
        "only the agents of a project that the space sees"
    );
    give(&h, 1, pick, &["a2"]);
    h.line("pick threw failed");

    run(&h, 1, "say('pick', k.projects.pick())");
    let (pick, _) = asked(&mut h);
    give(&h, 1, pick, &["p2"]);
    h.line("pick gave");
    run(
        &h,
        1,
        "say('all', k.projects.list().then((l) => l.map((p) => p.id)))",
    );
    h.line("all gave [\"p1\",\"p2\"]");
    run(
        &h,
        1,
        "say('two', k.agents.list('p2').then((l) => l.length))",
    );
    h.line("two gave 1");
    run(&h, 1, "say('three', k.agents.list('p3'))");
    h.line("three threw not-granted kubiq");

    run(&h, 1, "say('send', k.agents.send('a2', 'hi'))");
    h.line("send threw not-granted agents");
    run(&h, 1, "say('pick', k.agents.pick())");
    let (pick, _) = asked(&mut h);
    give(&h, 1, pick, &["a2"]);
    h.line("pick gave");
    run(&h, 1, "say('send', k.agents.send('a2', 'hi'))");
    h.line("send gave");
    // It did not start this one.
    run(&h, 1, "say('stop', k.agents.stop('a2'))");
    h.line("stop threw not-granted agents");
}

/// Open a dialog for files and give `chosen`. Then `g.got` is the answer.
fn pick(h: &mut Harness, options: &str, chosen: &[&str]) -> PickAsk {
    run(h, 1, &format!("say('pick', k.fs.pick({options}))"));
    let (id, ask) = asked(h);
    give(h, 1, id, chosen);
    ask
}

#[test]
fn a_selected_file_opens_that_file_alone() {
    let mut h = harness(Policy::AllowAll);
    let dir = bare(PICK);
    let out = tempfile::tempdir().unwrap();
    write(out.path(), &[("a.txt", "one"), ("b.txt", "two")]);
    std::fs::write(out.path().join("c.bin"), [0u8, 255, 128, 7]).unwrap();
    h.run(1, dir.path());
    let ask = pick(
        &mut h,
        "{kind: 'files', extensions: ['.txt', 'a b', '../x']}",
        &[
            text(&out.path().join("a.txt")),
            text(&out.path().join("c.bin")),
        ],
    );
    let PickWhat::File {
        select, extensions, ..
    } = ask.what
    else {
        panic!()
    };
    assert_eq!(
        (select, extensions),
        (FileSelect::Files, vec!["txt".to_string()])
    );
    let line = h.line("pick gave");
    assert!(
        line.text
            .contains("\"path\":\"$picked/0/a.txt\",\"name\":\"a.txt\",\"size\":3,\"dir\":false")
            || (line.text.contains("$picked/0/a.txt") && line.text.contains("\"size\":3")),
        "{}",
        line.text
    );
    run(&h, 1, "say('read', k.fs.read(got[0].path))");
    h.line("read gave \"one\"");
    run(
        &h,
        1,
        "say('bytes', k.fs.readBytes('$picked/1/c.bin').then((b) => [b instanceof Uint8Array, ...b]))",
    );
    h.line("bytes gave [true,0,255,128,7]");
    for path in [
        "$picked/0/b.txt",
        "$picked/0",
        "$picked/0/a.txt/../b.txt",
        "$picked/0/../b.txt",
        "$picked/9/a.txt",
        "$picked/-1/a.txt",
        "$picked/0/a.txt/x",
        "$picked",
    ] {
        run(&h, 1, &format!("say('read', k.fs.read('{path}'))"));
        h.line("read threw");
    }
    run(
        &h,
        1,
        &format!(
            "say('read', k.fs.read({:?}))",
            text(&out.path().join("a.txt"))
        ),
    );
    h.line("read threw not-granted fs");
    // It was selected to read.
    run(&h, 1, "say('write', k.fs.write('$picked/0/a.txt', 'x'))");
    h.line("write threw not-granted pick");
    run(
        &h,
        1,
        "say('write', k.fs.writeBytes('$picked/0/a.txt', new Uint8Array([1])))",
    );
    h.line("write threw not-granted pick");
    assert_eq!(std::fs::read(out.path().join("a.txt")).unwrap(), b"one");
    // It holds after a reload, and not after a close.
    h.send(Request::Reload { instance: 1 });
    h.ready(1);
    run(&h, 1, "say('read', k.fs.read('$picked/0/a.txt'))");
    h.line("read gave \"one\"");
    h.close(1);
    h.run(1, dir.path());
    run(&h, 1, "say('read', k.fs.read('$picked/0/a.txt'))");
    h.line("read threw not-found");
    // The folder of the file is nowhere in what the space, the console or the interface got.
    let real = text(out.path()).to_string();
    let told = h.seen.iter().filter(|e| {
        let said = serde_json::to_string(e).unwrap();
        // One line is the source of the eval, which this test wrote with the path in it.
        said.contains(&real) && !said.contains("say(")
    });
    let told: Vec<_> = told.collect();
    assert_eq!(
        told.len(),
        1,
        "only the refusal of the path that the script wrote: {told:?}"
    );
}

#[test]
fn a_folder_and_a_save() {
    let mut h = harness(Policy::AllowAll);
    let dir = bare(PICK);
    let out = tempfile::tempdir().unwrap();
    write(
        out.path(),
        &[("d/a.txt", "one"), ("d/in/b.txt", "two"), ("secret", "no")],
    );
    h.run(1, dir.path());
    pick(&mut h, "{kind: 'folder'}", &[text(&out.path().join("d"))]);
    h.line("pick gave");
    run(
        &h,
        1,
        "say('list', k.fs.list(got[0].path).then((l) => l.map((e) => e.name).sort()))",
    );
    h.line("list gave [\"a.txt\",\"in\"]");
    run(&h, 1, "say('read', k.fs.read('$picked/0/d/in/b.txt'))");
    h.line("read gave \"two\"");
    run(&h, 1, "say('read', k.fs.read('$picked/0/d/../secret'))");
    h.line("read threw failed");
    run(&h, 1, "say('write', k.fs.write('$picked/0/d/new', 'x'))");
    h.line("write threw not-granted pick");
    assert!(!out.path().join("d/new").exists());

    let to = out.path().join("report.bin");
    pick(&mut h, "{kind: 'save', name: 'report.bin'}", &[text(&to)]);
    h.line("pick gave");
    run(
        &h,
        1,
        "say('write', k.fs.writeBytes(got[0].path, new Uint8Array([0, 200, 10])))",
    );
    h.line("write gave");
    assert_eq!(std::fs::read(&to).unwrap(), [0, 200, 10]);
    run(&h, 1, "say('write', k.fs.write('$picked/1/other', 'x'))");
    h.line("write threw not-found");
    assert_eq!(std::fs::read_dir(out.path()).unwrap().count(), 3);

    // The user selected the place, and the files of Kubiq in it stay as they are.
    let own = out.path().join("project/.kubiq");
    std::fs::create_dir_all(&own).unwrap();
    pick(&mut h, "{kind: 'save'}", &[text(&own.join("env"))]);
    h.line("pick gave");
    run(&h, 1, "say('write', k.fs.write(got[0].path, 'x'))");
    h.line("write threw not-granted fs");
    assert!(!own.join("env").exists());

    // A path that is not one that a dialog gives.
    for wrong in ["report.bin", "/no/such/folder/x", "/tmp/../etc/passwd"] {
        pick(&mut h, "{kind: 'save'}", &[wrong]);
        let line = h.line("pick threw failed");
        assert!(!line.text.contains(wrong), "{}", line.text);
    }
    let folder = out.path().join("d");
    pick(&mut h, "{}", &[text(&folder)]);
    h.line("is not a file");
    pick(&mut h, "{}", &[text(&to), text(&to)]);
    h.line("pick threw too-large");
}

#[test]
fn without_read_only_a_save_opens() {
    let mut h = harness(Policy::AllowAll);
    let dir = bare("[permissions.pick]\nread = false\n");
    let out = tempfile::tempdir().unwrap();
    write(out.path(), &[("a.txt", "one")]);
    h.run(1, dir.path());
    run(&h, 1, "say('pick', k.fs.pick())");
    h.line("pick threw not-granted pick");
    pick(&mut h, "{kind: 'save'}", &[text(&out.path().join("a.txt"))]);
    h.line("pick gave");
    run(&h, 1, "say('read', k.fs.read(got[0].path))");
    h.line("read threw not-granted pick");
    run(&h, 1, "say('write', k.fs.write(got[0].path, 'new'))");
    h.line("write gave");
}

#[cfg(unix)]
#[test]
fn a_link_does_not_leave_what_the_user_selected() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let mut h = harness(Policy::AllowAll);
    let dir = bare("[permissions.pick]\nwrite = true\n");
    let out = tempfile::tempdir().unwrap();
    write(
        out.path(),
        &[("d/a.txt", "one"), ("secret", "no"), ("sub/x", "no")],
    );
    symlink(out.path().join("secret"), out.path().join("d/link")).unwrap();
    symlink(out.path().join("sub"), out.path().join("d/sub")).unwrap();
    symlink(out.path().join("secret"), out.path().join("save")).unwrap();
    let mode = std::fs::Permissions::from_mode(0o600);
    std::fs::set_permissions(out.path().join("d/a.txt"), mode).unwrap();
    h.run(1, dir.path());
    pick(&mut h, "{kind: 'folder'}", &[text(&out.path().join("d"))]);
    h.line("pick gave");
    for call in [
        "k.fs.read('$picked/0/d/link')",
        "k.fs.readBytes('$picked/0/d/link')",
        "k.fs.read('$picked/0/d/sub/x')",
        "k.fs.list('$picked/0/d/sub')",
        "k.fs.write('$picked/0/d/link', 'x')",
        "k.fs.write('$picked/0/d/sub/x', 'x')",
        "k.fs.write('$picked/0/d/sub/new', 'x')",
    ] {
        run(&h, 1, &format!("say('it', {call})"));
        let line = h.line("it threw");
        assert!(!line.text.contains(text(out.path())), "{}", line.text);
    }
    assert_eq!(std::fs::read(out.path().join("secret")).unwrap(), b"no");
    assert_eq!(
        std::fs::read_dir(out.path().join("sub")).unwrap().count(),
        1
    );
    pick(&mut h, "{kind: 'save'}", &[text(&out.path().join("save"))]);
    h.line("is a link");
    // A write keeps the mode of the file.
    run(&h, 1, "say('it', k.fs.write('$picked/0/d/a.txt', 'two'))");
    h.line("it gave");
    let meta = std::fs::metadata(out.path().join("d/a.txt")).unwrap();
    assert_eq!(meta.permissions().mode() & 0o777, 0o600);

    // The file that the user selected becomes a link to another one.
    pick(&mut h, "{}", &[text(&out.path().join("d/a.txt"))]);
    h.line("pick gave");
    std::fs::remove_file(out.path().join("d/a.txt")).unwrap();
    symlink(out.path().join("secret"), out.path().join("d/a.txt")).unwrap();
    run(&h, 1, "say('it', k.fs.read('$picked/1/a.txt'))");
    h.line("it threw failed");
}

#[test]
fn the_dialog_of_a_runtime_that_is_gone_closes() {
    let mut h = harness(Policy::AllowAll);
    let dir = bare(GITHUB);
    h.run(1, dir.path());
    run(
        &h,
        1,
        "say('pick', k.connections.pick({provider: 'github'}))",
    );
    let (pick, _) = asked(&mut h);
    h.send(Request::Reload { instance: 1 });
    h.wait(|e| matches!(e, Event::PickOver { pick: over, .. } if *over == pick));
    h.ready(1);
    give(&h, 1, pick, &["c1"]);
    run(&h, 1, "say('list', k.connections.list())");
    h.line("list gave []");
}

/// A page has a bridge to the script of its space and to nothing else.
#[test]
fn a_page_opens_no_dialog() {
    let mut h = harness(Policy::AllowAll);
    let dir = space(&[
        ("space.toml", &toml(PICK)),
        (
            "src/main.ts",
            "import { ui } from 'kubiq';\nui.html('p', 'web/index.html');\nconsole.log('open');\n",
        ),
        ("web/index.html", "<p>x</p>"),
    ]);
    h.run(1, dir.path());
    let page = h.seen.iter().find_map(|e| match e {
        Event::Html { url, .. } => Some(url.clone()),
        _ => None,
    });
    assert!(page.is_some(), "{}", h.dump());
    for (call, name) in [(1, "fs.pick"), (2, "connections.pick"), (3, "secrets.ask")] {
        h.html.from_page(HtmlMessage::Call {
            instance: 1,
            surface: "p".into(),
            call,
            name: name.into(),
            args: vec![json!({})],
        });
    }
    let end = std::time::Instant::now() + Duration::from_millis(500);
    while let Ok(event) = h.client.rx.recv_deadline(end) {
        assert!(!matches!(event, Event::Pick { .. }));
    }
}

/// The words of a secret and a path are not in what a log writes.
#[test]
fn an_answer_does_not_show_itself() {
    let request = Request::Picked {
        instance: 1,
        pick: 2,
        chosen: Chosen(vec!["sk-very-secret".into()]),
        remember: false,
        setup: Some(Box::new(Setup {
            account: Some("very-secret-account".into()),
            ..Setup::default()
        })),
    };
    let shown = format!("{request:?}");
    assert!(!shown.contains("very-secret"), "{shown}");
    let what = PickWhat::Confirm {
        title: "Run a query".into(),
        body: Quoted("where key = 'very-secret'".into()),
        verb: Verb::Run,
    };
    let shown = format!("{what:?}");
    assert!(!shown.contains("very-secret"), "{shown}");
}

/// The value of a secret goes to the host and nowhere else.
#[test]
fn a_secret_is_asked_by_kubiq() {
    let mut h = harness(Policy::AllowAll);
    let dir = bare(
        "[permissions.http]\nhosts = [\"api.example.com\"]\n[[permissions.secrets]]\nname = \"key\"\nhosts = [\"api.example.com\"]\nlabel = \"The key\"\n",
    );
    h.run(1, dir.path());
    run(&h, 1, "say('ask', k.secrets.ask('key'))");
    let (id, ask) = asked(&mut h);
    assert!(ask.gives.contains("api.example.com"));
    give(&h, 1, id, &["sk-very-secret"]);
    h.line("ask ");
    run(&h, 1, "say('ask', k.secrets.ask('key'))");
    let (id, _) = asked(&mut h);
    give(&h, 1, id, &[]);
    h.line("ask gave false");
    run(&h, 1, "say('ask', k.secrets.ask('other'))");
    h.line("ask threw not-granted secrets");
    assert!(
        h.seen
            .iter()
            .all(|e| !serde_json::to_string(e).unwrap().contains("very-secret"))
    );
}

const POWERS: &str = r#"
[permissions.agents]
headless = false
mcps = ["manage-kubiq-tasks"]
[permissions.kubiq]
projects = "current"
[[permissions.shell]]
name = "count"
command = "wc -l \"$file\""
params = { file = '[a-z./]+' }
[[permissions.tools]]
server = "manage-kubiq-tasks"
tools = ["list_tags"]
"#;

/// Each call of the powers that come later has its checks now.
#[test]
fn the_stubs_check_before_they_answer() {
    let mut h = harness(Policy::AllowAll);
    let dir = bare(POWERS);
    h.run(1, dir.path());
    for (call, want) in [
        (
            "k.shell.run('count', {file: 'a.txt'}, {stdin: 'x'.repeat(5 << 20)})",
            "too-large - shell: `stdin` is larger",
        ),
        (
            "k.shell.run('count')",
            "failed - shell: the parameter `file` is missing",
        ),
        (
            "k.shell.run('count', {file: 'a.txt', more: 1})",
            "failed - shell: the command has no parameter `more`",
        ),
        (
            "k.shell.run('count', {file: 'a.txt\\n'})",
            "not-granted shell",
        ),
        ("k.shell.run('count', {file: '$(id)'})", "not-granted shell"),
        ("k.shell.run('rm')", "not-granted shell"),
        (
            "k.shell.spawn('count', {file: 'a.txt'}).done",
            "not-granted shell",
        ),
        (
            "k.tools.call('manage-kubiq-tasks', 'list_tags')",
            "not-found - tools: this Kubiq has no tool `list_tags`",
        ),
        (
            "k.tools.call('manage-kubiq-tasks', 'delete_task')",
            "not-granted tools",
        ),
        (
            "k.tools.call('manage-kubiq-tasks', 'list_tags', {}, {project: 'p2'})",
            "not-granted kubiq",
        ),
        (
            "k.agents.start({prompt: 'x', kind: 'headless'})",
            "not-granted agents",
        ),
        (
            "k.agents.start({prompt: 'x', mcps: ['other']})",
            "not-granted agents",
        ),
        (
            "k.agents.start({prompt: 'x', project: 'p2'})",
            "not-granted kubiq",
        ),
        (
            "k.agents.start({prompt: 'x', permissionMode: 'none'})",
            "failed - agents: the options are not valid",
        ),
        (
            "k.agents.start({prompt: 'x'.repeat(40000)})",
            "too-large - agents",
        ),
        ("k.agents.stop('a1')", "not-granted agents"),
    ] {
        run(&h, 1, &format!("say('it', {call})"));
        let line = h.line("it threw");
        assert!(
            line.text.starts_with(&format!("it threw {want}")),
            "{call}: {}",
            line.text
        );
    }
}

/// The largest file goes both ways as bytes, and one byte more does not.
#[test]
fn bytes_have_the_limit_of_a_file() {
    let mut h = harness(Policy::AllowAll);
    let dir = bare("[limits]\nmemory_mb = 512\n");
    h.run(1, dir.path());
    run(
        &h,
        1,
        "say('write', k.fs.writeBytes('big', new Uint8Array(16 << 20).fill(200)))",
    );
    h.line("write gave");
    run(
        &h,
        1,
        "say('read', k.fs.readBytes('big').then((b) => [b.length, b[0], b[b.length - 1]]))",
    );
    h.line("read gave [16777216,200,200]");
    run(
        &h,
        1,
        "say('more', k.fs.writeBytes('big', new Uint8Array((16 << 20) + 1)))",
    );
    h.line("more threw too-large");
    // A part of a buffer is only that part.
    run(
        &h,
        1,
        "say('part', k.fs.writeBytes('part', new Uint8Array([1, 2, 3, 4]).subarray(1, 3)).then(() => k.fs.readBytes('part')).then((b) => [...b]))",
    );
    h.line("part gave [2,3]");
}
