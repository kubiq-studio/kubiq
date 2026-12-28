//! The command line, end to end: the exit codes and the files it writes.

use std::path::Path;
use std::process::{Command, Output};

fn cli(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_spaces-cli"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap()
}

fn text(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

#[test]
fn new_check_run_pack_verify() {
    let dir = tempfile::tempdir().unwrap();
    for template in ["a2ui", "canvas", "html", "nsh"] {
        let out = cli(dir.path(), &["new", template, "--template", template]);
        assert!(out.status.success(), "{}", text(&out));
        let out = cli(dir.path(), &["check", template]);
        assert!(out.status.success(), "{}", text(&out));
        let out = cli(dir.path(), &["run", template, "--for", "50"]);
        assert!(out.status.success(), "{template}: {}", text(&out));
    }
    assert!(
        !cli(dir.path(), &["new", "a2ui"]).status.success(),
        "`new` wrote over a folder"
    );

    std::fs::write(
        dir.path().join("a2ui/src/main.tsx"),
        "import { ui, state } from 'kubiq';\nimport { Button } from 'kubiq/a2ui';\nlet n = 0;\nconst s = ui.a2ui('s');\ns.render(() => <Button label={'n ' + n} onClick={() => { n++; if (n > 1) throw new Error('twice'); }} />);\n",
    )
    .unwrap();
    let click = r#"{"action":{"surface":"s","component":"root","name":"click","context":{}}}"#;
    std::fs::write(
        dir.path().join("once.json"),
        format!("[{click},{{\"wait\":10}},{{\"eval\":\"n\"}}]"),
    )
    .unwrap();
    std::fs::write(dir.path().join("twice.json"), format!("[{click},{click}]")).unwrap();

    let out = cli(
        dir.path(),
        &[
            "run",
            "a2ui",
            "--steps",
            "once.json",
            "--dump",
            "dump.json",
            "--json",
        ],
    );
    assert!(out.status.success(), "{}", text(&out));
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        serde_json::from_str::<serde_json::Value>(line)
            .unwrap_or_else(|e| panic!("not JSON ({e}): {line}"));
    }
    let dump: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("dump.json")).unwrap()).unwrap();
    assert_eq!(
        dump["surfaces"]["s"]["components"]["root"]["label"], "n 1",
        "{dump}"
    );

    // An error line makes the run fail, so a script can gate on it.
    let out = cli(dir.path(), &["run", "a2ui", "--steps", "twice.json"]);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    assert!(text(&out).contains("Error: twice"));

    let out = cli(dir.path(), &["pack", "a2ui", "--out", "a.kubiqspace"]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(
        cli(dir.path(), &["verify", "a.kubiqspace"])
            .status
            .success()
    );
    assert!(
        cli(dir.path(), &["run", "a.kubiqspace", "--steps", "once.json"])
            .status
            .success()
    );
    let out = cli(dir.path(), &["inspect", "a.kubiqspace"]);
    assert!(
        out.status.success() && text(&out).contains("\"modules\""),
        "{}",
        text(&out)
    );

    let mut bytes = std::fs::read(dir.path().join("a.kubiqspace")).unwrap();
    let at = bytes.len() / 2;
    bytes[at] ^= 0x55;
    std::fs::write(dir.path().join("bad.kubiqspace"), bytes).unwrap();
    assert!(
        !cli(dir.path(), &["verify", "bad.kubiqspace"])
            .status
            .success()
    );
    assert!(!cli(dir.path(), &["run", "bad.kubiqspace"]).status.success());

    std::fs::write(
        dir.path().join("a2ui/src/main.tsx"),
        "import './nothing';\n",
    )
    .unwrap();
    assert!(!cli(dir.path(), &["check", "a2ui"]).status.success());
    assert!(!cli(dir.path(), &["pack", "a2ui"]).status.success());
    assert!(!cli(dir.path(), &["run", "a2ui"]).status.success());
    assert!(!cli(dir.path(), &["nonsense"]).status.success());
}

/// A page from the template, drawn, saved as a picture, and a browser that ends with the command,
/// also when the command is killed and nothing of it runs any more.
#[cfg(unix)]
#[test]
fn a_page_is_drawn_and_leaves_nothing() {
    use std::time::{Duration, Instant};
    if let Err(why) = kubiq_spaces::html::frames::Frames::find() {
        println!("SKIPPED, no browser: {why}");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    // The profiles of these browsers go here, so what is left is easy to see.
    let temp = dir.path().join("tmp");
    std::fs::create_dir(&temp).unwrap();
    let left = || -> Vec<_> {
        let entries = std::fs::read_dir(&temp).unwrap().flatten();
        entries.map(|e| e.file_name()).collect()
    };
    let browsers = || {
        std::fs::read_dir("/proc")
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| std::fs::read(e.path().join("cmdline")).ok())
            .filter(|c| String::from_utf8_lossy(c).contains(temp.to_str().unwrap()))
            .count()
    };
    assert!(
        cli(dir.path(), &["new", "p", "--template", "html"])
            .status
            .success()
    );
    let run = |args: &[&str]| {
        let mut c = Command::new(env!("CARGO_BIN_EXE_spaces-cli"));
        c.current_dir(dir.path()).env("TMPDIR", &temp).args(args);
        c
    };
    let out = run(&[
        "run",
        "p",
        "--html",
        "frames",
        "--size",
        "320x200@2",
        "--dump",
        "d.json",
    ])
    .output()
    .unwrap();
    assert!(out.status.success(), "{}", text(&out));
    let png = std::fs::read(dir.path().join("d.page.png")).unwrap();
    assert_eq!(png[16..24], [0, 0, 2, 128, 0, 0, 1, 144]);
    assert_eq!((left(), browsers()), (vec![], 0), "after a run");

    let mut child = run(&["run", "p", "--html", "frames", "--watch"])
        .spawn()
        .unwrap();
    let wait = |what: &str, done: &dyn Fn() -> bool| {
        let until = Instant::now() + Duration::from_secs(15);
        while !done() {
            assert!(Instant::now() < until, "{what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    wait("no browser started", &|| browsers() > 1);
    child.kill().unwrap();
    child.wait().unwrap();
    wait("the browser outlived a killed host", &|| browsers() == 0);
}

#[test]
fn check_names_the_version_of_the_api() {
    let dir = tempfile::tempdir().unwrap();
    assert!(cli(dir.path(), &["new", "s"]).status.success());
    let have = kubiq_spaces::api::newest(kubiq_spaces::api::lines());
    let toml = dir.path().join("s/space.toml");
    let text_of = |api: &str| {
        let key = format!("api = \"{}\"\n", have.short());
        let old = std::fs::read_to_string(&toml).unwrap();
        assert!(old.contains(&key), "`new` writes the key: {old}");
        std::fs::write(&toml, old.replace(&key, api)).unwrap();
        let out = cli(dir.path(), &["check", "s"]);
        std::fs::write(&toml, old).unwrap();
        (out.status.success(), text(&out))
    };
    let (ok, said) = text_of(&format!("api = \"{}\"\n", have.short()));
    assert!(ok && said.contains(&format!("this build has {}", have.version)));
    let (ok, said) = text_of("");
    assert!(
        ok && said.contains("warning: space.toml has no `space.api`"),
        "{said}"
    );
    let (ok, said) = text_of("api = \"99.0\"\n");
    assert!(!ok && said.contains("API 99.0 required"), "{said}");

    let main = dir.path().join("s/src/main.tsx");
    std::fs::write(
        &main,
        "import { clipboard } from 'kubiq';\nclipboard.read();\n",
    )
    .unwrap();
    let out = cli(dir.path(), &["check", "s"]);
    assert!(!out.status.success() && text(&out).contains("imports `clipboard` from `kubiq`"));
}

#[test]
fn keygen_pack_and_who_signed() {
    let dir = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| cli(dir.path(), args);
    assert!(run(&["new", "demo"]).status.success());
    let made = run(&["keygen", "author.key"]);
    assert!(made.status.success(), "{}", text(&made));
    let made = text(&made);
    let whole = made
        .split("(sha256 ")
        .nth(1)
        .and_then(|t| t.split(')').next())
        .unwrap();
    let short = format!("signed with key {} {}", &whole[..4], &whole[4..8]);
    assert!(made.contains(&short), "{made}");
    let secret = std::fs::read_to_string(dir.path().join("author.key")).unwrap();
    let secret = secret.lines().nth(1).unwrap();
    assert!(!made.contains(secret));
    let again = run(&["keygen", "author.key"]);
    assert!(!again.status.success() && text(&again).contains("never written over"));

    for (out, key, wanted) in [
        ("a.kubiqspace", &["--key", "author.key"][..], short.as_str()),
        ("b.kubiqspace", &[], "not signed"),
    ] {
        let args = [&["pack", "demo", "-o", out][..], key].concat();
        for args in [&args[..], &["verify", out], &["check", out], &["run", out]] {
            let done = run(args);
            let said = text(&done);
            assert!(done.status.success() && said.contains(wanted), "{said}");
            assert!(!said.contains(secret));
        }
        let done = run(&["inspect", out]);
        let value: serde_json::Value = serde_json::from_slice(&done.stdout).unwrap();
        let signer = (!key.is_empty()).then_some(whole);
        assert_eq!(value["instance"]["signer"].as_str(), signer);
    }
    std::fs::copy(dir.path().join("author.key"), dir.path().join("demo/k")).unwrap();
    let done = run(&["pack", "demo", "--key", "author.key"]);
    assert!(!done.status.success() && text(&done).contains("private key"));
}

/// `--kubiq` puts a file in the place of the application, and a step changes it.
#[test]
fn a_file_stands_for_kubiq() {
    let dir = tempfile::tempdir().unwrap();
    let write = |name: &str, text: &str| {
        let path = dir.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write(
        "s/space.toml",
        "manifest = 1\n[space]\nid = \"test.k\"\nname = \"K\"\nversion = \"0.1.0\"\napi = \"0.2\"\n[permissions.kubiq]\nprojects = \"current\"\ntasks = \"read\"\n",
    );
    write(
        "s/src/main.ts",
        "import { projects, tasks } from 'kubiq';\nconsole.log('on', (await projects.current())?.name);\ntasks.on('change', (e) => console.log('sees', e.tasks.map((t) => `${t.title}:${t.status}`).join()));\n",
    );
    let task = |status: &str| {
        format!(
            r#"{{"p":{{"tasks":[{{"id":"t","title":"Sign","status":"{status}","priority":"low"}}]}}}}"#
        )
    };
    write(
        "kubiq.json",
        &format!(
            r#"{{"current":"p","projects":[{{"id":"p","name":"Demo","healthy":true,"openPanes":0}}],"work":{}}}"#,
            task("ready")
        ),
    );
    write(
        "steps.json",
        &format!(
            r#"[{{"wait":300}},{{"kubiq":{{"work":{}}}}},{{"wait":500}}]"#,
            task("done")
        ),
    );
    let run = ["run", "s", "--allow-all", "--steps", "steps.json"];
    let out = cli(dir.path(), &[&run[..], &["--kubiq", "kubiq.json"]].concat());
    let said = text(&out);
    assert!(out.status.success(), "{said}");
    for line in ["on Demo", "sees Sign:ready", "sees Sign:done"] {
        assert!(said.contains(line), "{line}: {said}");
    }
    // With no file, there is no Kubiq, and the run says so.
    let out = cli(dir.path(), &["run", "s", "--allow-all"]);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    assert!(
        text(&out).contains("No Kubiq behind this host"),
        "{}",
        text(&out)
    );
    write("bad.json", "{\"project\":[]}");
    let out = cli(
        dir.path(),
        &["run", "s", "--allow-all", "--kubiq", "bad.json"],
    );
    assert!(!out.status.success());
    assert!(text(&out).contains("bad.json"), "{}", text(&out));
}
