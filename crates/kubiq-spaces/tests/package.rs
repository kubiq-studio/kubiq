//! The package: what `pack` writes, and what `verify` refuses.

mod common;

use std::io::{Cursor, Write};

use common::*;
use kubiq_spaces::grants::sha256_hex;
use kubiq_spaces::host::Policy;
use kubiq_spaces::package::{self, SUMS};
use kubiq_spaces::proto::{Event, Request};

const MAIN: &str = "import { greet } from './lib';\nimport { fs } from 'kubiq';\nconsole.log(greet(), await fs.read('$bundle/assets/note.txt'));\n";

fn folder() -> tempfile::TempDir {
    space(&[
        ("src/main.ts", MAIN),
        (
            "src/lib.ts",
            "export const greet = (): string => 'packed';\n",
        ),
        ("assets/note.txt", "note"),
    ])
}

fn refused(bytes: &[u8]) -> String {
    package::verify(bytes)
        .expect_err("the package must be refused")
        .to_string()
}

#[test]
fn a_package_is_reproducible_and_runs_in_place() {
    let dir = folder();
    std::fs::write(dir.path().join(".env"), "TOKEN=secret").unwrap();
    std::fs::create_dir_all(dir.path().join("node_modules/x")).unwrap();
    std::fs::write(dir.path().join("node_modules/x/index.js"), "x").unwrap();
    let out = tempfile::tempdir().unwrap();
    let first = package::pack(dir.path(), Some(&out.path().join("a.kubiqspace"))).unwrap();
    // Another time and another file order on disk do not change a byte.
    std::fs::write(
        dir.path().join("src/lib.ts"),
        "export const greet = (): string => 'packed';\n",
    )
    .unwrap();
    let second = package::pack(dir.path(), Some(&out.path().join("b.kubiqspace"))).unwrap();
    assert_eq!(first.sha256, second.sha256);
    assert_eq!(first.files, 4);
    assert!(
        first.skipped.iter().any(|s| s == ".env")
            && first.skipped.iter().any(|s| s == "node_modules"),
        "{:?}",
        first.skipped
    );
    // The default place is inside the folder, and the next pack leaves the old package out.
    let inside = package::pack(dir.path(), None).unwrap();
    assert_eq!(
        package::pack(dir.path(), None).unwrap().sha256,
        inside.sha256
    );
    assert_eq!(inside.sha256, first.sha256);

    let bytes = std::fs::read(&first.path).unwrap();
    let files = package::verify(&bytes).unwrap().files;
    let names: Vec<&str> = files.keys().map(String::as_str).collect();
    assert_eq!(
        names,
        vec!["assets/note.txt", "space.toml", "src/lib.ts", "src/main.ts"]
    );

    let mut h = Harness::new(Policy::AllowAll);
    h.open(1, &first.path);
    h.line("packed note");
    h.ready(1);
    assert!(
        h.seen.iter().any(
            |e| matches!(e, Event::Opened { source, .. } if format!("{source:?}") == "Package")
        )
    );

    let dest = tempfile::tempdir().unwrap();
    assert_eq!(
        package::unpack(&first.path, &dest.path().join("copy")).unwrap(),
        4
    );
    assert_eq!(
        std::fs::read_to_string(dest.path().join("copy/src/main.ts")).unwrap(),
        MAIN
    );
    // The copy is a folder space like any other.
    h.open(2, &dest.path().join("copy"));
    h.line("packed note");
}

#[test]
fn pack_refuses_what_would_not_load() {
    let dir = space(&[("src/main.ts", "import './gone';\n")]);
    let e = package::pack(dir.path(), None).unwrap_err().to_string();
    assert!(e.contains("./gone"), "{e}");

    let dir = space(&[("src/main.ts", "const = 1;\n")]);
    let e = package::pack(dir.path(), None).unwrap_err().to_string();
    assert!(e.contains("src/main.ts:1:"), "{e}");

    let dir = space(&[("space.toml", "manifest = 1\n[space]\nid = \"x\"\n")]);
    assert!(package::pack(dir.path(), None).is_err());

    let dir = folder();
    std::fs::write(dir.path().join(SUMS), "x").unwrap();
    assert!(
        package::pack(dir.path(), None)
            .unwrap_err()
            .to_string()
            .contains(SUMS)
    );

    #[cfg(unix)]
    {
        let dir = folder();
        std::os::unix::fs::symlink("/etc/hostname", dir.path().join("assets/link.txt")).unwrap();
        let e = package::pack(dir.path(), None).unwrap_err().to_string();
        assert!(e.contains("symbolic link"), "{e}");
    }
}

#[test]
fn verify_refuses_a_package_that_is_not_what_it_states() {
    let toml = manifest("");
    let good: Vec<(&str, &[u8])> = vec![
        ("space.toml", toml.as_bytes()),
        ("src/main.ts", b"console.log(1);\n"),
    ];
    assert!(package::verify(&archive(&good, true)).is_ok());

    assert!(refused(b"not a zip at all").len() > 5);
    assert!(refused(&archive(&good, false)).contains("has no SHA256SUMS"));
    assert!(refused(&archive(&good[1..], true)).contains("has no space.toml"));

    // A path that leaves the package, in each of its forms.
    for name in [
        "../evil.ts",
        "src/../../evil.ts",
        "/abs/evil.ts",
        "src\\evil.ts",
        "C:/evil.ts",
        "src//evil.ts",
        "./src/evil.ts",
    ] {
        let mut entries = good.clone();
        entries.push((name, b"x"));
        let e = refused(&archive(&entries, true));
        assert!(
            e.contains("not a path inside the package") || e.contains("does not belong"),
            "{name}: {e}"
        );
    }
    for name in [".env", "node_modules/a/index.js", ".git/config"] {
        let mut entries = good.clone();
        entries.push((name, b"x"));
        assert!(
            refused(&archive(&entries, true)).contains("does not belong in a package"),
            "{name}"
        );
    }
    // Two names that one file system would fold into one file.
    let mut entries = good.clone();
    entries.push(("src/Main.ts", b"other"));
    assert!(refused(&archive(&entries, true)).contains("twice"));

    // A file the sums do not list, a file they list and the package lacks, and a changed file.
    let options = zip::write::SimpleFileOptions::default();
    let build = |sums: String, extra: Option<(&str, &[u8])>| {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, data) in good.iter().copied().chain(extra) {
            writer.start_file(name, options).unwrap();
            writer.write_all(data).unwrap();
        }
        writer.start_file(SUMS, options).unwrap();
        writer.write_all(sums.as_bytes()).unwrap();
        writer.finish().unwrap().into_inner()
    };
    let line = |name: &str, data: &[u8]| format!("{}  {name}\n", sha256_hex(data));
    let honest = line("space.toml", toml.as_bytes()) + &line("src/main.ts", b"console.log(1);\n");
    assert!(package::verify(&build(honest.clone(), None)).is_ok());
    let e = refused(&build(honest.clone(), Some(("src/extra.ts", b"x"))));
    assert!(
        e.contains("`src/extra.ts`, and SHA256SUMS does not list it"),
        "{e}"
    );
    let e = refused(&build(honest.clone() + &line("src/gone.ts", b"x"), None));
    assert!(
        e.contains("lists `src/gone.ts`, and the package does not hold it"),
        "{e}"
    );
    let e = refused(&build(
        line("space.toml", toml.as_bytes()) + &line("src/main.ts", b"console.log(2);\n"),
        None,
    ));
    assert!(e.contains("`src/main.ts` does not match its hash"), "{e}");
    assert!(
        refused(&build(
            honest.clone() + &line("src/main.ts", b"console.log(1);\n"),
            None
        ))
        .contains("twice")
    );
    assert!(refused(&build("garbage\n".into(), None)).contains("<sha256>  <path>"));

    // One changed byte anywhere in a real package.
    let dir = folder();
    let packed = package::pack(dir.path(), None).unwrap();
    let bytes = std::fs::read(&packed.path).unwrap();
    for at in [40, bytes.len() / 2, bytes.len() - 30] {
        let mut bad = bytes.clone();
        bad[at] ^= 0x55;
        assert!(
            package::verify(&bad).is_err(),
            "a changed byte at {at} went through"
        );
    }
    let mut h = Harness::new(Policy::AllowAll);
    let mut bad = bytes.clone();
    let at = bytes.len() / 2;
    bad[at] ^= 0x55;
    let path = dir.path().join("bad.kubiqspace");
    std::fs::write(&path, bad).unwrap();
    h.open(1, &path);
    h.crashed(1);
    assert!(!h.seen.iter().any(|e| matches!(e, Event::Ready { .. })));
}

#[test]
fn verify_refuses_a_bomb() {
    let toml = manifest("");
    // A file that unpacks to far more than its packed size.
    let zeros = vec![0u8; 8 << 20];
    let e = refused(&archive(
        &[
            ("space.toml", toml.as_bytes()),
            ("assets/zeros.bin", &zeros),
        ],
        true,
    ));
    assert!(e.contains("times its packed size"), "{e}");
    // One file over the size of a file.
    let noise: Vec<u8> = (0..(17u32 << 20))
        .map(|i| (i.wrapping_mul(2654435761) >> 13) as u8)
        .collect();
    let e = refused(&archive(
        &[("space.toml", toml.as_bytes()), ("assets/big.bin", &noise)],
        true,
    ));
    assert!(
        e.contains("larger than 16 MiB") || e.contains("larger than 64 MiB"),
        "{e}"
    );
    // More entries than a package may hold.
    let names: Vec<String> = (0..2100).map(|i| format!("assets/f{i}.txt")).collect();
    let mut entries: Vec<(&str, &[u8])> = vec![("space.toml", toml.as_bytes())];
    entries.extend(names.iter().map(|n| (n.as_str(), b"x".as_slice())));
    let e = refused(&archive(&entries, true));
    assert!(e.contains("more than 2000 files"), "{e}");
}

#[test]
fn verify_refuses_two_entries_with_one_name() {
    // The writer of the crate refuses a doubled name, so this patches one in: `b.ts` becomes `a.ts`
    // in the local header and in the index. A reader that keeps the last entry would run code that
    // the sums of the first one cover.
    let toml = manifest("");
    let honest = format!(
        "{}  space.toml\n{}  a.ts\n",
        sha256_hex(toml.as_bytes()),
        sha256_hex(b"good")
    );
    let options =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in [
        ("space.toml", toml.as_bytes()),
        ("a.ts", b"good".as_slice()),
        ("b.ts", b"evil".as_slice()),
        (SUMS, honest.as_bytes()),
    ] {
        writer.start_file(name, options).unwrap();
        writer.write_all(data).unwrap();
    }
    let mut bytes = writer.finish().unwrap().into_inner();
    let mut patched = 0;
    for at in 0..bytes.len() - 4 {
        if &bytes[at..at + 4] == b"b.ts" {
            bytes[at] = b'a';
            patched += 1;
        }
    }
    assert_eq!(patched, 2);
    let e = refused(&bytes);
    assert!(
        e.contains("two entries with one name") || e.contains("twice"),
        "{e}"
    );
}

/// An update of the same author finds its `state` and `$data`, and asks only for what is new.
#[cfg(unix)]
#[test]
fn an_update_with_the_same_key_keeps_its_data_and_its_answers() {
    let key = key();
    let shelf = tempfile::tempdir().unwrap();
    let release = |version: &str, who: &str, args: &str| {
        let path = shelf.path().join(format!("{version}.kubiqspace"));
        let dir = keeper(version, who, args);
        let packed = package::pack_with(dir.path(), Some(&path), Some(&key)).unwrap();
        assert_eq!(packed.signer, Some(key.signer()));
        path
    };
    let one = release("1.0.0", "one", "a");
    let two = release("1.10.0", "two", "a");
    let wider = release("1.11.0", "wider", ".*");

    let mut h = Harness::new(Policy::Ask);
    h.open(1, &one);
    let rows = h.card(1).expect("the first version asks");
    h.answer(1, &rows, true);
    h.line("one found none none");
    h.line("one wrote");
    h.close(1);

    h.open(2, &two);
    h.line("two found one one");
    h.line("two ran a");
    h.line("two wrote");
    assert!(h.card(2).is_none(), "the same row was asked again");
    let signer = Some(key.signer().fingerprint());
    assert!(
        h.seen
            .iter()
            .any(|e| matches!(e, Event::Opened { signer: s, .. } if *s == signer))
    );
    h.close(2);

    // A wider row is another ask. The data is still there.
    h.open(3, &wider);
    let rows = h.card(3).expect("a wider row must be asked");
    assert_eq!(rows.len(), 1);
    h.answer(3, &rows, false);
    h.line("wider found two two");
    h.line("wider ran denied");
    h.close(3);

    // The file of an open package becomes the next version, and the space goes on with its state.
    let place = shelf.path().join("installed.kubiqspace");
    let mut h = Harness::new(Policy::Ask);
    std::fs::copy(&one, &place).unwrap();
    h.open(1, &place);
    let rows = h.card(1).unwrap();
    h.answer(1, &rows, true);
    h.line("one wrote");
    h.ready(1);
    std::fs::copy(&two, &place).unwrap();
    h.send(Request::Reload { instance: 1 });
    assert_eq!(h.line("two found").text, "two found one one");
}

#[test]
fn a_signed_package_is_reproducible_and_needs_an_order_of_versions() {
    let (dir, out, key) = (folder(), tempfile::tempdir().unwrap(), key());
    let pack = |name: &str| {
        package::pack_with(dir.path(), Some(&out.path().join(name)), Some(&key)).unwrap()
    };
    let (a, b) = (pack("a.kubiqspace"), pack("b.kubiqspace"));
    assert_eq!(a.sha256, b.sha256);
    let read = package::verify(&std::fs::read(&a.path).unwrap()).unwrap();
    assert_eq!(read.signer, Some(key.signer()));
    // The files are the ones of the folder. Neither the sums nor the signature is one of them.
    assert_eq!(read.files.len(), 4);
    let plain = package::pack(dir.path(), Some(&out.path().join("c.kubiqspace"))).unwrap();
    let read = package::verify(&std::fs::read(&plain.path).unwrap()).unwrap();
    assert_eq!(read.signer, None);

    std::fs::write(
        dir.path().join("space.toml"),
        manifest("").replace("1.0.0", "one"),
    )
    .unwrap();
    package::pack(dir.path(), None).unwrap();
    let e = package::pack_with(dir.path(), None, Some(&key)).unwrap_err();
    assert!(e.to_string().contains("MAJOR.MINOR.PATCH"), "{e}");
}

/// A remembered answer is not for ever: the card opens again with it, and a change counts after the
/// reload and at the next start. A card that is closed again changes nothing.
#[cfg(unix)]
#[test]
fn a_person_can_change_an_answer_later() {
    let dir = keeper("1.0.0", "one", "a");
    let mut h = Harness::new(Policy::Ask);
    h.open(1, dir.path());
    let rows = h.card(1).expect("the first start asks");
    assert!(rows.iter().all(|r| r.answered.is_none()));
    h.answer(1, &rows, true);
    h.line("one ran a");
    // It can come after the line, and `card` takes it for a start without a card.
    h.ready(1);

    let review = |h: &mut Harness, open| {
        h.seen.clear();
        h.send(Request::Permissions { instance: 1, open });
    };
    review(&mut h, true);
    let rows = h.card(1).expect("the card opens again");
    assert!(rows.iter().all(|r| r.answered == Some(true)));
    review(&mut h, false);
    // An answer to a card that is closed does nothing.
    h.answer(1, &rows, false);

    review(&mut h, true);
    let rows = h.card(1).expect("the card opens once more");
    assert!(rows.iter().all(|r| r.answered == Some(true)));
    h.answer(1, &rows, false);
    h.line("one ran denied");
    h.close(1);

    h.seen.clear();
    h.open(2, dir.path());
    h.line("one ran denied");
    assert!(h.card(2).is_none(), "the changed answer was not kept");
    h.close(2);
}
