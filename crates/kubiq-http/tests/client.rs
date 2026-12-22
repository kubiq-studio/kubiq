#![cfg(feature = "client")]

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use kubiq_http::client::{ClientError, MAX_BODY, Outgoing, Payload, Tls, Transport, UreqTransport};
use kubiq_http::model::PartValue;
use kubiq_http::resolve::PreparedPart;

/// A server on the loopback. `answer` gets the head and body of each request.
fn serve(
    answer: impl Fn(&str, &mut TcpStream) + Send + Sync + 'static,
) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    let answer = Arc::new(answer);
    thread::spawn(move || {
        for stream in listener.incoming() {
            let (mut stream, log, answer) = (stream.unwrap(), log.clone(), answer.clone());
            thread::spawn(move || {
                let request = read_request(&mut stream);
                log.lock().unwrap().push(request.clone());
                answer(&request, &mut stream);
            });
        }
    });
    (url, seen)
}

fn read_request(stream: &mut TcpStream) -> String {
    let mut data = Vec::new();
    let mut chunk = [0; 4096];
    loop {
        let n = stream.read(&mut chunk).unwrap_or(0);
        data.extend_from_slice(&chunk[..n]);
        let text = String::from_utf8_lossy(&data).into_owned();
        if let Some((head, body)) = text.split_once("\r\n\r\n") {
            let length = head
                .to_ascii_lowercase()
                .split("content-length: ")
                .nth(1)
                .and_then(|rest| rest.split("\r\n").next()?.parse::<usize>().ok())
                .unwrap_or(0);
            if body.len() >= length {
                return text;
            }
        }
        if n == 0 {
            return text;
        }
    }
}

fn reply(stream: &mut TcpStream, status: &str, headers: &str, body: &[u8]) {
    let head = format!(
        "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body);
}

fn outgoing(method: &str, url: &str) -> Outgoing {
    Outgoing {
        method: method.into(),
        url: url.into(),
        headers: Vec::new(),
        payload: Payload::Empty,
        secret_headers: Vec::new(),
        secret_body: false,
        timeout_ms: 5_000,
        follow_redirects: true,
        max_redirects: 3,
        tls: Tls::default(),
    }
}

fn send(request: &Outgoing) -> Result<kubiq_http::client::Incoming, ClientError> {
    UreqTransport.send(request, &AtomicBool::new(false))
}

#[test]
fn methods_and_bodies() {
    let (url, seen) = serve(|_, s| reply(s, "418 I'm a teapot", "X-A: 1\r\n", b"hi"));
    for method in ["GET", "DELETE", "PROPFIND", "POST"] {
        let mut r = outgoing(method, &url);
        r.payload = Payload::Bytes(b"payload".to_vec());
        let got = send(&r).unwrap();
        assert_eq!((got.status, got.body.as_slice()), (418, &b"hi"[..]));
        assert!(got.headers.contains(&("x-a".into(), "1".into())));
        let last = seen.lock().unwrap().last().cloned().unwrap();
        assert!(last.starts_with(&format!("{method} / HTTP/1.1")), "{last}");
        assert!(last.ends_with("payload"), "{last}");
        assert!(last.contains("user-agent: kubiq"), "{last}");
    }
    let mut r = outgoing("POST", &url);
    r.payload = Payload::Multipart(vec![
        (
            PreparedPart {
                name: "a\"b".into(),
                value: PartValue::Text("v".into()),
                content_type: None,
            },
            Vec::new(),
        ),
        (
            PreparedPart {
                name: "f".into(),
                value: PartValue::Files(vec!["x".into()]),
                content_type: Some("a/b".into()),
            },
            vec![("x.bin".into(), b"123".to_vec())],
        ),
    ]);
    send(&r).unwrap();
    let last = seen.lock().unwrap().last().cloned().unwrap();
    assert!(
        last.contains("multipart/form-data; boundary=kubiq-"),
        "{last}"
    );
    assert!(last.contains("name=\"a%22b\"\r\n\r\nv\r\n"), "{last}");
    assert!(last.contains("filename=\"x.bin\"\r\nContent-Type: a/b\r\n\r\n123\r\n"));
}

#[test]
fn redirects() {
    let (other, other_seen) = serve(|_, s| reply(s, "200 OK", "", b"there"));
    let away = other.clone();
    let (url, seen) = serve(move |request, s| {
        let path = request.split(' ').nth(1).unwrap_or("");
        let to = |s: &mut TcpStream, status: &str, at: &str| {
            reply(s, status, &format!("Location: {at}\r\n"), b"")
        };
        match path {
            "/303" => to(s, "303 See Other", "/done"),
            "/307" => to(s, "307 Temporary Redirect", "/done"),
            "/away" => to(s, "302 Found", &format!("{away}/x")),
            "/away307" => to(s, "307 Temporary Redirect", &format!("{away}/x")),
            "/loop" => to(s, "302 Found", "/loop"),
            "/file" => to(s, "302 Found", "file:///etc/hosts"),
            _ => reply(s, "200 OK", "", b"done"),
        }
    });
    let request = |path: &str| {
        let mut r = outgoing("POST", &format!("{url}{path}"));
        r.headers = vec![
            ("Content-Type".into(), "text/plain".into()),
            ("X-Key".into(), "sekret".into()),
            ("Cookie".into(), "c=1".into()),
            ("X-Plain".into(), "p".into()),
        ];
        r.secret_headers = vec![1];
        r.payload = Payload::Bytes(b"body".to_vec());
        r
    };

    let got = send(&request("/303")).unwrap();
    assert_eq!(got.redirects, [format!("{url}/done")]);
    assert_eq!(got.url, format!("{url}/done"));
    let last = seen.lock().unwrap().last().cloned().unwrap();
    assert!(last.starts_with("GET /done"));
    assert!(last.contains("x-key: sekret"));
    assert!(!last.contains("content-type") && !last.ends_with("body"));

    send(&request("/307")).unwrap();
    let last = seen.lock().unwrap().last().cloned().unwrap();
    assert!(last.starts_with("POST /done") && last.ends_with("body"));

    assert_eq!(send(&request("/away")).unwrap().body, b"there");
    let last = other_seen.lock().unwrap().last().cloned().unwrap();
    assert!(last.contains("x-plain: p"), "{last}");
    assert!(!last.contains("sekret") && !last.contains("c=1"), "{last}");

    let mut r = request("/away307");
    r.secret_body = true;
    let before = other_seen.lock().unwrap().len();
    assert_eq!(send(&r), Err(ClientError::SecretRedirect(other.clone())));
    assert_eq!(other_seen.lock().unwrap().len(), before);

    assert_eq!(send(&request("/loop")), Err(ClientError::Redirects(3)));
    assert!(matches!(
        send(&request("/file")),
        Err(ClientError::Other(_))
    ));
    let mut r = request("/303");
    r.follow_redirects = false;
    assert_eq!(send(&r).unwrap().status, 303);
}

#[test]
fn limits() {
    let (url, _) = serve(|request, s| {
        let path = request.split(' ').nth(1).unwrap_or("");
        match path {
            "/big" => {
                reply(s, "200 OK", "", &vec![b'a'; MAX_BODY + 10]);
            }
            "/slow" => {
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\n");
                for _ in 0..100 {
                    thread::sleep(Duration::from_millis(50));
                    if s.write_all(b"a").is_err() {
                        break;
                    }
                }
            }
            _ => thread::sleep(Duration::from_secs(3)),
        }
    });
    let got = send(&outgoing("GET", &format!("{url}/big"))).unwrap();
    assert!(got.truncated);
    assert_eq!(got.body.len(), MAX_BODY);

    for path in ["/slow", "/silent"] {
        let mut r = outgoing("GET", &format!("{url}{path}"));
        r.timeout_ms = 300;
        assert_eq!(send(&r), Err(ClientError::Timeout(300)), "{path}");
    }

    let cancel = Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    thread::spawn(move || {
        thread::sleep(Duration::from_millis(200));
        flag.store(true, Ordering::Relaxed);
    });
    let got = UreqTransport.send(&outgoing("GET", &format!("{url}/slow")), &cancel);
    assert_eq!(got, Err(ClientError::Cancelled));
}

#[test]
fn connect_errors() {
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let got = send(&outgoing("GET", &format!("http://127.0.0.1:{port}/")));
    assert!(matches!(got, Err(ClientError::Connect(_))), "{got:?}");
    let mut r = outgoing("GET", "https://127.0.0.1:1/");
    r.tls.ca_pem = Some(b"nothing".to_vec());
    assert!(matches!(send(&r), Err(ClientError::Certificate(_))));
}
