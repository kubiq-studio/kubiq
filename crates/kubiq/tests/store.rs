//! Storage mode's interface state: the listing tab's reducers, the transfer list, the connection
//! form's mapping, and the listing panel's name and key.

use kubiq::state::dock::{PanelKind, Region};
use kubiq::state::store::form::{FormText, StoreConnForm, provider_is};
use kubiq::state::store::{
    AfterTransfer, StoreListingTab, StoreState, Transfer, TransferState, store_listing_from_key,
    store_listing_key, store_preview_key,
};
use kubiq_proto::connectors::ProviderId;
use kubiq_proto::ids::{SshProfileId, StoreConnId, StoreTransferId};
use kubiq_proto::store::{
    AuthKind, AuthOption, Caps, CredentialRef, DriverSpec, Entry, EntryKind, FieldKind, FieldSpec,
    Listing, SecretPart, StoreErrorKind, StoreFailure,
};

fn entry(key: &str) -> Entry {
    let dir = key.ends_with('/');
    Entry {
        name: key
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .unwrap()
            .to_string(),
        key: key.to_string(),
        kind: if dir {
            EntryKind::Dir
        } else {
            EntryKind::Object
        },
        size: (!dir).then_some(10),
        modified: None,
    }
}

fn page(keys: &[&str], cursor: Option<&str>) -> Listing {
    Listing {
        entries: keys.iter().map(|k| entry(k)).collect(),
        cursor: cursor.map(str::to_string),
    }
}

fn driver() -> DriverSpec {
    DriverSpec {
        id: "test.store".into(),
        label: "Test store".into(),
        caps: Caps {
            write: true,
            server_copy: false,
            presign: true,
            real_dirs: false,
            many_roots: true,
        },
        fields: vec![
            FieldSpec {
                key: "endpoint".into(),
                label: "Endpoint".into(),
                kind: FieldKind::Url,
                required: true,
                default: None,
                help: None,
            },
            FieldSpec {
                key: "port".into(),
                label: "Port".into(),
                kind: FieldKind::Port,
                required: false,
                default: Some("22".into()),
                help: None,
            },
        ],
        auth: vec![
            AuthOption {
                id: "keys".into(),
                label: "Keys".into(),
                kind: AuthKind::Secret {
                    parts: vec![SecretPart {
                        key: "secret".into(),
                        label: "Secret".into(),
                        masked: true,
                    }],
                },
            },
            AuthOption {
                id: "ssh".into(),
                label: "SSH".into(),
                kind: AuthKind::SshProfile,
            },
        ],
    }
}

fn text(name: &str, endpoint: &str, port: &str) -> FormText {
    FormText {
        name: name.into(),
        fields: [
            ("endpoint".to_string(), endpoint.to_string()),
            ("port".to_string(), port.to_string()),
        ]
        .into(),
        secrets: Default::default(),
    }
}

#[test]
fn a_listing_key_round_trips_and_the_panel_rebuilds_from_its_payload_only() {
    let conn = StoreConnId::generate();
    let key = store_listing_key(conn, "bucket", "a:b/");
    assert_eq!(
        store_listing_from_key(&key),
        Some((conn, "bucket".to_string(), "a:b/".to_string()))
    );
    let kind = PanelKind::StoreListing(key.clone());
    assert_eq!(kind.name(), "kubiq.store.listing");
    assert_eq!(kind.name(), PanelKind::STORE_LISTING);
    assert_eq!(kind.home(), Region::Centre);
    assert_eq!(kind.store_key(), Some(key.as_str()));
    assert_eq!(PanelKind::from_name(kind.name()), None);
    assert!(kind.closable());
}

#[test]
fn the_preview_is_a_free_bottom_panel_that_rebuilds_from_its_payload_only() {
    let conn = StoreConnId::generate();
    let key = store_preview_key(conn, "bucket", "a:b.txt");
    let kind = PanelKind::StorePreview(key.clone());
    assert_eq!(kind.name(), "kubiq.store.preview");
    assert_eq!(kind.name(), PanelKind::STORE_PREVIEW);
    assert_eq!(kind.home(), Region::Bottom);
    assert!(kind.class().allows(Region::Bottom) && kind.class().allows(Region::Right));
    assert_eq!(kind.store_key(), Some(key.as_str()));
    assert_eq!(PanelKind::from_name(kind.name()), None);
    assert!(kind.closable() && kind.is_mode_owned() && kind.is_lens_governed());
}

#[test]
fn pages_append_folders_first_and_a_stale_answer_is_dropped() {
    let mut tab = StoreListingTab::new(StoreConnId::generate(), "bucket", "");
    tab.begin(1, true);
    assert!(tab.accept(1, Ok(page(&["b.txt", "z/"], Some("next")))));
    assert_eq!(tab.cursor.as_deref(), Some("next"));
    tab.begin(2, false);
    // An answer to an older request changes nothing.
    assert!(!tab.accept(1, Ok(page(&["old.txt"], None))));
    assert!(tab.accept(2, Ok(page(&["a/", "a.txt", "b.txt"], None))));
    let keys: Vec<&str> = tab.entries.iter().map(|e| e.key.as_str()).collect();
    // Folders first; inside each group the rows keep the order the host sent them in.
    assert_eq!(keys, ["z/", "a/", "b.txt", "a.txt"]);
    assert!(tab.cursor.is_none());
    assert!(!tab.loading);
}

#[test]
fn a_failed_listing_says_why_and_a_reset_page_replaces_the_rows() {
    let mut tab = StoreListingTab::new(StoreConnId::generate(), "bucket", "");
    tab.begin(1, true);
    tab.accept(1, Ok(page(&["a.txt"], None)));
    tab.begin(2, true);
    let failure = StoreFailure::new(StoreErrorKind::Denied, "Access denied.");
    tab.accept(2, Err(failure.clone()));
    assert_eq!(tab.error, Some(failure));
    tab.begin(3, true);
    tab.accept(3, Ok(page(&["b.txt"], None)));
    assert!(tab.error.is_none());
    assert_eq!(tab.entries.len(), 1);
    assert_eq!(tab.entries[0].key, "b.txt");
}

#[test]
fn walking_folders_keeps_a_history_and_the_selection_follows_clicks() {
    let mut tab = StoreListingTab::new(StoreConnId::generate(), "bucket", "");
    tab.enter("logs/");
    tab.enter("logs/2026/");
    assert_eq!(tab.prefix, "logs/2026/");
    assert!(tab.up());
    assert_eq!(tab.prefix, "logs/");
    assert!(tab.go_back());
    assert_eq!(tab.prefix, "logs/2026/");
    assert!(tab.go_forward());
    assert_eq!(tab.prefix, "logs/");
    let crumbs: Vec<String> = tab.crumbs().into_iter().map(|(label, _)| label).collect();
    assert_eq!(crumbs, ["bucket", "logs"]);

    tab.begin(1, true);
    tab.accept(1, Ok(page(&["logs/a/", "logs/b.txt", "logs/c.txt"], None)));
    tab.click("logs/b.txt", false, false);
    assert_eq!(
        tab.single_object().map(|at| at.key),
        Some("logs/b.txt".into())
    );
    tab.click("logs/c.txt", true, false);
    assert_eq!(tab.selected_objects().len(), 2);
    tab.click("logs/a/", false, true);
    assert_eq!(tab.selected_refs().len(), 3, "a range from the anchor");
    assert_eq!(tab.selected_objects().len(), 2, "a folder is not an object");
}

#[test]
fn transfers_report_progress_and_finish() {
    let mut store = StoreState::default();
    let id = StoreTransferId::generate();
    store.transfers.push(Transfer {
        id,
        conn: StoreConnId::generate(),
        label: "a.txt".into(),
        upload: true,
        done: 0,
        total: Some(200),
        state: TransferState::Running,
        after: AfterTransfer::Nothing,
    });
    assert!(store.progress(id, 50, Some(200)));
    assert_eq!(store.transfers[0].fraction(), Some(0.25));
    assert!(!store.progress(StoreTransferId::generate(), 1, None));
    let done = store.finish(id).expect("the transfer was running");
    assert_eq!(done.label, "a.txt");
    assert!(store.transfers.is_empty());
}

#[test]
fn the_form_maps_to_a_connection_and_refuses_what_is_missing() {
    let spec = driver();
    let mut form = StoreConnForm::new(StoreConnId::generate(), &spec);
    assert!(form.read_only, "read-only is on by default");
    assert_eq!(form.auth, "keys");
    assert_eq!(form.params.get("port").map(String::as_str), Some("22"));

    assert_eq!(
        form.collect(&spec, &text("", "https://x", "22")),
        Err("Name is required.".into())
    );
    assert_eq!(
        form.collect(&spec, &text("n", "", "22")),
        Err("Missing: Endpoint.".into())
    );
    assert!(
        form.collect(&spec, &text("n", "https://x", "port"))
            .is_err()
    );

    let conn = form
        .collect(&spec, &text("n", "https://x", "2222"))
        .unwrap();
    assert_eq!(conn.cred, CredentialRef::Sealed);
    assert_eq!(conn.params.get("port").map(String::as_str), Some("2222"));

    form.auth = "ssh".into();
    assert_eq!(
        form.collect(&spec, &text("n", "https://x", "22")),
        Err("Choose an SSH profile.".into())
    );
    let profile = SshProfileId::generate();
    form.ssh = Some(profile);
    let conn = form.collect(&spec, &text("n", "https://x", "22")).unwrap();
    assert_eq!(conn.cred, CredentialRef::SshProfile(profile));
}

#[test]
fn a_kubiq_connection_is_matched_by_its_provider_slug() {
    assert!(provider_is(ProviderId::Entra, "entra"));
    assert!(!provider_is(ProviderId::Github, "entra"));
}
