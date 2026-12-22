use std::collections::BTreeMap;

use kubiq_http::mask::Masker;
use kubiq_http::model::{
    Auth, Body, Defaults, Environment, KeyPlace, Pair, Param, ParamKind, Part, PartValue, RawKind,
    Request, Variable,
};
use kubiq_http::resolve::{
    Layer, Layers, PrepareError, PreparedBody, Scope, names, names_in, origin, prepare,
};
use kubiq_http::{curl, edit, read};

fn var(name: &str, value: &str) -> Variable {
    Variable {
        name: name.into(),
        value: value.into(),
        ..Default::default()
    }
}

fn map(list: &[(&str, &str)]) -> BTreeMap<String, String> {
    list.iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

fn scope(vars: &[(&str, &str)], secrets: &[(&str, &str)]) -> Scope {
    let request: Vec<_> = vars.iter().map(|(n, v)| var(n, v)).collect();
    let secrets = map(secrets);
    Scope::build(Layers {
        request: &request,
        secrets: Some(&secrets),
        ..Default::default()
    })
}

#[test]
fn layers_and_expansion() {
    let secret = |name: &str| Variable {
        name: name.into(),
        secret: true,
        ..Default::default()
    };
    let environments = [
        Environment {
            variables: vec![var("a", "env"), secret("pw"), secret("unset")],
            ..Default::default()
        },
        Environment {
            variables: vec![var("a", "base"), var("b", "base")],
            ..Default::default()
        },
    ];
    let folders = [
        Defaults {
            variables: vec![var("c", "outer"), var("b", "outer")],
            ..Default::default()
        },
        Defaults {
            variables: vec![var("c", "inner")],
            ..Default::default()
        },
    ];
    let machine = map(&[("a", "mine")]);
    let secrets = map(&[("pw", "hunter22")]);
    let built_in = map(&[("$uuid", "u"), ("c", "no")]);
    let scope = Scope::build(Layers {
        machine: Some(&machine),
        secrets: Some(&secrets),
        environments: &environments,
        folders: &folders,
        built_in: Some(&built_in),
        ..Default::default()
    });
    assert_eq!(scope.values["a"].layer, Layer::Machine);
    assert_eq!(scope.values["b"].text, "base");
    assert_eq!(scope.values["c"].text, "inner");
    assert_eq!(scope.unset_secrets, ["unset"]);
    let out = scope.expand("{{ a }}-{{$uuid}}-{{pw}} {\"x\":{}}").unwrap();
    assert_eq!(out.text, "mine-u-hunter22 {\"x\":{}}");
    assert_eq!(out.secrets, ["pw"]);
    assert_eq!(
        scope.expand("{{no}} {{unset}} {{no}}"),
        Err(vec!["no".into(), "unset".into()])
    );
    assert_eq!(names("{{a}} {{b}} {{a}}"), ["a", "b"]);
}

#[test]
fn nested_cycles_and_blow_up() {
    let s = scope(
        &[("h", "Bearer {{t}}"), ("x", "{{y}}"), ("y", "{{x}}")],
        &[("t", "tok")],
    );
    assert_eq!(s.expand("{{h}}").unwrap().secrets, ["t"]);
    assert_eq!(s.expand("{{x}}"), Err(vec!["x".into()]));
    let many: Vec<(String, String)> = (0..40)
        .map(|i| {
            (
                format!("v{i}"),
                format!("{{{{v{}}}}}{{{{v{}}}}}", i + 1, i + 1),
            )
        })
        .chain([("v40".to_string(), "xxxxxxxx".to_string())])
        .collect();
    let many: Vec<(&str, &str)> = many.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
    assert!(scope(&many, &[]).expand("{{v0}}").is_err());
}

fn request(url: &str) -> Request {
    Request {
        method: "get".into(),
        url: url.into(),
        ..Default::default()
    }
}

#[test]
fn prepared_request() {
    let collection = Defaults {
        headers: vec![
            Pair::new("X-A", "collection"),
            Pair::new("x-b", "collection"),
        ],
        auth: Auth::Bearer {
            token: "{{token}}".into(),
        },
        ..Default::default()
    };
    let folders = [Defaults {
        headers: vec![Pair::new("x-a", "folder")],
        ..Default::default()
    }];
    let mut r = request("{{host}}/users/:id/x?old=1#frag");
    r.method = "post".into();
    r.headers = vec![Pair::new("X-B", "{{pw}}")];
    r.params = vec![
        Param {
            kind: ParamKind::Path,
            pair: Pair::new("id", "a b/c"),
        },
        Param {
            kind: ParamKind::Query,
            pair: Pair::new("q", "{{pw}} &="),
        },
        Param {
            kind: ParamKind::Query,
            pair: Pair {
                disabled: true,
                ..Pair::new("off", "1")
            },
        },
    ];
    r.body = Body::Raw {
        kind: RawKind::Json,
        text: "{\"p\":\"{{pw}}\"}".into(),
    };
    let s = scope(
        &[("host", "api.test:8080/v1")],
        &[("pw", "s3cret"), ("token", "tkn")],
    );
    let p = prepare(&r, &folders, &collection, &s).unwrap();
    assert_eq!(p.method, "POST");
    assert_eq!(
        p.url,
        "http://api.test:8080/v1/users/a%20b%2Fc/x?q=s3cret%20%26%3D"
    );
    let headers: Vec<_> = p
        .headers
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    assert_eq!(
        headers,
        [
            ("x-a", "folder"),
            ("X-B", "s3cret"),
            ("Authorization", "Bearer tkn"),
            ("Content-Type", "application/json"),
        ]
    );
    assert_eq!(p.secret_headers, [1, 2]);
    assert!(p.secret_body);
    assert_eq!(p.secrets, ["pw", "token"]);
    assert_eq!(p.body, PreparedBody::Text("{\"p\":\"s3cret\"}".into()));
    assert_eq!(
        (p.timeout_ms, p.max_redirects, p.follow_redirects),
        (30_000, 5, true)
    );
    assert!(names_in(&r).contains(&"host".to_string()));
}

#[test]
fn prepare_auth_and_refusals() {
    let none = Defaults::default();
    let s = scope(&[("nl", "a\nb")], &[]);

    let mut r = request("https://u:p%40@h.test/x?a=1");
    let p = prepare(&r, &[], &none, &s).unwrap();
    assert_eq!(p.url, "https://h.test/x?a=1");
    assert_eq!(
        p.headers,
        [("Authorization".to_string(), "Basic dTpwQA==".to_string())]
    );
    assert_eq!(p.secret_headers, [0]);

    r.auth = Auth::ApiKey {
        key: "k".into(),
        value: "v w".into(),
        place: KeyPlace::Query,
    };
    assert!(
        prepare(&r, &[], &none, &s)
            .unwrap()
            .url
            .ends_with("?a=1&k=v%20w")
    );

    r.auth = Auth::Unsupported("oauth2".into());
    assert_eq!(
        prepare(&r, &[], &none, &s),
        Err(PrepareError::Auth("oauth2".into()))
    );
    r.auth = Auth::None;
    r.headers = vec![Pair::new("X", "{{nl}}")];
    assert!(matches!(
        prepare(&r, &[], &none, &s),
        Err(PrepareError::Header(_))
    ));
    r.headers = vec![Pair::new("X", "{{gone}}")];
    r.url = "{{base}}/x".into();
    assert_eq!(
        prepare(&r, &[], &none, &s),
        Err(PrepareError::Unresolved(vec!["gone".into(), "base".into()]))
    );
    for bad in ["ftp://x/y", "http://", "http://exa mple/"] {
        assert!(matches!(
            prepare(&request(bad), &[], &none, &s),
            Err(PrepareError::Url(_))
        ));
    }
}

#[test]
fn origins() {
    assert_eq!(
        origin("HTTPS://Good.COM:443/a").as_deref(),
        Some("https://good.com")
    );
    assert_eq!(
        origin("https://good.com@evil.com/").as_deref(),
        Some("https://evil.com")
    );
    assert_eq!(
        origin("http://[::1]:8080/x").as_deref(),
        Some("http://[::1]:8080")
    );
    assert_eq!(origin("http://a.test:80").as_deref(), Some("http://a.test"));
    assert_eq!(origin("good.com"), None);
}

#[test]
fn masking() {
    let secret = "p@ss word/+\"\n";
    let m = Masker::new([secret, "abc", "user:p@ss"]);
    for text in [
        "p@ss word/+\"\n",
        "p%40ss%20word%2F%2B%22%0A",
        "p%40ss+word%2f%2b%22%0a",
        "p@ss%20word/%2B%22%0A",
        "p@ss word\\/+\\\"\\n",
        "p\\u0040ss word/+\\u0022\\n",
        "cEBzcyB3b3JkLysiCg==",
        "cEBzcyB3b3JkLysiCg",
        "dXNlcjpwQHNz",
    ] {
        assert_eq!(m.mask(&format!("<é {text} é>")), "<é ••• é>", "{text:?}");
    }
    assert_eq!(m.mask("abc stays 100% + \\x"), "abc stays 100% + \\x");
    // A secret inside another, and two that overlap.
    let m = Masker::new(["word", "password1", "d1234"]);
    assert_eq!(m.mask("password1234 word"), "••• •••");
    assert_eq!(m.mask("wordword"), "••••••");
}

#[test]
fn curl_bash() {
    let r = curl::parse(
        "curl 'https://a.test/x/users?q=a%20b' \\\n  -H 'Accept: */*' -H \"Authorization: Bearer t\\$1\" \\\n  -H 'content-type: application/json' --data-raw $'{\"a\":\"it\\'s\\n\"}' --compressed -sSL -k --wat",
    )
    .unwrap();
    assert_eq!(r.method, "POST");
    assert_eq!(r.name, "POST users");
    assert_eq!(r.url, "https://a.test/x/users?q=a%20b");
    assert_eq!(r.params[0].pair, Pair::new("q", "a b"));
    assert_eq!(
        r.auth,
        Auth::Bearer {
            token: "t$1".into()
        }
    );
    assert_eq!(r.headers.len(), 2);
    assert_eq!(
        r.body,
        Body::Raw {
            kind: RawKind::Json,
            text: "{\"a\":\"it's\n\"}".into()
        }
    );
    assert_eq!(r.notes.len(), 2);

    let r = curl::parse("curl -XPUT --url=http://a.test -u me:p:w -d a=1 -d 'b=x+y' -b c=2 -A ua")
        .unwrap();
    assert_eq!(r.method, "PUT");
    assert_eq!(
        r.body,
        Body::Form(vec![Pair::new("a", "1"), Pair::new("b", "x y")])
    );
    assert_eq!(
        r.auth,
        Auth::Basic {
            username: "me".into(),
            password: "p:w".into()
        }
    );
    assert_eq!(
        r.headers,
        [Pair::new("Cookie", "c=2"), Pair::new("User-Agent", "ua")]
    );

    let r = curl::parse("curl -G http://a.test --data-urlencode 'q=a b&c'").unwrap();
    assert_eq!(r.method, "GET");
    assert_eq!(r.params[0].pair, Pair::new("q", "a b&c"));
    let r = curl::parse("curl -I http://a.test").unwrap();
    assert_eq!(r.method, "HEAD");
    let r = curl::parse("curl http://a.test -F 'f=@a.png;type=image/png' -F t=v").unwrap();
    assert!(matches!(&r.body, Body::Multipart(parts) if parts.len() == 2));
    let r = curl::parse("curl http://a.test --data-binary @f.bin --json '{}' ").unwrap();
    assert!(matches!(r.body, Body::File { .. }));
    assert!(curl::parse("curl 'x").is_err());
    assert!(curl::parse("curl -s").is_err());
    assert!(curl::parse("wget x").is_err());
    assert!(!curl::is_curl("curly"));
}

#[test]
fn curl_cmd() {
    let text = "curl ^\"https://a.test/x?a=1^&b=2^\" ^\r\n  -H ^\"accept: */*^\" ^\r\n  --data-raw ^\"^{^\\^\"a^\\^\":^\\^\"1^%^^\\^\"^}^\"";
    let r = curl::parse(text).unwrap();
    assert_eq!(r.url, "https://a.test/x?a=1&b=2");
    assert_eq!(r.headers, [Pair::new("accept", "*/*")]);
    assert_eq!(
        r.body,
        Body::Raw {
            kind: RawKind::Json,
            text: "{\"a\":\"1%^\"}".into()
        }
    );
}

#[test]
fn curl_round_trip() {
    let mut r = request("https://a.test/x");
    r.method = "PATCH".into();
    r.headers = vec![Pair::new("X-Q", "it's \"q\""), Pair::new("X-E", "")];
    r.body = Body::Raw {
        kind: RawKind::Text,
        text: "a\nb\u{1}'".into(),
    };
    let s = Scope::default();
    let prepared = prepare(&r, &[], &Defaults::default(), &s).unwrap();
    let parsed = curl::parse(&curl::write(&prepared)).unwrap();
    assert_eq!(parsed.method, "PATCH");
    assert_eq!(parsed.url, prepared.url);
    assert_eq!(parsed.body, r.body);
    assert_eq!(parsed.headers[..2], r.headers[..]);
    let written = read::request(&edit::write_request(&parsed)).unwrap();
    assert_eq!(written.body, r.body);
}

#[test]
fn a_secret_is_literal_text() {
    let s = scope(
        &[("h", "Bearer {{pw}}"), ("cd", "no")],
        &[("pw", "ab{{cd}}{{x}}")],
    );
    let out = s.expand("{{h}}").unwrap();
    assert_eq!(out.text, "Bearer ab{{cd}}{{x}}");
    assert_eq!(out.secrets, ["pw"]);
}

#[test]
fn large_bodies() {
    let mut r = request("http://a.test");
    let long = "x".repeat(9 * 1024 * 1024);
    r.body = Body::Raw {
        kind: RawKind::Text,
        text: format!("{long}{{{{id}}}}"),
    };
    let s = scope(&[("id", "7")], &[]);
    let sent = prepare(&r, &[], &Defaults::default(), &s).unwrap();
    assert_eq!(sent.body, PreparedBody::Text(format!("{long}7")));

    r.body = Body::Raw {
        kind: RawKind::Text,
        text: "{{id}}".into(),
    };
    assert_eq!(
        prepare(&r, &[], &Defaults::default(), &scope(&[("id", &long)], &[])),
        Err(PrepareError::TooLarge)
    );
}

#[test]
fn curl_escapes() {
    let body = |escaped: &str| {
        let text = format!("curl http://a.test -H 'Content-Type: text/plain' -d $'{escaped}'");
        match curl::parse(&text).unwrap().body {
            Body::Raw { text, .. } => text,
            other => panic!("{other:?}"),
        }
    };
    assert_eq!(body("a\\ud83d\\ude00b"), "a😀b");
    assert_eq!(body("\\ud83dx\\udE00"), "\\ud83dx\\udE00");
    assert_eq!(body("caf\\xc3\\xa9 \\303\\251"), "café é");
    assert_eq!(body("caf\\xe9\\n\\u00e9\\xZ"), "café\né\\xZ");
}

#[test]
fn curl_options_with_a_value() {
    let r = curl::parse("curl --retry-delay 5 --proxy-user u:pass localhost:8080/x").unwrap();
    assert_eq!(r.url, "localhost:8080/x");
    assert_eq!(r.notes.len(), 2);
    assert!(!r.notes.concat().contains("pass"));
}

#[test]
fn curl_file_types() {
    for (option, kind) in [
        ("-d @f", "application/x-www-form-urlencoded"),
        ("-d @f -H 'Content-Type: a/b'", "a/b"),
        ("--json @f", "application/json"),
        ("-T f", ""),
    ] {
        assert_eq!(
            curl::parse(&format!("curl http://a.test {option}"))
                .unwrap()
                .body,
            Body::File {
                path: "f".into(),
                content_type: kind.into()
            },
            "{option}"
        );
    }
}

#[test]
fn curl_form_text_is_no_file() {
    let part = |name: &str, value| Part {
        name: name.into(),
        value,
        content_type: Some("text/plain".into()),
        disabled: false,
    };
    let mut r = request("http://a.test");
    r.method = "POST".into();
    r.body = Body::Multipart(vec![
        part("t", PartValue::Text("@/etc/hosts".into())),
        part("u", PartValue::Text("<a\\b;type=\"x\"".into())),
        part("f", PartValue::Files(vec!["a,b;c.txt".into()])),
        part("g", PartValue::Files(vec!["plain.txt".into()])),
    ]);
    let prepared = prepare(&r, &[], &Defaults::default(), &Scope::default()).unwrap();
    let text = curl::write(&prepared);
    assert!(
        text.contains("-F 't=\"@/etc/hosts\";type=text/plain'"),
        "{text}"
    );
    assert!(
        text.contains("-F 'f=@\"a,b;c.txt\";type=text/plain'"),
        "{text}"
    );
    assert!(text.contains("-F 'g=@plain.txt;type=text/plain'"), "{text}");
    assert_eq!(curl::parse(&text).unwrap().body, r.body);
}
