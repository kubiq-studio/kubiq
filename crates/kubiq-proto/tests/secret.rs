//! Material on the bus: the one shape it takes, and the guarantee that shape carries.
//!
//! The contract's rule is not "these variants are blessed" but "material crosses only in a
//! `Secret`, and a `Secret` is never printed". These tests are what make that a guarantee rather
//! than a comment — the whole `Message` derives `Debug`, and both halves log messages.

use kubiq_proto::ids::{ConnectId, OauthAppId};
use kubiq_proto::messages::{Message, Secret};

const MATERIAL: &str = "ghp_a_real_looking_token";

#[test]
fn a_secret_never_prints_itself() {
    let secret = Secret::new(MATERIAL);
    assert_eq!(format!("{secret:?}"), "Secret(***)");
    assert!(!format!("{secret:?}").contains(MATERIAL));
}

#[test]
fn a_message_carrying_material_does_not_print_it() {
    // The path that matters: something logs a whole message, as both halves do.
    let message = Message::SubmitConnectSecret {
        connect_id: ConnectId::generate(),
        secret: Secret::new(MATERIAL),
    };
    let printed = format!("{message:?}");
    assert!(
        !printed.contains(MATERIAL),
        "material reached a Debug: {printed}"
    );
    assert!(printed.contains("Secret(***)"));

    let registration = OauthAppId::generate();
    let app = Message::SetAppSecret {
        app: registration,
        secret: Secret::new(MATERIAL),
    };
    let printed = format!("{app:?}");
    assert!(
        !printed.contains(MATERIAL),
        "material reached a Debug: {printed}"
    );
    let check = Message::CheckOauthApp {
        check: ConnectId::generate(),
        app: None,
        provider: kubiq_proto::connectors::ProviderId::Github,
        origin: None,
        client_id: "client".into(),
        secret: Some(Secret::new(MATERIAL)),
    };
    assert!(!format!("{check:?}").contains(MATERIAL));
    // The non-secret half of the payload still reads, so a log line stays useful.
    assert!(printed.contains(&registration.to_string()));
}

/// A share link's key is its fragment. It reaches the window whole, and no log line or tape row.
#[test]
fn a_share_key_reaches_no_log_and_no_tape() {
    use kubiq_proto::bus::{To, hub, tape};
    use kubiq_proto::ids::{ProjectId, ShareId};
    use kubiq_proto::share::{ShareInfo, SharePhase};

    const KEY: &str = "a_share_key_nobody_may_log";
    let share = ShareInfo {
        id: ShareId::generate(),
        project_id: ProjectId::generate(),
        rel_path: "notes.txt".into(),
        url: Some(format!("https://send.example/download/abc123/#{KEY}")),
        phase: SharePhase::Ready,
        downloads: 1,
        expiry_secs: 300,
        zip: false,
        expires_at: None,
    };
    let printed = format!("{share:?}");
    assert!(!printed.contains(KEY), "the key reached a Debug: {printed}");
    assert!(printed.contains("https://send.example/download/abc123/#***"));

    let (hub, host) = hub();
    let window = hub.connect();
    let everyone = host.mailbox(To::Everyone);
    everyone.send(Message::ShareStarted {
        share: share.clone(),
    });
    everyone.send(Message::ShareReady {
        share: share.clone(),
    });
    everyone.send(Message::Shares {
        shares: vec![share.clone()],
    });
    let taped: Vec<_> = tape()
        .snapshot()
        .into_iter()
        .filter(|entry| entry.json.contains(&share.id.to_string()))
        .collect();
    assert_eq!(taped.len(), 3);
    for entry in taped {
        assert!(
            !entry.json.contains(KEY),
            "the key reached the tape: {}",
            entry.json
        );
        assert!(entry.json.contains("abc123/#***"));
    }
    // The window still gets the whole link: it is what the user copies.
    match window.from_host().recv().unwrap() {
        Message::ShareStarted { share: got } => assert_eq!(got.url, share.url),
        other => panic!("expected ShareStarted, got {other:?}"),
    }
}

#[test]
fn a_secret_still_reaches_the_host_intact() {
    // Redacting the wire as well as the log would leave the host nothing to store.
    let json = serde_json::to_string(&Secret::new(MATERIAL)).unwrap();
    assert_eq!(json, format!("\"{MATERIAL}\""));
    let back: Secret = serde_json::from_str(&json).unwrap();
    assert_eq!(back.expose(), MATERIAL);
}
