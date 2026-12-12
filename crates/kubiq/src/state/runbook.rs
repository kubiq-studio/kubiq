//! The runbook viewer's interface state: one `Global`, keyed by (project, path), never a field on
//! `AppState`.
//!
//! **The document is the tab's buffer**: the viewer parses it to draw prose and cells (pure,
//! `kubiq_runbook`), and the editor saves it like any markdown file. What only the host knows —
//! each step's derived state, the commands after substitution and their hashes, pending agent
//! requests, the bound agent — arrives as a [`Snapshot`]; live tails arrive as frames into a
//! bounded ring per cell.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::rc::Rc;

use gpui::{App, AppContext as _, Entity, Global, Subscription};
use gpui_component::input::{EditorState, InputState};
use kubiq_proto::ids::{ProjectId, SshProfileId};
use kubiq_proto::runbook::{ActionSpec, Approval, RunOptions, RunbookSettings, Snapshot, Tail};
use kubiq_proto::work::AgentId;
use kubiq_runbook::model::Runbook;

/// A runbook: its project and its project-relative path.
pub type Key = (ProjectId, String);

/// Lines a live tail keeps.
pub const TAIL_LINES: usize = 15;

/// One running cell's live tail: the newest lines and how many were passed over.
#[derive(Default, Clone)]
pub struct Ring {
    pub attempt: u64,
    pub lines: VecDeque<String>,
    pub skipped: u64,
}

impl Ring {
    pub fn push(&mut self, tail: Tail) {
        if tail.attempt != self.attempt {
            *self = Ring {
                attempt: tail.attempt,
                ..Ring::default()
            };
        }
        self.skipped += tail.skipped;
        for line in tail.lines {
            self.lines.push_back(line);
            if self.lines.len() > TAIL_LINES {
                self.lines.pop_front();
                self.skipped += 1;
            }
        }
    }
}

/// What a reason or note field is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    Skip,
    Override,
    Pass,
    Fail,
    AcceptReadonly,
}

/// A run that needs a second yes before it goes: the cells, the options it will carry, and what
/// the confirmation says.
#[derive(Clone)]
pub struct Confirm {
    pub approvals: Vec<Approval>,
    pub options: RunOptions,
    pub message: String,
}

/// The one open in-place editor of a tab: what it writes to, its text, its height, why the last
/// commit wrote nothing. The buffer is untouched until a commit. The field is a code editor,
/// highlighted in the cell's language (markdown for prose).
pub struct Edit {
    pub target: kubiq_runbook::edit::Target,
    pub input: Entity<EditorState>,
    pub height: f32,
    pub refused: Option<String>,
    /// Blur commits. Dropped with the editor, so a cancel cannot commit.
    pub _blur: Subscription,
}

#[derive(Default)]
pub struct Tab {
    /// `Open` has been sent.
    pub opened: bool,
    /// The host's last word. Shared, so a draw takes it without a copy.
    pub snapshot: Option<Rc<Snapshot>>,
    /// The buffer as last parsed. A draw parses again only when the buffer's text changed.
    pub parsed: Option<Rc<Parsed>>,
    pub bound: Option<AgentId>,
    pub agents_open: bool,
    pub tails: HashMap<String, Ring>,
    /// The selected cell, for the keys.
    pub selected: Option<String>,
    /// Results mode: the selected result (a run box) of the selected cell. `None` is cell mode.
    pub result: Option<usize>,
    /// The open reason/note field: the cell, what it is for, the field.
    pub ask: Option<(String, Ask, Entity<InputState>)>,
    pub confirm: Option<Confirm>,
    /// The open action form: the action and its values.
    pub form: Option<(ActionSpec, BTreeMap<String, String>)>,
    pub form_inputs: HashMap<String, Entity<InputState>>,
    /// The last notice (a refusal, a finished run) and whether it is an error.
    pub notice: Option<(String, bool)>,
    /// The cell the notice names, with the notice text it belongs to: the banner draws `#id` as a
    /// link while the notice is still that text.
    pub notice_cell: Option<(String, String)>,
    /// A provider's report (Runs, Compare, Promote, History), shown until closed.
    pub report: Option<(String, String)>,
    pub focus: Option<gpui::FocusHandle>,
    /// The first key of `I I`.
    pub chord: Option<char>,
    /// The open in-place editor (a prose block, a command, a new block).
    pub edit: Option<Edit>,
    /// Output blocks the reader opened or closed, by `<cell>:<attempt>`. View state only: the
    /// file is not written.
    pub runs_open: HashMap<String, bool>,
    /// Earlier runs' recorded excerpts, by (cell, attempt), asked for when the reader opens one
    /// (its block in the file is one line). `None` while the host has not answered.
    pub excerpts: HashMap<(String, u64), Option<String>>,
    /// When each excerpt was last asked for: a request with no answer after a while is given up,
    /// and opening the box asks again.
    pub excerpts_asked: HashMap<(String, u64), std::time::Instant>,
    /// Code cells the reader collapsed to their header line, by id. View state only.
    pub shut: std::collections::HashSet<String>,
    /// Code cells whose code block the reader collapsed to its first lines, by id. The cell's
    /// runs stay. View state only.
    pub code_shut: std::collections::HashSet<String>,
    /// The open requirements popover: the cell and where the pointer went down.
    pub required: Option<(String, (f32, f32))>,
    /// The open preludes popover: the cell and where the pointer went down.
    pub after: Option<(String, (f32, f32))>,
    /// The document header is collapsed to its first row. View state only.
    pub header_shut: bool,
    /// The document as the host has it, taken at the last draw where the buffer was clean and the
    /// snapshot current: what a dirty buffer is compared with.
    pub saved: Option<Saved>,
    /// The open `⋯` menu: the section and where the pointer went down.
    pub menu: Option<(Section, (f32, f32))>,
    /// The open shell menu: the cell and where the pointer went down.
    pub shell_menu: Option<(String, (f32, f32))>,
    /// A delete waiting for its confirmation.
    pub delete: Option<Delete>,
    /// The open rename prompt: the cell and the field.
    pub rename: Option<(String, Entity<InputState>)>,
    /// The open settings dialog.
    pub settings: Option<SettingsForm>,
    /// What this host keeps for the runbook outside its file, as it last said (`Settings`).
    pub filed: Option<RunbookSettings>,
    /// The open connection picker of a cell: the cell and its filter field.
    pub target_menu: Option<(String, Entity<InputState>)>,
}

/// The settings dialog. Environment rows and the name lists go into the frontmatter on Save. A
/// secret value and a connection's profile go to the host, never into the buffer.
pub struct SettingsForm {
    pub env: Vec<EnvRow>,
    pub secrets: Vec<SecretRow>,
    pub connections: Vec<ConnRow>,
    pub open: Option<SettingsMenu>,
    /// The filter field of the open picker.
    pub search: Entity<InputState>,
    /// Why the last Save wrote nothing.
    pub error: Option<String>,
}

#[derive(Clone)]
pub struct EnvRow {
    pub key: Entity<InputState>,
    pub value: Entity<InputState>,
}

/// A secret: its name and a write-only value field, empty on open.
#[derive(Clone)]
pub struct SecretRow {
    pub name: Entity<InputState>,
    pub value: Entity<InputState>,
    pub forget: bool,
}

/// A connection: its name and the SSH profile it is bound to on this host. `touched` is set when
/// the person picks a profile, so a late answer from the host does not replace the pick.
#[derive(Clone)]
pub struct ConnRow {
    pub name: Entity<InputState>,
    pub profile: Option<SshProfileId>,
    pub touched: bool,
}

/// A write-only secret value field: masked, empty.
pub fn secret_field(window: &mut gpui::Window, cx: &mut App) -> Entity<InputState> {
    cx.new(|cx| {
        InputState::new(window, cx)
            .masked(true)
            .placeholder("Type a new value")
    })
}

/// The open picker of the settings dialog.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SettingsMenu {
    /// The Linux hosts list.
    Hosts,
    /// The profile picker of connection row `n`.
    Row(usize),
}

/// A connection name made from an SSH profile's name: lowercase letters and digits, every other
/// run of characters as one `-`. `host` when nothing is left.
pub fn connection_slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.trim().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    let out = out.trim_end_matches('-').to_string();
    if out.is_empty() { "host".into() } else { out }
}

/// `base`, or `base-2`, `base-3`… : the first that `taken` does not hold.
pub fn unique_name(base: &str, taken: &[String]) -> String {
    let mut name = base.to_string();
    let mut n = 2;
    while taken.contains(&name) {
        name = format!("{base}-{n}");
        n += 1;
    }
    name
}

/// An environment or secret name: `[A-Za-z_][A-Za-z0-9_]*`.
pub fn valid_var(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Why the settings cannot be saved, or `None`. The names are trimmed, empty rows dropped.
pub fn settings_problem(
    env: &[String],
    secrets: &[String],
    connections: &[String],
) -> Option<String> {
    let mut vars: Vec<&String> = Vec::new();
    for name in env.iter().chain(secrets) {
        if !valid_var(name) {
            return Some(format!(
                "{name}: a variable name has letters, digits and _, and does not start with a digit"
            ));
        }
        if name == "RUNBOOK_ENV" {
            return Some("RUNBOOK_ENV is set by the runbook: use another name".into());
        }
        if vars.contains(&name) {
            return Some(format!("{name} is given two times"));
        }
        vars.push(name);
    }
    let mut seen: Vec<&String> = Vec::new();
    for name in connections {
        if !kubiq_runbook::shell::is_connection_name(name) {
            return Some(format!(
                "{name}: a connection name has letters, digits, -, _ and ., and does not start \
                 with - or ."
            ));
        }
        if name == "local" {
            return Some("local is the local machine: use another connection name".into());
        }
        if seen.contains(&name) {
            return Some(format!("Connection {name} is given two times"));
        }
        seen.push(name);
    }
    None
}

/// A section of the document: a cell by id, or a prose block by index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Section {
    Cell(String),
    Prose(usize),
}

/// What a confirmed delete removes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Delete {
    Section(Section),
    Run { cell: String, attempt: u64 },
    Runs { cell: String },
}

/// What the host runs until the buffer is saved: the `gate:` value and each cell's script, taken
/// from the text at `rev`.
#[derive(Default, Clone)]
pub struct Saved {
    pub rev: String,
    pub gate: Option<String>,
    pub scripts: HashMap<String, String>,
}

impl Saved {
    /// Whether the buffer's script for `cell` is not the saved one. The script holds the preludes
    /// above the cell, so a prelude added, edited or removed above it counts, not only its body.
    pub fn differs(&self, parsed: &Parsed, cell: &str) -> bool {
        self.scripts.get(cell) != parsed.scripts.get(cell)
    }
}

/// The buffer parsed once: its text, the text's hash, the runbook it reads as, and each cell's
/// preludes and raw script (`graph::script`). `generation` counts the parses of a tab, so a view
/// built from one knows when it is out of date.
pub struct Parsed {
    pub text: String,
    pub rev: String,
    pub book: Runbook,
    /// The preludes each cell runs after, in the buffer.
    pub preludes: HashMap<String, Vec<String>>,
    /// Each cell's raw script in the buffer: its preludes' bodies, then its own.
    pub scripts: HashMap<String, String>,
    pub generation: u64,
}

impl Parsed {
    /// The parse of `text`, or `previous` when the text has not changed. `same` says whether the
    /// buffer still holds `previous.text`, so the caller can compare without a copy.
    pub fn refresh(
        previous: Option<&Rc<Parsed>>,
        same: impl FnOnce(&str) -> bool,
        text: impl FnOnce() -> String,
    ) -> Rc<Parsed> {
        if let Some(p) = previous
            && same(&p.text)
        {
            return p.clone();
        }
        let text = text();
        let book = Runbook::parse(&text);
        let commands = kubiq_runbook::graph::commands(
            &book,
            &kubiq_runbook::params::Bindings::defaults(&book),
        );
        let scripts = commands
            .values()
            .map(|c| (c.cell.clone(), kubiq_runbook::graph::script(&book, c)))
            .collect();
        let preludes = commands
            .into_iter()
            .map(|(id, c)| (id, c.prelude))
            .collect();
        Rc::new(Parsed {
            rev: kubiq_runbook::params::short_hash(text.as_bytes()),
            book,
            preludes,
            scripts,
            generation: previous.map_or(1, |p| p.generation + 1),
            text,
        })
    }
}

impl Tab {
    pub fn cell_state(&self, cell: &str) -> Option<kubiq_proto::runbook::StepState> {
        self.snapshot
            .as_ref()
            .and_then(|s| s.states.step(cell))
            .map(|s| s.state)
    }
}

#[derive(Default)]
pub struct Runbooks {
    pub tabs: HashMap<Key, Tab>,
}

impl Global for Runbooks {}

pub fn runbooks(cx: &mut App) -> &mut Runbooks {
    cx.default_global::<Runbooks>()
}

/// One Up or Down of the selection keys. `counts[i]` is how many results cell `i` has, `at` the
/// selected cell and `result` the selected result (`None` is cell mode). Gives the new pair.
/// Cell mode moves across cells. Results mode moves across the results of the cell: Down past the
/// last one selects the next cell, Up before the first one selects the cell itself.
pub fn step_selection(
    counts: &[usize],
    at: Option<usize>,
    result: Option<usize>,
    down: bool,
) -> (Option<usize>, Option<usize>) {
    let Some(last) = counts.len().checked_sub(1) else {
        return (None, None);
    };
    let Some(c) = at.filter(|c| *c <= last) else {
        return (Some(0), None);
    };
    match (result, down) {
        (None, true) => (Some((c + 1).min(last)), None),
        (None, false) => (Some(c.saturating_sub(1)), None),
        (Some(r), true) if r + 1 < counts[c] => (Some(c), Some(r + 1)),
        (Some(_), true) if c < last => (Some(c + 1), None),
        (Some(r), true) => (Some(c), Some(r)),
        (Some(r), false) if r > 0 => (Some(c), Some(r - 1)),
        (Some(_), false) => (Some(c), None),
    }
}

/// The result Shift-Down enters on cell `at`: its first one, or `None` when it has none.
pub fn first_result(counts: &[usize], at: Option<usize>) -> Option<usize> {
    at.and_then(|c| counts.get(c))
        .filter(|n| **n > 0)
        .map(|_| 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cell_mode_moves_across_cells_and_stops_at_the_ends() {
        let counts = [2, 0, 1];
        assert_eq!(step_selection(&counts, None, None, true), (Some(0), None));
        assert_eq!(
            step_selection(&counts, Some(0), None, true),
            (Some(1), None)
        );
        assert_eq!(
            step_selection(&counts, Some(2), None, true),
            (Some(2), None)
        );
        assert_eq!(
            step_selection(&counts, Some(0), None, false),
            (Some(0), None)
        );
        assert_eq!(
            step_selection(&counts, Some(2), None, false),
            (Some(1), None)
        );
        assert_eq!(step_selection(&[], Some(0), None, true), (None, None));
    }

    #[test]
    fn results_mode_moves_across_results_then_leaves_the_cell() {
        let counts = [2, 0, 1];
        assert_eq!(first_result(&counts, Some(0)), Some(0));
        assert_eq!(first_result(&counts, Some(1)), None);
        // Down inside the cell, then past the last result to the next cell in cell mode.
        assert_eq!(
            step_selection(&counts, Some(0), Some(0), true),
            (Some(0), Some(1))
        );
        assert_eq!(
            step_selection(&counts, Some(0), Some(1), true),
            (Some(1), None)
        );
        // Up inside the cell, then before the first result to the cell itself.
        assert_eq!(
            step_selection(&counts, Some(0), Some(1), false),
            (Some(0), Some(0))
        );
        assert_eq!(
            step_selection(&counts, Some(0), Some(0), false),
            (Some(0), None)
        );
        // Down past the last result of the last cell stays on it.
        assert_eq!(
            step_selection(&counts, Some(2), Some(0), true),
            (Some(2), Some(0))
        );
    }

    #[test]
    fn a_parse_is_kept_until_the_text_changes() {
        let text = "# T\n\n```sh {#a}\necho a\n```\n";
        let first = Parsed::refresh(None, |_| false, || text.to_string());
        assert_eq!(first.generation, 1);
        assert_eq!(first.book.cells.len(), 1);
        // Same text: the same parse, and no copy of the buffer is asked for.
        let same = Parsed::refresh(Some(&first), |t| t == text, || unreachable!());
        assert!(Rc::ptr_eq(&first, &same));
        // A changed text parses again, one generation later.
        let next = Parsed::refresh(Some(&first), |_| false, || format!("{text}\nmore\n"));
        assert_eq!(next.generation, 2);
        assert_ne!(next.rev, first.rev);
    }

    #[test]
    fn a_prelude_added_above_a_cell_makes_it_not_saved() {
        let text = "# T\n\n```sh {#a}\necho a\n```\n\n```sh {#b}\necho b\n```\n";
        let first = Parsed::refresh(None, |_| false, || text.to_string());
        let saved = Saved {
            scripts: first.scripts.clone(),
            ..Saved::default()
        };
        assert!(first.preludes["b"].is_empty());
        // A prelude between `a` and `b`, in the buffer only: `b`'s own body is the same.
        let edited = text.replace(
            "\n\n```sh {#b}",
            "\n\n```sh {#p prelude}\nset -e\n```\n\n```sh {#b}",
        );
        let next = Parsed::refresh(Some(&first), |_| false, || edited);
        assert_eq!(
            next.book.cell("b").unwrap().body,
            first.book.cell("b").unwrap().body
        );
        assert_eq!(next.preludes["b"], ["p"]);
        assert!(saved.differs(&next, "b"));
        assert!(!saved.differs(&next, "a"));
    }

    #[test]
    fn a_profile_name_makes_a_connection_name() {
        assert_eq!(connection_slug("Prod DB (eu)"), "prod-db-eu");
        assert_eq!(connection_slug("  --  "), "host");
        assert_eq!(unique_name("db", &["db".into(), "db-2".into()]), "db-3");
        assert!(kubiq_runbook::shell::is_connection_name(&connection_slug(
            "Build #1"
        )));
    }

    #[test]
    fn settings_names_are_checked() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(
            settings_problem(&s(&["A", "_b1"]), &s(&["TOKEN"]), &s(&["prod-db"])),
            None
        );
        assert!(settings_problem(&s(&["1A"]), &[], &[]).is_some());
        assert!(settings_problem(&s(&["A"]), &s(&["A"]), &[]).is_some());
        assert!(settings_problem(&[], &s(&["RUNBOOK_ENV"]), &[]).is_some());
        assert!(settings_problem(&[], &[], &s(&["local"])).is_some());
        assert!(settings_problem(&[], &[], &s(&["a", "a"])).is_some());
        assert!(settings_problem(&[], &[], &s(&["-a"])).is_some());
    }

    #[test]
    fn the_ring_keeps_the_newest_lines_and_counts_the_rest() {
        let mut ring = Ring::default();
        ring.push(Tail {
            cell: "a".into(),
            attempt: 1,
            lines: (1..=10).map(|n| n.to_string()).collect(),
            skipped: 3,
        });
        ring.push(Tail {
            cell: "a".into(),
            attempt: 1,
            lines: (11..=20).map(|n| n.to_string()).collect(),
            skipped: 0,
        });
        assert_eq!(ring.lines.len(), TAIL_LINES);
        assert_eq!(ring.lines.back().unwrap(), "20");
        assert_eq!(ring.skipped, 3 + 5);
        // A new attempt starts a new ring.
        ring.push(Tail {
            cell: "a".into(),
            attempt: 2,
            lines: vec!["x".into()],
            skipped: 0,
        });
        assert_eq!(ring.lines.len(), 1);
        assert_eq!(ring.skipped, 0);
    }
}
