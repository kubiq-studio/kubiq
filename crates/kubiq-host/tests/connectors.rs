//! Connections to external services: the URL a provider's instance is reached at, the table behind
//! it, and the one thing in the family that is a security boundary rather than a convenience.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agent_manager::credentials::{
    CredentialBlob, CredentialId, CredentialMeta, MemorySecretStore, SecretStore,
};
use kubiq_host::connectors::flow::Answer;
use kubiq_host::connectors::providers::{self, api_url};
use kubiq_host::connectors::{Connectors, app, store, tls};
use kubiq_host::reply::Reply;
use kubiq_host::settings::Settings;
use kubiq_host::store::memory::MemorySettingsStore;
use kubiq_host::store::{SettingsStore, StoreError};
use kubiq_proto::bus::{self, Client, Hub, To};
use kubiq_proto::connectors::{AuthKind, ConnectError, Connection, OauthApp, ProviderId};
use kubiq_proto::ids::{ConnectId, ConnectionId, OauthAppId, SshProfileId};
use kubiq_proto::messages::{LoginStatus, Message, Secret};
use kubiq_proto::settings::{HostSettings, SettingsLayer};
use rustls::client::danger::ServerCertVerifier;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use tempfile::TempDir;

/// A leaf nothing on any machine trusts, generated once and committed:
///
/// ```text
/// openssl req -x509 -newkey rsa:2048 -nodes -keyout /dev/null -outform der \
///   -out crates/kubiq-host/tests/data/self-signed.der -days 3650 -subj "/CN=kubiq.test"
/// ```
const SELF_SIGNED: &[u8] = include_bytes!("data/self-signed.der");

#[test]
fn an_instance_url_is_joined_not_rebuilt() {
    // An on-premises install under a path keeps it — which is the whole reason the instance is
    // stored as typed rather than reconstructed from a host name.
    assert_eq!(
        api_url(
            ProviderId::Gitlab,
            Some("https://example.com/gitlab"),
            "/user"
        )
        .unwrap(),
        "https://example.com/gitlab/api/v4/user"
    );
    // One trailing slash is the same address, not a different one.
    assert_eq!(
        api_url(
            ProviderId::Gitlab,
            Some("https://example.com/gitlab/"),
            "/user"
        )
        .unwrap(),
        "https://example.com/gitlab/api/v4/user"
    );
    // The cloud host already has its base baked in; a self-hosted one does not.
    assert_eq!(
        api_url(ProviderId::Github, None, "/user").unwrap(),
        "https://api.github.com/user"
    );
    assert_eq!(
        api_url(ProviderId::Gitlab, None, "/user").unwrap(),
        "https://gitlab.com/api/v4/user"
    );
    assert_eq!(
        api_url(ProviderId::Gitlab, Some("https://gitlab.com"), "/user").unwrap(),
        "https://gitlab.com/api/v4/user"
    );
    assert_eq!(
        api_url(ProviderId::Github, Some("https://ghe.corp"), "/user").unwrap(),
        "https://ghe.corp/api/v3/user"
    );
}

#[test]
fn a_bare_host_name_is_not_an_instance() {
    // There is no scheme to assume, so this is refused where the user typed it rather than
    // guessed at and failed later.
    assert_eq!(
        api_url(ProviderId::Github, Some("ghe.corp"), "/user"),
        Err(ConnectError::BadInstance)
    );
}

#[test]
fn every_provider_row_is_complete() {
    // A half-landed edit to the table is what this catches: a row with no whoami cannot identify
    // an account, and a row with no account keys cannot read the answer.
    for &provider in ProviderId::all() {
        let row = providers::of(provider);
        assert!(!row.whoami.is_empty(), "{provider:?} names no whoami path");
        assert!(
            !row.account_keys.is_empty(),
            "{provider:?} names no account key"
        );
        assert!(!row.secret_prompt.is_empty(), "{provider:?} has no prompt");
    }
}

#[test]
fn an_account_name_is_the_first_key_the_body_has() {
    // Gitea answers `login`; a body with only `username` still resolves, because the row names
    // both in order.
    let login = serde_json::json!({ "login": "ada", "username": "ada-l" });
    assert_eq!(
        providers::account_name(ProviderId::Gitea, &login).as_deref(),
        Some("ada")
    );
    let username = serde_json::json!({ "username": "ada-l" });
    assert_eq!(
        providers::account_name(ProviderId::Gitea, &username).as_deref(),
        Some("ada-l")
    );
    // A body that answered something else is not this product — which is how a Gitea URL typed
    // into a GitLab connection fails at connect time rather than at first use.
    let elsewhere = serde_json::json!({ "displayName": "Ada" });
    assert_eq!(
        providers::account_name(ProviderId::Gitlab, &elsewhere),
        None
    );
}

#[test]
fn a_pin_accepts_exactly_one_certificate_and_describes_the_rest() {
    let der = CertificateDer::from(SELF_SIGNED);
    let name = ServerName::try_from("kubiq.test").unwrap();
    let sha256 = tls::fingerprint(SELF_SIGNED);

    // The pin the user vouched for: the machine still refuses the chain, and the fingerprint is
    // what lets it through.
    let seen = tls::seen();
    let verifier = tls::PinVerifier::new(Some(sha256.clone()), seen.clone());
    assert!(
        verifier
            .verify_server_cert(&der, &[], &name, &[], UnixTime::now())
            .is_ok()
    );

    // One hex digit out is a different certificate, and the answer is the same as for no pin at
    // all — plus a description of what was actually offered.
    let mut wrong = sha256.clone();
    wrong.replace_range(0..1, if sha256.starts_with('a') { "b" } else { "a" });
    let seen = tls::seen();
    let verifier = tls::PinVerifier::new(Some(wrong), seen.clone());
    assert!(
        verifier
            .verify_server_cert(&der, &[], &name, &[], UnixTime::now())
            .is_err()
    );
    let offered = tls::lock(&seen).clone().expect("the leaf was described");
    assert_eq!(offered.sha256, sha256);
    assert!(offered.self_signed, "a self-signed leaf says so");

    // No pin: refused, and described, so the interface has something to ask about.
    let seen = tls::seen();
    let verifier = tls::PinVerifier::new(None, seen.clone());
    assert!(
        verifier
            .verify_server_cert(&der, &[], &name, &[], UnixTime::now())
            .is_err()
    );
    assert_eq!(
        tls::lock(&seen).clone().map(|info| info.sha256).as_deref(),
        Some(sha256.as_str())
    );
}

#[test]
fn a_token_says_what_it_can_about_its_own_validity() {
    let now = 1_700_000_000_000;
    // An expiry in the future, in the seconds the OAuth answers use.
    let valid = vec![br#"{"access_token":"x","expires_at":1700000600}"#.to_vec()];
    assert_eq!(
        store::Store::status_of(&valid, now),
        LoginStatus::Valid {
            expires_at_ms: 1_700_000_600_000
        }
    );
    let expired = vec![br#"{"access_token":"x","expires_at":1699999000}"#.to_vec()];
    assert_eq!(
        store::Store::status_of(&expired, now),
        LoginStatus::Expired {
            expires_at_ms: 1_699_999_000_000
        }
    );
    // A personal access token names no expiry, and usually works anyway.
    let unknown = vec![br#"{"access_token":"x"}"#.to_vec()];
    assert_eq!(store::Store::status_of(&unknown, now), LoginStatus::Unknown);
    // Nothing stored at all.
    assert_eq!(store::Store::status_of(&[], now), LoginStatus::Missing);
}

/// A registration, named and filed where the resolver looks for it.
fn registration(name: &str, origin: Option<&str>, client_id: &str) -> OauthApp {
    OauthApp {
        id: OauthAppId::generate(),
        provider: ProviderId::Gitlab,
        name: name.to_string(),
        origin: origin.map(str::to_string),
        client_id: client_id.to_string(),
        has_secret: false,
    }
}

#[test]
fn a_named_registration_answers_before_one_that_merely_matches() {
    let matched = registration("the install's", Some("https://git.example.com"), "matched");
    let named = registration("team ci", Some("https://git.example.com"), "named");
    let settings = HostSettings {
        oauth_apps: vec![matched.clone(), named.clone()],
        ..HostSettings::default()
    };

    // Two registrations on one install: what tells them apart is the id the connection carries,
    // which is the whole reason a connection carries one.
    let (id, source) = app::resolve(
        &settings,
        ProviderId::Gitlab,
        Some("https://git.example.com"),
        None,
        Some(named.id),
    );
    assert_eq!(id.as_deref(), Some("named"));
    assert_eq!(source, app::ClientIdSource::Registration(named.id));

    // With none named, the one matching the provider and the instance still answers.
    let (id, source) = app::resolve(
        &settings,
        ProviderId::Gitlab,
        Some("https://git.example.com"),
        None,
        None,
    );
    assert_eq!(id.as_deref(), Some("matched"));
    assert_eq!(source, app::ClientIdSource::Registration(matched.id));

    // And a connection's own id still beats both: it names one install and one application.
    let (id, source) = app::resolve(
        &settings,
        ProviderId::Gitlab,
        Some("https://git.example.com"),
        Some("its own"),
        Some(named.id),
    );
    assert_eq!(id.as_deref(), Some("its own"));
    assert_eq!(source, app::ClientIdSource::Connection);

    // The interface sends the id of the picked registration too. The registration still answers,
    // because its client secret is filed under it.
    let (id, source) = app::resolve(
        &settings,
        ProviderId::Gitlab,
        Some("https://git.example.com"),
        Some("named"),
        Some(named.id),
    );
    assert_eq!(id.as_deref(), Some("named"));
    assert_eq!(source, app::ClientIdSource::Registration(named.id));
}

#[test]
fn a_registration_answers_before_the_build_does() {
    // Gitea ships no built-in application, so nothing answers without a registration — which is
    // what makes "there is no browser flow to open" a refusal rather than a broken URL.
    let settings = HostSettings::default();
    let (id, source) = app::resolve(&settings, ProviderId::Gitea, None, None, None);
    assert_eq!(id, None);
    assert_eq!(source, app::ClientIdSource::None);

    let registered = OauthApp {
        provider: ProviderId::Gitea,
        ..registration("ours", Some("https://git.example.com"), "registered")
    };
    let settings = HostSettings {
        oauth_apps: vec![registered.clone()],
        ..HostSettings::default()
    };
    let (id, source) = app::resolve(
        &settings,
        ProviderId::Gitea,
        Some("https://git.example.com"),
        None,
        None,
    );
    assert_eq!(id.as_deref(), Some("registered"));
    assert_eq!(source, app::ClientIdSource::Registration(registered.id));
}

#[test]
fn two_registrations_on_one_install_keep_two_secrets() {
    // The secret is filed under the registration's id and not under its provider and origin, which
    // is what stops the second registration overwriting the first one's secret.
    let first = registration("team ci", Some("https://git.example.com"), "one");
    let second = registration("personal", Some("https://git.example.com"), "two");
    assert_ne!(store::app_key(first.id), store::app_key(second.id));
    assert_eq!(store::app_key(first.id), store::app_key(first.id));
}

#[test]
fn a_registration_with_no_name_or_no_client_id_is_refused() {
    let dir = TempDir::new().unwrap();
    let settings = Arc::new(Settings::open(Box::new(MemorySettingsStore::default())));
    let connectors = Connectors::new(settings.clone(), dir.path());

    let refused = |replies: Vec<Reply>| {
        matches!(
            replies.as_slice(),
            [Reply::Asker(Message::ConnectorError { .. })]
        )
    };
    assert!(refused(connectors.save_app(
        None,
        ProviderId::Gitlab,
        "  ".to_string(),
        None,
        "an-id".to_string(),
    )));
    assert!(refused(connectors.save_app(
        None,
        ProviderId::Gitlab,
        "team ci".to_string(),
        None,
        String::new(),
    )));
    // A URL that is not one is refused where it is typed rather than stored as a row nothing can
    // ever match.
    assert!(refused(connectors.save_app(
        None,
        ProviderId::Gitlab,
        "team ci".to_string(),
        Some("git.example.com".to_string()),
        "an-id".to_string(),
    )));
    assert!(settings.host().oauth_apps.is_empty());

    // A complete one is written, and gets an id it did not send.
    let saved = connectors.save_app(
        None,
        ProviderId::Gitlab,
        "team ci".to_string(),
        Some("https://git.example.com/".to_string()),
        "an-id".to_string(),
    );
    assert!(!refused(saved));
    let held = settings.host().oauth_apps;
    assert_eq!(held.len(), 1);
    assert_eq!(held[0].name, "team ci");
    assert_eq!(held[0].origin.as_deref(), Some("https://git.example.com"));
}

/// An SSH profile's secret is filed in a namespace of its own, under the profile's id alone.
///
/// The id and not the address, so renaming a host or moving it to another port keeps the material
/// it already had; a namespace of its own, so nothing a connection or a registration files can
/// collide with it.
#[test]
fn an_ssh_secret_is_filed_under_the_profile_and_nothing_else() {
    let one = SshProfileId::generate();
    let two = SshProfileId::generate();

    assert_eq!(store::ssh_key(one).harness, "ssh");
    assert_eq!(store::ssh_key(one).name, one.to_string());
    assert_ne!(store::ssh_key(one), store::ssh_key(two));
    assert_eq!(store::ssh_key(one), store::ssh_key(one));
}

/// The material round trips, and a profile that stops naming it loses it.
///
/// Skipped where the platform has no secret service to talk to — the store is the real one on
/// purpose, because what this asserts is that a secret written through it comes back.
#[test]
fn an_ssh_secret_round_trips_and_is_pruned_with_its_profile() {
    let dir = TempDir::new().unwrap();
    let store = store::Store::open(dir.path());
    if store.usable().is_err() {
        eprintln!("no platform secret store here; skipping");
        return;
    }

    let profile = SshProfileId::generate();
    assert!(!store.has_ssh_secret(profile));
    assert_eq!(store.ssh_secret(profile), None);

    store.set_ssh_secret(profile, "a pass phrase").unwrap();
    assert!(store.has_ssh_secret(profile));
    assert_eq!(store.ssh_secret(profile).as_deref(), Some("a pass phrase"));

    // A second profile is a second secret, not an overwrite.
    let other = SshProfileId::generate();
    store.set_ssh_secret(other, "another").unwrap();
    assert_eq!(store.ssh_secret(profile).as_deref(), Some("a pass phrase"));

    store.clear_ssh_secret(profile).unwrap();
    assert!(!store.has_ssh_secret(profile));
    assert_eq!(store.ssh_secret(profile), None);
    assert!(store.has_ssh_secret(other));
}

// ── a connection that is renewed ─────────────────────────────────────

/// What a test does at the moment that a new token is written.
type OnPut = Arc<Mutex<Option<Box<dyn FnOnce() + Send>>>>;

/// Secrets in memory, with a stop before a write or a delete.
struct HookedSecrets(MemorySecretStore, OnPut);

impl SecretStore for HookedSecrets {
    fn list(&self) -> anyhow::Result<Vec<CredentialMeta>> {
        self.0.list()
    }

    fn get(&self, id: &CredentialId) -> anyhow::Result<Option<Vec<CredentialBlob>>> {
        self.0.get(id)
    }

    fn set(&self, id: &CredentialId, blobs: &[CredentialBlob]) -> anyhow::Result<()> {
        if let Some(run) = self.1.lock().unwrap().take() {
            run();
        }
        self.0.set(id, blobs)
    }

    fn delete(&self, id: &CredentialId) -> anyhow::Result<()> {
        if let Some(run) = self.1.lock().unwrap().take() {
            run();
        }
        self.0.delete(id)
    }

    fn rename(&self, from: &CredentialId, to_name: &str) -> anyhow::Result<()> {
        self.0.rename(from, to_name)
    }
}

/// While a token is taken away, nothing can find the connection to store another one for it.
#[test]
fn a_deleted_connection_has_no_record_when_its_token_goes() {
    let held = Renewal::new();
    let (settings, id) = (held.settings.clone(), held.id);
    let (tell, told) = std::sync::mpsc::channel();
    *held.on_put.lock().unwrap() = Some(Box::new(move || {
        let known = settings.host().connections.iter().any(|one| one.id == id);
        tell.send(known).unwrap();
    }));
    held.connectors.delete(id);
    assert_eq!(told.recv_timeout(Duration::from_secs(10)), Ok(false));
}

/// A record that cannot be taken away keeps its token.
#[test]
fn a_connection_that_stays_keeps_its_token() {
    let held = Renewal::new();
    held.disk.fail_writes(true);
    held.connectors.delete(held.id);
    std::thread::sleep(Duration::from_millis(100));
    let token = held.connectors.store().token(ProviderId::Gitlab, held.id);
    assert!(token.is_some());
}

#[test]
fn a_secret_is_not_in_a_debug_text() {
    let token = store::Token {
        access_token: "ghp_secret".into(),
        refresh_token: Some("ghr_secret".into()),
        ..Default::default()
    };
    let who = kubiq_host::tasksrc::Identity {
        provider: ProviderId::Github,
        instance: None,
        account: "ada".into(),
        token: Some("ghp_secret".into()),
        pin: None,
    };
    let text = format!("{token:?} {who:?}");
    assert!(text.contains("ada") && !text.contains("secret"), "{text}");
}

/// Settings in memory that the test can still reach, to make a write fail.
struct SharedSettings(Arc<MemorySettingsStore>);

impl SettingsStore for SharedSettings {
    fn get(&self, layer: SettingsLayer) -> Result<Option<String>, StoreError> {
        self.0.get(layer)
    }

    fn set(&self, layer: SettingsLayer, value: &str) -> Result<(), StoreError> {
        self.0.set(layer, value)
    }

    fn clear(&self, layer: SettingsLayer) -> Result<(), StoreError> {
        self.0.clear(layer)
    }
}

/// One GitLab connection with an old token, and a server that takes the token `good` only.
struct Renewal {
    _hub: Hub,
    ui: Client,
    host: bus::HostEnd,
    settings: Arc<Settings>,
    connectors: Connectors,
    id: ConnectionId,
    base: String,
    /// The server answers only after this is set.
    go: Arc<AtomicBool>,
    asked: Arc<AtomicBool>,
    renewed: Arc<Mutex<Vec<ConnectionId>>>,
    disk: Arc<MemorySettingsStore>,
    on_put: OnPut,
}

impl Renewal {
    fn new() -> Self {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let base = format!(
            "http://127.0.0.1:{}",
            server.server_addr().to_ip().unwrap().port()
        );
        let (go, asked) = (
            Arc::new(AtomicBool::new(true)),
            Arc::new(AtomicBool::new(false)),
        );
        let (gate, seen) = (go.clone(), asked.clone());
        std::thread::spawn(move || {
            for request in server.incoming_requests() {
                seen.store(true, Ordering::SeqCst);
                while !gate.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(5));
                }
                let good = request
                    .headers()
                    .iter()
                    .any(|one| one.value.as_str().ends_with("good"));
                let answer = tiny_http::Response::from_string(r#"{"username":"ada"}"#)
                    .with_status_code(if good { 200 } else { 401 });
                let _ = request.respond(answer);
            }
        });
        let disk = Arc::new(MemorySettingsStore::default());
        let settings = Arc::new(Settings::open(Box::new(SharedSettings(disk.clone()))));
        let id = ConnectionId::generate();
        settings
            .update_host(|host| {
                host.connections.push(Connection {
                    id,
                    provider: ProviderId::Gitlab,
                    label: "work".into(),
                    instance: Some(base.clone()),
                    auth: AuthKind::Token,
                    scopes: Vec::new(),
                    account: "old".into(),
                    client_id: None,
                    oauth_app: None,
                    via: None,
                    own_cli: false,
                })
            })
            .unwrap();
        let on_put = OnPut::default();
        let secrets = HookedSecrets(MemorySecretStore::new(), on_put.clone());
        let connectors = Connectors::with_store(
            settings.clone(),
            store::Store::with_secrets(Box::new(secrets)),
        );
        let old = store::Token {
            access_token: "old".into(),
            ..Default::default()
        };
        connectors
            .store()
            .put(ProviderId::Gitlab, id, &old)
            .unwrap();
        let renewed = Arc::new(Mutex::new(Vec::new()));
        let told = renewed.clone();
        connectors.on_renewed(move |id| told.lock().unwrap().push(id));
        let (hub, host) = bus::hub();
        let ui = hub.connect();
        Self {
            _hub: hub,
            ui,
            host,
            settings,
            connectors,
            id,
            base,
            go,
            asked,
            renewed,
            disk,
            on_put,
        }
    }

    fn begin(&mut self, provider: ProviderId, instance: &str) -> (ConnectId, Vec<Reply>) {
        let (client, flow) = (self.ui.id(), ConnectId::generate());
        let replies = self.connectors.begin(
            client,
            flow,
            provider,
            Some(instance.to_string()),
            "new name".into(),
            AuthKind::Token,
            None,
            None,
            None,
            Some(self.id),
            self.host.mailbox(To::Everyone),
            self.host.mailbox(To::Everyone),
        );
        (flow, replies)
    }

    /// Type a token into a flow that waits for one.
    fn paste(&mut self, flow: ConnectId, token: &str) {
        self.wait(|message| matches!(message, Message::ConnectPending { .. }));
        let answer = Answer::Secret(Secret::new(token));
        assert!(self.connectors.answer(flow, answer).is_empty());
    }

    fn wait(&self, done: impl Fn(&Message) -> bool) -> Message {
        loop {
            let left = Duration::from_secs(20);
            let message = self.ui.from_host().recv_timeout(left).expect("a message");
            if done(&message) {
                return message;
            }
        }
    }

    fn token(&self) -> String {
        let held = self.connectors.store().token(ProviderId::Gitlab, self.id);
        held.expect("a token").access_token
    }

    /// Nothing of the held connection changed.
    fn assert_untouched(&self) {
        let held = self.settings.host().connections;
        assert_eq!(held.len(), 1);
        assert_eq!((held[0].id, held[0].account.as_str()), (self.id, "old"));
        assert_eq!(held[0].label, "work");
        assert_eq!(self.token(), "old");
        assert!(self.renewed.lock().unwrap().is_empty());
    }
}

#[test]
fn a_renewed_connection_keeps_its_id_and_gets_the_new_token() {
    let mut desk = Renewal::new();
    let base = format!("{}/", desk.base);
    let (flow, _) = desk.begin(ProviderId::Gitlab, &base);
    desk.paste(flow, "good");
    let done = desk.wait(|message| matches!(message, Message::ConnectCaptured { .. }));
    let Message::ConnectCaptured { connection, .. } = done else {
        unreachable!()
    };
    assert_eq!(connection.connection.id, desk.id);
    let held = desk.settings.host().connections;
    assert_eq!(held.len(), 1);
    assert_eq!((held[0].id, held[0].account.as_str()), (desk.id, "ada"));
    assert_eq!(held[0].label, "new name");
    assert_eq!(desk.token(), "good");
    assert_eq!(*desk.renewed.lock().unwrap(), [desk.id]);
}

#[test]
fn a_renewal_that_fails_or_is_cancelled_changes_nothing() {
    let mut desk = Renewal::new();
    let base = desk.base.clone();
    let (flow, _) = desk.begin(ProviderId::Gitlab, &base);
    desk.paste(flow, "bad");
    desk.wait(|message| matches!(message, Message::ConnectFailed { .. }));
    desk.assert_untouched();

    // Cancelled while the server looks at a good token.
    desk.go.store(false, Ordering::SeqCst);
    desk.asked.store(false, Ordering::SeqCst);
    let (flow, _) = desk.begin(ProviderId::Gitlab, &base);
    desk.paste(flow, "good");
    while !desk.asked.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(5));
    }
    desk.connectors.cancel(flow);
    desk.go.store(true, Ordering::SeqCst);
    std::thread::sleep(Duration::from_millis(300));
    desk.assert_untouched();
}

/// The new token was written, and then the record could not be.
#[test]
fn a_renewal_whose_record_is_not_saved_puts_the_old_token_back() {
    let mut desk = Renewal::new();
    let base = desk.base.clone();
    let (flow, _) = desk.begin(ProviderId::Gitlab, &base);
    desk.disk.fail_writes(true);
    desk.paste(flow, "good");
    desk.wait(|message| matches!(message, Message::ConnectFailed { .. }));
    desk.assert_untouched();
}

/// The user deletes the connection while its new token is written.
#[test]
fn a_renewal_does_not_bring_back_a_deleted_connection() {
    let mut desk = Renewal::new();
    let base = desk.base.clone();
    let (flow, _) = desk.begin(ProviderId::Gitlab, &base);
    let settings = desk.settings.clone();
    *desk.on_put.lock().unwrap() = Some(Box::new(move || {
        settings
            .update_host(|host| host.connections.clear())
            .unwrap();
    }));
    desk.paste(flow, "good");
    desk.wait(|message| matches!(message, Message::ConnectFailed { .. }));
    assert!(desk.settings.host().connections.is_empty());
    let held = desk.connectors.store().token(ProviderId::Gitlab, desk.id);
    assert!(held.is_none(), "the new token is gone too");
    assert!(desk.renewed.lock().unwrap().is_empty());
}

/// What uses the connection has ids of its server, so another server is another connection.
#[test]
fn a_renewal_for_another_server_or_provider_is_refused() {
    let mut desk = Renewal::new();
    let base = desk.base.clone();
    for (provider, instance) in [
        (ProviderId::Gitlab, "https://gitlab.example.com"),
        (ProviderId::Gitlab, &format!("{base}/other") as &str),
        (ProviderId::Gitea, &base),
    ] {
        let (_, replies) = desk.begin(provider, instance);
        assert!(
            matches!(
                replies.as_slice(),
                [Reply::Asker(Message::ConnectFailed {
                    error: ConnectError::NotRenewed(_),
                    ..
                })]
            ),
            "{replies:?}"
        );
    }
    assert!(!desk.asked.load(Ordering::SeqCst));
    desk.assert_untouched();
}

// ── the check of a registration ──────────────────────────────────────

/// A GitLab that knows the client `known` with the secret `right`, and refuses every code.
#[test]
fn a_check_tells_a_refused_client_from_a_refused_code() {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let base = format!("http://{}", server.server_addr().to_ip().unwrap());
    std::thread::spawn(move || {
        for mut request in server.incoming_requests() {
            let mut body = String::new();
            request.as_reader().read_to_string(&mut body).unwrap();
            let known = body.contains("client_id=known") && body.contains("client_secret=right");
            let answer = match known {
                true => r#"{"error":"invalid_grant"}"#,
                false => r#"{"error":"invalid_client"}"#,
            };
            let answer = tiny_http::Response::from_string(answer).with_status_code(400);
            let _ = request.respond(answer);
        }
    });
    let settings = Arc::new(Settings::open(Box::new(MemorySettingsStore::default())));
    let connectors = Connectors::with_store(
        settings.clone(),
        store::Store::with_secrets(Box::new(MemorySecretStore::new())),
    );
    let save = |id, name: &str| {
        connectors.save_app(
            id,
            ProviderId::Gitlab,
            name.to_string(),
            Some(base.clone()),
            "known".to_string(),
        )
    };
    save(None, "team");
    let id = settings.host().oauth_apps[0].id;
    connectors.set_app_secret(id, Secret::new("right"));
    // A rename keeps the secret.
    save(Some(id), "renamed");
    let held = settings.host().oauth_apps[0].clone();
    assert_eq!((held.name.as_str(), held.has_secret), ("renamed", true));

    let (hub, host) = bus::hub();
    let ui = hub.connect();
    let check = |client: &str, secret: Option<&str>| {
        connectors.check_app(
            ConnectId::generate(),
            Some(id),
            ProviderId::Gitlab,
            Some(base.clone()),
            client.to_string(),
            secret.map(Secret::new),
            host.mailbox(To::Everyone),
        );
        match ui.from_host().recv_timeout(Duration::from_secs(20)) {
            Ok(Message::OauthAppChecked { rows, .. }) => rows[0].clone(),
            other => panic!("no answer: {other:?}"),
        }
    };
    assert!(check("known", None).ok, "the stored secret is used");
    assert!(!check("known", Some("wrong")).ok, "the typed secret wins");
    // The stored secret does not go out with another client id.
    let moved = check("other", None);
    assert!(!moved.ok && moved.note.contains("Type the secret again"));
}
