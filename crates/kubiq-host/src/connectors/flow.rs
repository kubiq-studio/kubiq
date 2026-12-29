//! One authentication, on a thread of its own.
//!
//! Every flow here talks to a network, and nothing that talks to a network may run on the thread
//! that carries keystrokes — so a flow is a thread, and the coordinator holds nothing but a sender.
//!
//! **The channel is the whole synchronisation story.** One `flume::bounded(1)` per flow: the
//! receiver lives in the thread, the sender in the coordinator's map. Every way a flow can stop —
//! the user cancelling, the window closing, a deadline passing — arrives as a failed receive, so
//! there is no flag to check, no flag to forget to check, and no window between checking one and
//! writing a token. The three helpers ([`ask`], [`nap`], [`wanted`]) are the only places that
//! touch it.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use kubiq_proto::bus::Mailbox;
use kubiq_proto::connectors::{
    AuthKind, CertInfo, ConnectError, ConnectStage, Connection, OauthApp, ProviderId, TrustedCert,
};
use kubiq_proto::ids::{ConnectId, ConnectionId, OauthAppId};
use kubiq_proto::messages::{Message, Secret};
use kubiq_proto::providers::Reach;
use kubiq_proto::settings::{HostSettings, SettingsLayer};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::settings::Settings;

use super::http::{self, Failure};
use super::store::{Store, Token};
use super::{app, providers, refresh};

/// The loopback port an authorization code comes back on, and the redirect URI it forms.
///
/// Both live on the contract rather than here: the interface has to *show* the redirect URI to
/// whoever is registering an application, and a second spelling of it would be a string that
/// drifts from the one this file actually binds. Failing on a busy port is still clearer than
/// succeeding into a redirect the provider will refuse.
pub use kubiq_proto::connectors::{OAUTH_REDIRECT as REDIRECT, OAUTH_REDIRECT_PORT as PORT};

/// How long a flow waits for a person. Longer than a person takes, shorter than forever.
const PATIENCE: Duration = Duration::from_secs(600);

/// What the coordinator can tell a waiting flow.
#[derive(Debug)]
pub enum Answer {
    /// A pasted token, or an application's client secret.
    Secret(Secret),
    /// The user vouched for a certificate. Carries the fingerprint back so the flow can check it is
    /// the one it offered.
    Certificate { origin: String, sha256: String },
    /// The URL the browser was redirected to, pasted by the user. Finishes a browser flow in place
    /// of the loopback callback (`G490`).
    Redirect(Secret),
    /// Stop. Dropping the sender says the same thing, and is what a closed window does.
    Cancel,
}

/// One flow, addressed and equipped. Everything it needs, so the thread borrows nothing.
pub struct Job {
    pub connect_id: ConnectId,
    pub provider: ProviderId,
    pub instance: Option<String>,
    pub label: String,
    pub auth: AuthKind,
    /// The client id the interface was told to ask for, when it asked.
    pub client_id: Option<String>,
    /// The registration the user picked, when they picked one. Written onto the connection, and
    /// what a stored client secret is filed under.
    pub oauth_app: Option<OauthAppId>,
    /// Set only for a probe: the connection being checked.
    pub connection: Option<ConnectionId>,
    /// The Entra connection that signs the new one in, for [`AuthKind::Entra`].
    pub via: Option<ConnectionId>,
    /// The connection that gets the new credential. `None` makes a new connection.
    pub replaces: Option<ConnectionId>,
    pub renewed: Arc<OnceLock<super::Renewed>>,
    pub answers: flume::Receiver<Answer>,
    pub settings: Arc<Settings>,
    pub store: Arc<Store>,
    /// The window that asked. Stages and the outcome go here.
    pub asker: Mailbox,
    /// Every window. A record that changed is everyone's news.
    pub everyone: Mailbox,
}

/// Start a flow. It ends by itself, and the coordinator learns so when its sender disconnects.
pub fn spawn(job: Job) {
    let name = format!("kubiq-connect-{}", job.connect_id);
    if let Err(error) = thread::Builder::new().name(name).spawn(move || run(job)) {
        tracing::error!("a connect flow did not start: {error}");
    }
}

fn run(job: Job) {
    let outcome = match job.auth {
        AuthKind::Token => token(&job),
        AuthKind::Device => device(&job),
        AuthKind::Oauth => pkce(&job),
        AuthKind::Probe => probe(&job),
        AuthKind::Cli => cli(&job),
        AuthKind::Entra => entra(&job),
    };
    match outcome {
        Ok(()) => {}
        // Nobody is waiting to be told a flow they abandoned has stopped.
        Err(Failure::Cancelled) => tracing::debug!("connect flow {} was abandoned", job.connect_id),
        Err(Failure::Certificate(cert)) => {
            // A certificate that reached here was refused a second time, after the user vouched
            // for it — the honest reading is that the server is not offering what they approved.
            fail(
                &job,
                ConnectError::Tls(format!("certificate {}", cert.sha256)),
            );
        }
        Err(Failure::Connect(error)) => fail(&job, error),
    }
}

/// What an OAuth endpoint said in place of the answer that was asked for (RFC 6749, 5.2).
///
/// The sentence of the provider is what the user can act on, such as "Device Flow must be
/// explicitly enabled for this App". Only `access_denied` is the user's own refusal.
fn refusal(code: Option<&str>, description: Option<&str>) -> ConnectError {
    let description = description.map(str::trim).filter(|text| !text.is_empty());
    match (code, description) {
        (Some("access_denied"), _) => ConnectError::Denied,
        (Some("expired_token"), _) => ConnectError::Expired,
        (Some(code), Some(text)) => ConnectError::Http(format!("{text} ({code})")),
        (Some(code), None) => ConnectError::Http(code.to_string()),
        (None, _) => ConnectError::Http("the answer is not a sign-in answer".to_string()),
    }
}

/// [`refusal`], read out of a JSON body.
fn refused(body: &Value) -> ConnectError {
    refusal(
        string(body, "error").as_deref(),
        string(body, "error_description").as_deref(),
    )
}

// ── the three helpers ────────────────────────────────────────────────

/// Say how far the flow has got, then wait for an answer.
///
/// `None` is every way of not getting one: the user cancelled, the window went, or the deadline
/// passed. A caller that turns `None` into anything but "stop" is a bug.
pub fn ask(job: &Job, stage: ConnectStage, deadline: Instant) -> Option<Answer> {
    pending(job, stage);
    match job.answers.recv_deadline(deadline) {
        Ok(Answer::Cancel) | Err(_) => None,
        Ok(answer) => Some(answer),
    }
}

/// Wait out a poll interval, and answer whether the flow should still be polling.
///
/// The device flow's sleep and its cancel check are one call, because a flow that sleeps first and
/// checks afterwards keeps a cancelled poll alive for one more interval.
pub fn nap(job: &Job, interval: Duration) -> bool {
    matches!(
        job.answers.recv_timeout(interval),
        Err(flume::RecvTimeoutError::Timeout)
    )
}

/// Whether anybody is still waiting for this flow.
///
/// Checked immediately before a token is written, and that is the point: a token that arrives after
/// a cancel is discarded rather than stored, so an abandoned flow really does leave nothing behind.
pub fn wanted(job: &Job) -> bool {
    !job.answers.is_disconnected()
}

// ── certificates ─────────────────────────────────────────────────────

/// Run a request, and on a certificate stop, ask once and retry once.
///
/// The retry is deliberately singular: a server that refuses the certificate the user just vouched
/// for is not going to be talked round by a third attempt.
pub fn with_trust<T>(
    job: &Job,
    origin: &str,
    call: impl Fn(Option<&str>) -> Result<T, Failure>,
) -> Result<T, Failure> {
    let refused = match call(pin(job, origin).as_deref()) {
        Err(Failure::Certificate(cert)) => cert,
        other => return other,
    };
    confirm(job, origin, &refused)?;
    call(Some(&refused.sha256))
}

/// Offer a certificate, wait for the answer, and pin it.
fn confirm(job: &Job, origin: &str, cert: &CertInfo) -> Result<(), Failure> {
    job.asker.send(Message::ConfirmCertificate {
        connect_id: job.connect_id,
        origin: origin.to_string(),
        cert: cert.clone(),
    });
    let Some(answer) = ask(job, ConnectStage::AwaitingCertificate, deadline()) else {
        return Err(Failure::Cancelled);
    };
    let Answer::Certificate {
        origin: vouched,
        sha256,
    } = answer
    else {
        return Err(Failure::Cancelled);
    };
    // The confirmation is meaningful only if it is about the certificate that was offered.
    // Anything else and the flow stays stopped with nothing pinned.
    if vouched != origin || sha256 != cert.sha256 {
        return Err(ConnectError::StateMismatch.into());
    }
    // Written *before* the retry, not after success: the user's answer was about the server, so the
    // pin outlives a flow they then abandon, and a second connection to the same server is not
    // asked again.
    let record = TrustedCert {
        origin: origin.to_string(),
        sha256,
        subject: cert.subject.clone(),
        issuer: cert.issuer.clone(),
        not_after: cert.not_after,
    };
    let settings = job
        .settings
        .update_host(|host| {
            host.trusted_certs
                .retain(|held| held.origin != record.origin);
            host.trusted_certs.push(record);
        })
        .map_err(|error| Failure::Connect(ConnectError::Http(error)))?;
    announce(job, &settings);
    Ok(())
}

/// The fingerprint already vouched for at this origin, if any.
fn pin(job: &Job, origin: &str) -> Option<String> {
    job.settings
        .host()
        .trusted_certs
        .into_iter()
        .find(|held| held.origin == origin)
        .map(|held| held.sha256)
}

// ── the five flows ───────────────────────────────────────────────────

/// Azure DevOps has no address that serves every organization: whatever the way in, the account is
/// checked, and later used, under the organization that the instance names. Refused before anything
/// is asked for.
fn needs_organization(job: &Job) -> Result<(), Failure> {
    let given = job
        .instance
        .as_deref()
        .is_some_and(|address| as_origin(address).is_some());
    match job.provider == ProviderId::AzureDevops && !given {
        true => Err(ConnectError::BadInstance.into()),
        false => Ok(()),
    }
}

/// The origin of the server that the sign-in talks to: the user's own, or the cloud's.
fn sign_in_origin(job: &Job) -> Result<String, ConnectError> {
    let own = providers::own_server(job.provider, job.instance.as_deref());
    providers::instance_origin(job.provider, own)
}

/// A pasted personal access token: ask, check it against the instance, write it down.
fn token(job: &Job) -> Result<(), Failure> {
    needs_organization(job)?;
    let prompt = providers::of(job.provider).secret_prompt.to_string();
    let Some(Answer::Secret(secret)) = ask(job, ConnectStage::NeedSecret { prompt }, deadline())
    else {
        return Err(Failure::Cancelled);
    };
    pending(job, ConnectStage::Exchanging);
    let account = whoami(job, secret.expose(), AuthKind::Token)?;
    capture(
        job,
        Token {
            access_token: secret.expose().to_string(),
            ..Token::default()
        },
        account,
        Vec::new(),
    )
}

/// The device flow: a code the user types into a browser, then a poll.
fn device(job: &Job) -> Result<(), Failure> {
    let row = providers::of(job.provider);
    if row.device.is_empty() {
        return Err(ConnectError::NoApplication.into());
    }
    let client_id = application(job)?;
    let origin = sign_in_origin(job)?;
    let start = providers::web_url(job.provider, job.instance.as_deref(), row.device)?;
    let opened = with_trust(job, &origin, |pin| {
        http::post_form(
            pin,
            &start,
            &[("client_id", client_id.as_str()), ("scope", row.scopes)],
        )
    })?;
    let device_code = string(&opened, "device_code").ok_or_else(|| refused(&opened))?;
    let user_code = string(&opened, "user_code").ok_or_else(|| refused(&opened))?;
    // Providers disagree on the spelling; the specification says `verification_uri`.
    let verification_url = string(&opened, "verification_uri")
        .or_else(|| string(&opened, "verification_url"))
        .ok_or_else(|| refused(&opened))?;
    let expires_in = opened
        .get("expires_in")
        .and_then(Value::as_u64)
        .unwrap_or(900);
    // Five seconds is the floor the specification sets; a provider asking for less is not obeyed.
    let mut interval = Duration::from_secs(
        opened
            .get("interval")
            .and_then(Value::as_u64)
            .map_or(5, |asked| asked.max(5)),
    );

    pending(
        job,
        ConnectStage::DeviceCode {
            user_code,
            verification_url,
            expires_in,
        },
    );

    let exchange = providers::web_url(job.provider, job.instance.as_deref(), row.token)?;
    let until = Instant::now() + Duration::from_secs(expires_in);
    while nap(job, interval) {
        if Instant::now() >= until {
            return Err(ConnectError::Expired.into());
        }
        let answer = with_trust(job, &origin, |pin| {
            http::post_form(
                pin,
                &exchange,
                &[
                    ("client_id", client_id.as_str()),
                    ("device_code", device_code.as_str()),
                    ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                ],
            )
        })?;
        match string(&answer, "error").as_deref() {
            None => {
                let token = token_from(&answer).ok_or_else(|| refused(&answer))?;
                let account = whoami(job, &token.access_token, job.auth)?;
                let scopes = scopes(&token);
                return capture(job, token, account, scopes);
            }
            Some("authorization_pending") => {}
            // The provider is telling us the interval it wants; taking it is what keeps a flow
            // from being throttled off entirely.
            Some("slow_down") => interval += Duration::from_secs(5),
            Some(_) => return Err(refused(&answer).into()),
        }
    }
    Err(Failure::Cancelled)
}

/// An authorization code with PKCE, returned to a loopback listener.
fn pkce(job: &Job) -> Result<(), Failure> {
    needs_organization(job)?;
    let row = providers::of(job.provider);
    let client_id = application(job)?;
    let origin = sign_in_origin(job)?;

    let verifier = nonce(32);
    let challenge = b64url(&Sha256::digest(verifier.as_bytes()));
    let state = nonce(16);

    // Bound before a URL is offered, so a busy port is a refusal rather than a browser sent
    // somewhere nothing is listening.
    let listener = tiny_http::Server::http(("127.0.0.1", PORT))
        .map_err(|_| Failure::Connect(ConnectError::PortBusy))?;

    let url = format!(
        "{}?response_type=code&client_id={}&redirect_uri={}&scope={}&state={}&code_challenge={}&code_challenge_method=S256",
        providers::web_url(job.provider, job.instance.as_deref(), row.authorize)?,
        encode(&client_id),
        encode(REDIRECT),
        encode(row.scopes),
        encode(&state),
        encode(&challenge),
    );
    // The host does not open a browser. The URL travels, and the interface opens it — which is also
    // what lets the interface offer it as a link when opening one did not work.
    pending(job, ConnectStage::AwaitingCallback { port: PORT, url });

    let returned = wait_for_callback(job, &listener)?;
    // Checked before the code is exchanged, not after: a code from a callback nobody asked for is
    // never traded for anything.
    if returned.get("state").map(String::as_str) != Some(state.as_str()) {
        return Err(ConnectError::StateMismatch.into());
    }
    if let Some(code) = returned.get("error") {
        let description = returned.get("error_description").map(String::as_str);
        return Err(refusal(Some(code), description).into());
    }
    let code = returned
        .get("code")
        .ok_or_else(|| refusal(None, None))?
        .clone();

    pending(job, ConnectStage::Exchanging);
    let exchange = providers::web_url(job.provider, job.instance.as_deref(), row.token)?;
    let registration = resolve(job).1.registration();
    let secret = registration
        .and_then(|app| job.store.app_secret(app))
        .unwrap_or_default();
    let filed = |app: &&OauthApp| Some(app.id) == registration && app.has_secret;
    if secret.is_empty() && job.settings.host().oauth_apps.iter().any(|app| filed(&app)) {
        tracing::warn!("the client secret cannot be read from the credential store");
    }
    let answer = with_trust(job, &origin, |pin| {
        let mut fields = vec![
            ("grant_type", "authorization_code"),
            ("client_id", client_id.as_str()),
            ("code", code.as_str()),
            ("redirect_uri", REDIRECT),
            ("code_verifier", verifier.as_str()),
        ];
        // A public client has none, and sending an empty one is not the same as sending nothing.
        if !secret.is_empty() {
            fields.push(("client_secret", secret.as_str()));
        }
        http::post_form(pin, &exchange, &fields)
    })?;
    if answer.get("error").is_some() {
        return Err(refused(&answer).into());
    }
    let token = token_from(&answer).ok_or_else(|| refused(&answer))?;
    let account = whoami(job, &token.access_token, job.auth)?;
    let scopes = scopes(&token);
    capture(job, token, account, scopes)
}

/// The provider's own command-line tool, already signed in: the Azure CLI for Entra.
///
/// A Graph token from `az account get-access-token` says who is signed in. What is stored is an
/// empty token: the CLI holds the credential, and `refresh::token_for` asks it each time.
fn cli(job: &Job) -> Result<(), Failure> {
    if job.provider != ProviderId::Entra {
        return Err(ConnectError::NoApplication.into());
    }
    pending(job, ConnectStage::Exchanging);
    let account = whoami(job, &cli_token(job, None)?, job.auth)?;
    capture(job, Token::default(), account, Vec::new())
}

/// A Graph token from the Azure CLI, for the tenant the job names, out of the CLI folder `home`.
fn cli_token(job: &Job, home: Option<&std::path::Path>) -> Result<String, Failure> {
    refresh::az_token(job.instance.as_deref(), refresh::GRAPH, home)
        .map(|(token, _)| token)
        .map_err(|error| match error {
            refresh::TokenError::NotSignedIn => ConnectError::Denied.into(),
            other => ConnectError::Http(other.to_string()).into(),
        })
}

/// An Azure DevOps connection signed in through an existing Entra connection. No browser: the
/// Entra connection redeems a token for the Azure DevOps resource, and the organization says who
/// it belongs to. Nothing is stored: every use asks the Entra connection again.
fn entra(job: &Job) -> Result<(), Failure> {
    if job.provider != ProviderId::AzureDevops {
        return Err(ConnectError::NoApplication.into());
    }
    needs_organization(job)?;
    // A server on premises does not accept an Entra token.
    if !job.provider.in_cloud(job.instance.as_deref()) {
        return Err(ConnectError::NoApplication.into());
    }
    pending(job, ConnectStage::Exchanging);
    let account = whoami(job, &entra_token(job, job.via)?, AuthKind::Entra)?;
    capture(job, Token::default(), account, Vec::new())
}

/// A token for the Azure DevOps resource from the Entra connection `via`.
fn entra_token(job: &Job, via: Option<ConnectionId>) -> Result<String, Failure> {
    let host = job.settings.host();
    let entra = via
        .and_then(|id| host.connections.iter().find(|held| held.id == id))
        .filter(|held| held.provider == ProviderId::Entra)
        .ok_or_else(|| ConnectError::Http("the Entra connection no longer exists".to_string()))?;
    refresh::token_for(
        &job.settings,
        &job.store,
        entra,
        kubiq_proto::connectors::AZURE_DEVOPS_RESOURCE,
    )
    .map_err(|error| match error {
        refresh::TokenError::NotSignedIn => ConnectError::Http(
            "the Entra connection is not signed in. Test or reconnect it first".to_string(),
        )
        .into(),
        other => ConnectError::Http(other.to_string()).into(),
    })
}

/// Who an Azure DevOps bearer token belongs to, from the Azure DevOps profile service.
fn devops_profile(job: &Job, token: &str) -> Result<String, Failure> {
    const ORIGIN: &str = "https://app.vssps.visualstudio.com";
    let url = format!("{ORIGIN}/_apis/profile/profiles/me?api-version=7.1");
    let body = with_trust(job, ORIGIN, |pin| http::get_json(pin, &url, Some(token)))?;
    providers::account_name(ProviderId::AzureDevops, &body).ok_or(ConnectError::BadInstance.into())
}

/// One row that says whether the provider still knows the token of a connection. It asks nobody
/// about a certificate: a server that nobody vouched for is a row that failed.
pub fn reach(settings: &Settings, store: &Store, id: ConnectionId) -> Vec<Reach> {
    let host = settings.host();
    let Some(record) = host.connections.iter().find(|held| held.id == id) else {
        return Vec::new();
    };
    let named = (|| -> Result<String, Failure> {
        let token =
            refresh::access_token(settings, store, record).ok_or(ConnectError::NoSecureStore)?;
        let instance = record.instance.as_deref();
        let url = providers::api_url(
            record.provider,
            instance,
            providers::of(record.provider).whoami,
        )?;
        let origin = providers::instance_origin(record.provider, instance)?;
        let pin = host
            .trusted_certs
            .iter()
            .find(|held| held.origin == origin)
            .map(|held| held.sha256.as_str());
        let basic = record.provider == ProviderId::AzureDevops && record.auth == AuthKind::Token;
        let body = match basic {
            true => http::get_json_basic(pin, &url, &token)?,
            false => http::get_json(pin, &url, Some(&token))?,
        };
        providers::account_name(record.provider, &body).ok_or(ConnectError::BadInstance.into())
    })();
    vec![match named {
        Ok(name) => Reach {
            label: format!("Signed in as {name}"),
            ok: true,
            note: String::new(),
            link: None,
        },
        Err(why) => Reach {
            label: "Sign-in".into(),
            ok: false,
            note: match why {
                Failure::Certificate(_) => {
                    "The certificate of the server is not trusted. Check the connection to accept it."
                        .into()
                }
                Failure::Connect(ConnectError::NoSecureStore) => {
                    "There is no token for this connection. Reconnect it.".into()
                }
                Failure::Connect(ConnectError::BadInstance) => {
                    "The server did not say who the account is.".into()
                }
                Failure::Connect(ConnectError::Tls(note) | ConnectError::Http(note)) => note,
                Failure::Connect(_) | Failure::Cancelled => "The sign-in is refused.".into(),
            },
            link: None,
        },
    }]
}

/// Whether the provider knows an application: one row for each of its browser flows.
///
/// The code flow is tried with a code that cannot exist. RFC 6749 (5.2) keeps a refused client
/// apart from a refused code, so a refusal of the code is a client that is accepted. The device
/// flow is started and abandoned. Entra gets the device row only: it can refuse a malformed code
/// before it looks at the client.
pub fn check_app(
    host: &HostSettings,
    provider: ProviderId,
    origin: Option<&str>,
    client_id: &str,
    secret: Option<&Secret>,
) -> Vec<Reach> {
    let row = providers::of(provider);
    let post = |path: &str, fields: &[(&str, &str)]| -> Result<Value, String> {
        let said = |error: ConnectError| match error {
            ConnectError::Http(note) | ConnectError::Tls(note) => note,
            _ => "The URL is not a server of this provider.".to_string(),
        };
        let at = providers::instance_origin(provider, origin).map_err(said)?;
        let url = providers::web_url(provider, origin, path).map_err(said)?;
        let pin = host.trusted_certs.iter().find(|held| held.origin == at);
        http::post_form(pin.map(|held| held.sha256.as_str()), &url, fields).map_err(|failure| {
            match failure {
                Failure::Connect(error) => said(error),
                Failure::Certificate(_) | Failure::Cancelled => {
                    "The certificate of the server is not trusted. Sign in once to accept it."
                        .to_string()
                }
            }
        })
    };
    let refused_note = |body: &Value| match string(body, "error").as_deref() {
        Some("invalid_client" | "incorrect_client_credentials" | "Not Found") => {
            "The provider refused the client id or the secret.".to_string()
        }
        Some("redirect_uri_mismatch") => {
            "The callback URL is not registered at the provider.".to_string()
        }
        _ => match refused(body) {
            ConnectError::Http(note) => format!("The provider answered: {note}"),
            _ => "The provider refused the application.".to_string(),
        },
    };
    let mut rows = Vec::new();
    for (way, blocked) in provider.ways_in(origin) {
        if blocked.is_some() {
            continue;
        }
        let (label, found) = match way {
            AuthKind::Oauth if provider.needs_secret(way) && secret.is_none() => (
                "Browser login",
                Err("It needs a client secret.".to_string()),
            ),
            AuthKind::Oauth if provider != ProviderId::Entra => {
                let mut fields = vec![
                    ("grant_type", "authorization_code"),
                    ("client_id", client_id),
                    ("code", "kubiq-check"),
                    ("redirect_uri", REDIRECT),
                    (
                        "code_verifier",
                        "kubiq-check-kubiq-check-kubiq-check-kubiq-check",
                    ),
                ];
                fields.extend(secret.map(|secret| ("client_secret", secret.expose())));
                let found = post(row.token, &fields).and_then(|body| {
                    match string(&body, "error").as_deref() {
                        Some("invalid_grant" | "bad_verification_code") => Ok(match secret {
                            Some(_) => "The provider accepts the client id and the secret.",
                            None => "The provider accepts the client id.",
                        }),
                        _ => Err(refused_note(&body)),
                    }
                });
                ("Browser login", found)
            }
            AuthKind::Device => {
                let fields = [("client_id", client_id), ("scope", row.scopes)];
                let found = post(row.device, &fields).and_then(|body| {
                    match body.get("device_code").is_some() {
                        true => Ok("The provider accepts the client id."),
                        false => Err(refused_note(&body)),
                    }
                });
                ("Device code", found)
            }
            _ => continue,
        };
        rows.push(Reach {
            label: label.into(),
            ok: found.is_ok(),
            note: found.map_or_else(|why| why, str::to_string),
            link: None,
        });
    }
    if rows.is_empty() {
        rows.push(Reach {
            label: "Check".into(),
            ok: false,
            note: "This provider has no sign-in that uses an application.".into(),
            link: None,
        });
    }
    rows
}

/// An existing connection, checked against its instance.
///
/// Not authentication — but a flow all the same, because it is a handshake, and this is the one
/// place an existing connection's certificate can be confirmed or replaced. A connection made
/// through the CLI is checked with a fresh token from the CLI.
fn probe(job: &Job) -> Result<(), Failure> {
    let id = job.connection.ok_or(ConnectError::BadInstance)?;
    let host = job.settings.host();
    let record = host
        .connections
        .iter()
        .find(|held| held.id == id)
        .ok_or(ConnectError::BadInstance)?;
    let auth = record.auth;
    let token = match auth {
        AuthKind::Cli => {
            pending(job, ConnectStage::Exchanging);
            let home = refresh::cli_home(&job.store, record)
                .map_err(|error| ConnectError::Http(error.to_string()))?;
            cli_token(job, home.as_deref())?
        }
        AuthKind::Entra => {
            pending(job, ConnectStage::Exchanging);
            entra_token(job, job.via)?
        }
        _ => {
            let stored = job
                .store
                .token(job.provider, id)
                .ok_or(ConnectError::NoSecureStore)?;
            pending(job, ConnectStage::Exchanging);
            stored.access_token
        }
    };
    whoami(job, &token, auth)?;
    probed(job, id)
}

/// A probe that worked: the connection's status, then the record itself.
fn probed(job: &Job, id: ConnectionId) -> Result<(), Failure> {
    let host = job.settings.host();
    if let Some(record) = host.connections.iter().find(|held| held.id == id) {
        job.asker.send(Message::ConnectionStatus {
            connection: id,
            status: super::status(&host, &job.store, record, now_ms()),
        });
    }
    let info = super::infos(&host, Some(&job.store), now_ms())
        .into_iter()
        .find(|info| info.connection.id == id)
        .ok_or(ConnectError::BadInstance)?;
    job.asker.send(Message::ConnectCaptured {
        connect_id: job.connect_id,
        connection: info,
    });
    Ok(())
}

// ── the pieces the flows share ───────────────────────────────────────

/// Who the provider says this token belongs to.
///
/// A body with none of the provider's account keys is [`ConnectError::BadInstance`]: it answered,
/// but it is not this product — a Gitea URL typed into a GitLab connection fails here.
///
/// Azure DevOps takes a personal access token as basic auth, and the token of a browser flow or of
/// an Entra connection as a bearer. The organization answers. A connection from before the
/// organization was required names none, and the profile service answers for it.
fn whoami(job: &Job, token: &str, auth: AuthKind) -> Result<String, Failure> {
    let devops = job.provider == ProviderId::AzureDevops;
    if devops && job.instance.is_none() {
        return devops_profile(job, token);
    }
    let row = providers::of(job.provider);
    let url = providers::api_url(job.provider, job.instance.as_deref(), row.whoami)?;
    let origin = providers::instance_origin(job.provider, job.instance.as_deref())?;
    let body = with_trust(job, &origin, |pin| {
        match devops && auth == AuthKind::Token {
            true => http::get_json_basic(pin, &url, token),
            false => http::get_json(pin, &url, Some(token)),
        }
    })?;
    providers::account_name(job.provider, &body).ok_or(ConnectError::BadInstance.into())
}

/// Store the token and write the connection down. The last thing every flow but a probe does.
fn capture(job: &Job, token: Token, account: String, scopes: Vec<String>) -> Result<(), Failure> {
    let id = job.replaces.unwrap_or_else(ConnectionId::generate);
    // A refresh or a delete of the held connection ends first, and none starts before both halves
    // are written.
    let gate = job.store.hold(&refresh::gate(id));
    // The one check that matters: a token that arrived after the user cancelled is discarded, never
    // stored. Everything before this point is reversible by doing nothing.
    if !wanted(job) {
        return Err(Failure::Cancelled);
    }
    let mut old = None;
    if job.replaces.is_some() {
        super::renews(
            &job.settings.host(),
            id,
            job.provider,
            job.instance.as_deref(),
        )?;
        old = job.store.unsaved(id).or(job.store.token(job.provider, id));
    }
    // A connection signed in through another one has no token of its own.
    if job.auth != AuthKind::Entra {
        job.store
            .put(job.provider, id, &token)
            .map_err(|error| Failure::Connect(ConnectError::Http(error)))?;
    }
    let connection = Connection {
        id,
        provider: job.provider,
        label: job.label.clone(),
        instance: job.instance.clone(),
        auth: job.auth,
        scopes,
        account,
        client_id: job.client_id.clone(),
        oauth_app: job.oauth_app,
        via: (job.auth == AuthKind::Entra).then_some(job.via).flatten(),
        own_cli: false,
    };
    let mut deleted = false;
    let settings = job
        .settings
        .update_host(
            |host| match host.connections.iter_mut().find(|held| held.id == id) {
                Some(held) => *held = connection.clone(),
                // A delete writes the record without the gate. It wins over the renewal.
                None if job.replaces.is_some() => deleted = true,
                None => host.connections.push(connection.clone()),
            },
        )
        .map_err(|error| {
            // The record is the old one, so its credential comes back.
            if let Some(old) = &old
                && let Err(error) = job.store.put(job.provider, id, old)
            {
                tracing::error!("the credential of a connection was not put back: {error}");
            }
            Failure::Connect(ConnectError::Http(error))
        })?;
    if deleted {
        job.store.keep_unsaved(id, None);
        if let Err(reason) = job.store.delete(job.provider, id) {
            tracing::warn!("the token of a deleted connection was not deleted: {reason}");
        }
        super::renews(&settings, id, job.provider, job.instance.as_deref())?;
    }
    if job.replaces.is_some() {
        job.store.keep_unsaved(id, None);
        refresh::forget(id);
        if job.auth == AuthKind::Entra
            && let Err(reason) = job.store.delete(job.provider, id)
        {
            tracing::warn!("the old token of a connection was not deleted: {reason}");
        }
        if let Some(told) = job.renewed.get() {
            told(id);
        }
    }
    drop(gate);
    tracing::info!(provider = job.provider.label(), way = ?job.auth, "a connection is made");
    let infos = super::infos(&settings, Some(&job.store), now_ms());
    let captured = infos
        .iter()
        .find(|info| info.connection.id == id)
        .cloned()
        .ok_or(ConnectError::BadInstance)?;
    job.asker.send(Message::ConnectCaptured {
        connect_id: job.connect_id,
        connection: captured,
    });
    announce(job, &settings);
    Ok(())
}

/// The application this flow authenticates as, or the refusal that says there is none.
fn application(job: &Job) -> Result<String, Failure> {
    resolve(job).0.ok_or(ConnectError::NoApplication.into())
}

/// The same answer, with the registration that gave it — which is what a client secret is filed
/// under, so the two are never resolved by two different rules.
fn resolve(job: &Job) -> (Option<String>, app::ClientIdSource) {
    let origin = providers::own_server(job.provider, job.instance.as_deref()).and_then(as_origin);
    app::resolve(
        &job.settings.host(),
        job.provider,
        origin.as_deref(),
        job.client_id.as_deref(),
        job.oauth_app,
    )
}

/// Wait for the one request this listener exists for, or for the same URL pasted by the user.
///
/// `recv_timeout` is the deadline and the cancel check in one: every tick asks whether anybody is
/// still waiting, and the listener is dropped the moment this returns. A pasted redirect
/// ([`Answer::Redirect`]) is read on the same tick and gives the same query, so the `state` check
/// after this applies to both paths.
fn wait_for_callback(
    job: &Job,
    listener: &tiny_http::Server,
) -> Result<HashMap<String, String>, Failure> {
    let until = Instant::now() + PATIENCE;
    loop {
        if !wanted(job) {
            return Err(Failure::Cancelled);
        }
        if Instant::now() >= until {
            return Err(ConnectError::Expired.into());
        }
        match job.answers.try_recv() {
            Ok(Answer::Redirect(url)) => return Ok(query(url.expose())),
            Ok(Answer::Cancel) => return Err(Failure::Cancelled),
            // A secret or a certificate answers nothing this stage asked.
            Ok(_) | Err(_) => {}
        }
        match listener.recv_timeout(Duration::from_millis(250)) {
            Ok(Some(request)) => {
                let returned = query(request.url());
                let _ = request.respond(
                    tiny_http::Response::from_string(DONE).with_header(
                        tiny_http::Header::from_bytes(&b"Content-Type"[..], &b"text/html"[..])
                            .expect("a constant header"),
                    ),
                );
                return Ok(returned);
            }
            Ok(None) => {}
            Err(error) => return Err(ConnectError::Tls(error.to_string()).into()),
        }
    }
}

/// What the browser is left showing. Deliberately tiny: it is a full stop, not a page.
const DONE: &str =
    "<!doctype html><meta charset=utf-8><title>Signed in</title><p>You can close this tab.";

// ── saying things ────────────────────────────────────────────────────

fn pending(job: &Job, stage: ConnectStage) {
    job.asker.send(Message::ConnectPending {
        connect_id: job.connect_id,
        stage,
    });
}

fn fail(job: &Job, error: ConnectError) {
    tracing::warn!(
        provider = job.provider.label(),
        way = ?job.auth,
        "a connection was not made: {error:?}"
    );
    job.asker.send(Message::ConnectFailed {
        connect_id: job.connect_id,
        error,
    });
}

/// A record changed, so every window hears both halves: the settings blob it lives in, then the
/// list drawn from it.
fn announce(job: &Job, settings: &HostSettings) {
    let value = serde_json::to_string(settings).ok();
    job.everyone.send(Message::Settings {
        layer: SettingsLayer::Host,
        value,
    });
    job.everyone.send(Message::Connections {
        connections: super::infos(settings, Some(&job.store), now_ms()),
        bundled: providers::bundled(),
    });
}

// ── small things ─────────────────────────────────────────────────────

fn deadline() -> Instant {
    Instant::now() + PATIENCE
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|since| since.as_millis() as i64)
        .unwrap_or_default()
}

fn string(body: &Value, key: &str) -> Option<String> {
    body.get(key)?.as_str().map(str::to_string)
}

fn as_origin(instance: &str) -> Option<String> {
    kubiq_proto::connectors::origin(instance)
}

/// A token response, in whichever of the two shapes the provider answered.
fn token_from(body: &Value) -> Option<Token> {
    let access_token = string(body, "access_token")?;
    Some(Token {
        access_token,
        refresh_token: string(body, "refresh_token"),
        // Providers give a lifetime, not a moment. The moment is what survives a restart.
        expires_at: body
            .get("expires_in")
            .and_then(Value::as_i64)
            .map(|seconds| now_ms() / 1000 + seconds),
        token_type: string(body, "token_type"),
        scope: string(body, "scope"),
    })
}

/// What was actually granted, as the provider said it — not what was asked for.
fn scopes(token: &Token) -> Vec<String> {
    token
        .scope
        .as_deref()
        .unwrap_or_default()
        .split([' ', ','])
        .filter(|scope| !scope.is_empty())
        .map(str::to_string)
        .collect()
}

/// `count` random bytes, base64url with no padding — a PKCE verifier and a `state` nonce are the
/// same shape and the same requirement.
fn nonce(count: usize) -> String {
    let mut bytes = vec![0u8; count];
    rand::fill(&mut bytes[..]);
    b64url(&bytes)
}

/// Base64url without padding, as RFC 7636 wants it. Six lines against a dependency.
fn b64url(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let mut block = [0u8; 3];
        block[..chunk.len()].copy_from_slice(chunk);
        let packed = u32::from_be_bytes([0, block[0], block[1], block[2]]);
        for index in 0..chunk.len() + 1 {
            let shift = 18 - index * 6;
            out.push(ALPHABET[((packed >> shift) & 0x3f) as usize] as char);
        }
    }
    out
}

/// Percent-encoding for a query value. The unreserved set of RFC 3986, and everything else escaped.
///
/// Shared with [`crate::repos::list`], whose provider searches put user text in a query string for
/// the same reason and would otherwise grow a second copy of this.
pub(crate) fn encode(value: &str) -> String {
    value
        .bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (byte as char).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

/// The query of the one request the loopback listener answers.
fn query(url: &str) -> HashMap<String, String> {
    url.split_once('?')
        .map(|(_, query)| query)
        .unwrap_or_default()
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .map(|(key, value)| (decode(key), decode(value)))
        .collect()
}

/// Percent-decoding for a query value, `+` as a space. Shared with the MCP proxy route, which reads
/// an upstream path out of its own query.
pub(crate) fn decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'+' => out.push(b' '),
            b'%' if index + 2 < bytes.len() => {
                match u8::from_str_radix(&value[index + 1..index + 3], 16) {
                    Ok(byte) => {
                        out.push(byte);
                        index += 2;
                    }
                    Err(_) => out.push(b'%'),
                }
            }
            byte => out.push(byte),
        }
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// GitHub answers the start of a device flow this way when the application has it off. The
    /// user must read that, and not that the sign-in was declined.
    #[test]
    fn a_refusal_says_what_the_provider_said() {
        let body = serde_json::json!({
            "error": "device_flow_disabled",
            "error_description": "Device Flow must be explicitly enabled for this App",
        });
        assert!(matches!(
            refused(&body),
            ConnectError::Http(text) if text.contains("must be explicitly enabled")
        ));
        let declined = serde_json::json!({ "error": "access_denied" });
        assert_eq!(refused(&declined), ConnectError::Denied);
    }

    /// A pasted redirect gives the same query a loopback callback gives, so the `state` check reads
    /// both the same way.
    #[test]
    fn a_pasted_redirect_reads_like_a_callback() {
        let pasted = format!("{REDIRECT}?code=a%2Fb%3D&state=s-1");
        let returned = query(&pasted);
        assert_eq!(returned.get("code").map(String::as_str), Some("a/b="));
        assert_eq!(returned.get("state").map(String::as_str), Some("s-1"));
    }
}
