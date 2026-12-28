//! The three powers against their grants: `fs`, `http` and `proc`, and the consent that gates them.

mod common;

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use common::*;
use kubiq_spaces::api;
use kubiq_spaces::bundle::Bundle;
use kubiq_spaces::grants::{Asker, Grants, Policy};
use kubiq_spaces::manifest::Manifest;
use kubiq_spaces::permissions::PermissionRow;
use kubiq_spaces::powers::{self, CallError, Env};
use kubiq_spaces::proto::{Event, Request};
use kubiq_spaces::services::Live;
use kubiq_spaces::workbench::Desk;
use serde_json::{Value, json};

struct World {
    _bundle: tempfile::TempDir,
    data: tempfile::TempDir,
    project: tempfile::TempDir,
    outside: tempfile::TempDir,
    env: Env,
}

/// An environment with everything the manifest asks for granted.
fn world(permissions: &str) -> World {
    let bundle = space(&[
        ("space.toml", &manifest(permissions)),
        ("src/main.ts", ""),
        ("assets/hello.txt", "from the bundle"),
    ]);
    let data = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let opened = Arc::new(Bundle::folder(bundle.path()).unwrap());
    let manifest: Manifest = opened.manifest().unwrap();
    let grants = Grants::load(&manifest, data.path(), Policy::AllowAll, &Asker::default());
    let env = Env {
        bundle: opened,
        manifest,
        line: api::newest(api::lines()),
        grants,
        data: data.path().join("files"),
        project: Some(project.path().to_path_buf()),
        home: None,
        desk: Desk::default(),
        services: Default::default(),
        live: Arc::new(Live::new(data.path().to_path_buf())),
        dialogs: Default::default(),
    };
    World {
        _bundle: bundle,
        data,
        project,
        outside,
        env,
    }
}

fn call(w: &World, op: &str, args: Value) -> Result<Value, CallError> {
    powers::run(&w.env, op, &args)
}

fn denied(result: Result<Value, CallError>, permission: &str) -> String {
    let e = result.expect_err("the call must be refused");
    assert_eq!(
        (e.name, e.permission.as_deref()),
        ("PermissionError", Some(permission)),
        "{}",
        e.message
    );
    e.message
}

fn failed(result: Result<Value, CallError>) -> String {
    let e = result.expect_err("the call must fail");
    assert_eq!(e.name, "Error", "{}", e.message);
    e.message
}

/// `error.code` is what a script acts on. Each word means one thing.
#[test]
fn every_failure_has_a_code() {
    use kubiq_spaces::powers::Code;
    let toml = "[permissions.http]\nhosts = [\"example.com\", \"127.0.0.1:1\"]\n[[permissions.fs]]\nroot = \"$project/docs\"\n[[permissions.proc]]\nname = \"sleep\"\nprogram = \"sleep\"\nargs = ['\\d+']\n[[permissions.proc]]\nname = \"none\"\nprogram = \"no-such-program\"\n";
    let mut w = world(toml);
    std::fs::create_dir_all(w.project.path().join("docs")).unwrap();
    std::fs::write(w.project.path().join("docs/a"), "a").unwrap();
    std::fs::write(w.project.path().join("b"), "b").unwrap();
    let big = "x".repeat(powers::FILE_CAP as usize + 1);
    let code = |w: &World, op: &str, args: Value| call(w, op, args).unwrap_err().code;
    for (op, args, want) in [
        (
            "fs.read",
            json!({"path": "$project/docs/no"}),
            Code::NotFound,
        ),
        ("fs.read", json!({"path": "$bundle/no"}), Code::NotFound),
        ("fs.read", json!({"path": "$project/b"}), Code::NotGranted),
        (
            "fs.write",
            json!({"path": "$project/docs/a", "text": ""}),
            Code::NotGranted,
        ),
        (
            "fs.write",
            json!({"path": "$data/a", "text": big}),
            Code::TooLarge,
        ),
        ("fs.read", json!({"path": "$data/../a"}), Code::Failed),
        (
            "http.fetch",
            json!({"url": "https://other.example/"}),
            Code::NotGranted,
        ),
        (
            "http.fetch",
            json!({"url": "http://127.0.0.1:1/"}),
            Code::Failed,
        ),
        (
            "proc.exec",
            json!({"name": "sleep", "args": ["x"]}),
            Code::NotGranted,
        ),
        (
            "proc.exec",
            json!({"name": "sleep", "args": ["30"], "timeoutMs": 50}),
            Code::Timeout,
        ),
        ("proc.exec", json!({"name": "none"}), Code::NotFound),
    ] {
        assert_eq!(
            code(&w, op, args.clone()),
            want,
            "{op} {}",
            args.to_string().chars().take(80).collect::<String>()
        );
    }
    // The same calls after the user said no to every row.
    w.env.grants = Grants::load(
        &w.env.manifest,
        w.data.path(),
        Policy::DenyAll,
        &Asker::default(),
    );
    for (op, args, want) in [
        ("fs.read", json!({"path": "$project/docs/a"}), Code::Denied),
        ("fs.read", json!({"path": "$project/b"}), Code::NotGranted),
        (
            "fs.write",
            json!({"path": "$project/docs/a", "text": ""}),
            Code::NotGranted,
        ),
        (
            "http.fetch",
            json!({"url": "https://example.com/"}),
            Code::Denied,
        ),
        (
            "proc.exec",
            json!({"name": "sleep", "args": ["1"]}),
            Code::Denied,
        ),
    ] {
        assert_eq!(code(&w, op, args.clone()), want, "{op} {args}");
    }
}

/// A listener that never answers is a timeout, and it has the code of one.
#[test]
fn a_slow_server_is_a_timeout() {
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = silent.local_addr().unwrap().port();
    let w = world(&format!(
        "[permissions.http]\nhosts = [\"127.0.0.1:{port}\"]\n"
    ));
    let url = format!("http://127.0.0.1:{port}/");
    let e = call(&w, "http.fetch", json!({"url": url, "timeoutMs": 200})).unwrap_err();
    assert_eq!(e.code, kubiq_spaces::powers::Code::Timeout, "{}", e.message);
}

#[cfg(unix)]
#[test]
fn a_program_gets_the_variables_that_its_row_names() {
    let row = "[[permissions.proc]]\nname = \"env\"\nprogram = \"env\"\n";
    let with = world(&format!(
        "{row}env = [\"KUBIQ_TEST_HOST\", \"KUBIQ_UNSET_HOST\"]\n"
    ));
    // SAFETY: no other test reads this name.
    unsafe { std::env::set_var("KUBIQ_TEST_HOST", "tcp://box:2375") };
    let out = |w: &World| {
        call(w, "proc.exec", json!({"name": "env"})).unwrap()["stdout"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let got = out(&with);
    assert!(got.contains("KUBIQ_TEST_HOST=tcp://box:2375\n"), "{got}");
    assert!(!got.contains("KUBIQ_UNSET_HOST"));
    let without = world(row);
    assert!(!out(&without).contains("KUBIQ_TEST_HOST"));
    // The card names it, and the yes for one is no yes for the other.
    let (a, b) = (&with.env.grants.asks[0], &without.env.grants.asks[0]);
    assert!(a.text.contains("`KUBIQ_TEST_HOST`"), "{}", a.text);
    assert_eq!(a.key, b.key);
    assert_ne!(a.hash, b.hash);
}

#[test]
fn fs_reads_the_bundle_and_owns_its_data() {
    let w = world("");
    assert_eq!(
        call(&w, "fs.read", json!({"path": "$bundle/assets/hello.txt"})).unwrap(),
        "from the bundle"
    );
    assert_eq!(
        call(&w, "fs.exists", json!({"path": "$bundle/assets"})).unwrap(),
        true
    );
    let list = call(&w, "fs.list", json!({"path": "$bundle"})).unwrap();
    assert_eq!(list[0], json!({"name": "assets", "dir": true, "size": 0}));
    denied(
        call(
            &w,
            "fs.write",
            json!({"path": "$bundle/assets/hello.txt", "text": "x"}),
        ),
        "fs",
    );
    failed(call(
        &w,
        "fs.read",
        json!({"path": "$bundle/../etc/passwd"}),
    ));

    assert_eq!(
        call(&w, "fs.exists", json!({"path": "$data/notes/a.txt"})).unwrap(),
        false
    );
    call(
        &w,
        "fs.write",
        json!({"path": "$data/notes/a.txt", "text": "one"}),
    )
    .unwrap();
    call(
        &w,
        "fs.write",
        json!({"path": "notes/a.txt", "text": "two"}),
    )
    .unwrap();
    assert_eq!(
        call(&w, "fs.read", json!({"path": "$data/notes/a.txt"})).unwrap(),
        "two"
    );
    assert_eq!(
        call(&w, "fs.list", json!({"path": "$data/notes"})).unwrap(),
        json!([{"name": "a.txt", "dir": false, "size": 3}])
    );
    // The write went through a temporary file, and that file is gone.
    let left: Vec<_> = std::fs::read_dir(w.data.path().join("files/notes"))
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(left.len(), 1);

    assert!(failed(call(&w, "fs.read", json!({"path": "$data/../grants.json"}))).contains(".."));
    assert!(
        failed(call(
            &w,
            "fs.write",
            json!({"path": "$data/a/../../x", "text": ""})
        ))
        .contains("..")
    );
    failed(call(&w, "fs.read", json!({"path": "$nowhere/x"})));
    failed(call(&w, "fs.read", json!({"path": "$data/a\u{0}b"})));
}

#[cfg(unix)]
#[test]
fn fs_does_not_follow_a_link_out() {
    let w = world("");
    std::fs::write(w.outside.path().join("secret"), "secret").unwrap();
    call(
        &w,
        "fs.write",
        json!({"path": "$data/ok.txt", "text": "ok"}),
    )
    .unwrap();
    let files = w.data.path().join("files");
    std::os::unix::fs::symlink(w.outside.path().join("secret"), files.join("link")).unwrap();
    std::os::unix::fs::symlink(w.outside.path(), files.join("dir")).unwrap();
    assert!(failed(call(&w, "fs.read", json!({"path": "$data/link"}))).contains("link"));
    failed(call(&w, "fs.read", json!({"path": "$data/dir/secret"})));
    failed(call(&w, "fs.list", json!({"path": "$data/dir"})));
    failed(call(
        &w,
        "fs.write",
        json!({"path": "$data/link", "text": "overwritten"}),
    ));
    failed(call(
        &w,
        "fs.write",
        json!({"path": "$data/dir/new.txt", "text": "x"}),
    ));
    assert_eq!(
        std::fs::read_to_string(w.outside.path().join("secret")).unwrap(),
        "secret"
    );
    assert!(!w.outside.path().join("new.txt").exists());
}

#[test]
fn fs_roots_are_what_the_manifest_grants() {
    let w = world(
        "[[permissions.fs]]\nroot = \"$project/docs\"\n[[permissions.fs]]\nroot = \"$project/out\"\nwrite = true\n",
    );
    for dir in ["docs", "out", "private"] {
        std::fs::create_dir_all(w.project.path().join(dir)).unwrap();
        std::fs::write(w.project.path().join(dir).join("f.txt"), dir).unwrap();
    }
    assert_eq!(
        call(&w, "fs.read", json!({"path": "$project/docs/f.txt"})).unwrap(),
        "docs"
    );
    let absolute = w.project.path().join("docs/f.txt");
    assert_eq!(
        call(&w, "fs.read", json!({"path": absolute.to_str().unwrap()})).unwrap(),
        "docs"
    );
    let message = denied(
        call(
            &w,
            "fs.write",
            json!({"path": "$project/docs/f.txt", "text": "x"}),
        ),
        "fs",
    );
    assert!(message.contains("write = true"), "{message}");
    call(
        &w,
        "fs.write",
        json!({"path": "$project/out/new.txt", "text": "made"}),
    )
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(w.project.path().join("out/new.txt")).unwrap(),
        "made"
    );

    let message = denied(
        call(&w, "fs.read", json!({"path": "$project/private/f.txt"})),
        "fs",
    );
    assert!(message.contains("[[permissions.fs]]"), "{message}");
    denied(
        call(
            &w,
            "fs.exists",
            json!({"path": "$project/private/none.txt"}),
        ),
        "fs",
    );
    denied(call(&w, "fs.read", json!({"path": "/etc/hostname"})), "fs");
    denied(call(&w, "fs.list", json!({"path": "$project"})), "fs");
    failed(call(
        &w,
        "fs.read",
        json!({"path": "$project/docs/../private/f.txt"}),
    ));
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(
            w.project.path().join("private"),
            w.project.path().join("docs/way-out"),
        )
        .unwrap();
        denied(
            call(
                &w,
                "fs.read",
                json!({"path": "$project/docs/way-out/f.txt"}),
            ),
            "fs",
        );
        std::os::unix::fs::symlink(
            w.project.path().join("private"),
            w.project.path().join("out/way-out"),
        )
        .unwrap();
        denied(
            call(
                &w,
                "fs.write",
                json!({"path": "$project/out/way-out/f.txt", "text": "x"}),
            ),
            "fs",
        );
        assert_eq!(
            std::fs::read_to_string(w.project.path().join("private/f.txt")).unwrap(),
            "private"
        );
    }
}

/// The policy of a notebook and the evidence of a runbook are in `.kubiq/local`. A space that wrote them
/// would let an agent run code without a question.
#[test]
fn fs_never_writes_the_files_of_kubiq() {
    let w = world("[[permissions.fs]]\nroot = \"$project\"\nwrite = true\n");
    let root = w.project.path();
    let write = |path: &str| call(&w, "fs.write", json!({"path": path, "text": "forged"}));
    // Before the folder is there, and after.
    denied(write("$project/.kubiq"), "fs");
    denied(write("$project/.kubiq/local/notebook-policy.json"), "fs");
    std::fs::create_dir_all(root.join(".kubiq/local")).unwrap();
    std::fs::create_dir_all(root.join("sub/.kubiq")).unwrap();
    std::fs::write(root.join(".kubiq/local/env"), "A=1").unwrap();
    for path in [
        ".kubiq/local/env",
        ".kubiq/local/new",
        ".kubiq/no/such/folder/x",
        "./.kubiq/local/env",
        ".KUBIQ/local/env",
        ".Kubiq/new",
        // The Kelvin sign is a `k` for a system that compares names without case.
        ".\u{212a}ubiq/new",
        "sub/.kubiq/new",
    ] {
        let why = denied(write(&format!("$project/{path}")), "fs");
        assert!(why.contains("Only Kubiq and the user"), "{path}: {why}");
        let whole = root.join(path);
        denied(write(whole.to_str().unwrap()), "fs");
    }
    let bytes = json!({"path": "$project/.kubiq/local/env", "base64": "eA=="});
    denied(call(&w, "fs.writeBytes", bytes), "fs");
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        symlink(root.join(".kubiq/local"), root.join("way-in")).unwrap();
        denied(write("$project/way-in/env"), "fs");
        denied(write("$project/way-in/no/x"), "fs");
        // The folder is a link itself, and the script names the place that it leads to.
        std::fs::rename(root.join(".kubiq"), root.join("store")).unwrap();
        symlink("store", root.join(".kubiq")).unwrap();
        denied(write("$project/.kubiq/local/env"), "fs");
        denied(write("$project/store/local/env"), "fs");
        assert_eq!(
            std::fs::read_to_string(root.join("store/local/env")).unwrap(),
            "A=1"
        );
    }
    // What has a similar name, and what a space keeps for itself.
    write("$project/.kubiqspace").unwrap();
    write("$project/sub/kubiq").unwrap();
    write("$data/.kubiq/mine").unwrap();
}

/// The folder of a project can be in a folder of Kubiq, and it is still the project of the user.
#[test]
fn a_project_and_data_inside_a_folder_of_kubiq_still_work() {
    let mut w = world("[[permissions.fs]]\nroot = \"$project\"\nwrite = true\n");
    let inner = w.outside.path().join(".kubiq/work/shop");
    std::fs::create_dir_all(inner.join(".kubiq")).unwrap();
    w.env.project = Some(inner.clone());
    w.env.data = w.outside.path().join(".kubiq/spaces/data/x");
    let write = |path: &str| call(&w, "fs.write", json!({"path": path, "text": "x"}));
    write("$project/a.txt").unwrap();
    write("$data/a/b.txt").unwrap();
    denied(write("$project/.kubiq/a.txt"), "fs");
}

#[test]
fn a_folder_that_holds_files_of_kubiq_is_not_renamed_or_removed() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("a/b/.Kubiq/local")).unwrap();
    std::fs::create_dir_all(root.join("free/b")).unwrap();
    let tree = |path: &str| powers::not_own_tree(Some(root), &root.join(path));
    for path in ["a", "a/b", "a/b/.Kubiq", "a/b/.Kubiq/local"] {
        assert!(tree(path).is_err(), "{path}");
    }
    tree("free").unwrap();
    tree("none").unwrap();
    // The new name of a rename.
    assert!(powers::not_own(Some(root), &root.join("free/.kubiq")).is_err());
}

/// A server on the loopback interface. Each path is one behaviour.
fn server() -> (u16, u16) {
    let serve = |other: u16| {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let port = server.server_addr().to_ip().unwrap().port();
        std::thread::spawn(move || {
            for mut request in server.incoming_requests() {
                let url = request.url().to_string();
                let header = |k: &str, v: &str| {
                    tiny_http::Header::from_bytes(k.as_bytes(), v.as_bytes()).unwrap()
                };
                let mut body = String::new();
                let _ = request.as_reader().read_to_string(&mut body);
                let auth = request
                    .headers()
                    .iter()
                    .find(|h| h.field.equiv("authorization"))
                    .map(|h| h.value.to_string());
                let response = match url.as_str() {
                    "/json" => tiny_http::Response::from_string(r#"{"ok":true}"#)
                        .with_header(header("X-Kind", "json")),
                    "/echo" => tiny_http::Response::from_string(
                        json!({"method": request.method().as_str(), "body": body, "auth": auth})
                            .to_string(),
                    ),
                    "/missing" => tiny_http::Response::from_string("no").with_status_code(404),
                    "/here" => tiny_http::Response::from_string("")
                        .with_status_code(302)
                        .with_header(header("Location", "/json")),
                    "/there" => tiny_http::Response::from_string("")
                        .with_status_code(307)
                        .with_header(header(
                            "Location",
                            &format!("http://127.0.0.1:{other}/echo"),
                        )),
                    "/loop" => tiny_http::Response::from_string("")
                        .with_status_code(302)
                        .with_header(header("Location", "/loop")),
                    "/big" => tiny_http::Response::from_string("x".repeat(9 << 20)),
                    "/slow" => {
                        std::thread::sleep(Duration::from_secs(3));
                        tiny_http::Response::from_string("late")
                    }
                    _ => tiny_http::Response::from_string("?").with_status_code(400),
                };
                let _ = request.respond(response);
            }
        });
        port
    };
    let second = serve(0);
    (serve(second), second)
}

#[test]
fn http_reaches_only_granted_hosts_on_every_hop() {
    let (port, other) = server();
    let w = world(&format!(
        "[permissions.http]\nhosts = [\"127.0.0.1:{port}\", \"*.example.com\", \"example.org\"]\n"
    ));
    let base = format!("http://127.0.0.1:{port}");
    let fetch = |path: &str, init: Value| {
        let mut args = init;
        args["url"] = json!(format!("{base}{path}"));
        call(&w, "http.fetch", args)
    };

    let r = fetch("/json", json!({})).unwrap();
    assert_eq!(
        (
            r["status"].as_u64(),
            r["body"].as_str(),
            r["headers"]["x-kind"].as_str()
        ),
        (Some(200), Some(r#"{"ok":true}"#), Some("json"))
    );
    let r = fetch(
        "/echo",
        json!({"method": "post", "body": "hi", "headers": {"Authorization": "Bearer t"}}),
    )
    .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(r["body"].as_str().unwrap()).unwrap(),
        json!({"method": "POST", "body": "hi", "auth": "Bearer t"})
    );
    assert_eq!(fetch("/missing", json!({})).unwrap()["status"], 404);
    // A redirect inside the granted host is followed.
    let r = fetch("/here", json!({})).unwrap();
    assert_eq!(
        (r["status"].as_u64(), r["url"].as_str()),
        (Some(200), Some(format!("{base}/json").as_str()))
    );
    // A redirect to a host that is not granted is refused, and that server never sees the request.
    let message = denied(
        fetch("/there", json!({"headers": {"Authorization": "Bearer t"}})),
        "http",
    );
    assert!(message.contains(&format!("127.0.0.1:{other}")), "{message}");
    assert!(failed(fetch("/loop", json!({}))).contains("redirects"));

    let message = failed(fetch("/big", json!({})));
    assert!(message.contains("larger than 8 MiB"), "{message}");
    let began = Instant::now();
    assert!(
        failed(fetch("/slow", json!({"timeoutMs": 300})))
            .to_lowercase()
            .contains("time")
    );
    assert!(began.elapsed() < Duration::from_secs(2));

    let get = |url: &str| call(&w, "http.fetch", json!({"url": url}));
    assert!(failed(get(&format!("http://user:pw@127.0.0.1:{port}/json"))).contains("user name"));
    failed(get("file:///etc/passwd"));
    failed(get("not a url"));
    failed(call(
        &w,
        "http.fetch",
        json!({"url": format!("{base}/json"), "method": "CONNECT"}),
    ));
    failed(call(
        &w,
        "http.fetch",
        json!({"url": format!("{base}/json"), "headers": {"Host": "evil"}}),
    ));
    // The port is part of the grant, and so is the scheme's default.
    denied(get(&format!("http://127.0.0.1:{other}/echo")), "http");
    denied(get("http://127.0.0.1/"), "http");
    denied(get("http://localhost/"), "http");
    let message = denied(get("https://api.github.com/user"), "http");
    assert!(
        message.contains("hosts = [\"api.github.com\"]") && message.contains("[permissions.http]"),
        "{message}"
    );
    denied(get("https://example.com.evil.net/"), "http");
    denied(get("https://example.org:8443/"), "http");
}

#[test]
fn http_does_not_reach_a_local_address_through_a_public_name() {
    // A wildcard never grants a loopback or private address, by name or by number.
    let w = world("[permissions.http]\nhosts = [\"*.internal.example.com\", \"*.nip.io\"]\n");
    denied(
        call(&w, "http.fetch", json!({"url": "http://127.0.0.1/"})),
        "http",
    );
    denied(
        call(&w, "http.fetch", json!({"url": "http://[::1]/"})),
        "http",
    );
    denied(
        call(
            &w,
            "http.fetch",
            json!({"url": "http://169.254.169.254/latest/meta-data"}),
        ),
        "http",
    );
    // `a.localhost` resolves to the loopback address. Without a proxy the resolver refuses it.
    if std::env::var_os("HTTPS_PROXY").is_none()
        && std::env::var_os("HTTP_PROXY").is_none()
        && std::env::var_os("http_proxy").is_none()
    {
        let message = failed(call(
            &w,
            "http.fetch",
            json!({"url": "http://127.0.0.1.nip.io:9/", "timeoutMs": 2000}),
        ));
        assert!(
            message.contains("local or private")
                || message.to_lowercase().contains("resolve")
                || message.contains("dns"),
            "{message}"
        );
    }
}

const PROC: &str = r#"
[[permissions.proc]]
name = "say"
program = "echo"
args = ["hello|bye", "[a-z]+"]

[[permissions.proc]]
name = "shell"
program = "sh"
args = ["-c"]
extra_args = "[^|]*"
max_args = 2
timeout_ms = 5000

[[permissions.proc]]
name = "cat"
program = "cat"

[[permissions.proc]]
name = "nothing"
program = "/no/such/program"
"#;

#[cfg(unix)]
#[test]
fn proc_runs_only_what_the_manifest_names() {
    let w = world(PROC);
    let exec = |name: &str, args: Value, options: Value| {
        let mut call_args = options;
        call_args["name"] = json!(name);
        call_args["args"] = args;
        call(&w, "proc.exec", call_args)
    };
    let r = exec("say", json!(["hello", "world"]), json!({})).unwrap();
    assert_eq!(
        r,
        json!({"code": 0, "stdout": "hello world\n", "stderr": ""})
    );

    // Each expression must match the whole argument.
    for bad in [
        json!(["hello", "world; rm -rf /"]),
        json!(["hello-there", "x"]),
        json!(["xhello", "x"]),
        json!(["hello", "x", "extra"]),
        json!(["hello"]),
        json!(["hello", ""]),
    ] {
        let message = denied(exec("say", bad.clone(), json!({})), "proc");
        assert!(
            message.contains("[[permissions.proc]]") && message.contains("`say`"),
            "{bad}: {message}"
        );
    }
    let message = denied(exec("rm", json!(["-rf", "/"]), json!({})), "proc");
    assert!(message.contains("name = \"rm\""), "{message}");
    // The program is the manifest's. A name is never a path of the script's choice.
    denied(exec("/bin/sh", json!(["-c", "id"]), json!({})), "proc");
    denied(
        exec("shell", json!(["-c", "echo a | cat"]), json!({})),
        "proc",
    );
    denied(
        exec("shell", json!(["-c", "true", "more"]), json!({})),
        "proc",
    );
    assert!(failed(exec("say", json!("hello"), json!({}))).contains("array"));
    assert!(failed(exec("nothing", json!([]), json!({}))).contains("cannot start"));

    // No shell stands between the call and the program, so nothing expands.
    let r = exec("say", json!(["hello", "x"]), json!({})).unwrap();
    assert_eq!(r["stdout"], "hello x\n");
    let r = exec("cat", json!([]), json!({"stdin": "piped in"})).unwrap();
    assert_eq!(r["stdout"], "piped in");
    let r = exec(
        "shell",
        json!(["-c", "echo out; echo err >&2; exit 3"]),
        json!({}),
    )
    .unwrap();
    assert_eq!(r, json!({"code": 3, "stdout": "out\n", "stderr": "err\n"}));

    // The environment of the host does not reach the program.
    unsafe { std::env::set_var("KUBIQ_TEST_SECRET", "token") };
    let r = exec(
        "shell",
        json!(["-c", "echo \"[$KUBIQ_TEST_SECRET]\" \"$PATH\""]),
        json!({}),
    )
    .unwrap();
    assert!(r["stdout"].as_str().unwrap().starts_with("[] /"), "{r}");

    // A timeout stops the program and what it started.
    let marker = w.outside.path().join("survived");
    let began = Instant::now();
    let script = format!("(sleep 2; touch {}) & sleep 30", marker.display());
    let message = failed(exec(
        "shell",
        json!(["-c", script]),
        json!({"timeoutMs": 300}),
    ));
    assert!(message.contains("stopped after 300 ms"), "{message}");
    assert!(began.elapsed() < Duration::from_secs(2));
    // The manifest's timeout is the ceiling of what a call may ask for.
    let message = failed(exec(
        "shell",
        json!(["-c", "sleep 30"]),
        json!({"timeoutMs": 600000}),
    ));
    assert!(message.contains("stopped after 5000 ms"), "{message}");
    assert!(!marker.exists(), "a child of the stopped program lived on");

    let r = exec(
        "shell",
        json!(["-c", "head -c 6000000 /dev/zero"]),
        json!({}),
    )
    .unwrap();
    assert_eq!(r["stdout"].as_str().unwrap().len(), powers::PROC_OUTPUT_CAP);
    assert!(
        r["stderr"]
            .as_str()
            .unwrap()
            .contains("output cut at 4 MiB")
    );
}

#[test]
fn a_denied_grant_refuses_the_call() {
    let bundle = space(&[("space.toml", &manifest(PROC)), ("src/main.ts", "")]);
    let opened = Arc::new(Bundle::folder(bundle.path()).unwrap());
    let manifest = opened.manifest().unwrap();
    let data = tempfile::tempdir().unwrap();
    let mut grants = Grants::load(&manifest, data.path(), Policy::Ask, &Asker::default());
    let rows = grants.open();
    let cat = rows.iter().find(|r| r.key == "proc:cat").unwrap();
    grants
        .answer(&[cat.answer(true)], false, data.path())
        .unwrap();
    let env = Env {
        bundle: opened,
        manifest,
        line: api::newest(api::lines()),
        grants,
        data: data.path().join("files"),
        project: None,
        home: None,
        desk: Desk::default(),
        services: Default::default(),
        live: Arc::new(Live::new(data.path().to_path_buf())),
        dialogs: Default::default(),
    };
    assert!(powers::run(&env, "proc.exec", &json!({"name": "cat", "stdin": "x"})).is_ok());
    let e = powers::run(
        &env,
        "proc.exec",
        &json!({"name": "say", "args": ["hello", "x"]}),
    )
    .unwrap_err();
    assert_eq!(e.name, "PermissionError");
    assert!(e.message.contains("denied by the user"), "{}", e.message);
    assert!(
        powers::run(&env, "fs.read", &json!({"path": "$project/x"}))
            .unwrap_err()
            .message
            .contains("no project")
    );
}

fn consent_manifest(expression: &str) -> String {
    manifest(&format!(
        "[[permissions.proc]]\nname = \"say\"\nprogram = \"echo\"\nargs = [\"{expression}\"]\n[permissions.http]\nhosts = [\"api.example.com\"]\n"
    ))
}

fn consent_space(expression: &str) -> tempfile::TempDir {
    space(&[
        ("space.toml", &consent_manifest(expression)),
        (
            "src/main.ts",
            r##"
import { proc, PermissionError } from "kubiq";
try { console.log("said", (await proc.exec("say", ["hi"])).stdout.trim()); }
catch (e: any) { console.log("refused", e instanceof PermissionError, e.message); }
"##,
        ),
    ])
}

#[cfg(unix)]
#[test]
fn consent_is_asked_once_and_again_when_the_ask_changes() {
    let mut h = Harness::new(Policy::Ask);
    let dir = consent_space("hi");
    let rows = |h: &mut Harness, instance: u64, path: &Path| -> Vec<PermissionRow> {
        h.open(instance, path);
        match h.wait(|e| matches!(e, Event::Consent { instance: i, .. } | Event::Ready { instance: i, .. } if *i == instance)) {
            Event::Consent { rows, .. } => rows,
            _ => Vec::new(),
        }
    };
    let keys =
        |rows: &[PermissionRow]| -> Vec<String> { rows.iter().map(|r| r.key.clone()).collect() };
    // The script does not run before the answer.
    let first = rows(&mut h, 1, dir.path());
    assert_eq!(keys(&first), vec!["http:api.example.com", "proc:say"]);
    assert!(
        !h.seen
            .iter()
            .any(|e| matches!(e, Event::Console { .. } | Event::Ready { .. }))
    );
    h.send(Request::Consent {
        instance: 1,
        grants: vec![first[1].answer(true)],
        remember: true,
    });
    h.line("said hi");
    h.ready(1);

    // The same asks again: the stored answers count, the denied one too.
    assert!(rows(&mut h, 2, dir.path()).is_empty());
    assert!(
        h.seen
            .iter()
            .any(|e| matches!(e, Event::Console { instance: 2, line } if line.text == "said hi"))
    );

    // An edited expression is another ask. Only that row is asked, and a refusal is a refusal.
    write(dir.path(), &[("space.toml", &consent_manifest(".*"))]);
    assert_eq!(keys(&rows(&mut h, 3, dir.path())), vec!["proc:say"]);
    h.send(Request::Consent {
        instance: 3,
        grants: vec![],
        remember: false,
    });
    let line = h.line("refused");
    assert!(
        line.text
            .starts_with("refused true proc: the command `say` was denied by the user"),
        "{}",
        line.text
    );
    // That answer was not remembered.
    assert_eq!(keys(&rows(&mut h, 4, dir.path())), vec!["proc:say"]);
}

#[test]
fn deny_all_runs_the_space_without_its_powers() {
    let dir = consent_space("hi");
    let mut h = Harness::new(Policy::DenyAll);
    h.run(1, dir.path());
    assert!(h.seen.iter().any(
        |e| matches!(e, Event::Console { line, .. } if line.text.starts_with("refused true"))
    ));
    assert!(!h.seen.iter().any(|e| matches!(e, Event::Consent { .. })));
}
