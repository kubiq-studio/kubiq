//! The interface of spaces does no I/O of its own. The host does it, behind `kubiq_spaces::proto`.

#[cfg(feature = "gpui-fast")]
extern crate gpui_fast as gpui;

use std::path::Path;

fn sources(dir: &Path, out: &mut Vec<(String, String)>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push((
                path.display().to_string(),
                std::fs::read_to_string(&path).unwrap(),
            ));
        }
    }
}

#[test]
fn names_no_file_process_or_socket() {
    let mut files = Vec::new();
    sources(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ui/spaces"),
        &mut files,
    );
    assert!(files.len() > 5);
    for (path, text) in files {
        for word in ["std::fs", "std::process", "std::net", "tokio", "reqwest"] {
            assert!(!text.contains(word), "{path} names {word}");
        }
    }
}

/// A page of a space is not trusted. `html.rs` alone puts one in the web view of the system, and only
/// through the entry that keeps it inside its own address.
#[test]
fn a_page_reaches_the_web_view_only_with_its_guard() {
    let mut files = Vec::new();
    sources(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ui/spaces"),
        &mut files,
    );
    for (path, text) in files {
        for line in text.lines().filter(|l| !l.trim_start().starts_with("//")) {
            for word in ["wry", "HtmlMode::Origin", "web_view as", "web_view::*"] {
                assert!(!line.contains(word), "{path} names {word}");
            }
            for (at, _) in line.match_indices("web_view") {
                assert!(path.ends_with("spaces/html.rs"), "{path} names web_view");
                let rest = &line[at + "web_view".len()..];
                let known = [
                    "::open_guarded(",
                    "::element(",
                    "::close(",
                    "::SUPPORTED",
                    "}",
                ];
                assert!(
                    known.iter().any(|name| rest.starts_with(name)),
                    "{path}: {line}"
                );
            }
        }
    }
}

#[test]
fn names_no_literal_colour_or_text_size() {
    let mut files = Vec::new();
    sources(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ui/spaces"),
        &mut files,
    );
    for (path, text) in files {
        for word in [
            "gpui::rgb(",
            " rgb(",
            "rgba(",
            "hsla(",
            ".text_size(px(",
            ".text_sm(",
            ".text_xs(",
        ] {
            assert!(!text.contains(word), "{path} uses {word}");
        }
    }
}
