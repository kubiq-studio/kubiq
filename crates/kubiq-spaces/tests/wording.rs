//! No text of Kubiq speaks for a space (`_docs/_meta/authoring.md`, section 8).

use std::path::{Path, PathBuf};

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// The sentences of the card, of the dialogs and of their errors, in both halves.
#[test]
fn no_text_speaks_for_a_space() {
    let speaks = regex::Regex::new(r"(?i)\b(the|this|a) space (wants|asks|says)\b").unwrap();
    assert!(speaks.is_match("The space asks for a file."));
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut all = Vec::new();
    sources(&root.join("src"), &mut all);
    sources(&root.join("../kubiq/src/ui/spaces"), &mut all);
    for part in ["grants.rs", "picks.rs", "dialogs.rs", "pick.rs"] {
        assert!(all.iter().any(|p| p.ends_with(part)), "{part}");
    }
    for path in all {
        let code = std::fs::read_to_string(&path).unwrap();
        // A comment can say it. A text can go on in the next line.
        let code = code
            .lines()
            .map(str::trim)
            .filter(|line| !line.starts_with("//"));
        let code = code.map(|line| line.trim_end_matches('\\'));
        let code = code.collect::<Vec<_>>().join(" ");
        let found = speaks.find(&code).map(|m| m.as_str().to_string());
        assert_eq!(found, None, "{}", path.display());
    }
}
