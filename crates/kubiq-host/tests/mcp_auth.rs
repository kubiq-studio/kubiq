//! The MCP sign-in of the host (`D248`) against a mock authorization server on loopback: the grant
//! store over the connector store, the proxy route's token source, the composition rewrite, the
//! sign-in flow (loopback, pasted, cancelled), the sign-out, and a connector token refreshed on use.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use agent_manager::config::{McpOAuth, McpServer, McpTransport};
use agent_manager::credentials::MemorySecretStore;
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
use kubiq_proto::connectors::{AuthKind, Connection, ProviderId};
use kubiq_proto::ids::{ConnectionId, McpSignInId};
use kubiq_proto::mcp::McpAuthStatus;
use kubiq_proto::messages::{Message, Secret};
use serde_json::{Value, json};
use tempfile::TempDir;

// ── the mock authorization server and MCP server ────────────────────

#[derive(Default)]
struct Seen {
    refreshes: AtomicUsize,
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
                            json_response(400, &json!({"error": "invalid_grant"}))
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
    // A longer URL under the resource finds it in memory.
    assert_eq!(
        grants.cached("https://mcp.example/mcp/v1/"),
        Some(g.clone())
    );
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
            std::thread::spawn(move || grants.token(&url, false).unwrap())
        })
        .collect();
    for caller in callers {
        assert_eq!(caller.join().unwrap(), "fresh-1");
    }
    assert_eq!(seen.refreshes.load(Ordering::SeqCst), 1);
    // Valid now: no refresh. A refused token forces one, and the rotated refresh token is kept.
    assert_eq!(grants.token(&url, false).unwrap(), "fresh-1");
    assert_eq!(grants.token(&url, true).unwrap(), "fresh-2");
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
    let proxy = HostProxy::new(
        grants.clone(),
        agents.clone(),
        host.mailbox(To::Everyone),
        host.voice(),
    );
    let upstream = |url: String| Upstream {
        url,
        transport: UpstreamTransport::Http,
    };

    // No grant at all.
    let none = proxy.token("k", "remote", &upstream(format!("{base}/mcp")), false);
    assert!(
        matches!(none, Err(ProxyAuthError::NeedsSignIn(_))),
        "{none:?}"
    );
    // A grant the authorization server will not refresh.
    grants.save(&grant(&base, "bad", -1_000)).unwrap();
    let refused = proxy.token("k", "remote", &upstream(format!("{base}/mcp")), false);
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
        false,
    );
    assert!(
        matches!(transient, Err(ProxyAuthError::Transient(_))),
        "{transient:?}"
    );

    // A failure tells every window, and raises one notice for the agent, not one per request.
    agents.set_upstream("k", "remote", upstream(format!("{base}/mcp")));
    proxy.on_auth_failure("k", "remote", "the grant was refused");
    proxy.on_auth_failure("k", "remote", "the grant was refused");
    assert_eq!(auth_state(&client), McpAuthStatus::Expired);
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
    sign_ins.paste(flow, Secret::new(pasted));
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
    sign_ins.cancel(flow);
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

// ── a connector token, refreshed on use (`G144`) ────────────────────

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
