//! A project's tests, as the window holds them: the configuration view, each suite's tree with its
//! last results, the runs every window is told of, and the explorer's own view state.
//!
//! **The host owns all of it.** The window keeps the last answer and asks again. It never starts a
//! process and never reads a report (`kubiq_proto::tests`). The pure functions here flatten the
//! tree for the explorer and fold a node's status out of its children.

use std::collections::{BTreeMap, HashMap, HashSet};

use kubiq_proto::ids::TestRunId;
use kubiq_proto::tests::{
    ConfigView, Counts, ItemKind, Location, RunInfo, RunState, Selector, Status, TestItem,
    TestOrigin, TestResult,
};

/// How many output lines of the last run the window keeps.
pub const OUTPUT_MAX: usize = 2000;

/// How many ended runs the window keeps.
pub const RECENT_MAX: usize = 8;

/// One node of the explorer: a suite name and a test id. The suite's own root has an empty id.
pub type NodeKey = (String, String);

/// One suite's tree, as the last [`kubiq_proto::tests::TestsEvent::Tree`] gave it.
#[derive(Debug, Default, Clone)]
pub struct SuiteTree {
    pub items: Vec<TestItem>,
    /// The last status of each test id that has one.
    pub status: BTreeMap<String, Status>,
    pub stale: Option<String>,
}

/// What the window knows of one project's tests.
#[derive(Debug, Default)]
pub struct ProjectTests {
    pub config: Option<ConfigView>,
    pub trees: BTreeMap<String, SuiteTree>,
    /// The active runs and the last ended ones, oldest first.
    pub runs: Vec<RunInfo>,
    /// The results with a detail, by node.
    pub results: HashMap<NodeKey, TestResult>,
    /// The tests that reported in a running run, so the rest of its selection reads as running.
    pub seen: HashSet<NodeKey>,
    /// The output lines of the last run.
    pub output: Vec<String>,
    /// The last refusal, to show at the top of the explorer.
    pub notice: Option<String>,
    /// The nodes the person closed.
    pub folded: HashSet<NodeKey>,
    /// The nodes ticked for a selection run.
    pub checked: HashSet<NodeKey>,
    /// The node the results panel shows.
    pub selected: Option<NodeKey>,
}

/// The explorer's state, per project.
#[derive(Debug, Default)]
pub struct TestsState {
    pub projects: HashMap<kubiq_proto::ids::ProjectId, ProjectTests>,
    /// The projects the window asked for their tests, so a panel draw asks only once.
    pub asked: std::cell::RefCell<HashSet<kubiq_proto::ids::ProjectId>>,
    /// Show only the failed tests and what leads to them.
    pub only_failed: bool,
}

/// A node's status as the explorer draws it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Mark {
    Unknown,
    Skipped,
    Passed,
    Running,
    Failed,
    Errored,
}

impl Mark {
    pub fn of(status: Status) -> Mark {
        match status {
            Status::Passed => Mark::Passed,
            Status::Failed => Mark::Failed,
            Status::Skipped => Mark::Skipped,
            Status::Errored => Mark::Errored,
        }
    }

    /// Whether the node failed or errored.
    pub fn failed(self) -> bool {
        matches!(self, Mark::Failed | Mark::Errored)
    }

    /// The word for a reader.
    pub fn label(self) -> &'static str {
        match self {
            Mark::Unknown => "Not run",
            Mark::Skipped => "Skipped",
            Mark::Passed => "Passed",
            Mark::Running => "Running",
            Mark::Failed => "Failed",
            Mark::Errored => "Errored",
        }
    }
}

/// One visible row of the explorer.
#[derive(Debug, Clone)]
pub struct Row {
    pub key: NodeKey,
    pub label: String,
    pub kind: ItemKind,
    pub depth: usize,
    pub has_children: bool,
    pub open: bool,
    pub mark: Mark,
    pub location: Option<Location>,
}

impl ProjectTests {
    /// The suite names: the configuration's order, then any tree the configuration does not name.
    pub fn suites(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .config
            .as_ref()
            .and_then(|view| view.config.as_ref())
            .map(|config| config.suites.iter().map(|s| s.name.clone()).collect())
            .unwrap_or_default();
        for name in self.trees.keys() {
            if !out.contains(name) {
                out.push(name.clone());
            }
        }
        out
    }

    /// The runs that are queued or running.
    pub fn active(&self) -> impl Iterator<Item = &RunInfo> {
        self.runs
            .iter()
            .filter(|run| matches!(run.state, RunState::Queued | RunState::Running))
    }

    /// The active run an agent started, if any: the explorer names it.
    pub fn agent_run(&self) -> Option<(&RunInfo, &str)> {
        self.active().find_map(|run| match &run.origin {
            TestOrigin::Agent { name, .. } => Some((run, name.as_str())),
            TestOrigin::User => None,
        })
    }

    /// Whether a test reads as running: its suite has a running run whose selection takes it, and
    /// the test has not reported in that run.
    fn running(&self, suite: &str, id: &str, ancestors: &[&str]) -> bool {
        if self.seen.contains(&(suite.to_string(), id.to_string())) {
            return false;
        }
        self.active().any(|run| {
            run.suite == suite
                && run.state == RunState::Running
                && match &run.selector {
                    Selector::All => true,
                    Selector::Ids(ids) => ids
                        .iter()
                        .any(|sel| sel == id || ancestors.contains(&sel.as_str())),
                }
        })
    }

    /// A run started: it replaces an older record of the same id, and its suite's tests read as
    /// running until each reports.
    pub fn run_started(&mut self, info: RunInfo) {
        if info.state == RunState::Running || info.state == RunState::Queued {
            self.seen.retain(|(suite, _)| *suite != info.suite);
            self.output.clear();
        }
        self.upsert(info);
    }

    /// A batch of a running run's output and results.
    pub fn run_events(&mut self, run: TestRunId, output: Vec<String>, results: Vec<TestResult>) {
        let suite = self
            .runs
            .iter()
            .find(|r| r.run == run)
            .map(|r| r.suite.clone());
        self.output.extend(output);
        if self.output.len() > OUTPUT_MAX {
            let cut = self.output.len() - OUTPUT_MAX;
            self.output.drain(..cut);
        }
        if let Some(suite) = suite {
            self.apply_results(&suite, results);
        }
    }

    /// One run's results, or the end of one.
    pub fn apply_results(&mut self, suite: &str, results: Vec<TestResult>) {
        let tree = self.trees.entry(suite.to_string()).or_default();
        for result in results {
            let key = (suite.to_string(), result.id.clone());
            tree.status.insert(result.id.clone(), result.status);
            self.seen.insert(key.clone());
            self.results.insert(key, result);
        }
    }

    /// Record a run's latest state.
    pub fn upsert(&mut self, info: RunInfo) {
        match self.runs.iter_mut().find(|r| r.run == info.run) {
            Some(slot) => *slot = info,
            None => self.runs.push(info),
        }
        // Keep the active runs and the last few ended ones.
        let ended = self
            .runs
            .iter()
            .filter(|r| !matches!(r.state, RunState::Queued | RunState::Running))
            .count();
        let mut drop = ended.saturating_sub(RECENT_MAX);
        self.runs.retain(|r| {
            if drop > 0 && !matches!(r.state, RunState::Queued | RunState::Running) {
                drop -= 1;
                return false;
            }
            true
        });
    }

    /// The counts of the last run of every suite, summed: what the status bar shows.
    pub fn counts(&self) -> Counts {
        let mut total = Counts::default();
        for tree in self.trees.values() {
            for status in tree.status.values() {
                match status {
                    Status::Passed => total.passed += 1,
                    Status::Failed => total.failed += 1,
                    Status::Skipped => total.skipped += 1,
                    Status::Errored => total.errored += 1,
                }
            }
        }
        total
    }

    /// The ticked nodes, as one selector per suite.
    pub fn checked_selection(&self) -> BTreeMap<String, Selector> {
        let mut out: BTreeMap<String, Selector> = BTreeMap::new();
        for (suite, id) in &self.checked {
            if id.is_empty() {
                out.insert(suite.clone(), Selector::All);
                continue;
            }
            match out
                .entry(suite.clone())
                .or_insert_with(|| Selector::Ids(Vec::new()))
            {
                Selector::All => {}
                Selector::Ids(ids) => ids.push(id.clone()),
            }
        }
        out
    }

    /// The failed tests' ids, by suite, for the status bar and "rerun failed".
    pub fn any_failed(&self) -> bool {
        self.trees
            .values()
            .any(|tree| tree.status.values().any(|s| Mark::of(*s).failed()))
    }

    /// The explorer's rows: suite, then the tree under it, filtered by `needle` (lowercase) and by
    /// `only_failed`. A filter keeps a node that matches, everything under it, and the nodes that
    /// lead to it, and opens what it keeps.
    pub fn rows(&self, needle: &str, only_failed: bool) -> Vec<Row> {
        let mut out = Vec::new();
        let filtering = !needle.is_empty() || only_failed;
        for suite in self.suites() {
            let empty = SuiteTree::default();
            let tree = self.trees.get(&suite).unwrap_or(&empty);
            let walk = Walk::new(self, &suite, tree);
            let roots = walk.children_of(None);
            let suite_match = needle.is_empty() || suite.to_lowercase().contains(needle);
            let mut below = Vec::new();
            let mut marks = Vec::new();
            for &root in &roots {
                marks.push(walk.mark(root, &mut Vec::new()));
            }
            let key = (suite.clone(), String::new());
            let open = filtering || !self.folded.contains(&key);
            let mut kept_any = false;
            for &root in &roots {
                let at = Place {
                    depth: 1,
                    inherited: suite_match,
                    parent_open: open,
                };
                if walk.emit(root, at, needle, only_failed, &mut Vec::new(), &mut below) {
                    kept_any = true;
                }
            }
            let mark = marks.into_iter().max().unwrap_or(Mark::Unknown);
            let suite_kept = kept_any || (suite_match && (!only_failed || mark.failed()));
            if filtering && !suite_kept {
                continue;
            }
            out.push(Row {
                key,
                label: suite.clone(),
                kind: ItemKind::Suite,
                depth: 0,
                has_children: !roots.is_empty(),
                open,
                mark,
                location: None,
            });
            if open {
                out.extend(below);
            }
        }
        out
    }
}

/// Where a node sits in a walk: its depth, whether an ancestor matched the filter, and whether
/// its parent is open.
#[derive(Clone, Copy)]
struct Place {
    depth: usize,
    inherited: bool,
    parent_open: bool,
}

/// One suite's tree, indexed for a walk.
struct Walk<'a> {
    owner: &'a ProjectTests,
    suite: &'a str,
    tree: &'a SuiteTree,
    children: HashMap<Option<&'a str>, Vec<usize>>,
}

impl<'a> Walk<'a> {
    fn new(owner: &'a ProjectTests, suite: &'a str, tree: &'a SuiteTree) -> Self {
        let ids: HashSet<&str> = tree.items.iter().map(|i| i.id.as_str()).collect();
        let mut children: HashMap<Option<&str>, Vec<usize>> = HashMap::new();
        for (ix, item) in tree.items.iter().enumerate() {
            // A parent the tree does not hold puts the item at the root.
            let parent = item.parent.as_deref().filter(|p| ids.contains(p));
            children.entry(parent).or_default().push(ix);
        }
        Walk {
            owner,
            suite,
            tree,
            children,
        }
    }

    fn children_of(&self, parent: Option<&str>) -> Vec<usize> {
        self.children.get(&parent).cloned().unwrap_or_default()
    }

    /// A node's mark: its own result, else the worst of its children's.
    fn mark(&self, ix: usize, ancestors: &mut Vec<&'a str>) -> Mark {
        let item = &self.tree.items[ix];
        let kids = self.children_of(Some(&item.id));
        if kids.is_empty() {
            if self.owner.running(self.suite, &item.id, ancestors) {
                return Mark::Running;
            }
            return self
                .tree
                .status
                .get(&item.id)
                .map_or(Mark::Unknown, |s| Mark::of(*s));
        }
        ancestors.push(&item.id);
        let mark = kids
            .iter()
            .map(|&k| self.mark(k, ancestors))
            .max()
            .unwrap_or(Mark::Unknown);
        ancestors.pop();
        // A parent with a result of its own (a parameterised test) keeps the worse of the two.
        let own = self.tree.status.get(&item.id).map(|s| Mark::of(*s));
        own.map_or(mark, |own| own.max(mark))
    }

    /// Push the rows of one node and what is under it. Answers whether the node was kept.
    fn emit(
        &self,
        ix: usize,
        at: Place,
        needle: &str,
        only_failed: bool,
        ancestors: &mut Vec<&'a str>,
        out: &mut Vec<Row>,
    ) -> bool {
        let Place {
            depth,
            inherited,
            parent_open,
        } = at;
        let item = &self.tree.items[ix];
        let matched = inherited
            || needle.is_empty()
            || item.label.to_lowercase().contains(needle)
            || item.id.to_lowercase().contains(needle);
        let kids = self.children_of(Some(&item.id));
        let key = (self.suite.to_string(), item.id.clone());
        let filtering = !needle.is_empty() || only_failed;
        let open = filtering || !self.owner.folded.contains(&key);
        let mark = self.mark(ix, ancestors);
        let mut below = Vec::new();
        let mut kept_child = false;
        ancestors.push(&item.id);
        for &kid in &kids {
            let at = Place {
                depth: depth + 1,
                inherited: matched,
                parent_open: open,
            };
            if self.emit(kid, at, needle, only_failed, ancestors, &mut below) {
                kept_child = true;
            }
        }
        ancestors.pop();
        let kept = kept_child || (matched && (!only_failed || mark.failed()));
        if !kept {
            return false;
        }
        if parent_open {
            out.push(Row {
                key,
                label: item.label.clone(),
                kind: item.kind,
                depth,
                has_children: !kids.is_empty(),
                open,
                mark,
                location: item.location.clone(),
            });
            if open {
                out.extend(below);
            }
        }
        true
    }
}

#[cfg(test)]
#[allow(clippy::module_inception)] // The file is `tests.rs`; the inner module keeps the test paths stable.
mod tests {
    use super::*;

    fn item(id: &str, parent: Option<&str>, kind: ItemKind) -> TestItem {
        TestItem {
            id: id.to_string(),
            label: id.to_string(),
            kind,
            parent: parent.map(str::to_string),
            location: None,
        }
    }

    fn fixture() -> ProjectTests {
        let mut p = ProjectTests::default();
        let mut tree = SuiteTree {
            items: vec![
                item("a.rs", None, ItemKind::File),
                item("a.rs::one", Some("a.rs"), ItemKind::Test),
                item("a.rs::two", Some("a.rs"), ItemKind::Test),
            ],
            ..SuiteTree::default()
        };
        tree.status.insert("a.rs::one".into(), Status::Passed);
        tree.status.insert("a.rs::two".into(), Status::Failed);
        p.trees.insert("unit".into(), tree);
        p
    }

    #[test]
    fn a_parent_takes_the_worst_mark_of_its_children() {
        let rows = fixture().rows("", false);
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0].mark, Mark::Failed);
        assert_eq!(rows[1].mark, Mark::Failed);
        assert_eq!(rows[2].mark, Mark::Passed);
    }

    #[test]
    fn only_failed_keeps_the_path_to_a_failure() {
        let rows = fixture().rows("", true);
        let labels: Vec<_> = rows.iter().map(|r| r.label.as_str()).collect();
        assert_eq!(labels, ["unit", "a.rs", "a.rs::two"]);
    }

    #[test]
    fn a_filter_on_a_file_keeps_its_tests() {
        let rows = fixture().rows("a.rs", false);
        assert_eq!(rows.len(), 4);
        let rows = fixture().rows("one", false);
        let labels: Vec<_> = rows.iter().map(|r| r.label.as_str()).collect();
        assert_eq!(labels, ["unit", "a.rs", "a.rs::one"]);
    }
}
