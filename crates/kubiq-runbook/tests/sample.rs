//! Backward compatibility against a real runbook the repository does not hold.
//!
//! The file path comes from `KUBIQ_RUNBOOK_SAMPLE`, else `../_data/docs/sample.runbook.md` beside
//! this crate's workspace. When the file is absent the test prints a note and passes. The sample is
//! private: never copy it into the repository.

use std::collections::BTreeMap;

use kubiq_runbook::evidence::Evidence;
use kubiq_runbook::format::BlockKind;
use kubiq_runbook::lint::{self, Severity};
use kubiq_runbook::model::{OUTPUT, Runbook};
use kubiq_runbook::{excerpt, project, structure};

fn sample() -> Option<String> {
    let path = std::env::var("KUBIQ_RUNBOOK_SAMPLE").unwrap_or_else(|_| {
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../_data/docs/sample.runbook.md"
        )
        .to_string()
    });
    match std::fs::read_to_string(&path) {
        Ok(t) => Some(t),
        Err(_) => {
            eprintln!("sample runbook: skipped, no file at {path}");
            None
        }
    }
}

#[test]
fn the_sample_reads_lints_and_edits_without_loss() {
    let Some(text) = sample() else { return };
    let book = Runbook::parse(&text);
    assert!(
        book.front.error.is_none(),
        "frontmatter: {:?}",
        book.front.error
    );

    // Every fenced cell is found: each non-output fence with an attribute group, plus check fences.
    let fences: Vec<_> = book
        .source
        .blocks
        .iter()
        .filter_map(|b| match &b.kind {
            BlockKind::Fence(f) => Some(f),
            _ => None,
        })
        .collect();
    let expected = fences
        .iter()
        .filter(|f| f.lang != OUTPUT && (f.attrs.is_some() || f.lang == "check"))
        .count();
    assert_eq!(book.cells.len(), expected, "cell count");
    assert!(fences.iter().all(|f| f.closed), "an unclosed fence");
    let preludes = book.preludes().count();
    assert!(preludes >= 1, "no prelude recognised");

    // Lints.
    let lints = lint::lint(&book, None);
    let mut by_code: BTreeMap<(String, bool), usize> = BTreeMap::new();
    for l in &lints.lints {
        let err = l.severity == Severity::Error;
        eprintln!(
            "lint {} {} line {} cell {:?}: {}",
            if err { "ERROR" } else { "warn " },
            l.code,
            l.line,
            l.cell,
            l.message
        );
        *by_code.entry((l.code.clone(), err)).or_default() += 1;
    }

    // Output blocks parse and their excerpts read in both forms.
    let outputs: Vec<_> = fences.iter().filter(|f| f.lang == OUTPUT).collect();
    let mut numbered = 0;
    let mut excerpt_lines = 0;
    for f in &outputs {
        assert!(f.attrs.is_some(), "an output block with no attributes");
        let lines = excerpt::lines(&f.body);
        excerpt_lines += lines.len();
        if f.body.lines().any(|l| {
            let t = l.trim_start();
            t.split_once(" | ")
                .is_some_and(|(n, _)| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
        }) {
            numbered += 1;
        }
        let raw = excerpt::raw(&f.body);
        let _ = excerpt::lines(&raw);
    }

    // Edit and structure round-trips.
    let secs = structure::sections(&text);
    assert!(!secs.is_empty());
    for s in &secs {
        let same = format!(
            "{}{}{}",
            &text[..s.span.start],
            &text[s.span.clone()],
            &text[s.span.end..]
        );
        assert_eq!(same, text, "section replaced by itself");
    }
    let mut moved = 0;
    let mut merged = 0;
    for s in &secs {
        let Some(down) = structure::move_section(&text, s.head, structure::Direction::Down) else {
            continue;
        };
        assert_eq!(down.len(), text.len(), "move down changed the length");
        let after = structure::sections(&down);
        let k = secs.iter().position(|x| x.head == s.head).unwrap();
        if after.len() != secs.len() {
            // A prose section moved below a cell lands against the next prose block: the two
            // become one block, so the swap has no section-level inverse. Nothing may be lost.
            let sorted = |s: &str| {
                let mut l: Vec<&str> = s.lines().collect();
                l.sort_unstable();
                l.into_iter().map(String::from).collect::<Vec<_>>()
            };
            assert_eq!(
                sorted(&down),
                sorted(&text),
                "move down lost a line, section {k}"
            );
            merged += 1;
            continue;
        }
        let up = structure::move_section(&down, after[k + 1].head, structure::Direction::Up)
            .expect("move up");
        assert_eq!(up, text, "move down then up, section {k}");
        moved += 1;
    }
    let mut renamed = 0;
    for c in book.cells.iter().filter(|c| c.explicit) {
        let tmp = "zz-renamed-cell";
        let there = structure::rename_cell(&text, &c.id, tmp)
            .unwrap_or_else(|e| panic!("rename {} failed: {e}", c.id));
        let back = structure::rename_cell(&there, tmp, &c.id)
            .unwrap_or_else(|e| panic!("rename back {} failed: {e}", c.id));
        assert_eq!(back, text, "rename round trip of cell at line {}", c.line);
        renamed += 1;
    }

    // Re-projecting with no evidence leaves every output block as it was.
    let projected = project::project(&text, &Evidence::default());
    assert_eq!(
        projected, text,
        "project with empty evidence changed the file"
    );

    eprintln!(
        "sample summary: {} cells, {} preludes, {} output blocks ({} old-numbered, {} excerpt lines), \
         {} sections ({} moved, {} merged by the swap, {} renamed)",
        book.cells.len(),
        preludes,
        outputs.len(),
        numbered,
        excerpt_lines,
        secs.len(),
        moved,
        merged,
        renamed
    );
    eprintln!("lints by code: {by_code:?}");
    let errors: Vec<_> = lints
        .lints
        .iter()
        .filter(|l| l.severity == Severity::Error)
        .collect();
    assert!(errors.is_empty(), "error lints: {errors:?}");
}
