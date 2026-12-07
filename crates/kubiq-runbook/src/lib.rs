//! The runbook engine: a markdown document whose fenced cells a human runs, one decision at a time,
//! while an agent writes and reads it.
//!
//! A leaf like `kubiq-md` and `kubiq-archify`: no GPUI and no Kubiq crate. Everything is pure
//! except [`service`] (feature `service`), the worker the host runs: files, processes, logs.
//!
//! - [`edit`] — the viewer's in-place edits: a block, a command, a new block, the gate line
//! - [`structure`] — moving and deleting a section, renaming a cell and every reference to it
//! - [`format`] — frontmatter and fences with their `{#id key=value}` attributes, as byte spans
//! - [`model`] — the cells and the frontmatter settings
//! - [`params`] — `{{name}}` substitution and the command hash an approval binds
//! - [`lint`] — validation, and which cells an error keeps from running
//! - [`graph`] — the step graph and every derived state (never stored)
//! - [`evidence`] — the append-only records the states are derived from
//! - [`project`] — writing the evidence into the document as `output` blocks
//! - [`excerpt`] — the bounded head-and-tail excerpt
//! - [`redact`] — masking known secrets across chunk boundaries
//! - [`gate`] — the shared run gate for an agent's request (`every-cell`, `readonly-auto`)
//! - [`shell`] — the interpreter and invocation of a cell by the target's OS
//! - [`view`] — the records the viewer and the agent read

pub mod edit;
pub mod evidence;
pub mod excerpt;
pub mod format;
pub mod gate;
pub mod graph;
pub mod lint;
pub mod model;
pub mod params;
pub mod project;
pub mod redact;
#[cfg(feature = "service")]
pub mod service;
pub mod shell;
pub mod structure;
pub mod view;

/// The suffix a runbook's file name ends in.
pub const SUFFIX: &str = ".runbook.md";

impl kubiq_cells::CellDocument for model::Runbook {
    fn cell_ids(&self) -> Vec<String> {
        self.cells.iter().map(|c| c.id.clone()).collect()
    }
    fn source(&self, id: &str) -> Option<String> {
        self.cell(id).map(|c| c.body.clone())
    }
    fn kind_label(&self, id: &str) -> Option<&'static str> {
        self.cell(id).map(|c| match c.kind {
            model::CellKind::Step if c.prelude => "prelude",
            model::CellKind::Step => "step",
            model::CellKind::Check => "check",
            model::CellKind::Manual => "manual check",
        })
    }
}

/// A new runbook's text: what *New ▸ Runbook* writes. The one cell is a bare fence, so it runs
/// under the creating host's default interpreter (`sh` on Unix, PowerShell on Windows), and its
/// command means the same in both.
pub fn template() -> String {
    "---\nrunbook: untitled\ngate: every-cell\n---\n\n# Untitled runbook\n\nWhat this procedure is for, what must hold before it starts, and how to roll it back.\n\n```console {#first}\necho hello\n```\n".to_string()
}

/// The format reference an agent reads (`runbook_guide`): one markdown source, `src/guide.md`.
pub const GUIDE: &str = include_str!("guide.md");

/// The guide, or one `## ` section of it whose title starts with `topic` (any case). An unknown
/// topic answers the list of sections.
pub fn guide(topic: Option<&str>) -> String {
    let Some(topic) = topic.map(str::trim).filter(|t| !t.is_empty()) else {
        return GUIDE.to_string();
    };
    let sections: Vec<&str> = GUIDE.split("\n## ").skip(1).collect();
    let want = topic.to_ascii_lowercase();
    match sections
        .iter()
        .find(|s| s.to_ascii_lowercase().starts_with(&want))
    {
        Some(s) => format!("## {}", s.trim_end()),
        None => {
            let titles: Vec<&str> = sections
                .iter()
                .map(|s| s.lines().next().unwrap_or(""))
                .collect();
            format!(
                "No section {topic}. Sections: {}. Omit `topic` for the whole guide.",
                titles.join(", ")
            )
        }
    }
}

/// Whether `path` names a runbook.
pub fn is_runbook(path: &str) -> bool {
    path.to_ascii_lowercase().ends_with(SUFFIX)
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_template_is_a_clean_runbook_with_one_ready_cell() {
        let text = super::template();
        let book = super::model::Runbook::parse(&text);
        assert_eq!(book.cells.len(), 1);
        assert_eq!(book.cells[0].id, "first");
        assert!(super::lint::lint(&book, None).lints.is_empty());
    }

    #[test]
    fn the_guides_example_is_a_clean_runbook_and_topics_select_a_section() {
        let (_, rest) = super::GUIDE.split_once("````markdown\n").unwrap();
        let (example, _) = rest.split_once("\n````").unwrap();
        let book = super::model::Runbook::parse(example);
        let ids: Vec<_> = book.cells.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["setup", "build", "deploy", "healthy", "smoke"]);
        let bindings = super::params::Bindings::defaults(&book);
        let lints = super::lint::lint(&book, Some(&bindings));
        assert!(lints.lints.is_empty(), "{:?}", lints.lints);
        assert!(super::GUIDE.lines().count() <= 250);
        assert!(super::guide(Some("prel")).starts_with("## Preludes"));
        assert!(super::guide(Some("nothing")).contains("Sections: Front matter, Cells"));
        assert_eq!(super::guide(None), super::GUIDE);
    }
}
