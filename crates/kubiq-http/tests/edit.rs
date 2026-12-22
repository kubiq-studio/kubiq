use kubiq_http::edit::{self, Edit, EditError, Field};
use kubiq_http::model::{
    Auth, Body, Example, KeyPlace, Pair, Param, ParamKind, Part, PartValue, RawKind, Request,
    SavedResponse, Variable,
};
use kubiq_http::read;

const REQUEST: &str = r#"# The login request.
info:
  name: Login # shown in the tree
  type: http
  seq: 1

http:
  # where it goes
  method: POST
  url: "{{base_url}}/login"
  headers:
    - name: Accept
      value: application/json # always
      description: what we read
    # the next one is for tracing
    - name: X-Trace
      value: "1"
      disabled: true
  params:
    - name: v
      value: "2"
      type: query
  body:
    type: json
    data: |-
      {
        "user": "{{user}}"
      }
  auth: inherit

runtime:
  # keep me
  actions:
    - type: set-variable
      phase: after-response
      selector: { method: jsonq, expression: res.body.token }
      variable: { name: token, scope: environment }
  custom: [1, 2]

examples:
  # first
  - name: admin
    request:
      body: { type: json, data: '{ "user": "admin" }' }
  - name: wrong password
    request:
      url: "{{base_url}}/login"
    response:
      status: 401

docs: Logs a user in.
x-unknown: kept
"#;

fn apply(text: &str, edit: Edit) -> String {
    edit::apply(text, &edit).expect("the edit applies")
}

/// The lines that are only in one of the two texts, in order.
fn changed<'a>(old: &'a str, new: &'a str) -> (Vec<&'a str>, Vec<&'a str>) {
    let a: Vec<&str> = old.split_inclusive('\n').collect();
    let b: Vec<&str> = new.split_inclusive('\n').collect();
    let mut len = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            len[i][j] = if a[i] == b[j] {
                len[i + 1][j + 1] + 1
            } else {
                len[i + 1][j].max(len[i][j + 1])
            };
        }
    }
    let (mut i, mut j, mut gone, mut came) = (0, 0, Vec::new(), Vec::new());
    while i < a.len() || j < b.len() {
        if i < a.len() && j < b.len() && a[i] == b[j] {
            i += 1;
            j += 1;
        } else if j == b.len() || (i < a.len() && len[i + 1][j] >= len[i][j + 1]) {
            gone.push(a[i].trim_end_matches('\n'));
            i += 1;
        } else {
            came.push(b[j].trim_end_matches('\n'));
            j += 1;
        }
    }
    (gone, came)
}

fn field(example: Option<usize>, field: Field) -> Edit {
    Edit::Field { example, field }
}

#[test]
fn name_and_scalars_keep_comments() {
    let out = apply(REQUEST, Edit::Name("Sign in".into()));
    assert_eq!(
        changed(REQUEST, &out),
        (
            vec!["  name: Login # shown in the tree"],
            vec!["  name: Sign in # shown in the tree"]
        )
    );
    let out = apply(REQUEST, field(None, Field::Method("put".into())));
    assert_eq!(
        changed(REQUEST, &out),
        (vec!["  method: POST"], vec!["  method: PUT"])
    );
    let out = apply(REQUEST, field(None, Field::Url("http://x/y?a=1".into())));
    assert_eq!(
        changed(REQUEST, &out),
        (
            vec!["  url: \"{{base_url}}/login\""],
            vec!["  url: http://x/y?a=1"]
        )
    );
}

#[test]
fn headers_change_in_place() {
    let mut headers = read::request(REQUEST).unwrap().headers;
    headers[0].value = "text/plain".into();
    let out = apply(REQUEST, field(None, Field::Headers(headers.clone())));
    assert_eq!(
        changed(REQUEST, &out),
        (
            vec!["      value: application/json # always"],
            vec!["      value: text/plain # always"]
        )
    );

    headers[1].disabled = false;
    headers.push(Pair::new("X-New", "yes"));
    let out = apply(REQUEST, field(None, Field::Headers(headers.clone())));
    assert_eq!(read::request(&out).unwrap().headers, headers);
    assert!(out.contains("# the next one is for tracing"));
    assert!(out.contains("description: what we read"));

    headers.remove(0);
    let out = apply(REQUEST, field(None, Field::Headers(headers.clone())));
    assert_eq!(read::request(&out).unwrap().headers, headers);
    assert!(out.contains("# the next one is for tracing"));

    let out = apply(REQUEST, field(None, Field::Headers(Vec::new())));
    let (gone, came) = changed(REQUEST, &out);
    assert!(came.is_empty(), "{came:?}");
    assert_eq!(gone.first(), Some(&"  headers:"));
}

#[test]
fn params_body_auth_and_docs() {
    let params = vec![
        Param {
            kind: ParamKind::Query,
            pair: Pair::new("v", "3"),
        },
        Param {
            kind: ParamKind::Path,
            pair: Pair::new("id", "7"),
        },
    ];
    let out = apply(REQUEST, field(None, Field::Params(params.clone())));
    assert_eq!(read::request(&out).unwrap().params, params);
    assert_eq!(changed(REQUEST, &out).0, vec!["      value: \"2\""]);

    let body = Body::Raw {
        kind: RawKind::Json,
        text: "{\n  \"user\": \"b\"\n}\n".into(),
    };
    let out = apply(REQUEST, field(None, Field::Body(body.clone())));
    assert_eq!(read::request(&out).unwrap().body, body);
    let (gone, came) = changed(REQUEST, &out);
    assert_eq!(gone, ["    data: |-", "        \"user\": \"{{user}}\""]);
    assert_eq!(came, ["    data: |", "        \"user\": \"b\""]);

    let out = apply(REQUEST, field(None, Field::Body(Body::None)));
    assert_eq!(read::request(&out).unwrap().body, Body::None);
    assert!(out.contains("  auth: inherit\n\nruntime:\n  # keep me\n"));

    let auth = Auth::ApiKey {
        key: "X-Key".into(),
        value: "{{key}}".into(),
        place: KeyPlace::Query,
    };
    let out = apply(REQUEST, Edit::Auth(auth.clone()));
    assert_eq!(read::request(&out).unwrap().auth, auth);
    assert_eq!(changed(REQUEST, &out).0, vec!["  auth: inherit"]);

    let out = apply(REQUEST, Edit::Docs("Line one.\nLine two: #x".into()));
    assert_eq!(read::request(&out).unwrap().docs, "Line one.\nLine two: #x");
    assert_eq!(changed(REQUEST, &out).0, vec!["docs: Logs a user in."]);
    assert!(out.ends_with("x-unknown: kept\n"));
    let out = apply(REQUEST, Edit::Docs(String::new()));
    assert_eq!(changed(REQUEST, &out).0, vec!["docs: Logs a user in."]);
}

#[test]
fn examples() {
    let new = Example {
        name: "third".into(),
        url: Some("{{base_url}}/x".into()),
        headers: Some(vec![Pair::new("A", "b")]),
        body: Some(Body::Form(vec![Pair::new("a", "1")])),
        ..Default::default()
    };
    let out = apply(REQUEST, Edit::AddExample(new.clone()));
    assert_eq!(read::request(&out).unwrap().examples[2], new);
    assert!(changed(REQUEST, &out).0.is_empty());

    let out = apply(
        REQUEST,
        Edit::RenameExample {
            at: 1,
            name: "bad".into(),
        },
    );
    assert_eq!(
        changed(REQUEST, &out),
        (vec!["  - name: wrong password"], vec!["  - name: bad"])
    );

    let out = apply(REQUEST, Edit::RemoveExample(1));
    let (gone, came) = changed(REQUEST, &out);
    assert_eq!(gone.len(), 5);
    assert!(came.is_empty());

    let out = apply(REQUEST, Edit::RemoveExample(0));
    assert_eq!(read::request(&out).unwrap().examples.len(), 1);
    assert!(out.contains("# first"));

    let response = SavedResponse {
        status: Some(200),
        status_text: "OK".into(),
        headers: vec![Pair::new("content-type", "application/json")],
        body_type: "json".into(),
        body: "{\n  \"ok\": true\n}".into(),
    };
    for at in [0, 1] {
        let out = apply(
            REQUEST,
            Edit::SetResponse {
                at,
                response: response.clone(),
            },
        );
        let read = read::request(&out).unwrap();
        assert_eq!(read.examples[at].response, Some(response.clone()));
        assert!(out.contains("# keep me"));
    }

    // A flow line becomes a block, and only that line goes.
    let body = Body::Raw {
        kind: RawKind::Json,
        text: "{}".into(),
    };
    let out = apply(REQUEST, field(Some(0), Field::Body(body.clone())));
    assert_eq!(read::request(&out).unwrap().examples[0].body, Some(body));
    assert_eq!(
        changed(REQUEST, &out).0,
        vec!["      body: { type: json, data: '{ \"user\": \"admin\" }' }"]
    );

    let out = apply(REQUEST, field(Some(1), Field::Body(Body::None)));
    assert_eq!(
        read::request(&out).unwrap().examples[1].body,
        Some(Body::None)
    );
    let out = apply(REQUEST, field(Some(1), Field::Headers(Vec::new())));
    assert_eq!(
        read::request(&out).unwrap().examples[1].headers,
        Some(Vec::new())
    );
    let out = apply(REQUEST, field(Some(0), Field::Method("get".into())));
    assert_eq!(
        read::request(&out).unwrap().examples[0].method.as_deref(),
        Some("GET")
    );

    assert_eq!(
        edit::apply(REQUEST, &Edit::RemoveExample(9)),
        Err(EditError::NoExample(9))
    );
}

#[test]
fn environment_variables() {
    let text = "name: dev\nvariables:\n  # the host\n  - name: base_url\n    value: http://localhost\n    description: here\n  - secret: true\n    name: password\n  - name: count\n    value: { type: number, data: \"5\" }\n";
    let mut list = read::environment(text).unwrap().variables;
    list[0].value = "http://other".into();
    list[2].value = "6".into();
    list.push(Variable {
        name: "token".into(),
        secret: true,
        ..Default::default()
    });
    let out = apply(text, Edit::EnvironmentVariables(list.clone()));
    assert_eq!(read::environment(&out).unwrap().variables, list);
    assert!(out.contains("# the host"));
    assert!(out.contains("description: here"));
    assert!(out.contains("type: number"));

    let empty = edit::new_environment("qa");
    let out = apply(&empty, Edit::EnvironmentVariables(list.clone()));
    assert_eq!(read::environment(&out).unwrap().variables, list);
    let out = apply(&out, Edit::EnvironmentVariables(Vec::new()));
    assert_eq!(out, empty);
}

#[test]
fn layouts() {
    // CRLF, no newline at the end, a sequence that is not indented, a one-line body.
    let text = "info:\r\n  name: a\r\nhttp:\r\n  method: GET\r\n  url: /x\r\n  headers:\r\n  - name: A\r\n    value: '1\r\n      2'\r\n  # end\r\n  - name: B\r\n    value: >\r\n      folded\r\n  body: { type: text, data: hi }";
    let mut headers = read::request(text).unwrap().headers;
    headers[0].value = "3".into();
    headers.push(Pair::new("C", "4"));
    let out = apply(text, field(None, Field::Headers(headers.clone())));
    assert_eq!(read::request(&out).unwrap().headers, headers);
    assert!(out.contains("# end\r\n"), "{out:?}");
    assert!(!out.replace("\r\n", "").contains('\n'));
    assert!(!out.ends_with('\n'));

    let out = apply(
        text,
        field(
            None,
            Field::Body(Body::Raw {
                kind: RawKind::Text,
                text: "yo".into(),
            }),
        ),
    );
    assert!(out.starts_with(&text[..text.find("  body").unwrap()]));

    // Flow at the top cannot be edited in place.
    assert_eq!(
        edit::apply("{ info: { name: a } }\n", &Edit::Name("b".into())),
        Err(EditError::Layout)
    );
    // Flow below the top is rewritten as a block.
    let out = apply(
        "# c\ninfo: { name: a, type: http, seq: 1 }\n",
        Edit::Name("b".into()),
    );
    assert_eq!(out, "# c\ninfo:\n  name: b\n  type: http\n  seq: 1\n");
    // No change, no rewrite.
    assert_eq!(apply(text, Edit::Name("a".into())), text);
    assert!(matches!(
        edit::apply("- a\n", &Edit::Name("b".into())),
        Err(EditError::Read(_))
    ));
}

const ODD: &[&str] = &[
    "",
    "true",
    "null",
    "12",
    "1.5e3",
    "0x1F",
    "1_000",
    "yes",
    "- x",
    "a: b",
    "a #b",
    "#",
    "{x}",
    "[x",
    "'q'",
    "\"q\"",
    "  lead",
    "trail  ",
    "\ttab",
    "a\tb",
    "a\r\nb",
    "bell\u{7}",
    "\u{2028}",
    "é ✓ 🚀",
    "line\nline",
    "line\nline\n",
    "line\n\n\n",
    "\n",
    "\nstart",
    "  indented\nnext",
    "\tindented\nnext",
    "a\n\n  \nb",
    "x\n# not a comment\n---\ny",
    "key: |\n  nested",
    "back\\slash \\n",
    "...",
];

#[test]
fn odd_text_round_trips() {
    for odd in ODD {
        let body = Body::Raw {
            kind: RawKind::Text,
            text: (*odd).into(),
        };
        let out = apply(REQUEST, field(None, Field::Body(body.clone())));
        assert_eq!(read::request(&out).unwrap().body, body, "{odd:?}\n{out}");
        assert!(out.contains("# keep me"), "{odd:?}");

        let headers = vec![Pair::new(*odd, *odd)];
        let out = apply(REQUEST, field(None, Field::Headers(headers.clone())));
        assert_eq!(read::request(&out).unwrap().headers, headers, "{odd:?}");

        let request = Request {
            name: (*odd).into(),
            method: "GET".into(),
            url: (*odd).into(),
            body: body.clone(),
            docs: (*odd).into(),
            auth: Auth::None,
            ..Default::default()
        };
        let written = edit::write_request(&request);
        assert_eq!(read::request(&written).unwrap(), request, "{written}");
    }
}

#[test]
fn a_whole_request_round_trips() {
    let mut request = Request {
        name: "Make: it".into(),
        seq: Some(3),
        method: "PROPFIND".into(),
        url: "{{base}}/a/:id?q=1".into(),
        headers: vec![Pair::new("A", "b")],
        params: vec![Param {
            kind: ParamKind::Path,
            pair: Pair::new("id", "9"),
        }],
        body: Body::Multipart(vec![
            Part {
                name: "t".into(),
                value: PartValue::Text("v".into()),
                content_type: Some("text/plain".into()),
                disabled: true,
            },
            Part {
                name: "f".into(),
                value: PartValue::Files(vec!["a.png".into()]),
                content_type: None,
                disabled: false,
            },
        ]),
        auth: Auth::Basic {
            username: "u".into(),
            password: "{{p}}".into(),
        },
        variables: vec![Variable {
            name: "x".into(),
            value: "1".into(),
            ..Default::default()
        }],
        examples: vec![Example {
            name: "e".into(),
            method: Some("POST".into()),
            body: Some(Body::None),
            params: Some(Vec::new()),
            response: Some(SavedResponse {
                status: Some(204),
                ..Default::default()
            }),
            ..Default::default()
        }],
        docs: "d".into(),
        ..Default::default()
    };
    request.settings.timeout_ms = Some(10);
    request.settings.follow_redirects = Some(false);
    for body in [
        request.body.clone(),
        Body::File {
            path: "data.bin".into(),
            content_type: "a/b".into(),
        },
        Body::Form(vec![Pair::new("a", "b")]),
    ] {
        request.body = body;
        for auth in [
            request.auth.clone(),
            Auth::Bearer { token: "t".into() },
            Auth::Inherit,
        ] {
            request.auth = auth;
            let text = edit::write_request(&request);
            assert_eq!(read::request(&text).unwrap(), request, "{text}");
        }
    }
}

#[test]
fn new_files() {
    let text = edit::new_request("Get it", "get", "{{base_url}}/x", 2);
    assert_eq!(
        text,
        "info:\n  name: Get it\n  type: http\n  seq: 2\n\nhttp:\n  method: GET\n  url: \"{{base_url}}/x\"\n  auth: inherit\n"
    );
    let head = read::head(&edit::new_folder("Auth", 1)).unwrap();
    assert_eq!(head.name, "Auth");
    assert_eq!(head.seq, Some(1));
    assert_eq!(
        edit::new_collection("Orders"),
        "opencollection: 1.0.0\n\ninfo:\n  name: Orders\nbundled: false\n"
    );
    assert_eq!(read::group(&edit::new_collection("O")).unwrap().name, "O");
    assert_eq!(edit::new_environment("dev"), "name: dev\n");
}

#[test]
fn lenient_reading() {
    let text = r#"
info: { name: q, type: http, seq: "4", description: { content: d } }
http:
  method: post
  url: /x
  body:
    - title: one
      body: { type: text, data: one }
    - title: two
      selected: true
      body: { type: text, data: two }
runtime:
  variables:
    - name: n
      value: { type: number, data: "5" }
    - name: v
      value:
        - { title: a, value: a }
        - { title: b, value: b, selected: true }
  scripts:
    - type: tests
      code: x
settings: { httpVersion: "2", timeout: 0, maxRedirects: 3, encodeUrl: inherit }
"#;
    let request = read::request(text).unwrap();
    assert_eq!(request.method, "POST");
    assert_eq!(request.seq, Some(4));
    assert_eq!(request.auth, Auth::None);
    assert_eq!(
        request.body,
        Body::Raw {
            kind: RawKind::Text,
            text: "two".into()
        }
    );
    assert_eq!(request.variables[0].value, "5");
    assert_eq!(request.variables[1].value, "b");
    assert_eq!(request.settings.timeout_ms, None);
    assert_eq!(request.settings.max_redirects, Some(3));
    assert_eq!(request.notes.len(), 2);

    let changed = Body::Raw {
        kind: RawKind::Text,
        text: "three".into(),
    };
    let out = apply(text, field(None, Field::Body(changed.clone())));
    assert_eq!(read::request(&out).unwrap().body, changed);
    assert!(out.contains("title: one"));

    let other = read::request("http:\n  auth: { type: oauth2 }\n  body: { type: graphql }\n");
    let other = other.unwrap();
    assert_eq!(other.auth, Auth::Unsupported("oauth2".into()));
    assert_eq!(other.notes.len(), 2);
    assert!(read::request("a: [\n").unwrap_err().line.is_some());
    assert!(read::request("text").is_err());
}

/// The login file of the proposal, a Bruno file, and awkward layouts, each with every edit.
#[test]
fn every_edit_on_every_layout() {
    let proposal = r#"info: { name: Login, type: http, seq: 1 }
http:
  method: POST
  url: "{{base_url}}/login"
  body: { type: json, data: '{ "user": "{{user}}" }' }
runtime:
  actions:
    - type: set-variable
      phase: after-response
      selector: { method: jsonq, expression: res.body.access_token }
      variable: { name: token, scope: environment }
examples:
  - name: admin
    request: { body: { type: json, data: '{ "user": "admin" }' } }
  - name: wrong password
    request: { body: { type: json, data: '{ "user": "admin", "password": "nope" }' } }
    response: { status: 401 }
"#;
    let loose = "---\ninfo:\n    name: a\n    type: http\nhttp:\n    method: GET\n    url: 'it''s'\n    headers:\n    -   name: A\n        value: |+\n            x\n\n    -\n        name: B\n        value: \"multi\nline\"\n    params: [ { name: q, value: \"1\",\n      type: query } ]\nexamples:\n-   name: e\n# tail\n";
    let edits = [
        Edit::Name("n".into()),
        field(None, Field::Url("u\nv".into())),
        field(None, Field::Headers(vec![Pair::new("B", "2")])),
        field(
            None,
            Field::Headers(vec![Pair::new("Z", "1"), Pair::new("A", "2")]),
        ),
        field(None, Field::Params(Vec::new())),
        field(
            None,
            Field::Body(Body::Raw {
                kind: RawKind::Xml,
                text: "<a/>\n".into(),
            }),
        ),
        field(Some(0), Field::Headers(vec![Pair::new("h", "1")])),
        Edit::Auth(Auth::Bearer { token: "t".into() }),
        Edit::Docs("d".into()),
        Edit::AddExample(Example {
            name: "new".into(),
            ..Default::default()
        }),
        Edit::RemoveExample(0),
    ];
    let bom = format!("\u{feff}{}", REQUEST.replace('\n', "\r\n"));
    for text in [proposal, loose, REQUEST, &bom] {
        let mut current = text.to_string();
        for edit in &edits {
            current =
                edit::apply(&current, edit).unwrap_or_else(|e| panic!("{edit:?} {e}\n{current}"));
            read::request(&current).unwrap();
        }
    }
    let out = apply(proposal, field(None, Field::Url("x".into())));
    assert_eq!(changed(proposal, &out).0.len(), 1);
}

#[test]
fn a_file_part_becomes_text() {
    let text = "http:\n  body:\n    type: multipart-form\n    data:\n      - name: f\n        type: file\n        value: [a.txt]\n";
    let body = Body::Multipart(vec![Part {
        name: "f".into(),
        value: PartValue::Text("hello".into()),
        content_type: None,
        disabled: false,
    }]);
    let out = apply(text, field(None, Field::Body(body.clone())));
    assert_eq!(read::request(&out).unwrap().body, body);
}

#[test]
fn a_renamed_row_keeps_its_keys() {
    let mut headers = read::request(REQUEST).unwrap().headers;
    headers[0].name = "X-Accept".into();
    let out = apply(REQUEST, field(None, Field::Headers(headers.clone())));
    assert_eq!(
        changed(REQUEST, &out),
        (vec!["    - name: Accept"], vec!["    - name: X-Accept"])
    );
    // Two rows that go and two that come are no rename.
    let headers = vec![Pair::new("A", "1"), Pair::new("B", "2")];
    let out = apply(REQUEST, field(None, Field::Headers(headers)));
    assert!(!out.contains("what we read"));
}

#[test]
fn items_that_are_no_mapping_stay() {
    let text = "http:\n  headers:\n    - first\n    - name: A\n      value: x\n    - middle\n    - name: B\n      value: y\n";
    let out = apply(text, field(None, Field::Headers(vec![Pair::new("B", "z")])));
    assert_eq!(
        out,
        "http:\n  headers:\n    - first\n    - middle\n    - name: B\n      value: z\n"
    );
    let out = apply(text, field(None, Field::Headers(Vec::new())));
    assert_eq!(out, "http:\n  headers:\n    - first\n    - middle\n");
}

#[test]
fn no_body_keeps_the_other_variants() {
    let variants = "body:\n    - title: one\n      body: { type: text, data: one }\n    - title: two\n      selected: true\n      body: { type: text, data: two }\n";
    let out = apply(
        &format!("http:\n  {variants}"),
        field(None, Field::Body(Body::None)),
    );
    assert_eq!(read::request(&out).unwrap().body, Body::None);
    assert!(
        out.contains("data: one") && !out.contains("data: two"),
        "{out}"
    );

    let example = variants.replace("\n  ", "\n      ");
    let out = apply(
        &format!("http:\n  method: GET\nexamples:\n  - name: e\n    request:\n      {example}"),
        field(Some(0), Field::Body(Body::None)),
    );
    let request = read::request(&out).unwrap();
    assert_eq!(request.examples[0].body, Some(Body::None));
    assert!(out.contains("data: one"), "{out}");
}

#[test]
fn a_flow_value_leaves_no_text_in_a_comment() {
    for (value, comment) in [
        ("[{name: q, value: \"a #b\"}]", ""),
        ("[{name: q, value: \"a #b\"}]", " # kept"),
        ("&p [{name: q, value: 'a #b'}]", " # kept"),
    ] {
        let text = format!("http:\n  params: {value}{comment}\n");
        let params = vec![Param {
            kind: ParamKind::Query,
            pair: Pair::new("q", "2"),
        }];
        let out = apply(&text, field(None, Field::Params(params.clone())));
        assert_eq!(read::request(&out).unwrap().params, params);
        assert!(
            out.starts_with(&format!("http:\n  params:{comment}\n")),
            "{out}"
        );
        assert!(!out.contains("#b"), "{out}");
    }
}
