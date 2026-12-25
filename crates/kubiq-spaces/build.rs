//! Lists the guide and the examples, so that a build has them without the source tree.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

fn walk(folder: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        match path.is_dir() {
            true => walk(&path, out),
            false => out.push(path),
        }
    }
}

fn main() {
    let root = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let mut text = String::new();
    let mut examples = Vec::new();
    for (name, folder) in [("GUIDE", "guide"), ("EXAMPLES", "showcases")] {
        println!("cargo::rerun-if-changed={folder}");
        let base = root.join(folder);
        let mut files = Vec::new();
        walk(&base, &mut files);
        files.sort();
        writeln!(text, "pub const {name}: &[(&str, &[u8])] = &[").unwrap();
        for file in files {
            let rel = file.strip_prefix(&base).unwrap();
            let rel: Vec<_> = rel.iter().map(|p| p.to_string_lossy()).collect();
            // Only what is in a folder is an example. The files beside them are for the tools.
            if name == "EXAMPLES" && rel.len() < 2 {
                continue;
            }
            if name == "EXAMPLES" {
                examples.push(rel.join("/"));
            }
            writeln!(text, "    ({:?}, include_bytes!({file:?})),", rel.join("/")).unwrap();
        }
        writeln!(text, "];").unwrap();
    }
    // The same files as pages, without what no person wrote.
    writeln!(text, "const EXAMPLE_PAGES: &[(&str, usize)] = &[").unwrap();
    for (at, name) in examples.iter().enumerate() {
        if !name.contains("/vendor/") {
            writeln!(text, "    ({:?}, {at}),", format!("examples/{name}")).unwrap();
        }
    }
    writeln!(text, "];").unwrap();
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("assets.rs");
    std::fs::write(out, text).unwrap();
}
