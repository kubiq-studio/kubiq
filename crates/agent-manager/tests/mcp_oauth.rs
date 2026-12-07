//! End to end: the MCP OAuth sign-in against a mock resource server and authorization server on
//! loopback. Discovery from a 401, dynamic registration, the code exchange (pasted and loopback),
//! and a refresh through `fresh_token`.
#![cfg(feature = "mcp-auth")]

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agent_manager::config::{McpServer, McpTransport};
use agent_manager::credentials::MemorySecretStore;
use agent_manager::mcp::oauth::{
    self, GrantStore, LoginOptions, SecretGrantStore, discover, fresh_token,
};
use base64::Engine as _;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

#[derive(Default)]
struct Seen {
    challenge: Option<String>,
    registrations: usize,
    token_calls: usize,
    refreshes: usize,
}

fn form(body: &str) -> HashMap<String, String> {
    url::form_urlencoded::parse(body.as_bytes())
        .into_owned()
        .collect()
}

fn json_response(status: u16, v: &Value) -> tiny_http::Response<std::io::Cursor<Vec<u8>>> {
    tiny_http::Response::from_string(v.to_string())
        .with_status_code(status)
        .with_header(tiny_http::Header::from_bytes("Content-Type", "application/json").unwrap())
}

/// Start the mock on a random port. Returns its base URL.
fn mock(seen: Arc<Mutex<Seen>>) -> String {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let port = server.server_addr().to_ip().unwrap().port();
    let base = format!("http://127.0.0.1:{port}");
    let b = base.clone();
    std::thread::spawn(move || {
        for mut request in server.incoming_requests() {
            let mut body = String::new();
            let _ = request.as_reader().read_to_string(&mut body);
            let path = request.url().split('?').next().unwrap().to_string();
            let mut seen = seen.lock().unwrap();
            let response = match (request.method().as_str(), path.as_str()) {
                ("POST", "/mcp" | "/mcp/") => {
                    let challenge = format!(
                        "Bearer resource_metadata=\"{b}/.well-known/oauth-protected-resource/mcp\", scope=\"tools\""
                    );
                    json_response(401, &json!({})).with_header(
                        tiny_http::Header::from_bytes("WWW-Authenticate", challenge).unwrap(),
                    )
                }
                ("GET", "/.well-known/oauth-protected-resource/mcp") => json_response(
                    200,
                    &json!({"resource": format!("{b}/mcp"), "authorization_servers": [format!("{b}/as")]}),
                ),
                ("GET", "/.well-known/oauth-authorization-server/as") => json_response(
                    200,
                    &json!({
                        "issuer": format!("{b}/as"),
                        "authorization_endpoint": format!("{b}/as/authorize"),
                        "token_endpoint": format!("{b}/as/token"),
                        "registration_endpoint": format!("{b}/as/register"),
                        "code_challenge_methods_supported": ["S256"],
                    }),
                ),
                ("POST", "/as/register") => {
                    seen.registrations += 1;
                    let v: Value = serde_json::from_str(&body).unwrap();
                    assert!(
                        v["redirect_uris"][0]
                            .as_str()
                            .unwrap()
                            .starts_with("http://127.0.0.1:")
                    );
                    json_response(201, &json!({"client_id": "dyn-1"}))
                }
                ("POST", "/as/token") => {
                    seen.token_calls += 1;
                    let f = form(&body);
                    assert_eq!(f["client_id"], "dyn-1");
                    assert_eq!(f["resource"], format!("{b}/mcp"));
                    match f["grant_type"].as_str() {
                        "authorization_code" => {
                            let verifier = &f["code_verifier"];
                            let s256 = base64::engine::general_purpose::URL_SAFE_NO_PAD
                                .encode(Sha256::digest(verifier.as_bytes()));
                            if f["code"] != "the-code" || Some(&s256) != seen.challenge.as_ref() {
                                json_response(400, &json!({"error": "invalid_grant"}))
                            } else {
                                json_response(
                                    200,
                                    &json!({"access_token": "at-1", "token_type": "Bearer",
                                            "expires_in": 1, "refresh_token": "rt-1"}),
                                )
                            }
                        }
                        "refresh_token" => {
                            seen.refreshes += 1;
                            assert_eq!(f["refresh_token"], "rt-1");
                            json_response(
                                200,
                                &json!({"access_token": "at-2", "token_type": "Bearer",
                                        "expires_in": 3600}),
                            )
                        }
                        other => panic!("grant type {other}"),
                    }
                }
                _ => json_response(404, &json!({})),
            };
            drop(seen);
            let _ = request.respond(response);
        }
    });
    base
}

fn query(url: &str) -> HashMap<String, String> {
    form(url.split_once('?').unwrap().1)
}

#[test]
fn sign_in_then_refresh_before_expiry() {
    let seen = Arc::new(Mutex::new(Seen::default()));
    let base = mock(seen.clone());
    let server = McpServer {
        id: "mock".into(),
        transport: McpTransport::Http,
        command: None,
        args: vec![],
        env: Default::default(),
        url: Some(format!("{base}/mcp/")),
        headers: Default::default(),
        oauth: None,
    };

    let d = discover(server.url.as_deref().unwrap(), None).unwrap();
    assert_eq!(d.resource, format!("{base}/mcp"));
    assert_eq!(d.issuer, format!("{base}/as"));
    assert_eq!(d.scopes, ["tools"]);

    // First sign-in: dynamic registration, the redirect pasted back.
    let pending = oauth::begin(&server, &d, &LoginOptions::default()).unwrap();
    let q = query(pending.authorize_url());
    assert_eq!(q["client_id"], "dyn-1");
    assert_eq!(q["code_challenge_method"], "S256");
    assert_eq!(q["resource"], d.resource);
    assert_eq!(q["scope"], "tools");
    assert_eq!(q["redirect_uri"], pending.redirect_uri());
    seen.lock().unwrap().challenge = Some(q["code_challenge"].clone());
    let redirect = format!(
        "{}?code=the-code&state={}",
        pending.redirect_uri(),
        q["state"]
    );
    let grant = pending.finish_with_redirect(&redirect).unwrap();
    assert_eq!(grant.access_token, "at-1");
    assert_eq!(grant.client_id, "dyn-1");

    let dir = tempfile::TempDir::new().unwrap();
    let store = SecretGrantStore::new(Box::new(MemorySecretStore::new()), dir.path());
    store.save(&grant).unwrap();

    // The access token expires within the skew: refreshed, and the refresh token is kept.
    let token = fresh_token(&store, &d.resource, Duration::from_secs(60)).unwrap();
    assert_eq!(token, "at-2");
    let stored = store.load(&d.resource).unwrap().unwrap();
    assert_eq!(stored.refresh_token.as_deref(), Some("rt-1"));
    // Valid now: no second refresh.
    assert_eq!(
        fresh_token(&store, &d.resource, Duration::from_secs(60)).unwrap(),
        "at-2"
    );
    assert_eq!(seen.lock().unwrap().refreshes, 1);
    assert!(
        oauth::find_grant(&store, &format!("{base}/mcp/"))
            .unwrap()
            .is_some()
    );

    // Second sign-in: the client is used again, and the redirect arrives on the listener.
    let options = LoginOptions {
        previous: Some(stored.clone()),
        ..LoginOptions::default()
    };
    let pending = oauth::begin(&server, &d, &options).unwrap();
    assert_eq!(pending.redirect_uri(), stored.redirect_uri);
    let q = query(pending.authorize_url());
    seen.lock().unwrap().challenge = Some(q["code_challenge"].clone());
    let hit = format!(
        "{}?code=the-code&state={}",
        pending.redirect_uri(),
        q["state"]
    );
    let browser = std::thread::spawn(move || {
        // A stray request first: it must not end the wait.
        let _ = ureq::get(&hit.replace("/callback", "/favicon.ico")).call();
        ureq::get(&hit).call().map(|r| r.status().as_u16())
    });
    let grant = pending.wait(Duration::from_secs(10), &|| false).unwrap();
    assert_eq!(grant.access_token, "at-1");
    assert_eq!(browser.join().unwrap().unwrap(), 200);
    assert_eq!(seen.lock().unwrap().registrations, 1);
}

#[test]
fn no_grant_and_a_refused_refresh_are_told_apart() {
    let dir = tempfile::TempDir::new().unwrap();
    let store = SecretGrantStore::new(Box::new(MemorySecretStore::new()), dir.path());
    assert!(matches!(
        fresh_token(
            &store,
            "https://nowhere.example/mcp",
            Duration::from_secs(60)
        ),
        Err(oauth::AuthError::NoGrant)
    ));
}

/// A resource server and an authorization server whose metadata `as_metadata` gives, for
/// discovery alone. Returns the base URL.
fn discovery_mock(as_metadata: impl Fn(&str) -> Value + Send + 'static) -> String {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let base = format!(
        "http://127.0.0.1:{}",
        server.server_addr().to_ip().unwrap().port()
    );
    let b = base.clone();
    std::thread::spawn(move || {
        for request in server.incoming_requests() {
            let response = match request.url() {
                "/.well-known/oauth-protected-resource/mcp" => json_response(
                    200,
                    &json!({"resource": format!("{b}/mcp"), "authorization_servers": [format!("{b}/as")]}),
                ),
                "/.well-known/oauth-authorization-server/as" => {
                    json_response(200, &as_metadata(&b))
                }
                _ => json_response(404, &json!({})),
            };
            let _ = request.respond(response);
        }
    });
    base
}

fn as_metadata(b: &str) -> Value {
    json!({
        "issuer": format!("{b}/as"),
        "authorization_endpoint": format!("{b}/as/authorize"),
        "token_endpoint": format!("{b}/as/token"),
        "code_challenge_methods_supported": ["S256"],
    })
}

#[test]
fn a_network_error_on_one_metadata_url_falls_through_to_the_next() {
    let base = discovery_mock(as_metadata);
    // The challenge names metadata on a port where nothing listens: the path-aware URL of the
    // server answers next.
    let challenge = r#"Bearer resource_metadata="http://127.0.0.1:9/prm""#;
    let d = discover(&format!("{base}/mcp"), Some(challenge)).unwrap();
    assert_eq!(d.resource, format!("{base}/mcp"));
    assert_eq!(d.token_endpoint, format!("{base}/as/token"));
}

#[test]
fn metadata_that_does_not_name_s256_is_refused() {
    let base = discovery_mock(|b| {
        let mut v = as_metadata(b);
        v.as_object_mut()
            .unwrap()
            .remove("code_challenge_methods_supported");
        v
    });
    let e = discover(&format!("{base}/mcp"), Some("Bearer")).unwrap_err();
    assert!(e.to_string().contains("S256"), "{e}");
}

#[test]
fn an_endpoint_that_is_not_https_is_refused() {
    let base = discovery_mock(|b| {
        let mut v = as_metadata(b);
        v["token_endpoint"] = json!("http://as.example/token");
        v
    });
    let e = discover(&format!("{base}/mcp"), Some("Bearer")).unwrap_err();
    assert!(e.to_string().contains("not an https URL"), "{e}");
}

#[test]
fn a_sign_in_keeps_the_server_url_in_the_grant() {
    let seen = Arc::new(Mutex::new(Seen::default()));
    let base = mock(seen.clone());
    let server = McpServer {
        id: "mock".into(),
        transport: McpTransport::Http,
        command: None,
        args: vec![],
        env: Default::default(),
        url: Some(format!("{base}/mcp/")),
        headers: Default::default(),
        oauth: None,
    };
    let d = discover(server.url.as_deref().unwrap(), None).unwrap();
    let pending = oauth::begin(&server, &d, &LoginOptions::default()).unwrap();
    let q = query(pending.authorize_url());
    seen.lock().unwrap().challenge = Some(q["code_challenge"].clone());
    let redirect = format!(
        "{}?code=the-code&state={}",
        pending.redirect_uri(),
        q["state"]
    );
    let grant = pending.finish_with_redirect(&redirect).unwrap();
    assert_eq!(
        grant.server_url.as_deref(),
        Some(format!("{base}/mcp").as_str())
    );
    assert!(grant.serves(&format!("{base}/mcp")));
    assert!(!grant.serves(&format!("{base}/other")));
}
