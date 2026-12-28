//! A sign-in from a space: the dialog, the endpoint on this machine, and what the script gets.

mod common;

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};

use common::{Harness, manifest, space, worker, write};
use kubiq_spaces::host::Policy;
use kubiq_spaces::proto::{Chosen, Event, PickWhat, Request};
use kubiq_spaces::scopes::SpaceScope;
use kubiq_spaces::testing::{Setup, run as run_tests};

const IDP: &str = "[[permissions.oidc]]\nname = \"idp\"\nhosts = [\"login.a.com\"]\n";

fn toml(rest: &str) -> String {
    manifest(rest).replace("api = \"0.1\"", "api = \"0.6\"")
}

fn signs_in(permissions: &str) -> tempfile::TempDir {
    space(&[
        ("space.toml", &toml(permissions)),
        (
            "src/main.ts",
            r##"
import { oidc } from "kubiq";
const g = globalThis as any;
g.go = (name: string, more: any = {}) => {
  oidc.authorize("idp", { url: "https://login.a.com/authorize?p=one", clientId: "app", ...more }).then(
    (v) => { g.got = v; console.log(name, "gave", v.code, JSON.stringify(v.params)); },
    (e) => console.log(name, "threw", e.code, e.permission ?? "-", e.message),
  );
};
"##,
        ),
    ])
}

fn go(h: &Harness, name: &str, more: &str) {
    h.send(Request::Eval {
        instance: 1,
        source: format!("go('{name}', {more})"),
        ask: None,
    });
}

/// The dialog that opens next: its number, its origin and the parameters of the address.
#[track_caller]
fn asked(h: &mut Harness) -> (u64, String, BTreeMap<String, String>) {
    let Event::Pick { pick, ask, .. } = h.wait(|e| matches!(e, Event::Pick { .. })) else {
        unreachable!()
    };
    let PickWhat::SignIn { origin, url } = &ask.what else {
        panic!("{ask:?}")
    };
    assert!(!ask.what.keeps());
    assert!(!format!("{ask:?}").contains("code_challenge"));
    assert!(url.0.starts_with("https://login.a.com/authorize?p=one&"));
    let query = url.0.split_once('?').unwrap().1;
    let pairs = query.split('&').map(|p| p.split_once('=').unwrap());
    let decoded = |v: &str| {
        v.replace("%3A", ":")
            .replace("%2F", "/")
            .replace("%2D", "-")
    };
    let params = pairs.map(|(k, v)| (decoded(&k.replace("%5F", "_")), decoded(v)));
    let params = params.map(|(k, v)| (k, v.replace("%5F", "_").replace("%2E", ".")));
    (pick, origin.clone(), params.collect())
}

fn answer(h: &Harness, pick: u64, yes: bool) {
    h.send(Request::Picked {
        instance: 1,
        pick,
        chosen: Chosen(yes.then(|| "yes".into()).into_iter().collect()),
        remember: false,
        setup: None,
    });
}

/// What the browser does: one GET. The answer is the whole text.
fn get(redirect: &str, query: &str) -> String {
    let rest = redirect.strip_prefix("http://").unwrap();
    let (place, path) = rest.split_once('/').unwrap();
    let mut stream = TcpStream::connect(place).unwrap();
    write!(
        stream,
        "GET /{path}?{query} HTTP/1.1\r\nHost: {place}\r\n\r\n"
    )
    .unwrap();
    let mut out = String::new();
    stream.read_to_string(&mut out).unwrap();
    out
}

#[test]
fn a_sign_in_gives_the_code_to_the_script() {
    let dir = signs_in(IDP);
    let mut h = Harness::new(Policy::AllowAll);
    h.run(1, dir.path());
    go(
        &h,
        "in",
        "{ params: { prompt: 'login' }, reason: 'Load\\nyour list' }",
    );
    let (pick, origin, sent) = asked(&mut h);
    assert_eq!(origin, "https://login.a.com");
    assert_eq!(sent["response_type"], "code");
    assert_eq!(sent["client_id"], "app");
    assert_eq!(sent["scope"], "openid");
    assert_eq!(sent["prompt"], "login");
    assert_eq!(sent["code_challenge_method"], "S256");
    let redirect = &sent["redirect_uri"];
    assert!(redirect.starts_with("http://127.0.0.1:") && redirect.ends_with("/callback"));
    answer(&h, pick, true);

    // An idle connection of the browser, another path and a wrong state do not end the sign-in.
    let place = redirect.strip_prefix("http://").unwrap();
    let _idle = TcpStream::connect(place.split_once('/').unwrap().0).unwrap();
    assert!(get(redirect, "code=evil&state=x").starts_with("HTTP/1.1 400"));
    assert!(get(&redirect.replace("callback", "favicon.ico"), "").starts_with("HTTP/1.1 404"));
    let state = &sent["state"];
    let page = get(redirect, &format!("code=c%2F1&iss=me&state={state}"));
    assert!(page.starts_with("HTTP/1.1 200"), "{page}");
    assert!(page.contains("Sign-in complete.") && !page.contains("c/1"));
    h.line(r#"in gave c/1 {"iss":"me"}"#);
    assert_eq!(h.eval(1, "got.redirectUri"), *redirect);
    assert_eq!(h.eval(1, "got.nonce"), sent["nonce"]);
    assert_eq!(h.eval(1, "got.codeVerifier.length"), "43");
    // The endpoint is gone with the sign-in.
    assert!(TcpStream::connect(place.split_once('/').unwrap().0).is_err());
}

#[test]
fn a_cancel_and_a_no_at_the_service_are_errors() {
    let dir = signs_in(IDP);
    let mut h = Harness::new(Policy::AllowAll);
    h.run(1, dir.path());
    go(&h, "a", "{}");
    let (pick, _, sent) = asked(&mut h);
    answer(&h, pick, false);
    h.line("a threw denied dialog");
    let place = sent["redirect_uri"].strip_prefix("http://").unwrap();
    assert!(TcpStream::connect(place.split_once('/').unwrap().0).is_err());

    for (error, want) in [
        ("access_denied", "threw denied oidc"),
        ("invalid_scope", "threw failed -"),
    ] {
        go(&h, "b", "{}");
        let (pick, _, sent) = asked(&mut h);
        answer(&h, pick, true);
        let query = format!("error={error}&state={}", sent["state"]);
        let page = get(&sent["redirect_uri"], &query);
        assert!(page.contains("did not complete"), "{page}");
        assert!(h.line(want).text.contains(error));
    }
    go(&h, "late", "{ timeoutMs: 100 }");
    let (pick, _, _) = asked(&mut h);
    answer(&h, pick, true);
    h.line("late threw timeout");
}

#[test]
fn a_call_that_is_not_allowed_opens_no_dialog() {
    let dir = signs_in(IDP);
    let mut h = Harness::new(Policy::AllowAll);
    h.run(1, dir.path());
    for (more, want) in [
        ("{ url: 'https://evil.com/a' }", "threw not-granted oidc"),
        ("{ url: 'http://login.a.com/a' }", "https://"),
        ("{ params: { state: 'x' } }", "`state`"),
        ("{ params: { redirect_uri: 'x' } }", "`redirect_uri`"),
    ] {
        go(&h, "x", more);
        assert!(h.line("x threw").text.contains(want), "{more}");
    }
    assert!(!h.seen.iter().any(|e| matches!(e, Event::Pick { .. })));

    let mut no = Harness::new(Policy::DenyAll);
    no.run(1, dir.path());
    go(&no, "no", "{}");
    no.line("no threw denied oidc");
    let mut none = Harness::new(Policy::AllowAll);
    let bare = signs_in("");
    none.run(1, bare.path());
    go(&none, "none", "{}");
    none.line("none threw not-granted oidc");
}

#[test]
fn the_card_says_what_a_sign_in_gives() {
    let dir = signs_in(&format!(
        "[permissions.http]\nhosts = [\"api.a.com\"]\n{IDP}"
    ));
    let mut h = Harness::new(Policy::Ask);
    h.open(1, dir.path());
    let rows = h.card(1).unwrap();
    let row = rows.iter().find(|r| r.key == "oidc:idp").unwrap();
    assert_eq!(row.scopes, [SpaceScope::Oidc]);
    for part in ["login.a.com", "http://127.0.0.1/callback", "api.a.com"] {
        assert!(row.text.contains(part), "{}", row.text);
    }
}

/// A service can want the exact address. Then the port can be taken, also by the sign-in before.
#[test]
fn a_fixed_port_is_free_again_for_the_next_sign_in() {
    let holder = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = holder.local_addr().unwrap().port();
    let row = format!("{IDP}redirect = \"http://localhost:{port}/cb\"\n");
    let dir = signs_in(&row);
    let mut h = Harness::new(Policy::AllowAll);
    h.run(1, dir.path());
    go(&h, "busy", "{}");
    let why = h.line("busy threw").text;
    assert!(why.contains(&format!("the port {port}")), "{why}");
    drop(holder);

    go(&h, "one", "{}");
    let (pick, _, first) = asked(&mut h);
    assert_eq!(first["redirect_uri"], format!("http://localhost:{port}/cb"));
    answer(&h, pick, true);
    // The dialog is closed now, so a second one may open. It ends the first sign-in.
    h.eval(1, "1");
    std::thread::sleep(std::time::Duration::from_millis(200));
    go(&h, "two", "{}");
    let (pick, _, second) = asked(&mut h);
    let said = |e: &Event| matches!(e, Event::Console { line, .. } if line.text.contains("one threw failed - A newer"));
    if !h.seen.iter().any(said) {
        h.wait(said);
    }
    answer(&h, pick, true);
    let to = &second["redirect_uri"];
    assert!(get(to, &format!("code=a&state={}", first["state"])).starts_with("HTTP/1.1 400"));
    get(to, &format!("code=b&state={}", second["state"]));
    h.line("two gave b");
}

#[test]
fn the_endpoint_goes_with_the_space() {
    let dir = signs_in(IDP);
    let mut h = Harness::new(Policy::AllowAll);
    h.run(1, dir.path());
    go(&h, "in", "{}");
    let (pick, _, sent) = asked(&mut h);
    answer(&h, pick, true);
    let place = sent["redirect_uri"].strip_prefix("http://").unwrap();
    let place = place.split_once('/').unwrap().0;
    TcpStream::connect(place).unwrap();
    h.close(1);
    let gone = |_| {
        std::thread::sleep(std::time::Duration::from_millis(50));
        TcpStream::connect(place).is_err()
    };
    assert!((0..40).any(gone));
}

#[test]
fn a_test_of_an_author_stands_for_the_service() {
    let dir = space(&[
        ("space.toml", &toml(IDP)),
        (
            "src/main.ts",
            r##"
import { commands, oidc } from "kubiq";
commands.add({ id: "in", title: "Sign in", run: () => {
  oidc.authorize("idp", { url: "https://login.a.com/a", clientId: "app" })
    .then((v) => console.log("code", v.code), (e) => console.log("no", e.permission));
} });
"##,
        ),
    ]);
    write(
        dir.path(),
        &[(
            "tests/a.json",
            r#"{ "allow": true, "steps": [
              {"command": "in"}, {"signIn": {"code": "c 1"}}, {"expect": {"console": "code c 1"}},
              {"command": "in"}, {"signIn": false}, {"expect": {"console": "no dialog"}}
            ] }"#,
        )],
    );
    let setup = Setup {
        worker: worker(),
        ..Setup::default()
    };
    let report = run_tests(dir.path(), None, &setup).unwrap();
    assert!(report.cases[0].passed, "{report:?}");
}
