//! The origin of a page and its bridge, spoken to over a plain socket. No browser is needed here.

mod common;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

use common::*;
use kubiq_spaces::host::{HtmlMode, Policy};
use kubiq_spaces::package;
use kubiq_spaces::proto::{Event, Level, Request};
use serde_json::{Value, json};

fn origin(policy: Policy) -> Harness {
    Harness::with(policy, |o| {
        o.html_host = None;
        o.html = HtmlMode::Origin;
        o.watch = false;
    })
}

/// `http://127.0.0.1:<port>/<token>/<page>`, in parts.
#[derive(Clone, Debug)]
struct Url {
    host: String,
    token: String,
    page: String,
}

fn url(h: &mut Harness, surface: &str) -> Url {
    let find = |e: &Event| match e {
        Event::Html {
            surface: s, url, ..
        } if s == surface => Some(url.clone()),
        _ => None,
    };
    let text = h
        .seen
        .iter()
        .rev()
        .find_map(find)
        .unwrap_or_else(|| find(&h.wait(|e| find(e).is_some())).unwrap());
    let rest = text.strip_prefix("http://").unwrap();
    let mut parts = rest.splitn(3, '/').map(String::from);
    let mut next = || parts.next().unwrap();
    Url {
        host: next(),
        token: next(),
        page: next(),
    }
}

struct Answer {
    status: u16,
    head: String,
    body: Vec<u8>,
}

impl Answer {
    fn header(&self, name: &str) -> Option<&str> {
        self.head.lines().find_map(|l| {
            let (n, v) = l.split_once(':')?;
            n.eq_ignore_ascii_case(name).then(|| v.trim())
        })
    }
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

/// Send a request as it is written, with `Host` first unless `headers` has one.
fn ask(host: &str, method: &str, path: &str, headers: &[(&str, &str)], body: &[u8]) -> Answer {
    let mut s = TcpStream::connect(host).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let mut head = format!("{method} {path} HTTP/1.1\r\nConnection: close\r\n");
    if !headers.iter().any(|(n, _)| *n == "Host") {
        head.push_str(&format!("Host: {host}\r\n"));
    }
    for (n, v) in headers {
        head.push_str(&format!("{n}: {v}\r\n"));
    }
    if !body.is_empty() {
        head.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    s.write_all(format!("{head}\r\n").as_bytes()).unwrap();
    // A refusal can come before the body is read, and then the rest of it has nowhere to go.
    let _ = s.write_all(body);
    let mut r = BufReader::new(s);
    let mut head = String::new();
    while r.read_line(&mut head).unwrap() > 2 {}
    let status = head[9..12].parse().unwrap();
    let mut bytes = Vec::new();
    let _ = r.read_to_end(&mut bytes);
    let mut answer = Answer {
        status,
        head,
        body: bytes,
    };
    if answer.header("Transfer-Encoding") == Some("chunked") {
        let mut left = answer.body.as_slice();
        let mut whole = Vec::new();
        loop {
            let end = left.windows(2).position(|w| w == b"\r\n").unwrap();
            let n = usize::from_str_radix(std::str::from_utf8(&left[..end]).unwrap(), 16).unwrap();
            if n == 0 {
                break;
            }
            whole.extend(&left[end + 2..end + 2 + n]);
            left = &left[end + 4 + n..];
        }
        answer.body = whole;
    }
    answer
}

fn get(u: &Url, file: &str) -> Answer {
    ask(&u.host, "GET", &format!("/{}/{file}", u.token), &[], b"")
}

/// Load the page as a browser does. The answer is what the bridge starts from.
fn load(u: &Url) -> Value {
    let html = get(u, &u.page).text();
    let from = html.find("application/json\">").expect("no boot data") + 18;
    let to = from + html[from..].find("</script>").unwrap();
    serde_json::from_str(&html[from..to]).unwrap()
}

fn post(u: &Url, load: u64, ack: u64, messages: Value) -> Answer {
    let body = json!({"load": load, "ack": ack, "messages": messages}).to_string();
    let origin = format!("http://{}", u.host);
    ask(
        &u.host,
        "POST",
        &format!("/{}/_kubiq/send", u.token),
        &[("Origin", &origin), ("Content-Type", "application/json")],
        body.as_bytes(),
    )
}

/// The stream of a page, read event by event.
struct Stream(BufReader<TcpStream>);

impl Stream {
    fn open(u: &Url, load: u64, last: Option<u64>) -> Stream {
        let mut s = TcpStream::connect(&u.host).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let last = last
            .map(|n| format!("Last-Event-ID: {n}\r\n"))
            .unwrap_or_default();
        write!(
            s,
            "GET /{}/_kubiq/events?load={load} HTTP/1.1\r\nHost: {}\r\n{last}\r\n",
            u.token, u.host
        )
        .unwrap();
        let mut r = BufReader::new(s);
        let mut head = String::new();
        while r.read_line(&mut head).unwrap() > 2 {}
        assert!(
            head.starts_with("HTTP/1.1 200") && head.contains("text/event-stream"),
            "{head}"
        );
        Stream(r)
    }
    fn line(&mut self, prefix: &str) -> String {
        loop {
            let mut line = String::new();
            assert!(self.0.read_line(&mut line).unwrap() > 0, "the stream ended");
            if let Some(rest) = line.strip_prefix(prefix) {
                return rest.trim_end().to_string();
            }
        }
    }
    fn next(&mut self) -> (u64, Value) {
        let id = self.line("id: ").parse().unwrap();
        (id, serde_json::from_str(&self.line("data: ")).unwrap())
    }
}

const PAGE: &str = "import { ui } from 'kubiq';\nexport const page = ui.html('p', 'web/index.html', { data: { text: '</script><b>' } });\n";

fn site() -> tempfile::TempDir {
    let dir = space(&[
        (
            "src/main.ts",
            &format!("{PAGE}ui.html('q', 'web/index.html');\n"),
        ),
        (
            "web/index.html",
            "<!doctype html>\n<html><head>\n<title>x</title></head><body></body></html>",
        ),
        ("web/deep/a b.js", "export const a = 1;"),
        ("web/.secret", "no"),
        ("web/data.bin", "\0"),
        ("vendor/lib.mjs", "export default 1"),
        ("assets/x.svg", "<svg xmlns='http://www.w3.org/2000/svg'/>"),
        ("other/x.js", "no"),
        ("notes.txt", "no"),
    ]);
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        symlink("../src/main.ts", dir.path().join("web/inside.js")).unwrap();
        symlink("/etc/passwd", dir.path().join("web/outside.txt")).unwrap();
        symlink("/etc", dir.path().join("assets/etc")).unwrap();
        symlink("../assets/x.svg", dir.path().join("web/fine.svg")).unwrap();
    }
    dir
}

#[test]
fn the_origin_serves_the_page_and_nothing_else() {
    let dir = site();
    let mut h = origin(Policy::AllowAll);
    h.run(1, dir.path());
    let u = url(&mut h, "p");

    let page = get(&u, "web/index.html");
    assert_eq!(page.status, 200);
    let html = page.text();
    let (link, title) = (
        html.find("page.css").unwrap(),
        html.find("<title>").unwrap(),
    );
    assert!(link < title && html.starts_with("<!doctype html>\n<html><head><link"));
    assert_eq!(html.matches('\n').count(), 2, "the lines moved: {html}");
    assert!(!html.contains("</script><b>"), "the data left its element");
    assert_eq!(load(&u)["data"]["text"], "</script><b>");

    let csp = page.header("Content-Security-Policy").unwrap().to_string();
    assert!(!html.contains("nonce") && !csp.contains("nonce"));
    let map = html
        .split("<script type=\"importmap\">")
        .nth(1)
        .unwrap()
        .split("</script>")
        .next()
        .unwrap();
    let digest = {
        use base64::Engine;
        use sha2::Digest;
        base64::engine::general_purpose::STANDARD.encode(sha2::Sha256::digest(map))
    };
    for part in [
        "default-src 'none'",
        &format!("script-src 'self' 'sha256-{digest}';"),
        "connect-src 'self';",
        "img-src 'self' data: blob:;",
        "object-src 'none'",
        "base-uri 'none'",
        "form-action 'none'",
        "frame-ancestors 'none'",
        "frame-src 'none'",
        "sandbox allow-scripts allow-same-origin allow-forms",
    ] {
        assert!(csp.contains(part), "no `{part}` in {csp}");
    }
    assert!(!csp.contains("unsafe-eval") && !csp.contains('*'));
    assert_eq!(page.header("Cache-Control"), Some("no-store"));
    assert_eq!(page.header("X-Content-Type-Options"), Some("nosniff"));
    assert_eq!(page.header("Referrer-Policy"), Some("no-referrer"));
    assert_eq!(page.header("Access-Control-Allow-Origin"), None);

    for (file, mime) in [
        ("web/deep/a%20b.js", "text/javascript; charset=utf-8"),
        ("vendor/lib.mjs", "text/javascript; charset=utf-8"),
        ("assets/x.svg", "image/svg+xml"),
        ("web/data.bin", "application/octet-stream"),
        ("_kubiq/page.js", "text/javascript; charset=utf-8"),
        ("_kubiq/page.css", "text/css; charset=utf-8"),
    ] {
        let a = get(&u, file);
        assert_eq!(
            (a.status, a.header("Content-Type")),
            (200, Some(mime)),
            "{file}"
        );
        assert!(a.header("Content-Security-Policy").is_some());
    }
    #[cfg(unix)]
    assert_eq!(get(&u, "web/fine.svg").status, 200);

    for file in [
        "space.toml",
        "src/main.ts",
        "notes.txt",
        "other/x.js",
        "web/.secret",
        "web/%2esecret",
        "web/../src/main.ts",
        "web/%2e%2e/src/main.ts",
        "web%2f..%2fsrc/main.ts",
        "web/..%5csrc/main.ts",
        "/etc/passwd",
        "%2fetc/passwd",
        "web/inside.js",
        "web/outside.txt",
        "assets/etc/passwd",
        "web",
        "web/",
        "",
        "web/none.js",
        "web/%ff",
        "_kubiq/other",
    ] {
        assert_eq!(get(&u, file).status, 404, "{file}");
    }

    let path = format!("/{}/web/index.html", u.token);
    let with = |headers: &[(&str, &str)]| ask(&u.host, "GET", &path, headers, b"").status;
    let port = u.host.split(':').nth(1).unwrap();
    // A name that was pointed at this machine, and the other spellings of it.
    assert_eq!(with(&[("Host", &format!("evil.example:{port}"))]), 403);
    assert_eq!(with(&[("Host", &format!("localhost:{port}"))]), 403);
    assert_eq!(with(&[("Host", "127.0.0.1")]), 403);
    assert_eq!(with(&[("Host", &u.host), ("Host", "evil.example")]), 403);
    assert_eq!(with(&[("Origin", "http://evil.example")]), 403);
    assert_eq!(with(&[("Origin", "null")]), 403);
    assert_eq!(with(&[("Sec-Fetch-Site", "cross-site")]), 403);
    assert_eq!(with(&[("Sec-Fetch-Site", "same-site")]), 403);
    assert_eq!(
        with(&[("Sec-Fetch-Site", "none"), ("Sec-Fetch-Dest", "image")]),
        403
    );
    assert_eq!(
        with(&[("Sec-Fetch-Site", "none"), ("Sec-Fetch-Dest", "document")]),
        200
    );
    assert_eq!(
        with(&[
            ("Sec-Fetch-Site", "same-origin"),
            ("Sec-Fetch-Dest", "iframe")
        ]),
        403
    );
    assert_eq!(with(&[("Service-Worker", "script")]), 403);
    assert_eq!(ask(&u.host, "PUT", &path, &[], b"x").status, 405);

    // Two surfaces: two origins, two tokens, and neither opens the other.
    let q = url(&mut h, "q");
    assert!(q.host != u.host && q.token != u.token && u.token.len() == 64);
    let crossed = Url {
        host: q.host.clone(),
        ..u.clone()
    };
    assert_eq!(get(&crossed, "web/index.html").status, 404);
    assert_eq!(post(&crossed, 1, 0, json!([])).status, 404);
}

#[test]
fn a_page_gets_the_files_of_the_line_of_its_script() {
    let main = "import { ui } from 'kubiq';\nui.html('p', 'web/index.html');\n";
    let files = [("src/main.ts", main), ("web/index.html", "")];
    let (old, new) = (space(&files), space(&files));
    let toml = manifest("").replace("api = \"0.1\"", "api = \"1.0\"");
    write(new.path(), &[("space.toml", &toml)]);
    let mut h = Harness::with(Policy::AllowAll, |o| {
        o.html_host = None;
        o.html = HtmlMode::Origin;
        o.lines = two_lines();
    });
    h.run(1, old.path());
    let first = url(&mut h, "p");
    h.run(2, new.path());
    let second = url(&mut h, "p");
    assert!(get(&first, "_kubiq/page.js").text().contains("space"));
    assert_eq!(
        get(&second, "_kubiq/page.js").text(),
        "/* the page of 1.0 */"
    );
    assert_eq!(
        get(&second, "_kubiq/page.css").text(),
        "/* the style of 1.0 */"
    );
}

#[test]
fn a_package_serves_the_same_page() {
    let dir = space(&[
        ("src/main.ts", PAGE),
        ("web/index.html", "<h1>x</h1>"),
        ("web/a.js", "1"),
    ]);
    let out = dir.path().join("p.kubiqspace");
    package::pack(dir.path(), Some(&out)).unwrap();
    let mut h = origin(Policy::AllowAll);
    h.run(1, &out);
    let u = url(&mut h, "p");
    assert!(get(&u, "web/index.html").text().ends_with("<h1>x</h1>"));
    assert_eq!(get(&u, "web/a.js").status, 200);
    for file in [
        "src/main.ts",
        "space.toml",
        "SHA256SUMS",
        "web/../src/main.ts",
    ] {
        assert_eq!(get(&u, file).status, 404, "{file}");
    }
}

#[test]
fn a_page_needs_a_folder_of_its_own() {
    let dir = space(&[
        ("src/page.html", ""),
        ("index.html", ""),
        (
            "src/main.ts",
            "import { ui } from 'kubiq';\nfor (const p of ['index.html', 'src/page.html']) {\n  try { ui.html(p, p); console.log('served', p); } catch (e: any) { console.log(e.message); }\n}\n",
        ),
    ]);
    let mut h = origin(Policy::AllowAll);
    h.run(1, dir.path());
    assert!(
        h.dump()
            .contains("The page `index.html` must be in a folder")
    );
    assert!(
        h.dump()
            .contains("The page `src/page.html` must be in a folder")
    );
}

#[test]
fn a_library_is_checked_for_a_page_too() {
    let lib = "export default 1";
    let sha = kubiq_spaces::grants::sha256_hex(lib.as_bytes());
    let toml = manifest(&format!(
        "[libs]\ngood = {{ path = \"vendor/good.mjs\", sha256 = \"{sha}\" }}\nbad = {{ path = \"vendor/bad.mjs\", sha256 = \"{sha}\" }}\nloose = {{ path = \"vendor/loose.mjs\" }}\nhidden = {{ path = \"src/hidden.mjs\", sha256 = \"{sha}\" }}\n"
    ));
    let dir = space(&[
        ("space.toml", &toml),
        ("src/main.ts", PAGE),
        ("src/hidden.mjs", lib),
        ("web/index.html", ""),
        ("vendor/good.mjs", lib),
        ("vendor/bad.mjs", "export default 2"),
        ("vendor/loose.mjs", lib),
    ]);
    let mut h = origin(Policy::AllowAll);
    h.run(1, dir.path());
    let u = url(&mut h, "p");
    let warned = h.seen.iter().any(|e| {
        matches!(e, Event::Console { line, .. } if line.level == Level::System && line.text.contains("libs.loose has no sha256"))
    });
    assert!(warned, "{}", h.dump());

    let html = get(&u, "web/index.html").text();
    let map = html.split("<script type=\"importmap\">").nth(1).unwrap();
    let map = map.split("</script>").next().unwrap();
    let map: Value = serde_json::from_str(map).unwrap();
    assert_eq!(
        map["imports"]["good"],
        format!("/{}/vendor/good.mjs", u.token)
    );
    assert!(map["imports"].get("hidden").is_none(), "{map}");
    assert_eq!(get(&u, "vendor/good.mjs").status, 200);
    assert_eq!(get(&u, "vendor/bad.mjs").status, 403);
    h.line("The library `bad`");

    std::fs::write(dir.path().join("vendor/bad.mjs"), lib).unwrap();
    let refused = package::pack(dir.path(), None).unwrap_err().to_string();
    assert!(refused.contains("libs.loose has no sha256"), "{refused}");
}

#[test]
fn a_page_reaches_only_what_the_user_granted() {
    let toml = manifest(
        "[web]\nconnect = [\"https://api.example.com\", \"wss://live.example.com:9\"]\nresource = [\"https://cdn.example.com\"]\n",
    );
    let dir = space(&[
        ("space.toml", &toml),
        ("src/main.ts", PAGE),
        ("web/index.html", ""),
    ]);
    let csp = |h: &mut Harness| {
        let u = url(h, "p");
        let a = get(&u, "web/index.html");
        a.header("Content-Security-Policy").unwrap().to_string()
    };
    let mut h = origin(Policy::AllowAll);
    h.run(1, dir.path());
    let all = csp(&mut h);
    assert!(all.contains("connect-src 'self' https://api.example.com wss://live.example.com:9;"));
    assert!(all.contains("img-src 'self' data: blob: https://cdn.example.com;"));
    assert!(all.contains("script-src 'self' 'sha256-"));

    let mut h = origin(Policy::Ask);
    h.open(1, dir.path());
    let Event::Consent { rows, .. } = h.wait(|e| matches!(e, Event::Consent { .. })) else {
        unreachable!()
    };
    assert_eq!(rows.len(), 3);
    h.send(Request::Consent {
        instance: 1,
        grants: rows
            .iter()
            .map(|r| r.answer(r.key == "web:connect:https://api.example.com"))
            .collect(),
        remember: false,
    });
    h.ready(1);
    let some = csp(&mut h);
    assert!(
        some.contains("connect-src 'self' https://api.example.com;"),
        "{some}"
    );
    assert!(!some.contains("live.example") && !some.contains("cdn.example"));

    for bad in [
        "*",
        "https:",
        "https://*.example.com",
        "http://localhost",
        "https://a.b; x",
    ] {
        let toml = manifest(&format!("[web]\nconnect = [\"{bad}\"]\n"));
        write(dir.path(), &[("space.toml", &toml)]);
        let mut h = origin(Policy::AllowAll);
        h.open(1, dir.path());
        assert!(h.crashed(1).contains("web.connect"), "{bad}");
    }
}

#[test]
fn the_bridge_keeps_order_and_loses_nothing() {
    let dir = space(&[
        (
            "src/main.ts",
            &format!(
                "{PAGE}for (let i = 0; i < 50; i++) page.emit('n', i);\nconst got: number[] = [];\npage.on('m', (v: number) => {{ got.push(v); }});\npage.expose('add', async (a: number, b: number) => a + b);\npage.expose('fail', () => {{ throw new RangeError('too far'); }});\n(globalThis as any).got = got;\n(globalThis as any).more = (a: number, b: number) => {{ for (let i = a; i < b; i++) page.emit('n', i); }};\n"
            ),
        ),
        ("web/index.html", ""),
    ]);
    let mut h = origin(Policy::AllowAll);
    h.run(1, dir.path());
    let u = url(&mut h, "p");
    let boot = load(&u);
    assert_eq!(
        (boot["load"].as_u64(), &boot["base"]),
        (Some(1), &json!(format!("/{}/", u.token)))
    );

    // What the script said before the page loaded is there. The stream is then cut in the middle.
    let mut seen = Vec::new();
    let mut take = |s: &mut Stream, n: usize| {
        let mut last = 0;
        for _ in 0..n {
            let (id, m) = s.next();
            assert_eq!(m["name"], "n");
            seen.push(m["data"].as_u64().unwrap());
            last = id;
        }
        last
    };
    let mut s = Stream::open(&u, 1, None);
    let last = take(&mut s, 20);
    drop(s);
    h.eval(1, "more(50, 80)");
    let mut s = Stream::open(&u, 1, Some(last));
    let last = take(&mut s, 60);
    // A second stream takes over, and the first one ends.
    let mut second = Stream::open(&u, 1, Some(last));
    loop {
        let mut line = String::new();
        s.0.read_line(&mut line).unwrap();
        assert!(!line.starts_with("data: {"));
        if line == "0\r\n" {
            break;
        }
    }
    h.eval(1, "more(80, 90)");
    take(&mut second, 10);
    assert_eq!(seen, (0..90).collect::<Vec<u64>>());

    // To the script: a number that came before is skipped, so a batch can be sent again.
    let emit = |n: u64| json!([n, {"k": "emit", "name": "m", "data": n}]);
    let a = post(&u, 1, last, json!([emit(1), emit(2), emit(3)]));
    assert_eq!(
        (a.status, a.text().contains("\"accepted\":3")),
        (200, true),
        "{}",
        a.text()
    );
    post(&u, 1, last, json!([emit(2), emit(3), emit(4)]));
    // The answer to a post says that the host has the batch. The script gets it a moment later.
    let end = Instant::now() + Duration::from_secs(20);
    let mut got = h.eval(1, "got.join()");
    while got != "1,2,3,4" && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(20));
        got = h.eval(1, "got.join()");
    }
    assert_eq!(got, "1,2,3,4");

    let call = |s: u64, id: u64, name: &str, args: Value| json!([s, {"k": "call", "id": id, "name": name, "args": args}]);
    post(
        &u,
        1,
        last,
        json!([
            call(5, 7, "add", json!([2, 3])),
            call(6, 8, "fail", json!([])),
            call(7, 9, "none", json!([]))
        ]),
    );
    let mut answers: Vec<Value> = (0..3).map(|_| second.next().1).collect();
    answers.sort_by_key(|a| a["id"].as_u64());
    assert_eq!(
        answers[0],
        json!({"t": "answer", "id": 7, "ok": true, "value": 5})
    );
    assert_eq!(answers[1]["error"], "RangeError: too far");
    assert!(
        answers[2]["error"]
            .as_str()
            .unwrap()
            .contains("exposes no function")
    );

    // The console of the page, without the secret in its address.
    let text = format!("see http://{}/{}/web/a.js", u.host, u.token);
    post(
        &u,
        1,
        0,
        json!([[8, {"k": "log", "level": "warn", "text": text, "place": "web/a.js:3:7"}]]),
    );
    let line = h.line("see ");
    assert_eq!(
        (line.level, line.text.as_str()),
        (Level::Warn, "see web/a.js")
    );
    assert_eq!(line.origin.as_deref(), Some("web/a.js:3:7"));

    // Another load of the page. What the old document says has no place any more.
    assert_eq!(load(&u)["load"], 2);
    assert_eq!(post(&u, 1, 0, json!([emit(9)])).status, 410);
    assert_eq!(post(&u, 2, 0, json!([emit(1)])).status, 200);

    // What is not a message, and who may not send one.
    let path = format!("/{}/_kubiq/send", u.token);
    let own = format!("http://{}", u.host);
    let body = br#"{"load":2,"ack":0,"messages":[]}"#;
    let send =
        |headers: &[(&str, &str)], body: &[u8]| ask(&u.host, "POST", &path, headers, body).status;
    let json_type = ("Content-Type", "application/json");
    assert_eq!(send(&[("Origin", &own), json_type], body), 200);
    assert_eq!(send(&[json_type], body), 403);
    assert_eq!(
        send(&[("Origin", "http://127.0.0.1:1"), json_type], body),
        403
    );
    assert_eq!(
        send(&[("Origin", &own), ("Content-Type", "text/plain")], body),
        403
    );
    assert_eq!(send(&[("Origin", &own), json_type], b"{"), 400);
    let huge = vec![b' '; kubiq_spaces::html::origin::BODY_CAP + 1];
    assert_eq!(send(&[("Origin", &own), json_type], &huge), 413);

    // The page hears that the space has closed.
    let mut s = Stream::open(&u, 2, None);
    h.send(Request::Close { instance: 1 });
    s.line("event: bye");
    h.wait(|e| matches!(e, Event::Closed { .. }));
}

#[test]
fn a_flood_is_slowed_and_arrives_whole() {
    let dir = space(&[
        (
            "src/main.ts",
            &format!(
                "{PAGE}let n = 0, bad = 0;\npage.on('m', (v: number) => {{ if (v !== ++n) bad++; }});\n"
            ),
        ),
        ("web/index.html", ""),
    ]);
    let mut h = origin(Policy::AllowAll);
    h.run(1, dir.path());
    let u = url(&mut h, "p");
    load(&u);
    const N: u64 = 1_200;
    let began = Instant::now();
    let mut accepted = 0;
    while accepted < N {
        let batch: Vec<Value> = (accepted + 1..=N.min(accepted + 256))
            .map(|s| json!([s, {"k": "emit", "name": "m", "data": s}]))
            .collect();
        let a: Value = serde_json::from_slice(&post(&u, 1, 0, json!(batch)).body).unwrap();
        accepted = a["accepted"].as_u64().unwrap();
        std::thread::sleep(Duration::from_millis(a["wait"].as_u64().unwrap()));
    }
    let took = began.elapsed();
    assert!(
        took > Duration::from_millis(900),
        "{N} messages passed in {took:?}"
    );
    h.line("It is slowed down.");
    let until = Instant::now() + WAIT;
    while h.eval(1, "n + ' ' + bad") != format!("{N} 0") {
        assert!(Instant::now() < until, "{}", h.dump());
    }

    // Console lines have a lower limit, and the rest is counted.
    std::thread::sleep(Duration::from_millis(1_000));
    let lines: Vec<Value> = (1..=300)
        .map(|i| json!([N + i, {"k": "log", "level": "log", "text": format!("line {i}")}]))
        .collect();
    post(&u, 1, 0, json!(lines));
    std::thread::sleep(Duration::from_millis(100));
    post(
        &u,
        1,
        0,
        json!([[N + 301, {"k": "log", "level": "log", "text": "after"}]]),
    );
    let lost = h.line("console lines of the page were dropped");
    let lost: u64 = lost.text.split(' ').next().unwrap().parse().unwrap();
    assert!((50..=100).contains(&lost), "{lost}");
}

#[test]
fn a_reload_moves_the_page_and_a_failed_one_does_not() {
    let main = |text: &str| format!("{PAGE}page.on('m', () => console.log('{text} heard'));\n");
    let dir = space(&[("src/main.ts", &main("one")), ("web/index.html", "")]);
    let mut h = origin(Policy::AllowAll);
    h.run(1, dir.path());
    let first = url(&mut h, "p");
    load(&first);
    let hello = |s: u64| json!([[s, {"k": "emit", "name": "m"}]]);
    post(&first, 1, 0, hello(1));
    h.line("one heard");

    write(
        dir.path(),
        &[(
            "src/main.ts",
            &format!("{}throw new Error('no');\n", main("broken")),
        )],
    );
    h.send(Request::Reload { instance: 1 });
    h.line("The last version that loaded still runs.");
    assert_eq!(post(&first, 1, 0, hello(2)).status, 200);
    h.line("one heard");

    write(dir.path(), &[("src/main.ts", &main("two"))]);
    h.send(Request::Reload { instance: 1 });
    h.wait(|e| matches!(e, Event::Ready { reload: true, .. }));
    let second = url(&mut h, "p");
    assert_ne!(first.token, second.token);
    load(&second);
    post(&second, 1, 0, hello(1));
    h.line("two heard");
    // The server of the old page is gone.
    let until = Instant::now() + WAIT;
    while TcpStream::connect(&first.host).is_ok() {
        assert!(Instant::now() < until, "the old origin still listens");
        std::thread::sleep(Duration::from_millis(20));
    }
}
