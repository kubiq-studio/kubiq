//! The MCP sign-in of the host (`D248`) against a mock authorization server on loopback: the grant
//! store over the connector store and its index, the proxy route's token source, the composition
//! rewrite, the sign-in flow (loopback, pasted, refused, cancelled), the sign-out, and a connector
//! token refreshed on use.

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use agent_manager::config::{McpOAuth, McpServer, McpTransport};
use agent_manager::credentials::{
    CredentialBlob, CredentialId, CredentialMeta, MemorySecretStore, SecretStore,
};
use agent_manager::mcp::oauth::{Grant, GrantStore, now_ms};
use agent_manager::registry::{CatalogStore, McpEntry, McpExpose};
use agent_manager::spec::McpRef;
use kubiq_host::catalog::Catalog;
use kubiq_host::connectors::refresh::access_token;
use kubiq_host::connectors::store::{Store, Token, grant_key};
use kubiq_host::mcp::Registry;
use kubiq_host::mcp::auth::{Grants, HostProxy, route_through_proxy};
use kubiq_host::mcp::proxy::{ProxyAuthError, ProxyTarget, Upstream, UpstreamTransport};
use kubiq_host::mcp::sign_in::SignIns;
use kubiq_host::settings::Settings;
use kubiq_host::store::memory::MemorySettingsStore;
use kubiq_proto::bus::{self, Client, FromClient, To};
use kubiq_proto::connectors::{AuthKind, Connection, OauthApp, ProviderId};
use kubiq_proto::ids::{ConnectionId, McpSignInId, OauthAppId};
use kubiq_proto::mcp::McpAuthStatus;
use kubiq_proto::messages::LoginStatus;
use kubiq_proto::messages::{Message, Secret};
use serde_json::{Value, json};
use tempfile::TempDir;

// ── the mock authorization server and MCP server ────────────────────

#[derive(Default)]
struct Seen {
    refreshes: AtomicUsize,
    refused: AtomicUsize,
    exchanges: AtomicUsize,
}

fn json_response(status: u16, body: &Value) -> tiny_http::Response<std::io::Cursor<Vec<u8>>> {
    tiny_http::Response::from_string(body.to_string())
        .with_status_code(status)
        .with_header(tiny_http::Header::from_bytes("Content-Type", "application/json").unwrap())
}

fn form(body: &str) -> HashMap<String, String> {
    body.split('&')
        .filter_map(|pair| pair.split_once('='))
        .map(|(name, value)| {
            (
                name.to_string(),
                value.replace("%2F", "/").replace("%3A", ":"),
            )
        })
        .collect()
}

/// A resource server at `/mcp` and its authorization server at `/as`, on one port. A refresh of
/// the refresh token `bad` is refused with `invalid_grant`. Answers the base URL.
fn mock(seen: Arc<Seen>) -> String {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let base = format!(
        "http://127.0.0.1:{}",
        server.server_addr().to_ip().unwrap().port()
    );
    let b = base.clone();
    std::thread::spawn(move || {
        for mut request in server.incoming_requests() {
            let mut body = String::new();
            let _ = request.as_reader().read_to_string(&mut body);
            let path = request.url().split('?').next().unwrap().to_string();
            let response = match (request.method().as_str(), path.as_str()) {
                ("POST", "/mcp") => {
                    let challenge = format!(
                        "Bearer resource_metadata=\"{b}/.well-known/oauth-protected-resource/mcp\""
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
                ("POST", "/as/register") => json_response(201, &json!({"client_id": "dyn-1"})),
                ("POST", "/as/token" | "/oauth/token") => {
                    let fields = form(&body);
                    match fields.get("grant_type").map(String::as_str) {
                        Some("authorization_code")
                            if fields.get("code").map(String::as_str) == Some("the-code") =>
                        {
                            seen.exchanges.fetch_add(1, Ordering::SeqCst);
                            json_response(
                                200,
                                &json!({"access_token": "at-1", "token_type": "Bearer",
                                        "expires_in": 3600, "refresh_token": "rt-1"}),
                            )
                        }
                        Some("refresh_token")
                            if fields.get("refresh_token").map(String::as_str) == Some("bad") =>
                        {
                            seen.refused.fetch_add(1, Ordering::SeqCst);
                            json_response(400, &json!({"error": "invalid_grant"}))
                        }
                        // A provider that sends the lifetime as a string.
                        Some("refresh_token")
                            if fields.get("refresh_token").map(String::as_str)
                                == Some("rt-text") =>
                        {
                            json_response(
                                200,
                                &json!({"access_token": "text-1", "expires_in": "3600",
                                        "refresh_token": "rt-text-2"}),
                            )
                        }
                        Some("refresh_token") => {
                            let n = seen.refreshes.fetch_add(1, Ordering::SeqCst) + 1;
                            // Slow enough that a second caller arrives while this one runs.
                            std::thread::sleep(Duration::from_millis(100));
                            json_response(
                                200,
                                &json!({"access_token": format!("fresh-{n}"), "token_type": "Bearer",
                                        "expires_in": 3600, "refresh_token": format!("rt-{}", n + 1)}),
                            )
                        }
                        _ => json_response(400, &json!({"error": "invalid_grant"})),
                    }
                }
                _ => json_response(404, &json!({})),
            };
            let _ = request.respond(response);
        }
    });
    base
}

// ── small things ─────────────────────────────────────────────────────

fn store() -> Arc<Store> {
    Arc::new(Store::with_secrets(Box::new(MemorySecretStore::new())))
}

fn grant(base: &str, refresh: &str, expires_in_ms: i64) -> Grant {
    Grant {
        resource: format!("{base}/mcp"),
        server_url: None,
        issuer: format!("{base}/as"),
        token_endpoint: format!("{base}/as/token"),
        client_id: "dyn-1".into(),
        client_secret: None,
        secret_in_body: false,
        redirect_uri: "http://127.0.0.1:1/callback".into(),
        access_token: "old".into(),
        refresh_token: Some(refresh.into()),
        expires_at_ms: Some(now_ms() + expires_in_ms),
        scope: None,
    }
}

fn server(id: &str, transport: McpTransport, url: Option<&str>, oauth: bool) -> McpServer {
    McpServer {
        id: id.into(),
        transport,
        command: url.is_none().then(|| "tool".to_string()),
        args: Vec::new(),
        env: Default::default(),
        url: url.map(str::to_string),
        headers: Default::default(),
        oauth: oauth.then(McpOAuth::default),
    }
}

/// The next message on `client` that `pick` accepts, within five seconds.
fn next<T>(client: &Client, pick: impl Fn(Message) -> Option<T>) -> T {
    let until = Instant::now() + Duration::from_secs(5);
    while let Some(left) = until.checked_duration_since(Instant::now()) {
        if let Ok(message) = client.from_host().recv_timeout(left)
            && let Some(found) = pick(message)
        {
            return found;
        }
    }
    panic!("the expected message did not arrive");
}

fn auth_state(client: &Client) -> McpAuthStatus {
    next(client, |message| match message {
        Message::McpAuthState { state, .. } => Some(state),
        _ => None,
    })
}

fn query(url: &str) -> HashMap<String, String> {
    form(url.split_once('?').unwrap().1)
}

/// A catalog with the one remote server `remote` at `<base>/mcp`, which has an `oauth` block.
fn catalog(root: &Path, base: &str) {
    Catalog::new(root)
        .layer(None)
        .put_mcp(&McpEntry {
            id: "remote".into(),
            def: server(
                "remote",
                McpTransport::Http,
                Some(&format!("{base}/mcp")),
                true,
            ),
            expose: McpExpose::Tools,
            summary: None,
            description: None,
        })
        .unwrap();
}

// ── the grant store ──────────────────────────────────────────────────

#[test]
fn a_grant_is_kept_in_the_connector_store_and_the_cache() {
    let store = store();
    let grants = Grants::new(store.clone());
    let g = grant("https://mcp.example", "rt", 60_000);
    assert!(grants.cached("https://mcp.example/mcp").is_none());
    grants.save(&g).unwrap();
    // The store files it under its own namespace, keyed by the resource.
    assert_eq!(grant_key(&g.resource).harness, "mcp:grant");
    assert_eq!(store.grant(&g.resource).unwrap(), Some(g.clone()));
    // It serves its own server URL, and no other URL under the resource.
    assert_eq!(grants.cached("https://mcp.example/mcp"), Some(g.clone()));
    assert!(grants.cached("https://mcp.example/mcp/v1/").is_none());
    // A second cache over the same store reads it from the store.
    let other = Grants::new(store.clone());
    assert!(other.cached("https://mcp.example/mcp").is_none());
    assert_eq!(
        other.find("https://mcp.example/mcp").unwrap(),
        Some(g.clone())
    );
    assert_eq!(
        other.state("https://mcp.example/mcp"),
        McpAuthStatus::SignedIn
    );
    other.forget("https://mcp.example/mcp").unwrap();
    assert!(store.grant(&g.resource).unwrap().is_none());
    assert_eq!(
        other.state("https://mcp.example/mcp"),
        McpAuthStatus::Missing
    );
}

// ── the proxy route's token source ───────────────────────────────────

#[test]
fn a_token_is_refreshed_before_expiry_once_for_concurrent_callers() {
    let seen = Arc::new(Seen::default());
    let base = mock(seen.clone());
    let url = format!("{base}/mcp");
    let grants = Arc::new(Grants::new(store()));
    // Expires within the skew: the next use refreshes it.
    grants.save(&grant(&base, "rt-1", 10_000)).unwrap();
    let callers: Vec<_> = (0..4)
        .map(|_| {
            let (grants, url) = (grants.clone(), url.clone());
            std::thread::spawn(move || grants.token(&url, None).unwrap())
        })
        .collect();
    for caller in callers {
        assert_eq!(caller.join().unwrap(), "fresh-1");
    }
    assert_eq!(seen.refreshes.load(Ordering::SeqCst), 1);
    // Valid now: no refresh. A refused token forces one, and the rotated refresh token is kept.
    assert_eq!(grants.token(&url, None).unwrap(), "fresh-1");
    assert_eq!(grants.token(&url, Some("fresh-1")).unwrap(), "fresh-2");
    assert_eq!(
        grants.cached(&url).unwrap().refresh_token.as_deref(),
        Some("rt-3")
    );
}

#[test]
fn the_proxy_target_tells_a_missing_sign_in_from_a_transient_failure() {
    let seen = Arc::new(Seen::default());
    let base = mock(seen);
    let (hub, host) = bus::hub();
    let client = hub.connect();
    let agents = Registry::new();
    let grants = Arc::new(Grants::new(store()));
    let root = TempDir::new().unwrap();
    let proxy = HostProxy::new(
        grants.clone(),
        agents.clone(),
        Catalog::new(root.path()),
        host.mailbox(To::Everyone),
        host.voice(),
    );
    let upstream = |url: String| Upstream {
        url,
        transport: UpstreamTransport::Http,
    };

    // No grant at all.
    let none = proxy.token("k", "remote", &upstream(format!("{base}/mcp")), None);
    assert!(
        matches!(none, Err(ProxyAuthError::NeedsSignIn(_))),
        "{none:?}"
    );
    // A grant the authorization server will not refresh.
    grants.save(&grant(&base, "bad", -1_000)).unwrap();
    let refused = proxy.token("k", "remote", &upstream(format!("{base}/mcp")), None);
    assert!(
        matches!(refused, Err(ProxyAuthError::NeedsSignIn(_))),
        "{refused:?}"
    );
    // A token endpoint that does not answer.
    let mut gone = grant("http://127.0.0.1:9", "rt", -1_000);
    gone.token_endpoint = "http://127.0.0.1:9/token".into();
    grants.save(&gone).unwrap();
    let transient = proxy.token(
        "k",
        "remote",
        &upstream("http://127.0.0.1:9/mcp".into()),
        None,
    );
    assert!(
        matches!(transient, Err(ProxyAuthError::Transient(_))),
        "{transient:?}"
    );

    // A failure tells every window once, and raises one notice for the agent, not one per
    // request.
    agents.set_upstream("k", "remote", upstream(format!("{base}/mcp")));
    proxy.on_auth_failure("k", "remote", "the grant was refused");
    proxy.on_auth_failure("k", "remote", "the grant was refused");
    assert_eq!(auth_state(&client), McpAuthStatus::Expired);
    std::thread::sleep(Duration::from_millis(200));
    while let Ok(message) = client.from_host().try_recv() {
        assert!(
            !matches!(message, Message::McpAuthState { .. }),
            "a repeated failure is not broadcast again: {message:?}"
        );
    }
    let mut notices = 0;
    while let Ok(event) = host.recv_timeout(Duration::from_millis(300)) {
        if let FromClient::Said {
            message: Message::RaiseNotification { request },
            ..
        } = event
        {
            assert!(request.text.contains("remote"), "{}", request.text);
            notices += 1;
        }
    }
    assert_eq!(notices, 1);
}

// ── the composition rewrite ──────────────────────────────────────────

#[test]
fn a_remote_server_that_needs_a_sign_in_goes_through_the_proxy_route() {
    let agents = Registry::new();
    let mut mcps = vec![
        McpRef::Catalog(server(
            "oauth",
            McpTransport::Http,
            Some("https://a.example/mcp"),
            true,
        )),
        McpRef::Inline(server(
            "granted",
            McpTransport::Sse,
            Some("https://b.example/sse"),
            false,
        )),
        McpRef::Catalog(server(
            "plain",
            McpTransport::Http,
            Some("https://c.example/mcp"),
            false,
        )),
        McpRef::Catalog(server("local", McpTransport::Stdio, None, true)),
    ];
    let needs = |s: &McpServer| s.oauth.is_some() || s.id == "granted";
    route_through_proxy(
        &mut mcps,
        "key-1",
        "http://127.0.0.1:7",
        false,
        &agents,
        needs,
    );

    let bearer = format!("Bearer {}", agents.token("key-1"));
    let McpRef::Catalog(oauth) = &mcps[0] else {
        panic!("a catalog entry stays a catalog entry")
    };
    assert_eq!(
        oauth.url.as_deref(),
        Some("http://127.0.0.1:7/proxy/key-1/oauth")
    );
    assert_eq!(oauth.transport, McpTransport::Http);
    assert_eq!(oauth.headers.get("Authorization"), Some(&bearer));
    assert!(oauth.oauth.is_none());
    assert_eq!(
        agents.upstream("key-1", "oauth"),
        Some(Upstream {
            url: "https://a.example/mcp".into(),
            transport: UpstreamTransport::Http
        })
    );
    let McpRef::Inline(granted) = &mcps[1] else {
        panic!()
    };
    assert_eq!(
        granted.url.as_deref(),
        Some("http://127.0.0.1:7/proxy/key-1/granted")
    );
    assert_eq!(
        agents.upstream("key-1", "granted").unwrap().transport,
        UpstreamTransport::Sse
    );
    // A server with no sign-in, and a local one, are left as they are.
    let McpRef::Catalog(plain) = &mcps[2] else {
        panic!()
    };
    assert_eq!(plain.url.as_deref(), Some("https://c.example/mcp"));
    assert!(agents.upstream("key-1", "plain").is_none());
    let McpRef::Catalog(local) = &mcps[3] else {
        panic!()
    };
    assert_eq!(local.command.as_deref(), Some("tool"));

    // An ACP agent gets the stdio relay, with the bearer in its environment.
    let mut mcps = vec![McpRef::Catalog(server(
        "oauth",
        McpTransport::Http,
        Some("https://a.example/mcp"),
        true,
    ))];
    route_through_proxy(
        &mut mcps,
        "key-2",
        "http://127.0.0.1:7",
        true,
        &agents,
        needs,
    );
    let McpRef::Catalog(relay) = &mcps[0] else {
        panic!()
    };
    assert_eq!(relay.transport, McpTransport::Stdio);
    assert_eq!(
        relay.args,
        ["mcp-relay", "http://127.0.0.1:7/proxy/key-2/oauth"]
    );
    assert_eq!(
        relay.env.get("KUBIQ_MCP_RELAY_TOKEN"),
        Some(&agents.token("key-2"))
    );
    // Retiring the agent drops its upstreams.
    agents.forget("key-2");
    assert!(agents.upstream("key-2", "oauth").is_none());
}

// ── the sign-in flow ─────────────────────────────────────────────────

/// Start a sign-in to `remote` and answer the authorization URL and the redirect URI it waits on.
fn start(
    sign_ins: &mut SignIns,
    client: &Client,
    host: &bus::HostEnd,
    flow: McpSignInId,
) -> (String, String) {
    let replies = sign_ins.begin(
        client.id(),
        flow,
        "remote".into(),
        None,
        host.mailbox(To::Client(client.id())),
        host.mailbox(To::Everyone),
    );
    assert!(matches!(
        replies[0].message(),
        Message::McpSignInPending { .. }
    ));
    let url = next(client, |message| match message {
        Message::McpSignInAwaiting { url, .. } => Some(url),
        _ => None,
    });
    let redirect = query(&url)["redirect_uri"].clone();
    (url, redirect)
}

#[test]
fn a_sign_in_finishes_on_the_loopback_redirect_or_a_pasted_one() {
    let seen = Arc::new(Seen::default());
    let base = mock(seen.clone());
    let root = TempDir::new().unwrap();
    catalog(root.path(), &base);
    let (hub, host) = bus::hub();
    let client = hub.connect();
    let grants = Arc::new(Grants::new(store()));
    let mut sign_ins = SignIns::new(grants.clone(), root.path());

    // The browser comes back to the loopback listener.
    let (url, redirect) = start(&mut sign_ins, &client, &host, McpSignInId::generate());
    let state = query(&url)["state"].clone();
    let hit = format!("{redirect}?code=the-code&state={state}");
    assert_eq!(ureq::get(&hit).call().unwrap().status(), 200);
    assert_eq!(auth_state(&client), McpAuthStatus::SignedIn);
    assert_eq!(
        grants.cached(&format!("{base}/mcp")).unwrap().access_token,
        "at-1"
    );

    // The user pastes the URL the browser was sent to.
    grants.forget(&format!("{base}/mcp")).unwrap();
    let flow = McpSignInId::generate();
    let (url, redirect) = start(&mut sign_ins, &client, &host, flow);
    let state = query(&url)["state"].clone();
    let pasted = format!("{redirect}?code=the-code&state={state}")
        .replace("127.0.0.1", "localhost-on-the-other-machine");
    sign_ins.paste(client.id(), flow, Secret::new(pasted));
    assert_eq!(auth_state(&client), McpAuthStatus::SignedIn);
    assert_eq!(seen.exchanges.load(Ordering::SeqCst), 2);

    // A sign-out deletes the grant and tells every window.
    sign_ins.sign_out(
        "remote".into(),
        None,
        host.mailbox(To::Client(client.id())),
        host.mailbox(To::Everyone),
    );
    assert_eq!(auth_state(&client), McpAuthStatus::Missing);
    assert!(grants.find(&format!("{base}/mcp")).unwrap().is_none());
}

#[test]
fn a_cancelled_sign_in_says_nothing_and_stores_nothing() {
    let seen = Arc::new(Seen::default());
    let base = mock(seen.clone());
    let root = TempDir::new().unwrap();
    catalog(root.path(), &base);
    let (hub, host) = bus::hub();
    let client = hub.connect();
    let grants = Arc::new(Grants::new(store()));
    let mut sign_ins = SignIns::new(grants.clone(), root.path());
    let flow = McpSignInId::generate();
    let (_, redirect) = start(&mut sign_ins, &client, &host, flow);
    // Another window cannot cancel it.
    sign_ins.cancel(hub.connect().id(), flow);
    sign_ins.cancel(client.id(), flow);
    // The wait asks about a cancel every 200 ms; after that the listener is gone.
    std::thread::sleep(Duration::from_millis(600));
    assert!(
        ureq::get(&format!("{redirect}?code=the-code&state=x"))
            .call()
            .is_err()
    );
    while let Ok(message) = client.from_host().try_recv() {
        assert!(
            !matches!(message, Message::McpAuthState { .. }),
            "{message:?}"
        );
    }
    assert!(grants.find(&format!("{base}/mcp")).unwrap().is_none());
    assert_eq!(seen.exchanges.load(Ordering::SeqCst), 0);
}

// ── a connector token, refreshed on use ──────────────────────────────

#[test]
fn a_connector_token_near_expiry_is_refreshed_once_on_use() {
    let seen = Arc::new(Seen::default());
    let base = mock(seen.clone());
    let settings = Arc::new(Settings::open(Box::new(MemorySettingsStore::default())));
    let store = store();
    let connection = Connection {
        id: ConnectionId::generate(),
        provider: ProviderId::Gitlab,
        label: "work".into(),
        instance: Some(base.clone()),
        auth: AuthKind::Oauth,
        scopes: Vec::new(),
        account: "me".into(),
        client_id: Some("cid".into()),
        oauth_app: None,
        via: None,
        own_cli: false,
    };
    let now = now_ms() / 1000;
    store
        .put(
            connection.provider,
            connection.id,
            &Token {
                access_token: "old".into(),
                refresh_token: Some("rt-1".into()),
                expires_at: Some(now + 10),
                ..Token::default()
            },
        )
        .unwrap();
    let callers: Vec<_> = (0..3)
        .map(|_| {
            let (settings, store, connection) =
                (settings.clone(), store.clone(), connection.clone());
            std::thread::spawn(move || access_token(&settings, &store, &connection))
        })
        .collect();
    for caller in callers {
        assert_eq!(caller.join().unwrap().as_deref(), Some("fresh-1"));
    }
    assert_eq!(seen.refreshes.load(Ordering::SeqCst), 1);
    let stored = store.token(connection.provider, connection.id).unwrap();
    assert_eq!(stored.refresh_token.as_deref(), Some("rt-2"));
    assert!(stored.expires_at.unwrap() > now + 3000);

    // A token with no refresh token is handed out as it is.
    store
        .put(
            connection.provider,
            connection.id,
            &Token {
                access_token: "pat".into(),
                expires_at: Some(now - 10),
                ..Token::default()
            },
        )
        .unwrap();
    assert_eq!(
        access_token(&settings, &store, &connection).as_deref(),
        Some("pat")
    );
    assert_eq!(seen.refreshes.load(Ordering::SeqCst), 1);
}

// ── the review fixes: the gate, the index, the refused paste, the cancelled failure ──

#[test]
fn concurrent_401s_for_one_token_refresh_the_grant_once() {
    let seen = Arc::new(Seen::default());
    let base = mock(seen.clone());
    let url = format!("{base}/mcp");
    let grants = Arc::new(Grants::new(store()));
    // Valid for an hour: only the upstream's refusal makes it stale.
    grants.save(&grant(&base, "rt-1", 3_600_000)).unwrap();
    let callers: Vec<_> = (0..4)
        .map(|_| {
            let (grants, url) = (grants.clone(), url.clone());
            std::thread::spawn(move || grants.token(&url, Some("old")).unwrap())
        })
        .collect();
    for caller in callers {
        assert_eq!(caller.join().unwrap(), "fresh-1");
    }
    assert_eq!(seen.refreshes.load(Ordering::SeqCst), 1);
}

#[test]
fn the_index_read_at_start_routes_a_granted_server_before_any_grant_is_read() {
    let root = TempDir::new().unwrap();
    let store = store();
    let url = "https://granted.example/mcp";
    let mut g = grant("https://granted.example", "rt", 3_600_000);
    g.server_url = Some(url.to_string());
    Grants::open(store.clone(), root.path()).save(&g).unwrap();

    // A new host over the same root: a cold cache, and the index from the file.
    let cold = Grants::open(store.clone(), root.path());
    assert!(cold.cached(url).is_none());
    assert!(cold.known(url));
    assert!(!cold.known("https://granted.example/other"));
    let agents = Registry::new();
    let mut mcps = vec![McpRef::Catalog(server(
        "granted",
        McpTransport::Http,
        Some(url),
        false,
    ))];
    route_through_proxy(&mut mcps, "k", "http://127.0.0.1:7", false, &agents, |s| {
        s.url.as_deref().is_some_and(|url| cold.known(url))
    });
    let McpRef::Catalog(routed) = &mcps[0] else {
        panic!()
    };
    assert_eq!(
        routed.url.as_deref(),
        Some("http://127.0.0.1:7/proxy/k/granted")
    );

    // A sign-out takes it out of the file too.
    cold.forget(url).unwrap();
    assert!(!Grants::open(store, root.path()).known(url));
}

#[test]
fn a_sign_out_waits_for_a_refresh_in_flight_and_nothing_is_stored_after_it() {
    let seen = Arc::new(Seen::default());
    let base = mock(seen.clone());
    let url = format!("{base}/mcp");
    let store = store();
    let grants = Arc::new(Grants::new(store.clone()));
    grants.save(&grant(&base, "rt-1", 10_000)).unwrap();
    let refreshing = {
        let (grants, url) = (grants.clone(), url.clone());
        std::thread::spawn(move || grants.token(&url, None))
    };
    // The mock takes 100 ms to refresh: the sign-out arrives while it runs.
    std::thread::sleep(Duration::from_millis(30));
    grants.forget(&url).unwrap();
    assert_eq!(refreshing.join().unwrap().unwrap(), "fresh-1");
    assert!(store.grant(&format!("{base}/mcp")).unwrap().is_none());
    assert!(grants.find(&url).unwrap().is_none());
}

#[test]
fn a_bad_paste_ends_the_flow_with_a_failure_and_another_window_cannot_paste() {
    let seen = Arc::new(Seen::default());
    let base = mock(seen.clone());
    let root = TempDir::new().unwrap();
    catalog(root.path(), &base);
    let (hub, host) = bus::hub();
    let client = hub.connect();
    let other = hub.connect();
    let grants = Arc::new(Grants::new(store()));
    let mut sign_ins = SignIns::new(grants.clone(), root.path());
    let flow = McpSignInId::generate();
    let (url, redirect) = start(&mut sign_ins, &client, &host, flow);
    let state = query(&url)["state"].clone();

    // The right redirect, from a window that did not start the flow, is ignored.
    sign_ins.paste(
        other.id(),
        flow,
        Secret::new(format!("{redirect}?code=the-code&state={state}")),
    );
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(seen.exchanges.load(Ordering::SeqCst), 0);

    // A redirect of another sign-in ends this one with a failure for the flow.
    sign_ins.paste(
        client.id(),
        flow,
        Secret::new(format!("{redirect}?code=the-code&state=another")),
    );
    let (failed, reason) = next(&client, |message| match message {
        Message::McpSignInFailed { flow, reason } => Some((flow, reason)),
        _ => None,
    });
    assert_eq!(failed, flow);
    assert!(reason.contains("another sign-in"), "{reason}");
    assert_eq!(seen.exchanges.load(Ordering::SeqCst), 0);
    assert!(grants.find(&format!("{base}/mcp")).unwrap().is_none());
}

/// A server whose first request waits for `release`, and whose every request is a 404: a sign-in
/// to it fails in discovery, at a moment the test picks.
fn held_server(
    arrived: std::sync::mpsc::Sender<()>,
    release: std::sync::mpsc::Receiver<()>,
) -> String {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let base = format!(
        "http://127.0.0.1:{}",
        server.server_addr().to_ip().unwrap().port()
    );
    let release = Mutex::new(Some(release));
    std::thread::spawn(move || {
        for request in server.incoming_requests() {
            if let Some(release) = release.lock().unwrap().take() {
                let _ = arrived.send(());
                let _ = release.recv_timeout(Duration::from_secs(5));
            }
            let _ = request.respond(json_response(404, &json!({})));
        }
    });
    base
}

#[test]
fn a_flow_cancelled_during_discovery_reports_no_failure() {
    for cancel in [true, false] {
        let (arrived_tx, arrived) = std::sync::mpsc::channel();
        let (release, release_rx) = std::sync::mpsc::channel();
        let base = held_server(arrived_tx, release_rx);
        let root = TempDir::new().unwrap();
        catalog(root.path(), &base);
        let (hub, host) = bus::hub();
        let client = hub.connect();
        let mut sign_ins = SignIns::new(Arc::new(Grants::new(store())), root.path());
        let flow = McpSignInId::generate();
        sign_ins.begin(
            client.id(),
            flow,
            "remote".into(),
            None,
            host.mailbox(To::Client(client.id())),
            host.mailbox(To::Everyone),
        );
        arrived.recv_timeout(Duration::from_secs(5)).unwrap();
        if cancel {
            sign_ins.cancel(client.id(), flow);
        }
        release.send(()).unwrap();
        let failed = AtomicBool::new(false);
        let until = Instant::now() + Duration::from_secs(2);
        while let Some(left) = until.checked_duration_since(Instant::now()) {
            if let Ok(Message::McpSignInFailed { flow: told, .. }) =
                client.from_host().recv_timeout(left)
            {
                assert_eq!(told, flow);
                failed.store(true, Ordering::SeqCst);
                break;
            }
        }
        assert_eq!(failed.load(Ordering::SeqCst), !cancel, "cancel: {cancel}");
    }
}

// ── a connector token: a refused refresh, a lifetime in text, a store that refuses ──

/// A memory store whose writes fail while `refuse` is set.
#[derive(Default)]
struct Flaky {
    inner: MemorySecretStore,
    refuse: Arc<AtomicBool>,
}

impl SecretStore for Flaky {
    fn list(&self) -> agent_manager::Result<Vec<CredentialMeta>> {
        self.inner.list()
    }
    fn get(&self, id: &CredentialId) -> agent_manager::Result<Option<Vec<CredentialBlob>>> {
        self.inner.get(id)
    }
    fn set(&self, id: &CredentialId, blobs: &[CredentialBlob]) -> agent_manager::Result<()> {
        if self.refuse.load(Ordering::SeqCst) {
            anyhow::bail!("the store is locked");
        }
        self.inner.set(id, blobs)
    }
    fn delete(&self, id: &CredentialId) -> agent_manager::Result<()> {
        self.inner.delete(id)
    }
    fn rename(&self, from: &CredentialId, to_name: &str) -> agent_manager::Result<()> {
        self.inner.rename(from, to_name)
    }
}

fn gitlab(base: &str) -> Connection {
    Connection {
        id: ConnectionId::generate(),
        provider: ProviderId::Gitlab,
        label: "work".into(),
        instance: Some(base.to_string()),
        auth: AuthKind::Oauth,
        scopes: Vec::new(),
        account: "me".into(),
        client_id: Some("cid".into()),
        oauth_app: None,
        via: None,
        own_cli: false,
    }
}

#[test]
fn a_connector_refresh_refused_with_invalid_grant_expires_the_connection_once() {
    let seen = Arc::new(Seen::default());
    let base = mock(seen.clone());
    let settings = Arc::new(Settings::open(Box::new(MemorySettingsStore::default())));
    let store = store();
    let connection = gitlab(&base);
    let now = now_ms() / 1000;
    let token = Token {
        access_token: "old".into(),
        refresh_token: Some("bad".into()),
        expires_at: Some(now + 10),
        ..Token::default()
    };
    store
        .put(connection.provider, connection.id, &token)
        .unwrap();
    assert_eq!(
        access_token(&settings, &store, &connection).as_deref(),
        Some("old")
    );
    let stored = store.token(connection.provider, connection.id).unwrap();
    assert_eq!(stored.refresh_token, None);
    assert!(matches!(
        store.status(connection.provider, connection.id, now_ms()),
        LoginStatus::Expired { .. }
    ));
    // No later use asks the provider again.
    assert_eq!(
        access_token(&settings, &store, &connection).as_deref(),
        Some("old")
    );
    assert_eq!(seen.refused.load(Ordering::SeqCst), 1);
}

#[test]
fn a_connector_lifetime_in_text_is_read() {
    let seen = Arc::new(Seen::default());
    let base = mock(seen);
    let settings = Arc::new(Settings::open(Box::new(MemorySettingsStore::default())));
    let store = store();
    let connection = gitlab(&base);
    let now = now_ms() / 1000;
    let token = Token {
        access_token: "old".into(),
        refresh_token: Some("rt-text".into()),
        expires_at: Some(now + 10),
        ..Token::default()
    };
    store
        .put(connection.provider, connection.id, &token)
        .unwrap();
    assert_eq!(
        access_token(&settings, &store, &connection).as_deref(),
        Some("text-1")
    );
    let stored = store.token(connection.provider, connection.id).unwrap();
    assert!(stored.expires_at.unwrap() > now + 3000);
}

#[test]
fn a_rotated_connector_token_the_store_refuses_is_kept_and_stored_at_the_next_use() {
    let seen = Arc::new(Seen::default());
    let base = mock(seen.clone());
    let settings = Arc::new(Settings::open(Box::new(MemorySettingsStore::default())));
    let flaky = Flaky::default();
    let refuse = flaky.refuse.clone();
    let store = Arc::new(Store::with_secrets(Box::new(flaky)));
    let connection = gitlab(&base);
    let now = now_ms() / 1000;
    let token = Token {
        access_token: "old".into(),
        refresh_token: Some("rt-1".into()),
        expires_at: Some(now + 10),
        ..Token::default()
    };
    store
        .put(connection.provider, connection.id, &token)
        .unwrap();
    refuse.store(true, Ordering::SeqCst);
    assert_eq!(
        access_token(&settings, &store, &connection).as_deref(),
        Some("fresh-1")
    );
    // Not stored, and kept: the next use answers it without a second refresh.
    assert_eq!(
        store
            .token(connection.provider, connection.id)
            .unwrap()
            .refresh_token
            .as_deref(),
        Some("rt-1")
    );
    assert_eq!(
        access_token(&settings, &store, &connection).as_deref(),
        Some("fresh-1")
    );
    assert_eq!(seen.refreshes.load(Ordering::SeqCst), 1);
    // The store takes writes again: the next use stores the rotated refresh token.
    refuse.store(false, Ordering::SeqCst);
    assert_eq!(
        access_token(&settings, &store, &connection).as_deref(),
        Some("fresh-1")
    );
    let stored = store.token(connection.provider, connection.id).unwrap();
    assert_eq!(stored.refresh_token.as_deref(), Some("rt-2"));
    assert!(store.unsaved(connection.id).is_none());
}

/// GitHub answers a refused refresh with a 200 and a word of its own, and takes a refresh token
/// once. The refresh of a GitHub App carries the client secret of the registration.
#[test]
fn a_github_app_token_is_refreshed_with_the_secret_of_its_registration() {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let base = format!("http://{}", server.server_addr().to_ip().unwrap());
    let asked = Arc::new(AtomicUsize::new(0));
    let count = asked.clone();
    std::thread::spawn(move || {
        for mut request in server.incoming_requests() {
            count.fetch_add(1, Ordering::SeqCst);
            let mut body = String::new();
            let _ = request.as_reader().read_to_string(&mut body);
            let fields = form(&body);
            let field = |name: &str| fields.get(name).map(String::as_str);
            let answer = if request.url() != "/login/oauth/access_token" {
                json!({"error": "Not Found"})
            } else if field("client_id") != Some("Iv1") || field("client_secret") != Some("right") {
                json!({"error": "incorrect_client_credentials"})
            } else if field("refresh_token") == Some("ghr_1") {
                json!({"access_token": "ghu_2", "expires_in": 28800, "refresh_token": "ghr_2",
                       "token_type": "bearer", "scope": ""})
            } else {
                json!({"error": "bad_refresh_token"})
            };
            let _ = request.respond(json_response(200, &answer));
        }
    });
    let settings = Arc::new(Settings::open(Box::new(MemorySettingsStore::default())));
    let store = store();
    let app = OauthAppId::generate();
    settings
        .update_host(|host| {
            host.oauth_apps.push(OauthApp {
                id: app,
                provider: ProviderId::Github,
                name: "mine".into(),
                origin: Some(base.clone()),
                client_id: "Iv1".into(),
                has_secret: true,
            });
        })
        .unwrap();
    store.set_app_secret(app, "right").unwrap();
    let connection = Connection {
        provider: ProviderId::Github,
        client_id: Some("Iv1".into()),
        oauth_app: Some(app),
        ..gitlab(&base)
    };
    let hold = |refresh: &str| {
        let token = Token {
            access_token: "ghu_1".into(),
            refresh_token: Some(refresh.into()),
            expires_at: Some(now_ms() / 1000 + 10),
            ..Token::default()
        };
        store
            .put(connection.provider, connection.id, &token)
            .unwrap();
    };
    let ask = || access_token(&settings, &store, &connection);
    let held = || store.token(connection.provider, connection.id).unwrap();

    hold("ghr_1");
    assert_eq!(ask().as_deref(), Some("ghu_2"));
    assert_eq!(held().refresh_token.as_deref(), Some("ghr_2"));

    hold("used");
    assert_eq!(ask().as_deref(), Some("ghu_1"));
    assert_eq!(held().refresh_token, None);
    ask();
    assert_eq!(
        asked.load(Ordering::SeqCst),
        2,
        "a refused token is not sent again"
    );
}
