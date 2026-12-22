//! The ⌘K navigator: one field over everywhere the window can go.
//!
//! Flat, single-select, and it answers nobody — which is why it is a **sibling** of the file
//! picker rather than a second use of it. There is no picked set, no commit and no owner waiting
//! for a reply: a row is pressed and the window is somewhere else.
//!
//! The rows are not held anywhere. They are the query's answer, built afresh from the window's own
//! lists by [`rows`] — a free function that names neither `AppState` nor a window, which is what
//! makes it testable and costs nothing.

use kubiq_proto::ids::{ProjectId, TaskId};
use kubiq_proto::repos::parse_repo_url;
use kubiq_proto::work::AgentId;

use kubiq_proto::nav::NavTarget;

use crate::state::nav::{Bookmark, Destination, Locus, View};

/// How many rows one group offers. Enough to recognise the one you meant, short enough that the
/// list is read rather than scrolled.
const GROUP_MAX: usize = 8;

/// The words the `Open` command answers to. A query that is a prefix of this offers the command.
const OPEN_COMMAND: &str = "open project";

/// The words the `Analyze a plan` command answers to, and its short word.
const ANALYZE_COMMAND: &str = "analyze a plan";
const ANALYZE_WORD: &str = "plan";

/// The words the test explorer command answers to.
const TESTS_COMMAND: &str = "test explorer";

/// The words the discovery command answers to.
const DISCOVER_COMMAND: &str = "discover with an agent";

/// The query that offers the browser of the work items.
const ITEMS_COMMAND: &str = "browse work items";
/// Its shorter spelling.
const ITEMS_WORD: &str = "work items";

/// The chord that opens the project picker, as the `Open project…` row prints it. Bound in
/// `ui::project_menu::key_bindings`.
const OPEN_HINT: &str = "\u{2318}E";

/// How many places a project remembers arriving at.
pub const RECENTS_MAX: usize = 32;

/// Which list a row came from. **The order here is the order the groups are drawn in.**
///
/// `Command` holds the few commands the field knows by name. It is not an action catalogue: a
/// pass over every action in the crate for one consumer is backlogged.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Group {
    /// What was typed, offered as a content search over the project. First, and so the row the
    /// cursor opens on: Enter twice is a search, which is the shortest thing the field can mean.
    Search,
    /// A command the field knows by name, offered when the query is the start of its name.
    Command,
    Uri,
    /// A web address, or the word `browser`, offered as a page to open in the internal browser.
    Browser,
    /// A repository URL, offered as a clone rather than as a place. The only group whose row goes
    /// nowhere: it opens the clone modal instead — see [`NavAction`].
    Clone,
    Recent,
    Bookmark,
    File,
    Task,
    Agent,
    /// A definition in the project, for a query that starts with `#` (`ProjectSymbols`).
    Symbol,
}

impl Group {
    /// The heading this group is drawn under.
    pub fn label(self) -> &'static str {
        match self {
            Group::Search => "Search",
            Group::Command => "Commands",
            Group::Uri => "Link",
            Group::Browser => "Browser",
            Group::Clone => "Clone",
            Group::Recent => "Recent",
            Group::Bookmark => "Bookmarks",
            Group::File => "Files",
            Group::Task => "Tasks",
            Group::Agent => "Agents",
            Group::Symbol => "Symbols",
        }
    }
}

/// One offer: one line, and where it goes.
#[derive(Clone, PartialEq, Debug)]
pub struct NavRow {
    pub group: Group,
    pub label: String,
    pub detail: String,
    /// Where the row goes. `None` is a row that only *says* something — a link to a project this
    /// catalogue does not hold — and it is not clickable.
    pub dest: Option<Destination>,
    /// Whether the bookmark behind the row has lost its line. Drawn, never repaired.
    pub adrift: bool,
    /// What pressing the row does when it is not a place. Checked before `dest`, because a row
    /// carrying an action never carries a destination too.
    pub action: Option<NavAction>,
}

/// What a row does instead of going somewhere.
///
/// An enum rather than a bool: the navigator is where every "type this and something happens"
/// lands, and the next one is a variant rather than a second field.
#[derive(Clone, PartialEq, Debug)]
pub enum NavAction {
    /// Open the clone modal with this URL already in its field.
    Clone(String),
    /// Run the project content search for this term.
    Search(String),
    /// Open this address in a new internal-browser tab. Empty is the start page.
    OpenBrowser(String),
    /// Open the project picker.
    OpenProject,
    /// Open the plan analyzer's "Analyze a plan" dialog, in DB mode.
    AnalyzePlan,
    /// Open the test explorer.
    OpenTests,
    /// Open the discovery start dialog for the project on screen.
    Discover,
    /// Find a work item of the project providers.
    BrowseItems,
}

/// The navigator, while it is up: what was typed, and which row the keyboard is on.
#[derive(Default, Debug)]
pub struct NavigatorState {
    pub query: String,
    pub cursor: usize,
}

/// What the navigator offers for a query.
///
/// Empty query is "where was I": recents, then what was written down, and **no files** — a file
/// list with nothing typed is just the explorer. A non-empty one offers every group, capped and
/// stopped at [`GROUP_MAX`] each.
#[allow(clippy::too_many_arguments)]
pub fn rows(
    query: &str,
    project: ProjectId,
    // The project's definitions the host listed for a `#` query, best first.
    symbols: &[NavTarget],
    recents: &[Destination],
    bookmarks: &[Bookmark],
    // Name, path, and whether it is a folder — the explorer's rows, already filtered by it.
    files: &[(String, String, bool)],
    tasks: &[(TaskId, String)],
    // Id, title, identity — the agent's `AgentLabel` halves.
    agents: &[(AgentId, String, String)],
    name_of: &dyn Fn(ProjectId) -> Option<String>,
) -> Vec<NavRow> {
    let query = query.trim();
    // `#` is "go to symbol in project": the list is the host's answer and nothing else.
    if query.starts_with('#') {
        return symbols
            .iter()
            .take(SYMBOLS_MAX)
            .map(|symbol| symbol_row(project, symbol))
            .collect();
    }
    let browser_row = crate::state::browser::nav_target(query).map(|target| NavRow {
        group: Group::Browser,
        label: "Open in internal browser".to_string(),
        detail: match target.is_empty() {
            true => "start page".to_string(),
            false => target.clone(),
        },
        dest: None,
        adrift: false,
        action: Some(NavAction::OpenBrowser(target)),
    });

    // A pasted link is an answer rather than a filter: it names one place, so the list collapses
    // to it.
    if let Ok(dest) = query.parse::<Destination>() {
        return vec![match name_of(dest.project) {
            // The project's **name**, never its ULID: a link is read, not decoded.
            Some(name) => NavRow {
                group: Group::Uri,
                label: format!("{name} · {}", dest.label()),
                detail: query.to_string(),
                dest: Some(dest),
                adrift: false,
                action: None,
            },
            None => NavRow {
                group: Group::Uri,
                label: "Unknown project".to_string(),
                detail: query.to_string(),
                dest: None,
                adrift: false,
                action: None,
            },
        }];
    }

    // A repository URL is likewise an answer rather than a filter: it names one repository, so
    // the list collapses to the one thing that can be done with it.
    if let Some(parsed) = parse_repo_url(query).filter(|parsed| unambiguous(query, parsed)) {
        let label = if parsed.owner.is_empty() {
            format!("Clone {}", parsed.name)
        } else {
            format!("Clone {}/{}", parsed.owner, parsed.name)
        };
        let mut found = vec![NavRow {
            group: Group::Clone,
            label,
            detail: parsed.host.clone(),
            dest: None,
            adrift: false,
            action: Some(NavAction::Clone(query.to_string())),
        }];
        // A repository is also a page: the clone stays first, the browser row beside it.
        found.extend(browser_row);
        return found;
    }

    let needle = query.to_lowercase();
    let mut out = Vec::new();

    // An explicit ask (a scheme, or the `browser` word) comes before the search; a bare string
    // that merely looks like an address does not, or Enter would hijack ordinary searches.
    let explicit = crate::state::browser::nav_explicit(query);
    let mut browser_row = browser_row;
    if explicit {
        out.extend(browser_row.take());
    }

    // Always first (after an address), and never filtered: it *is* what was typed.
    if !query.is_empty() {
        out.push(NavRow {
            group: Group::Search,
            label: query.to_string(),
            detail: "in project".to_string(),
            dest: None,
            adrift: false,
            action: Some(NavAction::Search(query.to_string())),
        });
    }

    // The `Open` command: the project picker, for `o`, `open`, `open pro`. A longer query that
    // merely starts with `open` (`open the door`) is a search, not this command.
    if !needle.is_empty() && OPEN_COMMAND.starts_with(&needle) {
        out.push(NavRow {
            group: Group::Command,
            label: "Open project\u{2026}".to_string(),
            detail: OPEN_HINT.to_string(),
            dest: None,
            adrift: false,
            action: Some(NavAction::OpenProject),
        });
    }

    // The plan analyzer's dialog, for `analyze`, `analyze a pl`, or `plan`.
    if !needle.is_empty()
        && (ANALYZE_COMMAND.starts_with(&needle) || ANALYZE_WORD.starts_with(&needle))
    {
        out.push(NavRow {
            group: Group::Command,
            label: "Analyze a plan\u{2026}".to_string(),
            detail: "plan analyzer".to_string(),
            dest: None,
            adrift: false,
            action: Some(NavAction::AnalyzePlan),
        });
    }

    // The test explorer, for `tests` or `test explorer`.
    if (needle.len() >= 2 && TESTS_COMMAND.starts_with(&needle)) || needle == "tests" {
        out.push(NavRow {
            group: Group::Command,
            label: "Test explorer".to_string(),
            detail: "tests".to_string(),
            dest: None,
            adrift: false,
            action: Some(NavAction::OpenTests),
        });
    }

    // The discovery dialog, for `discover`.
    if needle.len() >= 2 && DISCOVER_COMMAND.starts_with(&needle) {
        out.push(NavRow {
            group: Group::Command,
            label: "Discover with an agent\u{2026}".to_string(),
            detail: "project configuration".to_string(),
            dest: None,
            adrift: false,
            action: Some(NavAction::Discover),
        });
    }

    // The browser of the work items, for `browse w` or `work items`.
    if needle.len() >= 3 && (ITEMS_COMMAND.starts_with(&needle) || ITEMS_WORD.starts_with(&needle)) {
        out.push(NavRow {
            group: Group::Command,
            label: "Browse work items\u{2026}".to_string(),
            detail: "project providers".to_string(),
            dest: None,
            adrift: false,
            action: Some(NavAction::BrowseItems),
        });
    }

    // The speculative browser row goes after the search row, before the other groups.
    out.extend(browser_row.take());

    keep(
        &mut out,
        recents.iter().map(|dest| NavRow {
            group: Group::Recent,
            label: dest.label(),
            detail: kind_of(&dest.view).to_string(),
            dest: Some(dest.clone()),
            adrift: false,
            action: None,
        }),
        &needle,
    );
    keep(
        &mut out,
        bookmarks.iter().map(|mark| NavRow {
            group: Group::Bookmark,
            label: mark.name.clone(),
            detail: mark.dest.label(),
            dest: Some(mark.dest.clone()),
            adrift: mark.adrift,
            action: None,
        }),
        &needle,
    );

    if needle.is_empty() {
        return out;
    }

    keep(
        &mut out,
        files.iter().map(|(name, path, is_dir)| NavRow {
            group: Group::File,
            label: name.clone(),
            detail: path.clone(),
            dest: Some(Destination::new(
                project,
                match is_dir {
                    true => View::Explorer { path: path.clone() },
                    // An unprefixed tab key *is* the path, which is what a plain file opens under.
                    false => View::Ide { key: path.clone() },
                },
            )),
            adrift: false,
            action: None,
        }),
        &needle,
    );
    keep(
        &mut out,
        tasks.iter().map(|(task, title)| NavRow {
            group: Group::Task,
            label: title.clone(),
            detail: String::new(),
            dest: Some(Destination::new(project, View::Tasks { task: *task })),
            adrift: false,
            action: None,
        }),
        &needle,
    );
    keep(
        &mut out,
        agents.iter().map(|(agent, title, identity)| NavRow {
            group: Group::Agent,
            label: title.clone(),
            detail: identity.clone(),
            dest: Some(Destination::new(project, View::Agents { agent: *agent })),
            adrift: false,
            action: None,
        }),
        &needle,
    );

    out
}

/// How many symbols a `#` query lists. The host sends at most 200, best first.
const SYMBOLS_MAX: usize = 50;

/// One project symbol: its kind sigil, name and container, and the place it is defined.
/// Whether a parsed repository is surely a repository and not search text. `user@host:path` is
/// also what a package spec (`lodash@npm:@scope/lodash`) or a workspace filter
/// (`ui@workspace:packages/ui`) looks like, so a scp-like URL collapses the list only when its
/// user is `git` or its path ends in `.git`. An https or `ssh://` URL names its transport.
fn unambiguous(query: &str, parsed: &kubiq_proto::repos::ParsedRepo) -> bool {
    let text = query.trim();
    if text.starts_with("https://") || text.starts_with("ssh://") {
        return true;
    }
    let user = text.split_once('@').map_or("", |(user, _)| user);
    user == "git" || parsed.clone_url.ends_with(".git")
}

fn symbol_row(project: ProjectId, symbol: &NavTarget) -> NavRow {
    let sigil = crate::state::references::sigil(symbol.kind);
    let label = match &symbol.container {
        Some(container) => format!("{sigil}  {}  ({container})", symbol.name),
        None => format!("{sigil}  {}", symbol.name),
    };
    NavRow {
        group: Group::Symbol,
        label,
        detail: format!("{}:{}", symbol.path, symbol.line),
        dest: Some(Destination {
            project,
            // An unprefixed tab key *is* the path, which is what a plain file opens under.
            view: View::Ide {
                key: symbol.path.clone(),
            },
            lens: None,
            workspace: None,
            locus: Some(Locus::Line { line: symbol.line }),
        }),
        adrift: false,
        action: None,
    }
}

/// Keep a group's first [`GROUP_MAX`] matches, and stop there.
fn keep(out: &mut Vec<NavRow>, rows: impl Iterator<Item = NavRow>, needle: &str) {
    out.extend(rows.filter(|row| matches(needle, row)).take(GROUP_MAX));
}

/// Whether a row answers the query: every character of it, in order, somewhere in the row's own
/// two strings. No scorer and no fuzzy library — a subsequence is what a person typing an
/// abbreviation means, and ranking six short lists is ceremony.
fn matches(needle: &str, row: &NavRow) -> bool {
    subsequence(needle, &format!("{} {}", row.label, row.detail))
}

/// The matcher itself, over one already-lowercased needle and any haystack.
///
/// Shared with the clone modal's repository filter so "does this answer what was typed?" has one
/// answer in the window rather than two that drift apart.
pub(crate) fn subsequence(needle: &str, hay: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    let hay = hay.to_lowercase();
    let mut have = hay.chars();
    needle.chars().all(|want| have.any(|seen| seen == want))
}

/// What a place is called as a kind, for the second half of a row that already reads as a name.
fn kind_of(view: &View) -> &'static str {
    match view {
        View::Control => "Dashboard",
        View::Kb => "Knowledge",
        View::Git => "Git",
        View::Db => "Databases",
        View::Storage => "Storage",
        View::Api => "API",
        View::Logs => "Logs",
        View::Ide { .. } => "File",
        View::Explorer { .. } => "Folder",
        View::Query { .. } => "Query",
        View::Terminal { .. } => "Terminal",
        View::Teams { .. } => "Teams",
        View::Agents { .. } => "Agents",
        View::Tasks { .. } => "Task",
        View::Chat { .. } => "Chat",
        View::Help { .. } => "Help",
    }
}

/// Put a place at the front of what a project has just visited.
///
/// Deduped on the **place** rather than on the whole destination: a locus is not part of where you
/// are, so equality would leave thirty-two copies of one file behind a single scroll.
pub fn remember(recents: &mut Vec<String>, dest: &Destination) {
    if !dest.persistable() {
        return;
    }
    recents.retain(|held| {
        !held
            .parse::<Destination>()
            .is_ok_and(|held| held.same_place(dest))
    });
    recents.insert(0, dest.to_string());
    recents.truncate(RECENTS_MAX);
}

/// Read a recents list, keeping what still parses — one lost row rather than a lost list, the same
/// bargain the stored bookmarks make.
pub fn kept_recents(recents: &[String]) -> Vec<Destination> {
    recents
        .iter()
        .filter_map(|text| text.parse().ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commands(query: &str) -> Vec<NavAction> {
        rows(
            query,
            ProjectId::generate(),
            &[],
            &[],
            &[],
            &[],
            &[],
            &[],
            &|_| None,
        )
        .into_iter()
        .filter(|r| r.group == Group::Command)
        .filter_map(|r| r.action)
        .collect()
    }

    #[test]
    fn the_analyze_command_answers_to_its_words() {
        for q in ["analyze", "Analyze a pl", "plan", "pl"] {
            assert_eq!(commands(q), [NavAction::AnalyzePlan], "{q}");
        }
        assert!(commands("planner").is_empty());
        assert!(commands("").is_empty());
        assert_eq!(commands("open"), [NavAction::OpenProject]);
    }
}
