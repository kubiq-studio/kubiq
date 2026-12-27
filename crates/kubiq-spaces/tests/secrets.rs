//! The secrets of a space and the requests with a connection: what the script, a server and other
//! code cannot get out of them. Each server is on 127.0.0.1, at a port that the manifest names.

mod common;

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::{Harness, space};
use kubiq_spaces::api;
use kubiq_spaces::bundle::Bundle;
use kubiq_spaces::connections::{Connection, Connections, Incoming, Outgoing};
use kubiq_spaces::grants::{Asker, Grants, Policy};
use kubiq_spaces::host::data_dir;
use kubiq_spaces::picks;
use kubiq_spaces::powers::{self, CallError, Code, Env};
use kubiq_spaces::proto::{Event, Held, Request};
use kubiq_spaces::secrets::{VALUE_CAP, VALUES_CAP, Vault};
use kubiq_spaces::services::{Caller, Live, Services};
use kubiq_spaces::workbench::Desk;
use serde_json::{Value, json};

fn manifest(rest: &str) -> String {
    common::manifest(rest).replace("api = \"0.1\"", "api = \"0.5\"")
}

#[derive(Default)]
struct Memory {
    values: Mutex<BTreeMap<(String, String), String>>,
    /// Stands for a keychain that does not open.
    locked: Mutex<bool>,
}

impl Memory {
    fn open(&self) -> Result<(), String> {
        match *self.locked.lock().unwrap() {
            true => Err("the keychain is locked".into()),
            false => Ok(()),
        }
    }
}

impl Vault for Memory {
    fn usable(&self) -> Result<(), String> {
        self.open()
    }
    fn get(&self, caller: &Caller, name: &str) -> Result<Option<String>, String> {
        self.open()?;
        let key = (caller.identity.clone(), name.to_string());
        Ok(self.values.lock().unwrap().get(&key).cloned())
    }
    fn set(&self, caller: &Caller, name: &str, value: &str) -> Result<(), String> {
        self.open()?;
        let key = (caller.identity.clone(), name.to_string());
        self.values.lock().unwrap().insert(key, value.into());
        Ok(())
    }
    fn delete(&self, caller: &Caller, name: &str) -> Result<(), String> {
        self.open()?;
        let key = (caller.identity.clone(), name.to_string());
        self.values.lock().unwrap().remove(&key);
        Ok(())
    }
}

/// The code in `bundle`, with its data under `root`, as the host opens it.
fn env(bundle: &Path, root: &Path, vault: &Arc<Memory>, policy: Policy) -> Env {
    let bundle = Arc::new(Bundle::folder(bundle).unwrap());
    let manifest = bundle.manifest().unwrap();
    let dir = data_dir(root, &manifest.space.id, &bundle.identity());
    let grants = Grants::load(&manifest, &dir, policy, &Asker::default());
    Env {
        bundle,
        manifest,
        line: api::newest(api::lines()),
        grants,
        data: dir.join("files"),
        project: None,
        home: None,
        desk: Desk::default(),
        services: Services {
            vault: Some(vault.clone()),
            ..Services::default()
        },
        live: Arc::new(Live::new(dir)),
        dialogs: Default::default(),
    }
}

struct World {
    bundle: tempfile::TempDir,
    root: tempfile::TempDir,
    vault: Arc<Memory>,
    env: Env,
}

fn world(permissions: &str) -> World {
    let bundle = space(&[("space.toml", &manifest(permissions)), ("src/main.ts", "")]);
    let root = tempfile::tempdir().unwrap();
    let vault = Arc::new(Memory::default());
    let env = env(bundle.path(), root.path(), &vault, Policy::AllowAll);
    World {
        bundle,
        root,
        vault,
        env,
    }
}

impl World {
    fn call(&self, op: &str, args: Value) -> Result<Value, CallError> {
        powers::run(&self.env, op, &args)
    }
    fn set(&self, name: &str, value: &str) {
        self.call("secrets.set", json!({"name": name, "value": value}))
            .unwrap();
    }
}

type Heard = Arc<Mutex<Vec<(String, String, String)>>>;

/// A server that says back the header `x-key` and the body, in the form that the path names. It
/// keeps the path, the header and the body of each request.
fn serve(other: u16) -> (u16, Heard) {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let port = server.server_addr().to_ip().unwrap().port();
    let heard = Heard::default();
    let keep = heard.clone();
    std::thread::spawn(move || {
        for mut request in server.incoming_requests() {
            let path = request.url().to_string();
            let mut body = String::new();
            let _ = request.as_reader().read_to_string(&mut body);
            let key = request.headers().iter().find(|h| h.field.equiv("x-key"));
            let key = key.map(|h| h.value.to_string()).unwrap_or_default();
            keep.lock()
                .unwrap()
                .push((path.clone(), key.clone(), body.clone()));
            let (status, text, location) = match path.as_str() {
                "/away" => (307, String::new(), format!("http://127.0.0.1:{other}/end")),
                "/leak" => (302, String::new(), format!("/end?key={key}")),
                "/refused" => (302, String::new(), format!("http://{key}.example/")),
                "/json" => (200, json!([key, body]).to_string(), key),
                _ => (200, format!("{key} {body}"), String::new()),
            };
            let mut response = tiny_http::Response::from_string(text).with_status_code(status);
            if !location.is_empty() {
                let name = if status == 200 { "X-Echo" } else { "Location" };
                response.add_header(tiny_http::Header::from_bytes(name, location).unwrap());
            }
            let _ = request.respond(response);
        }
    });
    (port, heard)
}

/// Two hosts in `[permissions.http]`. The secret `key` goes to the first one only, also in a body.
fn two(port: u16, other: u16) -> String {
    format!(
        "[permissions.http]\nhosts = [\"127.0.0.1:{port}\", \"127.0.0.1:{other}\", \"example.org\"]\n[[permissions.secrets]]\nname = \"key\"\nbody = true\nhosts = [\"127.0.0.1:{port}\"]\n[[permissions.secrets]]\nname = \"open\"\nhosts = [\"example.org\"]\n"
    )
}

const MARK: &str = "{{secret:key}}";

#[test]
fn a_value_goes_to_its_host_and_never_comes_back() {
    let (port, heard) = serve(0);
    let w = world(&two(port, 1));
    let secret = "k\"1\"/é+v";
    let fetch = |path: &str, init: Value| {
        let mut args = init;
        args["url"] = json!(format!("http://127.0.0.1:{port}{path}"));
        args["method"] = json!("POST");
        w.call("http.fetch", args)
    };
    let e = fetch("/", json!({"body": MARK})).unwrap_err();
    assert_eq!(e.code, Code::NotFound, "{}", e.message);
    w.set("key", secret);
    assert_eq!(
        w.call("secrets.has", json!({"name": "key"})),
        Ok(json!(true))
    );

    let answer = fetch("/", json!({"body": format!("a={MARK}&b={MARK}")})).unwrap();
    assert_eq!(answer["body"], " a=…&b=…");
    let last = || heard.lock().unwrap().last().unwrap().clone();
    assert_eq!(last().2, format!("a={secret}&b={secret}"));

    // A header has no quotes, no break and no letter outside ASCII.
    let bad = fetch("/", json!({"headers": {"X-Key": MARK}})).unwrap_err();
    assert!(bad.message.contains("header cannot have"), "{bad:?}");
    w.set("key", "tok-12345");
    let answer = fetch(
        "/json",
        json!({"headers": {"X-Key": format!("Bearer {MARK}")}}),
    )
    .unwrap();
    assert_eq!(answer["headers"]["x-echo"], "Bearer …");
    assert!(!answer.to_string().contains("12345"), "{answer}");
    assert_eq!(last().1, "Bearer tok-12345");

    // It is gone at the next call.
    w.call("secrets.delete", json!({"name": "key"})).unwrap();
    assert_eq!(
        w.call("secrets.has", json!({"name": "key"})),
        Ok(json!(false))
    );
    assert!(fetch("/", json!({"body": MARK})).is_err());
}

#[test]
fn a_value_with_quotes_and_breaks_stays_one_text_in_json() {
    let (port, heard) = serve(0);
    let w = world(&two(port, 1));
    let secret = "a\"b\\c\nd\", \"admin\": \"1";
    w.set("key", secret);
    let url = format!("http://127.0.0.1:{port}/json");
    for kind in [
        "application/json; charset=utf-8",
        "application/vnd.api+json",
    ] {
        let body = json!({ "key": MARK }).to_string();
        let answer = w
            .call(
                "http.fetch",
                json!({"url": url, "method": "POST", "body": body, "headers": {"content-type": kind}}),
            )
            .unwrap();
        let got = heard.lock().unwrap().last().unwrap().2.clone();
        let got: Value = serde_json::from_str(&got).unwrap();
        assert_eq!(got, json!({ "key": secret }));
        let said = answer["body"].as_str().unwrap();
        assert!(!said.contains("admin"), "{said}");
    }
    // Without a JSON type it goes in as it is. With a break it never goes into a header.
    let raw = json!({"url": url, "method": "POST", "body": MARK});
    w.call("http.fetch", raw).unwrap();
    assert_eq!(heard.lock().unwrap().last().unwrap().2, secret);
    for smuggled in ["x\r\nX-Admin: 1", "xxx\nyyy", "xxxx\0"] {
        w.set("key", smuggled);
        let count = heard.lock().unwrap().len();
        let e = w.call(
            "http.fetch",
            json!({"url": url, "headers": {"X-Key": MARK}}),
        );
        assert!(e.unwrap_err().message.contains("line break"));
        assert_eq!(heard.lock().unwrap().len(), count);
    }
}

#[test]
fn a_mark_works_only_for_a_host_of_the_secret() {
    let (other, far) = serve(0);
    let (port, near) = serve(other);
    let w = world(&two(port, other));
    w.set("key", "tok-12345");
    w.set("open", "tok-67890");
    let key = json!({"X-Key": MARK});
    let fetch = |url: String, headers: &Value| {
        w.call("http.fetch", json!({"url": url, "headers": headers}))
    };
    // Granted to `http`, and not to the secret.
    let e = fetch(format!("http://127.0.0.1:{other}/"), &key).unwrap_err();
    assert_eq!(
        (e.code, e.permission.as_deref()),
        (Code::NotGranted, Some("secrets"))
    );
    // The first host may have it. The one that it names may not, and gets no request.
    let e = fetch(format!("http://127.0.0.1:{port}/away"), &key).unwrap_err();
    assert_eq!(
        (e.code, e.permission.as_deref()),
        (Code::NotGranted, Some("secrets"))
    );
    assert_eq!(near.lock().unwrap().len(), 1);
    assert!(far.lock().unwrap().is_empty());
    // A header that does not follow to another host takes its mark with it.
    let auth = json!({"Authorization": MARK});
    fetch(format!("http://127.0.0.1:{port}/away"), &auth).unwrap();
    assert_eq!(far.lock().unwrap().len(), 1);
    // A host of the secret, but in the open.
    let e = fetch(
        "http://example.org/".into(),
        &json!({"X-Key": "{{secret:open}}"}),
    );
    assert!(e.unwrap_err().message.contains("https only"));

    // A server that puts the value into the next address does not show it to the script.
    let answer = fetch(format!("http://127.0.0.1:{port}/leak"), &key).unwrap();
    assert_eq!(answer["url"], format!("http://127.0.0.1:{port}/end?key=…"));
    let e = fetch(format!("http://127.0.0.1:{port}/refused"), &key).unwrap_err();
    assert!(!e.message.contains("12345"), "{}", e.message);
}

#[test]
fn a_mark_in_a_wrong_place_sends_nothing() {
    let (port, heard) = serve(0);
    let w = world(&two(port, 1));
    w.set("key", "tok-12345");
    let base = format!("http://127.0.0.1:{port}");
    let mut large = json!({"url": base, "method": "POST"});
    large["body"] = json!(MARK.repeat(VALUE_CAP));
    let cases = [
        (json!({"url": format!("{base}/?k={MARK}")}), "in the URL"),
        (
            json!({"url": format!("{base}/?k=%7B%7Bsecret:key%7D%7D")}),
            "in the URL",
        ),
        (
            json!({"url": base, "headers": {MARK: "x"}}),
            "name of a header",
        ),
        (
            json!({"url": base, "headers": {"X-Key": "{{secret:nope}}"}}),
            "not in the manifest: `nope`",
        ),
        (
            json!({"url": base, "headers": {"X-Key": "{{secret:key"}}),
            "no end",
        ),
        (
            json!({"url": base, "headers": {"X-Key": MARK, "Accept-Encoding": "zstd"}}),
            "cannot have the header",
        ),
        (
            json!({"url": base, "headers": {"X-Key": MARK, "range": "bytes=0-3"}}),
            "cannot have the header",
        ),
    ];
    for (args, want) in cases {
        let e = w.call("http.fetch", args.clone()).unwrap_err();
        assert!(e.message.contains(want), "{args}: {}", e.message);
    }
    w.set("key", &"v".repeat(VALUE_CAP));
    assert_eq!(
        w.call("http.fetch", large).unwrap_err().code,
        Code::TooLarge
    );
    assert!(heard.lock().unwrap().is_empty());
}

#[test]
fn a_value_has_limits_and_a_closed_keychain_says_so() {
    let w = world(&two(1, 2));
    let set = |value: &str| w.call("secrets.set", json!({"name": "key", "value": value}));
    assert!(set("").is_err() && set("abc").is_err());
    assert_eq!(
        set(&"v".repeat(VALUE_CAP + 1)).unwrap_err().code,
        Code::TooLarge
    );
    set(&"v".repeat(VALUE_CAP)).unwrap();
    // Nothing gives a value back.
    for op in ["secrets.get", "secrets.use", "secrets.list"] {
        assert!(w.call(op, json!({"name": "key"})).is_err());
    }
    *w.vault.locked.lock().unwrap() = true;
    for (op, args) in [
        (
            "secrets.set",
            json!({"name": "key", "value": "long enough"}),
        ),
        ("secrets.has", json!({"name": "key"})),
        ("secrets.delete", json!({"name": "key"})),
        (
            "http.fetch",
            json!({"url": "http://127.0.0.1:1/", "headers": {"X-Key": MARK}}),
        ),
    ] {
        let e = w.call(op, args).unwrap_err();
        assert_eq!(e.message, "secrets: the keychain is locked", "{op}");
    }
}

const TWO: &str = "[permissions.http]\nhosts = [\"a.example\"]\n[[permissions.secrets]]\nname = \"key\"\nlabel = \"The key\"\nhosts = [\"a.example\"]\n[[permissions.secrets]]\nname = \"old\"\nhosts = [\"a.example\"]\n";
const SCRIPT: &str = r#"import { secrets } from "kubiq";
const all = ["key", "old"].map((n) => secrets.has(n).catch(() => "none"));
console.log("has", JSON.stringify(await Promise.all(all)));
"#;

fn card(h: &mut Harness, instance: u64) -> (usize, Vec<Held>) {
    h.send(Request::Permissions {
        instance,
        open: true,
    });
    match h.wait(|e| matches!(e, Event::Consent { .. })) {
        Event::Consent { rows, held, .. } => (rows.len(), held),
        _ => unreachable!(),
    }
}

/// The card lists what has a value, also after its row left the manifest, and removes it. The
/// keychain can wait for a person, and the space goes on.
#[test]
fn the_user_sees_each_secret_and_removes_it() {
    let vault = Arc::new(Memory::default());
    let mut h = Harness::with(Policy::AllowAll, |options| {
        options.services.vault = Some(vault.clone());
    });
    let dir = space(&[("space.toml", &manifest(TWO)), ("src/main.ts", SCRIPT)]);
    let data = common::data_of(h.data.path(), "test.space", dir.path());
    let env = env(dir.path(), h.data.path(), &vault, Policy::AllowAll);
    for name in ["key", "old"] {
        let args = json!({"name": name, "value": format!("tok-of-{name}")});
        powers::run(&env, "secrets.set", &args).unwrap();
    }
    let names = std::fs::read_to_string(data.join("secrets.json")).unwrap();
    assert!(
        names.contains("old") && !names.contains("tok-of"),
        "{names}"
    );

    h.run(1, dir.path());
    let said = |h: &Harness, text: &str| {
        let hit = |e: &Event| matches!(e, Event::Console { line, .. } if line.text.contains(text));
        assert!(h.seen.iter().any(hit), "{}", h.dump());
    };
    said(&h, "has [true,true]");
    let (_, held) = card(&mut h, 1);
    let seen: Vec<_> = held
        .iter()
        .map(|h| (h.kind.as_str(), h.label.as_str(), h.detail.as_str()))
        .collect();
    let old = ("Secret", "old", "a.example");
    let key = ("Secret", "key", "a.example \u{b7} Description: The key");
    assert_eq!(seen, [key, old]);

    // While the keychain waits, the loop of the space answers.
    let waits = vault.values.lock().unwrap();
    h.send(Request::Unpick {
        instance: 1,
        key: held[0].key.clone(),
    });
    h.send(Request::Permissions {
        instance: 1,
        open: false,
    });
    h.send(Request::Eval {
        instance: 1,
        source: "console.log('still here')".into(),
        ask: None,
    });
    h.line("still here");
    drop(waits);
    let gone = Instant::now() + Duration::from_secs(10);
    while vault.values.lock().unwrap().len() > 1 {
        assert!(Instant::now() < gone);
        std::thread::sleep(Duration::from_millis(5));
    }

    // The manifest asks for nothing now. The secret is still on the card.
    h.close(1);
    common::write(dir.path(), &[("space.toml", &manifest(""))]);
    h.run(2, dir.path());
    said(&h, "has [\"none\",\"none\"]");
    assert!(matches!(
        h.seen.iter().rfind(|e| matches!(e, Event::Opened { .. })),
        Some(Event::Opened { keeps: true, .. })
    ));
    let (rows, held) = card(&mut h, 2);
    assert_eq!((rows, held.len()), (0, 1));
    assert_eq!(held[0].detail, "not used now \u{b7} a.example");

    // A keychain that does not open keeps the secret, and the card says so.
    *vault.locked.lock().unwrap() = true;
    let key = held[0].key.clone();
    let unpick = || Request::Unpick {
        instance: 2,
        key: key.clone(),
    };
    h.send(unpick());
    let Event::Consent { held, .. } = h.wait(|e| matches!(e, Event::Consent { .. })) else {
        unreachable!()
    };
    assert_eq!(held.len(), 1);
    let toast = |e: &Event| matches!(e, Event::Toast { text, .. } if text.contains("not removed"));
    assert!(h.seen.iter().any(toast));
    *vault.locked.lock().unwrap() = false;
    h.send(unpick());
    let gone = Instant::now() + Duration::from_secs(10);
    while std::fs::read_to_string(data.join("secrets.json")).unwrap() != "[]" {
        assert!(Instant::now() < gone);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(vault.values.lock().unwrap().is_empty());
}

/// A value that the keychain did not take leaves no name.
#[test]
fn a_refused_value_is_not_on_the_card() {
    let w = world(&two(1, 2));
    *w.vault.locked.lock().unwrap() = true;
    let args = json!({"name": "key", "value": "long enough"});
    assert!(w.call("secrets.set", args).is_err());
    let names = std::fs::read_to_string(w.env.live.picks.dir().join("secrets.json")).unwrap();
    assert_eq!(names, "[]");
}

#[test]
fn other_code_with_the_same_id_has_other_secrets() {
    let w = world(&two(1, 2));
    w.set("key", "tok-12345");
    let copy = space(&[("space.toml", &manifest(&two(1, 2))), ("src/main.ts", "")]);
    let other = env(copy.path(), w.root.path(), &w.vault, Policy::AllowAll);
    let has = |env: &Env| powers::run(env, "secrets.has", &json!({"name": "key"}));
    assert_eq!(has(&other), Ok(json!(false)));
    powers::run(&other, "secrets.delete", &json!({"name": "key"})).unwrap();
    assert_eq!(has(&w.env), Ok(json!(true)));
    // The same code finds it again.
    let again = env(w.bundle.path(), w.root.path(), &w.vault, Policy::AllowAll);
    assert_eq!(has(&again), Ok(json!(true)));
    // After a no of the user the value is there, and no call reaches it.
    let denied = env(w.bundle.path(), w.root.path(), &w.vault, Policy::DenyAll);
    assert_eq!(has(&denied).unwrap_err().code, Code::Denied);
}

/// A service that keeps the header `x-key` and the body of a request, and gives them to the next one.
fn keeper() -> (u16, Arc<Mutex<String>>) {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let port = server.server_addr().to_ip().unwrap().port();
    let kept = Arc::new(Mutex::new(String::new()));
    let keep = kept.clone();
    std::thread::spawn(move || {
        for mut request in server.incoming_requests() {
            let mut kept = keep.lock().unwrap();
            if request.method() == &tiny_http::Method::Post {
                let key = request.headers().iter().find(|h| h.field.equiv("x-key"));
                *kept = key.map(|h| h.value.to_string()).unwrap_or_default();
                let _ = request.as_reader().read_to_string(&mut kept);
            }
            let said = match request.method() {
                tiny_http::Method::Post => "kept".to_string(),
                _ => kept.clone(),
            };
            let _ = request.respond(tiny_http::Response::from_string(said));
        }
    });
    (port, kept)
}

/// A connection of the user to the same service.
struct Notes(&'static str, Arc<Mutex<String>>);

impl Connections for Notes {
    fn list(&self) -> Result<Vec<Connection>, String> {
        Ok(vec![Connection {
            id: "c1".into(),
            provider: self.0.into(),
            ..Connection::default()
        }])
    }
    fn fetch(&self, _: &str, _: Outgoing) -> Result<Incoming, CallError> {
        let kept = self.1.lock().unwrap().clone();
        Ok(Incoming {
            status: 200,
            url: "https://notes.example/1".into(),
            headers: [("x-note".to_string(), kept.clone())].into(),
            body: kept,
        })
    }
}

fn keeps(port: u16, more: &str) -> String {
    format!(
        "[permissions.http]\nhosts = [\"127.0.0.1:{port}\"]\n[[permissions.secrets]]\nname = \"key\"\nhosts = [\"127.0.0.1:{port}\"]\n{more}"
    )
}

/// The user selected the connection `c1` for `row`.
fn select(w: &World, row: &str) {
    let stamp = w.env.grants.stamp(row);
    let kept = json!([{"kind": "connection", "id": "c1", "row": row, "stamp": stamp, "label": ""}]);
    let dir = w.env.live.picks.dir();
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join(picks::FILE), kept.to_string()).unwrap();
}

/// The attack: store the value as a text of the service, and read that text in the next call.
#[test]
fn a_service_that_keeps_a_text_gives_no_value_back() {
    let (port, kept) = keeper();
    let url = format!("http://127.0.0.1:{port}/note");
    let store = |w: &World, init: Value| {
        let mut args = init;
        args["url"] = json!(url);
        args["method"] = json!("POST");
        w.call("http.fetch", args)
    };
    let read = |w: &World| {
        w.call("http.fetch", json!({"url": url}))
            .unwrap()
            .to_string()
    };

    // A header only, when the manifest says no more.
    let w = world(&keeps(port, ""));
    w.set("key", "tok-of-ada");
    let e = store(&w, json!({"body": format!("note={MARK}")})).unwrap_err();
    assert_eq!(
        (e.code, e.permission.as_deref()),
        (Code::NotGranted, Some("secrets"))
    );
    assert!(e.message.contains("body = true"), "{}", e.message);
    assert_eq!(*kept.lock().unwrap(), "");
    store(&w, json!({"headers": {"X-Key": MARK}})).unwrap();
    assert_eq!(*kept.lock().unwrap(), "tok-of-ada");
    let said = read(&w);
    assert!(said.contains('…') && !said.contains("ada"), "{said}");

    // With `body = true` the open space does not hear it either, and not by another way.
    let mut w = world(&keeps(
        port,
        "body = true\n[[permissions.connections]]\nprovider = \"gitea\"\n",
    ));
    w.env.services.connections = Some(Arc::new(Notes("gitea", kept.clone())));
    w.set("key", "tok-of-bob");
    store(&w, json!({"body": format!("note={MARK}")})).unwrap();
    assert_eq!(*kept.lock().unwrap(), "note=tok-of-bob");
    // A new value does not free the old one.
    w.set("key", "another-one");
    let said = read(&w);
    assert!(said.contains("note=…") && !said.contains("bob"), "{said}");
    select(&w, "connections:gitea:read");
    let answer = w
        .call(
            "connections.fetch",
            json!({"connection": "c1", "path": "/1"}),
        )
        .unwrap()
        .to_string();
    assert!(
        answer.contains("note=…") && !answer.contains("bob"),
        "{answer}"
    );
    assert!(!format!("{:?}", w.env).contains("bob"));
}

/// Each value that went out costs memory and time, so a script cannot send new ones without end.
#[test]
fn a_space_sends_only_so_many_values() {
    let (port, _) = keeper();
    let w = world(&keeps(port, ""));
    let send = |n: usize| {
        w.set("key", &format!("value-{n}"));
        let url = format!("http://127.0.0.1:{port}/");
        w.call(
            "http.fetch",
            json!({"url": url, "headers": {"X-Key": MARK}}),
        )
    };
    for n in 0..VALUES_CAP {
        send(n).unwrap();
    }
    send(0).unwrap();
    let e = send(VALUES_CAP).unwrap_err();
    assert!(e.message.contains("different values"), "{}", e.message);
}

/// With the token of an administrator `sudo` acts as another user of GitLab.
#[test]
fn a_request_to_gitlab_acts_as_its_own_user() {
    let mut w = world("[[permissions.connections]]\nprovider = \"gitlab\"\naccess = \"write\"\n");
    w.env.services.connections = Some(Arc::new(Notes("gitlab", Arc::default())));
    select(&w, "connections:gitlab:write");
    let send = |path: &str, body: &str| {
        let args = json!({"connection": "c1", "path": path, "method": "POST", "body": body});
        w.call("connections.fetch", args)
    };
    send("/issues?q=sudo", "title=x").unwrap();
    for (path, body) in [
        ("/issues?SUDO=root", ""),
        ("/issues", r#"{"sudo": "root"}"#),
    ] {
        let e = send(path, body).unwrap_err();
        assert_eq!(e.code, Code::NotGranted, "{path} {body}");
        assert!(e.message.contains("another user"), "{}", e.message);
    }
}
