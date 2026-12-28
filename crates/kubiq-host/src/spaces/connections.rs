//! The connections of the user, for the power `connections` of a space.
//!
//! The engine checked the manifest, the answers of the user and the path. Here the path is joined to
//! the address of the API, and the credential goes in. **The parsed address decides**, and it is
//! checked again for each redirect: the origin and the base path are those of the connection. So a
//! credential reaches the API that the user connected, and nothing else.
//!
//! Plain `http` works only for a server that the user connected with an `http` address, as in the
//! rest of Kubiq.

use std::collections::BTreeMap;
use std::io::Read;
use std::sync::Arc;
use std::time::Instant;

use kubiq_proto::connectors::{self as wire, AuthKind, InstanceNeed, ProviderId};
use kubiq_spaces::connections::{self as engine, Connection, Incoming, Outgoing, acts_as_another};
use kubiq_spaces::powers::{CallError, Code, HTTP_BODY_CAP, HTTP_REDIRECTS};
use kubiq_spaces::secrets::Hidden;
use ureq::{ErrorKind, RequestUrl};

use crate::connectors::store::{Store, slug};
use crate::connectors::{http, providers, refresh, tls};
use crate::settings::Settings;
use crate::tasksrc::{trello, wire::USER_AGENT};

pub struct Connections {
    settings: Arc<Settings>,
    store: Arc<Store>,
}

impl Connections {
    pub fn new(settings: Arc<Settings>, store: Arc<Store>) -> Connections {
        Connections { settings, store }
    }
}

fn fail(why: impl std::fmt::Display) -> CallError {
    CallError::fail(format!("connections: {why}"))
}

/// An address, as the HTTP client itself reads it.
fn parse(url: &str) -> Option<RequestUrl> {
    ureq::get(url).request_url().ok()
}

/// Where the API of a connection is.
struct Api {
    provider: String,
    origin: String,
    /// With no `/` at its end.
    path: String,
}

impl Api {
    fn of(connection: &wire::Connection) -> Option<Api> {
        let url = providers::api_url(connection.provider, connection.instance.as_deref(), "");
        let url = parse(&url.ok()?)?;
        let url = url.as_url();
        // The client would send a name in the address as a credential, and after a `?` the path of
        // the script would not be a path.
        let plain = url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none();
        plain.then(|| Api {
            provider: slug(connection.provider),
            origin: url.origin().ascii_serialization(),
            path: url.path().trim_end_matches('/').to_string(),
        })
    }

    /// Is this address in the API, and at a path that the space may use?
    fn holds(&self, url: &RequestUrl, request: &Outgoing) -> bool {
        let url = url.as_url();
        if url.origin().ascii_serialization() != self.origin
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return false;
        }
        let under = url.path().strip_prefix(&self.path);
        let query = format!("?{}", url.query().unwrap_or_default());
        under.is_some_and(|path| request.allows(path))
            && !acts_as_another(&self.provider, &query, None)
    }
}

/// The `Authorization` header that Kubiq itself sends for this connection.
fn authorization(
    settings: &Settings,
    store: &Store,
    connection: &wire::Connection,
    hidden: &mut Hidden,
) -> Result<String, CallError> {
    if connection.auth == AuthKind::Cli || connection.own_cli {
        return Err(fail(
            "this connection uses the sign-in of a command line tool, which is not available in a space.",
        ));
    }
    let token = refresh::access_token(settings, store, connection);
    let token = token.filter(|t| !t.trim().is_empty()).ok_or_else(|| {
        fail(
            "this connection is not signed in. Test it in the settings of Kubiq, or connect again.",
        )
    })?;
    hidden.add(&token);
    Ok(match (connection.provider, connection.auth) {
        (ProviderId::Trello, _) => {
            let (key, token) = trello::split_secret(&token).map_err(fail)?;
            hidden.add(key);
            hidden.add(token);
            trello::auth_header(key, token)
        }
        (ProviderId::AzureDevops, AuthKind::Token) => http::basic(&token),
        _ => format!("Bearer {token}"),
    })
}

/// Why no answer came. The words of the client hold the address, so only its kind goes out.
fn unreachable(error: &ureq::Transport, seen: &tls::Seen, late: bool) -> CallError {
    if tls::lock(seen).take().is_some() {
        return fail(
            "the certificate of the server is not trusted. Test the connection in the settings of Kubiq to look at it.",
        );
    }
    match error.kind() {
        _ if late => timed_out(),
        ErrorKind::Dns => CallError::new(
            Code::NotFound,
            "connections: the address of the server is unknown.",
        ),
        kind => fail(format!("there is no answer: {kind}.")),
    }
}

fn timed_out() -> CallError {
    CallError::new(
        Code::Timeout,
        "connections: no answer from the server in time.",
    )
}

/// The address of a redirect that nobody follows. A service can put a key of its own into the query,
/// for a download from another host.
fn without_secrets(url: &RequestUrl) -> String {
    let mut url = url.as_url().clone();
    let _ = url.set_username("");
    let _ = url.set_password(None);
    url.set_query(None);
    url.set_fragment(None);
    url.to_string()
}

impl Connections {
    fn send(
        &self,
        id: &str,
        request: &Outgoing,
        hidden: &mut Hidden,
    ) -> Result<Incoming, CallError> {
        let deadline = Instant::now() + request.timeout;
        // Read for each call, so a connection that the user removed is gone at the next one.
        let host = self.settings.host();
        let mut all = host.connections.iter();
        let connection = all
            .find(|c| c.id.to_string() == id)
            .ok_or_else(|| CallError::new(Code::NotFound, "connections: this one is gone."))?;
        let bad = || fail("the address of this connection is not available in a space.");
        let api = Api::of(connection).ok_or_else(bad)?;
        let instance = connection.instance.as_deref();
        let url = providers::api_url(connection.provider, instance, &request.path);
        let mut url = url.ok().and_then(|url| parse(&url)).ok_or_else(bad)?;
        if !api.holds(&url, request) {
            return Err(fail("the path leaves the API of the connection."));
        }
        let origin = providers::instance_origin(connection.provider, instance);
        let pin = origin.ok().and_then(|origin| {
            let mut pins = host.trusted_certs.iter();
            pins.find(|held| held.origin == origin)
                .map(|held| held.sha256.as_str())
        });
        let authorization = authorization(&self.settings, &self.store, connection, hidden)?;

        let seen = tls::seen();
        let agent = http::agent(pin, &seen);
        let mut method = request.method.as_str();
        let mut body = request.body.as_deref();
        for _ in 0..=HTTP_REDIRECTS {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(timed_out());
            }
            let mut call = agent
                .request(method, url.as_url().as_str())
                .timeout(left)
                .set("Accept", "application/json")
                .set("User-Agent", USER_AGENT);
            for (name, value) in &request.headers {
                let of_body = name.to_ascii_lowercase().starts_with("content-");
                // A redirect can turn the request into one with no body.
                if !of_body || method == request.method {
                    call = call.set(name, value);
                }
            }
            // The last one, so no header of the script is in its place.
            call = call.set("Authorization", &authorization);
            let sent = match body {
                Some(body) if !["GET", "HEAD"].contains(&method) => {
                    call.send_bytes(body.as_bytes())
                }
                None if ["POST", "PUT", "PATCH"].contains(&method) => call.send_bytes(&[]),
                _ => call.call(),
            };
            let late = || Instant::now() >= deadline;
            let response = match sent {
                Ok(response) | Err(ureq::Error::Status(_, response)) => response,
                Err(ureq::Error::Transport(e)) => return Err(unreachable(&e, &seen, late())),
            };
            let status = response.status();
            if matches!(status, 301 | 302 | 303 | 307 | 308)
                && let Some(location) = response.header("location")
            {
                let next = url.as_url().join(location).ok();
                let next = next.and_then(|next| parse(next.as_str()));
                match next {
                    Some(next) if api.holds(&next, request) => {
                        url = next;
                        if status <= 303 && method != "HEAD" {
                            method = "GET";
                            body = None;
                        }
                        continue;
                    }
                    // The body of such an answer has the whole address again.
                    next => {
                        let location = next.as_ref().map(without_secrets).unwrap_or_default();
                        return Ok(Incoming {
                            status,
                            url: url.as_url().to_string(),
                            headers: BTreeMap::from([("location".into(), location)]),
                            body: String::new(),
                        });
                    }
                }
            }
            let mut headers = BTreeMap::new();
            for name in response.headers_names() {
                let values = response.all(&name).join(", ");
                headers.insert(name.to_ascii_lowercase(), values);
            }
            let mut bytes = Vec::new();
            let read = response
                .into_reader()
                .take(HTTP_BODY_CAP + 1)
                .read_to_end(&mut bytes);
            if bytes.len() as u64 > HTTP_BODY_CAP {
                return Err(CallError::new(
                    Code::TooLarge,
                    format!(
                        "connections: the answer is larger than {} MiB.",
                        HTTP_BODY_CAP >> 20
                    ),
                ));
            }
            read.map_err(|e| match late() {
                true => timed_out(),
                false => fail(format!("the answer broke off: {}.", e.kind())),
            })?;
            return Ok(Incoming {
                status,
                url: url.as_url().to_string(),
                headers,
                body: String::from_utf8_lossy(&bytes).into_owned(),
            });
        }
        Err(fail(format!("more than {HTTP_REDIRECTS} redirects.")))
    }
}

/// The address that a person typed, without a credential in it.
fn shown(connection: &wire::Connection) -> Option<String> {
    if connection.provider.instance_need() == InstanceNeed::Tenant {
        return None;
    }
    let url = parse(connection.instance.as_deref()?.trim())?;
    Some(without_secrets(&url).trim_end_matches('/').to_string())
}

impl engine::Connections for Connections {
    fn list(&self) -> Result<Vec<Connection>, String> {
        let all = self.settings.host().connections;
        let all = all.into_iter().map(|c| Connection {
            id: c.id.to_string(),
            provider: slug(c.provider),
            instance: shown(&c),
            label: c.label,
            account: c.account,
        });
        Ok(all.collect())
    }

    fn fetch(&self, id: &str, request: Outgoing) -> Result<Incoming, CallError> {
        let mut hidden = Hidden::default();
        match self.send(id, &request, &mut hidden) {
            Ok(answer) => Ok(Incoming {
                status: answer.status,
                url: hidden.clean(&answer.url),
                headers: answer
                    .headers
                    .iter()
                    .map(|(name, value)| (hidden.clean(name), hidden.clean(value)))
                    .collect(),
                body: hidden.clean(&answer.body),
            }),
            Err(mut error) => {
                error.message = hidden.clean(&error.message);
                Err(error)
            }
        }
    }
}

/// Each server is on 127.0.0.1. A connection with an `http` address of its own reaches it by the
/// rules of the real thing, so nothing here opens a door for a test.
#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::time::Duration;

    use agent_manager::credentials::MemorySecretStore;
    use base64::Engine as _;
    use base64::prelude::BASE64_STANDARD;
    use kubiq_proto::ids::ConnectionId;
    use kubiq_spaces::connections::Connections as _;

    use super::*;
    use crate::connectors::store::Token;
    use crate::store::memory::MemorySettingsStore;

    const TOKEN: &str = "pat/with+odd=\"chars\"";

    type Reply = tiny_http::Response<std::io::Cursor<Vec<u8>>>;
    /// The method, the path and the headers of each request, as `name: value` in lower-case names.
    type Asked = Arc<Mutex<Vec<(String, String, Vec<String>)>>>;

    fn serve(answer: impl Fn(&str, &[String]) -> Reply + Send + 'static) -> (String, Asked) {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let base = format!("http://{}", server.server_addr().to_ip().unwrap());
        let asked = Asked::default();
        let heard = asked.clone();
        std::thread::spawn(move || {
            for request in server.incoming_requests() {
                let headers: Vec<String> = request
                    .headers()
                    .iter()
                    .map(|h| format!("{}: {}", h.field.as_str().as_str().to_lowercase(), h.value))
                    .collect();
                let (method, url) = (request.method().to_string(), request.url().to_string());
                let reply = answer(&url, &headers);
                heard.lock().unwrap().push((method, url, headers));
                let _ = request.respond(reply);
            }
        });
        (base, asked)
    }

    fn said(text: impl Into<String>) -> Reply {
        tiny_http::Response::from_string(text)
    }

    fn header(name: &str, value: &str) -> tiny_http::Header {
        tiny_http::Header::from_bytes(name, value).unwrap()
    }

    fn redirect(status: u16, to: &str) -> Reply {
        said(format!("<a href=\"{to}\">Moved</a>"))
            .with_status_code(status)
            .with_header(header("Location", to))
    }

    struct Desk {
        connections: Connections,
        id: ConnectionId,
    }

    impl Desk {
        fn new(provider: ProviderId, instance: &str, auth: AuthKind, token: &str) -> Desk {
            let settings = Arc::new(Settings::open(Box::new(MemorySettingsStore::new())));
            let store = Arc::new(Store::with_secrets(Box::new(MemorySecretStore::new())));
            let id = ConnectionId::generate();
            let connection = wire::Connection {
                id,
                provider,
                label: "work".into(),
                instance: Some(instance.into()),
                auth,
                scopes: Vec::new(),
                account: "ada".into(),
                client_id: None,
                oauth_app: None,
                via: None,
                own_cli: false,
            };
            settings
                .update_host(|host| host.connections.push(connection))
                .unwrap();
            let token = Token {
                access_token: token.into(),
                ..Token::default()
            };
            store.put(provider, id, &token).unwrap();
            Desk {
                connections: Connections::new(settings, store),
                id,
            }
        }

        fn gitea(instance: &str) -> Desk {
            Desk::new(ProviderId::Gitea, instance, AuthKind::Token, TOKEN)
        }

        fn send(&self, request: Outgoing) -> Result<Incoming, CallError> {
            self.connections.fetch(&self.id.to_string(), request)
        }

        fn get(&self, path: &str) -> Result<Incoming, CallError> {
            self.send(ask("GET", path, None, &[]))
        }
    }

    fn ask(method: &str, path: &str, body: Option<&str>, paths: &[&str]) -> Outgoing {
        let paths: Vec<String> = paths.iter().map(|p| p.to_string()).collect();
        let body = body.map(str::to_string);
        let headers = vec![("Content-Type".to_string(), "text/plain".to_string())];
        Outgoing::new(method, path, headers, body, Duration::from_secs(10), &paths).unwrap()
    }

    fn sent(asked: &Asked, name: &str) -> Vec<String> {
        let asked = asked.lock().unwrap();
        let (_, _, headers) = asked.last().unwrap();
        let start = format!("{name}: ");
        let found = headers.iter().filter_map(|h| h.strip_prefix(&start));
        found.map(str::to_string).collect()
    }

    #[test]
    fn each_provider_gets_its_own_kind_of_credential() {
        let (base, asked) = serve(|_, _| said("{}"));
        let pat = format!("Basic {}", BASE64_STANDARD.encode(":pat"));
        let pair = r#"OAuth oauth_consumer_key="key1", oauth_token="token1""#;
        let trello = trello::split_secret("key1:token1").unwrap();
        assert_eq!(trello::auth_header(trello.0, trello.1), pair);
        for (provider, auth, path, want) in [
            (
                ProviderId::Github,
                AuthKind::Token,
                "/api/v3/x",
                "Bearer pat",
            ),
            (
                ProviderId::Gitlab,
                AuthKind::Token,
                "/api/v4/x",
                "Bearer pat",
            ),
            (
                ProviderId::Gitea,
                AuthKind::Token,
                "/api/v1/x",
                "Bearer pat",
            ),
            (ProviderId::Atlassian, AuthKind::Token, "/x", "Bearer pat"),
            (ProviderId::AzureDevops, AuthKind::Token, "/_apis/x", &pat),
            (
                ProviderId::AzureDevops,
                AuthKind::Oauth,
                "/_apis/x",
                "Bearer pat",
            ),
        ] {
            let desk = Desk::new(provider, &base, auth, "pat");
            let answer = desk.get("/x").unwrap();
            assert_eq!(answer.url, format!("{base}{path}"));
            assert_eq!(sent(&asked, "authorization"), [want], "{provider:?}");
        }
        // The two that have one cloud and no server of their own.
        for (provider, secret, origin, want) in [
            (
                ProviderId::Trello,
                "key1:token1",
                "https://api.trello.com",
                pair,
            ),
            (
                ProviderId::Google,
                "tok",
                "https://www.googleapis.com",
                "Bearer tok",
            ),
        ] {
            let desk = Desk::new(provider, "", AuthKind::Oauth, secret);
            let mut connection = desk.connections.settings.host().connections.remove(0);
            connection.instance = None;
            assert_eq!(Api::of(&connection).unwrap().origin, origin);
            let mut hidden = Hidden::default();
            let (settings, store) = (&desk.connections.settings, &desk.connections.store);
            let got = authorization(settings, store, &connection, &mut hidden).unwrap();
            assert_eq!(got, want);
            for part in secret.split(':') {
                assert_eq!(hidden.clean(&format!("[{part}]")), "[…]");
            }
        }
    }

    #[test]
    fn the_sign_in_of_a_command_line_tool_is_not_lent() {
        let (base, asked) = serve(|_, _| said("{}"));
        let desk = Desk::new(ProviderId::Entra, "contoso.com", AuthKind::Cli, "");
        let why = desk.get("/v1.0/me").err().unwrap().message;
        assert!(why.contains("command line tool"), "{why}");
        let desk = Desk::new(ProviderId::Gitea, &base, AuthKind::Token, "");
        let why = desk.get("/user").err().unwrap().message;
        assert!(why.contains("not signed in"), "{why}");
        assert!(asked.lock().unwrap().is_empty());
    }

    #[test]
    fn no_path_leaves_the_api() {
        let (base, asked) = serve(|_, _| said("{}"));
        let desk = Desk::gitea(&format!("{base}/git/"));
        assert_eq!(
            desk.get("/user?q=../a").unwrap().url,
            format!("{base}/git/api/v1/user?q=../a")
        );
        // The engine refuses these before. Here each one would have to pass the parsed address.
        for bad in [
            "",
            "user",
            "@evil.example/",
            ".evil.example/",
            ":1@evil.example/",
            "/../../admin",
            "/%2e%2e/%2E%2e/admin",
            "/..\\..\\admin",
            "/x/%252e%252e/admin",
            "/x/..%2fadmin",
            "/\t/../../admin",
            "\\\\evil.example/",
        ] {
            assert!(desk.get(bad).is_err(), "{bad}");
        }
        assert_eq!(asked.lock().unwrap().len(), 1);
        // An address that carries a credential, or where a path is no path.
        let bare = base.trim_start_matches("http://");
        for odd in [
            format!("http://ada:pw@{bare}"),
            format!("{base}/git?x="),
            format!("{base}/git#"),
        ] {
            assert!(Desk::gitea(&odd).get("/user").is_err(), "{odd}");
        }
        assert_eq!(asked.lock().unwrap().len(), 1);
        let list = Desk::gitea(&format!("http://ada:pw@{bare}/git/?k=v"));
        let list = list.connections.list().unwrap();
        assert_eq!(list[0].instance, Some(format!("{base}/git")));
        assert_eq!(list[0].provider, "gitea");
    }

    #[test]
    fn a_redirect_is_followed_only_inside_the_api() {
        let (other, stolen) = serve(|_, _| said("got it"));
        let to = other.clone();
        let (base, asked) = serve(move |url, _| match url {
            "/git/api/v1/old" => redirect(301, "/git/api/v1/new?a=b"),
            "/git/api/v1/keep" => redirect(307, "new"),
            "/git/api/v1/loop" => redirect(302, "loop"),
            "/git/api/v1/out" => redirect(302, "/admin?key=one"),
            "/git/api/v1/climb" => redirect(302, "../../admin?key=one"),
            "/git/api/v1/hidden" => redirect(302, "x/%252e%252e/admin"),
            "/git/api/v1/beside" => redirect(302, "/git/api/v10/x"),
            "/git/api/v1/odd" => redirect(302, "http://[bad"),
            "/git/api/v1/user" => redirect(302, &format!("http://ada:pw@{}/a", &to[7..])),
            "/git/api/v1/away" => redirect(307, &format!("{to}/file?sig=presigned#part")),
            "/git/api/v1/tls" => redirect(302, &to.replace("http:", "https:")),
            _ => said("here"),
        });
        let desk = Desk::gitea(&format!("{base}/git"));
        let answer = desk.send(ask("POST", "/old", Some("x"), &[])).unwrap();
        assert_eq!(answer.url, format!("{base}/git/api/v1/new?a=b"));
        assert_eq!((answer.status, answer.body.as_str()), (200, "here"));
        assert_eq!(asked.lock().unwrap().last().unwrap().0, "GET");
        assert!(sent(&asked, "content-type").is_empty());
        assert_eq!(sent(&asked, "authorization").len(), 1);
        desk.send(ask("POST", "/keep", Some("x"), &[])).unwrap();
        assert_eq!(asked.lock().unwrap().last().unwrap().0, "POST");
        assert!(
            desk.get("/loop")
                .err()
                .unwrap()
                .message
                .contains("redirects")
        );

        for (path, location) in [
            ("/out", format!("{base}/admin")),
            ("/climb", format!("{base}/git/admin")),
            ("/hidden", format!("{base}/git/api/v1/x/%252e%252e/admin")),
            ("/beside", format!("{base}/git/api/v10/x")),
            ("/odd", String::new()),
            ("/user", format!("{other}/a")),
            ("/away", format!("{other}/file")),
            ("/tls", format!("{}/", other.replace("http:", "https:"))),
        ] {
            let count = asked.lock().unwrap().len();
            let answer = desk.get(path).unwrap();
            assert!((301..=307).contains(&answer.status), "{path}");
            assert_eq!(answer.headers["location"], location, "{path}");
            assert_eq!((answer.headers.len(), answer.body.as_str()), (1, ""));
            assert_eq!(asked.lock().unwrap().len(), count + 1, "{path}");
        }
        assert!(stolen.lock().unwrap().is_empty());

        // `paths` of the manifest holds for a redirect too.
        let answer = desk.send(ask("GET", "/old", None, &["/old"])).unwrap();
        assert_eq!(answer.status, 301);
        let answer = desk.send(ask("GET", "/old", None, &["/old|/new"])).unwrap();
        assert_eq!(answer.status, 200);
    }

    /// `checked` of the engine refuses the first request. A redirect comes from the service.
    #[test]
    fn no_redirect_makes_gitlab_act_as_another_user() {
        let (base, asked) = serve(|url, _| match url {
            "/api/v4/old" => redirect(302, "/api/v4/user?s%75do=root"),
            _ => said("here"),
        });
        let desk = Desk::new(ProviderId::Gitlab, &base, AuthKind::Token, "pat");
        let answer = desk.get("/old").unwrap();
        assert_eq!(answer.status, 302);
        assert!(desk.get("/user?sudo=root").is_err());
        assert_eq!(asked.lock().unwrap().len(), 1);
        assert_eq!(desk.get("/user?a=sudo").unwrap().body, "here");
    }

    #[test]
    fn an_echo_of_the_credential_does_not_come_back() {
        let (base, _) = serve(|url, headers| {
            let auth = headers
                .iter()
                .find_map(|h| h.strip_prefix("authorization: "));
            let auth = auth.unwrap().to_string();
            let raw = auth.trim_start_matches("Bearer ").to_string();
            match &url["/api/v1".len()..] {
                "/raw" => said(auth.clone()).with_header(header("X-Echo", &auth)),
                "/json" => said(serde_json::json!({ "you": raw, "all": [auth] }).to_string()),
                "/base64" => said(BASE64_STANDARD.encode(format!("ada:{raw}"))),
                "/url" => said(crate::tasksrc::wire::encode(&raw)),
                "/error" => said(format!("no: {raw}")).with_status_code(401),
                "/here" => redirect(
                    302,
                    &format!("end?t={}", crate::tasksrc::wire::encode(&raw)),
                ),
                "/away" => redirect(302, &format!("https://{}.example/", "a")),
                _ => said("end"),
            }
        });
        let desk = Desk::gitea(&base);
        for path in [
            "/raw", "/json", "/base64", "/url", "/error", "/here", "/away",
        ] {
            let answer = desk.get(path).unwrap();
            let all = format!("{} {:?} {}", answer.url, answer.headers, answer.body);
            for form in [
                TOKEN.to_string(),
                TOKEN.replace('"', "\\\""),
                crate::tasksrc::wire::encode(TOKEN),
                BASE64_STANDARD.encode(format!("ada:{TOKEN}"))[8..24].to_string(),
            ] {
                assert!(!all.contains(&form), "{path}: {all}");
            }
            assert!(all.contains('…') || path == "/away", "{path}: {all}");
        }
        assert_eq!(desk.get("/error").unwrap().status, 401);
    }

    #[test]
    fn a_removed_connection_stops_at_the_next_call() {
        let (base, asked) = serve(|_, _| said("{}"));
        let desk = Desk::gitea(&base);
        desk.get("/user").unwrap();
        let settings = &desk.connections.settings;
        settings
            .update_host(|host| host.connections.clear())
            .unwrap();
        assert_eq!(desk.get("/user").err().unwrap().code, Code::NotFound);
        assert!(desk.connections.list().unwrap().is_empty());
        assert_eq!(asked.lock().unwrap().len(), 1);
    }

    #[test]
    fn a_large_answer_and_a_slow_one_end() {
        let (base, _) = serve(|url, _| {
            if url.ends_with("/slow") {
                std::thread::sleep(Duration::from_secs(3));
            }
            said("x".repeat(HTTP_BODY_CAP as usize + 1))
        });
        let desk = Desk::gitea(&base);
        assert_eq!(desk.get("/large").err().unwrap().code, Code::TooLarge);
        let began = Instant::now();
        let wait = Duration::from_millis(200);
        let slow = Outgoing::new("GET", "/slow", Vec::new(), None, wait, &[]).unwrap();
        assert_eq!(desk.send(slow).err().unwrap().code, Code::Timeout);
        assert!(began.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn an_expired_token_is_renewed_once_through_the_gate_of_kubiq() {
        let (base, asked) = serve(|url, _| match url {
            "/login/oauth/access_token" => {
                std::thread::sleep(Duration::from_millis(100));
                said(r#"{"access_token":"fresh","refresh_token":"r2","expires_in":3600}"#)
            }
            _ => said("{}"),
        });
        let desk = Desk::gitea(&base);
        let settings = &desk.connections.settings;
        settings
            .update_host(|host| host.connections[0].client_id = Some("app".into()))
            .unwrap();
        let old = Token {
            access_token: "stale".into(),
            refresh_token: Some("r1".into()),
            expires_at: Some(1),
            ..Token::default()
        };
        let store = &desk.connections.store;
        store.put(ProviderId::Gitea, desk.id, &old).unwrap();
        std::thread::scope(|scope| {
            for _ in 0..3 {
                scope.spawn(|| desk.get("/user").unwrap());
            }
        });
        let asked = asked.lock().unwrap();
        let renewals = asked.iter().filter(|(_, url, _)| url.starts_with("/login"));
        assert_eq!(renewals.count(), 1);
        let calls = asked.iter().filter(|(_, url, _)| url.ends_with("/user"));
        for (_, _, headers) in calls {
            assert!(headers.contains(&"authorization: Bearer fresh".to_string()));
        }
    }

    /// One answer over TLS for each connection, with the certificate of the tests of the tunnel.
    fn serve_tls() -> (String, String) {
        use std::io::{BufRead, BufReader, Write};
        let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/../kubiq-tunnel/testdata");
        let read = |name: &str| std::fs::read(format!("{folder}/{name}")).unwrap();
        let (cert, key) = (read("cert.pem"), read("key.pem"));
        let certs: Vec<_> = rustls_pemfile::certs(&mut &*cert)
            .map(Result::unwrap)
            .collect();
        let key = rustls_pemfile::private_key(&mut &*key).unwrap().unwrap();
        let pin = tls::fingerprint(&certs[0]);
        let config = rustls::ServerConfig::builder_with_provider(tls::provider())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(certs, key)
            .unwrap();
        let config = Arc::new(config);
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("https://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let tls = rustls::ServerConnection::new(config.clone()).unwrap();
                let mut stream = rustls::StreamOwned::new(tls, stream.unwrap());
                let head = BufReader::new(&mut stream).lines();
                // A client that does not trust the certificate goes away.
                if head.map_while(Result::ok).any(|line| line.is_empty()) {
                    let answer =
                        "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok";
                    let _ = stream.write_all(answer.as_bytes());
                    let _ = stream.flush();
                }
            }
        });
        (base, pin)
    }

    #[test]
    fn the_certificate_is_the_one_that_the_user_accepted() {
        let (base, sha256) = serve_tls();
        let desk = Desk::gitea(&base);
        let pin = |sha256: &str| {
            let cert = wire::TrustedCert {
                origin: base.clone(),
                sha256: sha256.into(),
                subject: String::new(),
                issuer: String::new(),
                not_after: 0,
            };
            let settings = &desk.connections.settings;
            settings
                .update_host(|host| host.trusted_certs = vec![cert])
                .unwrap();
        };
        let refused = || desk.get("/user").err().unwrap().message;
        assert!(refused().contains("certificate"));
        pin(&"0".repeat(64));
        assert!(refused().contains("certificate"));
        pin(&sha256);
        assert_eq!(desk.get("/user").unwrap().body, "ok");
    }

    #[test]
    fn no_error_says_the_token() {
        // Nobody listens there.
        let desk = Desk::gitea("http://127.0.0.1:1");
        let error = desk.get("/user?mine=1").err().unwrap();
        assert!(!error.message.contains("pat"), "{}", error.message);
        assert!(!error.message.contains("mine"), "{}", error.message);
    }
}
