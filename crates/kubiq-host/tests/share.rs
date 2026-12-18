//! Share via wormhole: the option mapping, the size limit, the payload count, the archive, and the
//! Send v3 crypto. One test talks to the default server and is ignored unless asked for.

use std::fs;
use std::io::{Read, Write};
use std::path::Path;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use kubiq_host::share::pack::{self, Summary};
use kubiq_host::share::send::{self, Keys};
use kubiq_host::share::{self, Shares, Throttle};
use kubiq_proto::bus::{To, hub};
use kubiq_proto::ids::ProjectId;
use kubiq_proto::messages::Message;
use kubiq_proto::share::{DEFAULT_SERVER, DOWNLOADS, EXPIRY_SECS, MAX_BYTES, check_options};

fn hex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&text[at..at + 2], 16).unwrap())
        .collect()
}

// ── options ─────────────────────────────────────────────────────────

#[test]
fn every_offered_option_is_accepted() {
    assert_eq!(DOWNLOADS, [1, 5, 10, 20]);
    assert_eq!(EXPIRY_SECS, [300, 900, 1800, 3600, 21600, 86400]);
    for downloads in DOWNLOADS {
        for expiry in EXPIRY_SECS {
            assert_eq!(check_options(downloads, expiry), Ok(()));
        }
    }
}

#[test]
fn an_option_off_the_list_is_refused() {
    // 100 downloads is past the default server's limit of 20.
    assert!(
        check_options(100, 300)
            .unwrap_err()
            .contains("100 downloads")
    );
    assert!(check_options(0, 300).is_err());
    assert!(check_options(1, 0).is_err());
    assert!(check_options(1, 7200).unwrap_err().contains("7200"));
    // Past the server's 72 hours.
    assert!(check_options(1, 4 * 86400).is_err());
}

// ── size limit ──────────────────────────────────────────────────────

#[test]
fn the_limit_is_inclusive() {
    assert_eq!(share::check_size(0), Ok(()));
    assert_eq!(share::check_size(MAX_BYTES), Ok(()));
    let reason = share::check_size(MAX_BYTES + 200 * 1024).unwrap_err();
    // The dialog's unit style: `3.4M`, and the limit as `100M`.
    assert_eq!(reason, "the payload is 100.2M, and the limit is 100M");
}

/// A Send server on loopback that takes connections and never answers, so a share stays
/// running until it is deleted.
fn silent_server() -> (std::net::TcpListener, String) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    (listener, url)
}

/// `count` one-line files `f0.txt`, `f1.txt`, … in `root`.
fn files(root: &Path, count: usize) {
    for at in 0..count {
        fs::write(root.join(format!("f{at}.txt")), "x").unwrap();
    }
}

#[test]
fn started_comes_first_and_a_path_is_shared_once() {
    let root = tempfile::tempdir().unwrap();
    files(root.path(), 1);
    let (_server, url) = silent_server();
    let (hub, host) = hub();
    let window = hub.connect();
    let project = ProjectId::generate();
    let mut shares = Shares::default();
    let mut start = |rel: &str| {
        shares.start(
            window.id(),
            project,
            root.path(),
            rel,
            1,
            300,
            false,
            &url,
            host.mailbox(To::Everyone),
        )
    };
    let id = start("f0.txt").unwrap();
    // The same file again, by another spelling, is refused while the first is live.
    let again = start("./f0.txt").unwrap_err();
    assert!(again.contains("shared already"), "{again}");
    match window.from_host().recv().unwrap() {
        Message::ShareStarted { share } => assert_eq!(share.id, id),
        other => panic!("ShareStarted must come first, got {other:?}"),
    }
    let deleted = shares.delete_where(|share, _| share.id == id);
    assert_eq!(deleted, vec![(project, id)]);
    assert!(shares.list().is_empty());
}

#[test]
fn at_most_four_shares_run_at_once() {
    let root = tempfile::tempdir().unwrap();
    files(root.path(), share::MAX_RUNNING + 1);
    let (_server, url) = silent_server();
    let (hub, host) = hub();
    let window = hub.connect();
    let mut shares = Shares::default();
    let mut start = |at: usize| {
        shares.start(
            window.id(),
            ProjectId::generate(),
            root.path(),
            &format!("f{at}.txt"),
            1,
            300,
            false,
            &url,
            host.mailbox(To::Everyone),
        )
    };
    for at in 0..share::MAX_RUNNING {
        start(at).unwrap();
    }
    let refused = start(share::MAX_RUNNING).unwrap_err();
    assert!(refused.contains("uploading"), "{refused}");
    shares.shutdown();
    assert!(shares.list().is_empty());
}

#[test]
fn a_share_on_a_server_that_refuses_fails_after_it_started() {
    let root = tempfile::tempdir().unwrap();
    files(root.path(), 1);
    // A port nothing listens on: the connection is refused at once.
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let (hub, host) = hub();
    let window = hub.connect();
    let mut shares = Shares::default();
    shares
        .start(
            window.id(),
            ProjectId::generate(),
            root.path(),
            "f0.txt",
            1,
            300,
            false,
            &format!("http://127.0.0.1:{port}"),
            host.mailbox(To::Everyone),
        )
        .unwrap();
    let mut kinds = Vec::new();
    while let Ok(message) = window.from_host().recv_timeout(Duration::from_secs(10)) {
        let failed = matches!(message, Message::ShareFailed { .. });
        if let Message::ShareFailed { reason, .. } = &message {
            assert!(!reason.contains("os error"), "{reason}");
        }
        kinds.push(message);
        if failed {
            break;
        }
    }
    assert!(matches!(kinds.first(), Some(Message::ShareStarted { .. })));
    assert!(matches!(
        kinds.last(),
        Some(Message::ShareFailed {
            share_id: Some(_),
            ..
        })
    ));
    // A failed share is gone.
    assert!(shares.list().is_empty());
}

#[test]
fn a_file_past_the_limit_is_refused_before_the_start() {
    let root = tempfile::tempdir().unwrap();
    // Sparse: the length is set, and nothing is written.
    let big = fs::File::create(root.path().join("big.bin")).unwrap();
    big.set_len(MAX_BYTES + 1).unwrap();
    drop(big);
    let (hub, host) = hub();
    let client = hub.connect();
    let mut shares = Shares::default();
    let start = |shares: &mut Shares, rel: &str, downloads| {
        shares.start(
            client.id(),
            ProjectId::generate(),
            root.path(),
            rel,
            downloads,
            300,
            false,
            DEFAULT_SERVER,
            host.mailbox(To::Everyone),
        )
    };
    assert!(
        start(&mut shares, "big.bin", 1)
            .unwrap_err()
            .contains("limit")
    );
    assert!(
        start(&mut shares, "big.bin", 100)
            .unwrap_err()
            .contains("100 downloads")
    );
    assert!(start(&mut shares, "../big.bin", 1).is_err());
    let missing = start(&mut shares, "missing.txt", 1).unwrap_err();
    assert_eq!(missing, "missing.txt does not exist");
    assert!(shares.list().is_empty());
}

#[test]
fn the_count_stops_past_the_limit() {
    let root = tempfile::tempdir().unwrap();
    for name in ["a", "b", "c"] {
        fs::write(root.path().join(name), [0u8; 10]).unwrap();
    }
    let summary = pack::summarize(root.path(), "", 15).unwrap();
    // The walk stopped at the second file, the first that passed 15 bytes.
    assert_eq!(summary.files, 2);
    assert_eq!(summary.bytes, 20);
}

// ── payload ─────────────────────────────────────────────────────────

/// `root/tree` with two files at the top, one folder with a file, one empty folder, and a `.git`
/// that every count and archive skips.
fn tree(root: &Path) -> std::path::PathBuf {
    let tree = root.join("tree");
    fs::create_dir_all(tree.join("sub")).unwrap();
    fs::create_dir_all(tree.join("empty")).unwrap();
    fs::create_dir_all(tree.join(".git")).unwrap();
    fs::write(tree.join(".git").join("config"), "[core]").unwrap();
    fs::write(tree.join("one.txt"), "one").unwrap();
    fs::write(tree.join("two.txt"), "two!").unwrap();
    fs::write(tree.join("sub").join("three.txt"), "three").unwrap();
    tree
}

#[test]
fn a_folder_counts_its_files_folders_and_bytes() {
    let root = tempfile::tempdir().unwrap();
    let tree = tree(root.path());
    assert_eq!(
        pack::summarize(&tree, "tree", MAX_BYTES).unwrap(),
        Summary {
            files: 3,
            folders: 2,
            bytes: 12,
            is_dir: true
        }
    );
    assert_eq!(
        pack::summarize(&tree.join("two.txt"), "tree/two.txt", MAX_BYTES).unwrap(),
        Summary {
            files: 1,
            folders: 0,
            bytes: 4,
            is_dir: false
        }
    );
}

#[cfg(unix)]
#[test]
fn a_symlink_is_skipped() {
    let root = tempfile::tempdir().unwrap();
    let tree = tree(root.path());
    std::os::unix::fs::symlink("/etc", tree.join("out")).unwrap();
    std::os::unix::fs::symlink(tree.join("one.txt"), tree.join("again.txt")).unwrap();
    let summary = pack::summarize(&tree, "tree", MAX_BYTES).unwrap();
    assert_eq!((summary.files, summary.folders), (3, 2));
}

#[cfg(unix)]
#[test]
fn a_symlink_out_of_the_project_is_refused_at_the_top_and_on_the_way() {
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("secret.txt"), "secret").unwrap();
    let root = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(
        outside.path().join("secret.txt"),
        root.path().join("leak.txt"),
    )
    .unwrap();
    std::os::unix::fs::symlink(outside.path(), root.path().join("door")).unwrap();
    fs::write(root.path().join("mine.txt"), "mine").unwrap();
    std::os::unix::fs::symlink(root.path().join("mine.txt"), root.path().join("alias.txt"))
        .unwrap();
    for bad in ["leak.txt", "door", "door/secret.txt"] {
        let refused = pack::resolve(root.path(), bad).unwrap_err();
        assert!(
            refused.contains("leads out of the project"),
            "{bad}: {refused}"
        );
    }
    // A link that stays inside resolves to its target.
    assert_eq!(
        pack::resolve(root.path(), "alias.txt").unwrap(),
        fs::canonicalize(root.path().join("mine.txt")).unwrap()
    );
}

#[cfg(unix)]
#[test]
fn a_special_file_is_refused_and_skipped() {
    let root = tempfile::tempdir().unwrap();
    let tree = tree(root.path());
    let _socket = std::os::unix::net::UnixListener::bind(tree.join("sock")).unwrap();
    let path = pack::resolve(root.path(), "tree/sock").unwrap();
    let refused = pack::is_dir(&path, "tree/sock").unwrap_err();
    assert_eq!(refused, "tree/sock is not a regular file or a folder");
    assert!(pack::summarize(&path, "tree/sock", MAX_BYTES).is_err());
    // Below a shared folder it is skipped.
    let summary = pack::summarize(&tree, "tree", MAX_BYTES).unwrap();
    assert_eq!(summary.files, 3);
}

#[cfg(unix)]
#[test]
fn an_unreadable_folder_below_is_skipped() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let tree = tree(root.path());
    let locked = tree.join("locked");
    fs::create_dir(&locked).unwrap();
    fs::write(locked.join("hidden.txt"), "x").unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    let summary = pack::summarize(&tree, "tree", MAX_BYTES);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    let summary = summary.unwrap();
    // The root user reads a folder whatever its mode, so nothing is unreadable to it.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    // The folder counts; what is in it could not be read and does not.
    assert_eq!((summary.files, summary.folders), (3, 3));
}

#[test]
fn a_path_joins_with_either_separator_and_never_leaves_the_root() {
    let root = Path::new("project");
    let inside = root.join("a").join("b.txt");
    assert_eq!(pack::join(root, "a/b.txt").unwrap(), inside);
    assert_eq!(pack::join(root, "a\\b.txt").unwrap(), inside);
    assert_eq!(pack::join(root, "./a//b.txt").unwrap(), inside);
    assert_eq!(pack::join(root, "").unwrap(), root);
    // A leading separator is an empty first segment, which is skipped: it stays inside.
    assert_eq!(pack::join(root, "/a/b.txt").unwrap(), inside);
    // A UNC root is a run of separators too, so it lands inside the project.
    assert_eq!(pack::join(root, "\\\\a\\b.txt").unwrap(), inside);
    for bad in [
        "..",
        "a/../../x",
        "C:\\x",
        "c:x",
        "a/b.txt:stream",
        "CON",
        "nul.txt",
        "a/com1.log",
        "LPT9",
        "trailing.",
        "trailing ",
    ] {
        let refused = pack::join(root, bad).unwrap_err();
        assert_eq!(refused, format!("{bad} is not a path inside the project"));
    }
    // Names that only look like devices are fine.
    for good in ["console.txt", "com0", "COM10", "lpt", ".env"] {
        assert!(pack::join(root, good).is_ok(), "{good}");
    }
}

#[test]
fn a_zip_names_its_entries_with_forward_slashes_under_the_folder() {
    let root = tempfile::tempdir().unwrap();
    let tree = tree(root.path());
    let out = root.path().join("out.zip");
    let mut seen = 0;
    pack::zip_to(&tree, fs::File::create(&out).unwrap(), MAX_BYTES, |done| {
        seen = done;
        true
    })
    .unwrap();
    assert_eq!(seen, 12);
    let mut archive = zip::ZipArchive::new(fs::File::open(&out).unwrap()).unwrap();
    let mut names: Vec<String> = archive
        .file_names()
        .map(|name| name.unwrap().into_owned())
        .collect();
    names.sort();
    assert_eq!(
        names,
        [
            "tree/",
            "tree/empty/",
            "tree/one.txt",
            "tree/sub/",
            "tree/sub/three.txt",
            "tree/two.txt"
        ]
    );
    let mut three = String::new();
    archive
        .by_name("tree/sub/three.txt")
        .unwrap()
        .read_to_string(&mut three)
        .unwrap();
    assert_eq!(three, "three");
    // The archive is closed: it can be deleted, which Windows refuses for an open file.
    fs::remove_file(&out).unwrap();
}

#[test]
fn a_zip_stops_when_told() {
    let root = tempfile::tempdir().unwrap();
    let tree = tree(root.path());
    let out = fs::File::create(root.path().join("out.zip")).unwrap();
    assert_eq!(
        pack::zip_to(&tree, out, MAX_BYTES, |_| false),
        Err(pack::Stop::Cancelled)
    );
}

#[test]
fn a_zip_stops_past_the_limit() {
    let root = tempfile::tempdir().unwrap();
    let tree = tree(root.path());
    let out = fs::File::create(root.path().join("out.zip")).unwrap();
    // The files are 12 bytes; a limit of 5 stops at the first file that passes it.
    assert!(matches!(
        pack::zip_to(&tree, out, 5, |_| true),
        Err(pack::Stop::TooLarge(bytes)) if bytes > 5
    ));
}

#[test]
fn a_zip_reads_a_file_only_up_to_its_walked_length() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("grows.txt");
    fs::write(&file, "0123456789").unwrap();
    let out = root.path().join("out.zip");
    let mut done = 0;
    pack::zip_to(&file, fs::File::create(&out).unwrap(), MAX_BYTES, |at| {
        done = at;
        // Grows while it is packed: what is past the length seen at the start is not read.
        fs::OpenOptions::new()
            .append(true)
            .open(&file)
            .unwrap()
            .write_all(b"more")
            .unwrap();
        true
    })
    .unwrap();
    assert_eq!(done, 10);
}

#[test]
fn a_temp_file_is_new_private_and_deleted_on_drop() {
    let (temp, file) = pack::TempFile::create("test-drop").unwrap();
    let path = temp.path().to_path_buf();
    assert!(path.starts_with(std::env::temp_dir()));
    // Created new: a second one of the same name is refused, not written into.
    assert!(pack::TempFile::create("test-drop").is_err());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    drop(file);
    drop(temp);
    assert!(!path.exists());
}

#[test]
fn a_stale_archive_is_swept_and_a_fresh_one_kept() {
    let dir = tempfile::tempdir().unwrap();
    let archive = dir.path().join("kubiq-share-01ABC.zip");
    let other = dir.path().join("kubiq-share-notes.txt");
    fs::write(&archive, "zip").unwrap();
    fs::write(&other, "keep").unwrap();
    assert_eq!(pack::sweep_stale(dir.path(), Duration::from_secs(3600)), 0);
    assert!(archive.exists());
    // With no age required, the archive counts as stale. Nothing else is touched.
    assert_eq!(pack::sweep_stale(dir.path(), Duration::ZERO), 1);
    assert!(!archive.exists());
    assert!(other.exists());
}

#[test]
fn an_entry_name_is_forward_slashed_and_safe() {
    let base = Path::new("base");
    assert_eq!(
        pack::entry_name(base, &base.join("a").join("b")).as_deref(),
        Some("a/b")
    );
    assert_eq!(pack::entry_name(base, base), None);
    assert_eq!(pack::entry_name(base, Path::new("elsewhere")), None);
    for bad in ["a:b", "tab\there", "line\nbreak"] {
        assert_eq!(pack::entry_name(base, &base.join(bad)), None, "{bad:?}");
    }
    #[cfg(unix)]
    assert_eq!(pack::entry_name(base, &base.join("back\\slash")), None);
}

#[test]
fn the_throttle_lets_the_end_through() {
    let mut throttle = Throttle::default();
    assert!(throttle.due(1, 100));
    assert!(!throttle.due(2, 100));
    assert!(throttle.due(100, 100));
    std::thread::sleep(share::PROGRESS_GAP);
    assert!(throttle.due(3, 100));
}

// ── crypto ──────────────────────────────────────────────────────────

#[test]
fn hkdf_matches_rfc_5869() {
    // Test case 1.
    let okm = send::hkdf_sha256(
        &[0x0b; 22],
        &hex("000102030405060708090a0b0c"),
        &hex("f0f1f2f3f4f5f6f7f8f9"),
        42,
    );
    assert_eq!(
        okm,
        hex("3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf34007208d5b887185865")
    );
    // Test case 3: no salt and no info, the shape of Send's metadata and auth keys.
    let okm = send::hkdf_sha256(&[0x0b; 22], &[], &[], 42);
    assert_eq!(
        okm,
        hex("8da4e775a563c18f715f802a063c5a31b8a11f5c5ee1879ec3454e5f3c738d2d9d201395faa4b61a96c8")
    );
}

/// RFC 8188 §3.1: one record, so the body is the same whatever the record size.
#[test]
fn a_record_matches_rfc_8188() {
    let ikm: [u8; 16] = URL_SAFE_NO_PAD
        .decode("yqdlZ-tYemfogSmv7Ws5PQ")
        .unwrap()
        .try_into()
        .unwrap();
    let expected = URL_SAFE_NO_PAD
        .decode("I1BsxtFttlv3u_Oo94xnmwAAEAAA-NAVub2qFgBEuQKRapoZu-IxkIva3MEB1PD-ly8Thjg")
        .unwrap();
    let keys = Keys::from_secret(ikm);
    assert_eq!(send::decrypt(&keys, &expected).unwrap(), b"I am the walrus");
    let salt: [u8; 16] = expected[..16].try_into().unwrap();
    let mut out = Vec::new();
    send::encrypt_stream_with(
        &keys,
        salt,
        &mut &b"I am the walrus"[..],
        &mut |bytes, _| {
            out.extend(bytes);
            Ok(())
        },
    )
    .unwrap();
    // The header differs only in the record size: Send's 64 KiB against the RFC's 4096.
    assert_eq!(out[..16], expected[..16]);
    assert_eq!(out[16..20], (send::RECORD_SIZE as u32).to_be_bytes());
    assert_eq!(out[20..], expected[20..]);
}

#[test]
fn a_stream_round_trips_at_every_record_boundary() {
    let keys = Keys::generate().unwrap();
    let chunk = send::RECORD_SIZE - 17;
    for len in [0, 1, chunk - 1, chunk, chunk + 1, 3 * chunk + 5] {
        let plain: Vec<u8> = (0..len).map(|at| (at % 251) as u8).collect();
        let mut out = Vec::new();
        let mut records = Vec::new();
        let mut last_done = 0;
        send::encrypt_stream(&keys, &plain[..], |bytes, done| {
            records.push(bytes.len());
            out.extend(bytes);
            last_done = done;
            Ok(())
        })
        .unwrap();
        assert_eq!(
            out.len() as u64,
            send::encrypted_len(len as u64),
            "len {len}"
        );
        assert_eq!(last_done, len as u64);
        assert_eq!(records[0], send::HEADER_LEN);
        // Every record but the last is full.
        if records.len() > 2 {
            assert!(
                records[1..records.len() - 1]
                    .iter()
                    .all(|&r| r == send::RECORD_SIZE)
            );
        }
        assert_eq!(send::decrypt(&keys, &out).unwrap(), plain, "len {len}");
        // Another secret does not open it.
        if len > 0 {
            assert!(send::decrypt(&Keys::generate().unwrap(), &out).is_err());
        }
    }
}

#[test]
fn metadata_round_trips_and_the_keys_have_send_lengths() {
    let keys = Keys::from_secret([7; 16]);
    let sealed = keys.encrypt_metadata(br#"{"name":"a.txt"}"#);
    assert_eq!(sealed.len(), 16 + 16);
    assert_eq!(
        keys.decrypt_metadata(&sealed).unwrap(),
        br#"{"name":"a.txt"}"#
    );
    assert!(
        Keys::from_secret([8; 16])
            .decrypt_metadata(&sealed)
            .is_none()
    );
    assert_eq!(keys.auth_key().len(), 64);
    assert_eq!(keys.secret_b64().len(), 22);
}

#[test]
fn a_server_url_is_read() {
    assert!(send::Server::parse("https://send.vis.ee/").is_ok());
    assert_eq!(
        send::Server::parse("https://send.vis.ee/").unwrap().base,
        "https://send.vis.ee"
    );
    assert!(send::Server::parse("http://127.0.0.1:1443").is_ok());
    assert!(send::Server::parse("http://localhost:1443").is_ok());
    assert!(send::Server::parse("http://[::1]:1443").is_ok());
    assert!(send::Server::parse("https://[::1]:8443").is_ok());
    // Plain http is for a server on this machine only.
    let refused = send::Server::parse("http://send.example").unwrap_err();
    assert!(refused.contains("https"), "{refused}");
    assert!(send::Server::parse("http://10.0.0.1").is_err());
    assert!(send::Server::parse("ftp://x").is_err());
    assert!(send::Server::parse("https://x:notaport").is_err());
    assert!(send::Server::parse("https://").is_err());
    assert!(send::Server::parse("https://user@x").is_err());
    // No debug quotes in what the user reads.
    assert!(!send::Server::parse("ftp://x").unwrap_err().contains('"'));
}

#[test]
fn a_share_id_is_letters_and_digits() {
    assert!(send::valid_id("0f3a9c2b11d4e5f6"));
    for bad in ["", "../x", "a/b", "a b", "a%2f", "ü", &"a".repeat(65)] {
        assert!(!send::valid_id(bad), "{bad}");
    }
}

// ── the default server ──────────────────────────────────────────────

/// Sign the server's last nonce with the auth key, as a download does.
fn signature(keys: &Keys, header: Option<&str>) -> String {
    let nonce = header
        .and_then(|h| h.strip_prefix("send-v1 "))
        .expect("a send-v1 nonce");
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, &keys.auth_key());
    let tag = ring::hmac::sign(&key, &STANDARD.decode(nonce).unwrap());
    format!("send-v1 {}", STANDARD.encode(tag.as_ref()))
}

/// Upload to the default server, read the share back as a browser does, then delete it.
/// `cargo test -p kubiq-host --test share -- --ignored`
#[test]
#[ignore = "talks to the default Send server"]
fn the_default_server_round_trips_a_share() {
    let server = send::Server::parse(DEFAULT_SERVER).unwrap();
    let keys = Keys::generate().unwrap();
    let plain: Vec<u8> = (0..200_000u32).map(|at| (at % 253) as u8).collect();
    let meta = br#"{"name":"kubiq-test.bin","size":200000,"type":"application/octet-stream","manifest":{"files":[]}}"#;
    let mut steps = 0;
    // Five downloads, so the delete below, and not the download limit, is what removes it.
    let remote = send::upload(
        &server,
        &keys,
        meta,
        300,
        5,
        &plain[..],
        plain.len() as u64,
        &|| false,
        |_| steps += 1,
    )
    .unwrap();
    assert!(steps >= 4);
    assert!(send::valid_id(&remote.id));
    assert_eq!(
        remote.url,
        format!("https://send.vis.ee/download/{}/", remote.id)
    );

    let agent = send::agent(Duration::from_secs(30));
    let api = |path: &str| format!("{}/api/{path}/{}", server.base, remote.id);
    // A wrong signature of the right length is answered with the nonce to sign.
    let wrong = format!("send-v1 {}", STANDARD.encode([0u8; 32]));
    let nonce = match agent
        .get(&api("metadata"))
        .set("Authorization", &wrong)
        .call()
    {
        Err(ureq::Error::Status(401, response)) => {
            response.header("WWW-Authenticate").map(str::to_string)
        }
        other => panic!("expected a 401, got {other:?}"),
    };
    let response = agent
        .get(&api("metadata"))
        .set("Authorization", &signature(&keys, nonce.as_deref()))
        .call()
        .unwrap();
    let nonce = response.header("WWW-Authenticate").map(str::to_string);
    let body: serde_json::Value = response.into_json().unwrap();
    let sealed = URL_SAFE_NO_PAD
        .decode(body["metadata"].as_str().unwrap().trim_end_matches('='))
        .unwrap();
    assert_eq!(keys.decrypt_metadata(&sealed).unwrap(), meta);

    let mut cipher = Vec::new();
    agent
        .get(&api("download"))
        .set("Authorization", &signature(&keys, nonce.as_deref()))
        .call()
        .unwrap()
        .into_reader()
        .read_to_end(&mut cipher)
        .unwrap();
    assert_eq!(send::decrypt(&keys, &cipher).unwrap(), plain);

    send::delete(&server, &remote, Duration::from_secs(30)).unwrap();
    match agent.get(&api("exists")).call() {
        Err(ureq::Error::Status(404, _)) => {}
        other => panic!("the share still exists: {other:?}"),
    }
}
