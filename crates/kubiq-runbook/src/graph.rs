//! The step graph and the states derived from it (proposal §3.2). Nothing here is stored: a state is
//! a projection of the current text, the bindings and the evidence, recomputed on every read.
//!
//! - A step needs the steps `needs=` names, or the previous step when it names none.
//! - A step is **done** when its latest attempt exited 0, every check of that attempt passed, and the
//!   attempt is still fresh: the command it ran hashes the same as the current one, and every
//!   prerequisite's proof is the one it started on.
//! - A check is eligible once its step's command succeeded, and judges that attempt only.
//! - A skip or an override counts as done while the step's command is unchanged.

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};

use crate::evidence::{Attempt, DecisionKind, Evidence, Outcome, Proof};
use crate::lint::{Lints, resolved_needs};
use crate::model::{CellKind, Runbook};
use crate::params::{self, Bindings, Form};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StepState {
    /// A prerequisite is not done.
    Waiting,
    /// Every prerequisite is done.
    Ready,
    /// The step or one of its checks is running.
    Running,
    /// The step exited 0 and its checks are pending.
    Checking,
    Done,
    Failed,
    Skipped,
    Overridden,
    Cancelled,
    TimedOut,
    Interrupted,
    /// Earlier evidence no longer proves the current definition or prerequisites.
    Stale,
    /// A lint error touches it: it runs nothing until fixed.
    Invalid,
}

impl StepState {
    /// Whether a step that needs this one may proceed.
    pub fn satisfies(self) -> bool {
        matches!(
            self,
            StepState::Done | StepState::Skipped | StepState::Overridden
        )
    }

    pub fn label(self) -> &'static str {
        match self {
            StepState::Waiting => "waiting",
            StepState::Ready => "ready",
            StepState::Running => "running",
            StepState::Checking => "checking",
            StepState::Done => "done",
            StepState::Failed => "failed",
            StepState::Skipped => "skipped",
            StepState::Overridden => "overridden",
            StepState::Cancelled => "cancelled",
            StepState::TimedOut => "timed-out",
            StepState::Interrupted => "interrupted",
            StepState::Stale => "stale",
            StepState::Invalid => "invalid",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CheckState {
    /// Its step has not succeeded yet.
    Waiting,
    /// Eligible, not run (automatic) or not judged (manual).
    Pending,
    Running,
    Passed,
    Failed,
}

/// One cell's command as it would run now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Command {
    pub cell: String,
    pub shell: String,
    /// After substitution, secrets as `•••`.
    pub display: String,
    /// What an approval binds ([`params::command_hash`]); for a manual check, the checklist's hash.
    pub hash: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unbound: Vec<String>,
    /// Where it runs, when not here (`ssh:<alias>[@windows]`): part of what an approval binds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    /// The prelude cells that run first, in this process, in document order. `display` and `hash`
    /// already include their text ([`script`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prelude: Vec<String>,
    /// This cell is a prelude: it never runs on its own.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_prelude: bool,
}

/// A prelude that applies to no cell is a warning: its interpreter is not a known shell
/// (`code: prelude-shell`), or no cell below it of its family and on its target exists
/// (`code: unused-prelude`).
pub fn lint_preludes(book: &Runbook, commands: &BTreeMap<String, Command>, lints: &mut Lints) {
    for p in book.preludes() {
        let Some(cmd) = commands.get(&p.id) else {
            continue;
        };
        let (code, message) = if crate::shell::prelude_family(&cmd.shell).is_none() {
            (
                "prelude-shell",
                format!(
                    "#{}: a prelude of {} applies to no cell; only sh, bash, zsh, dash, ksh, PowerShell and cmd cells take a prelude",
                    p.id, cmd.shell
                ),
            )
        } else if !commands.values().any(|c| c.prelude.contains(&p.id)) {
            (
                "unused-prelude",
                format!(
                    "#{}: no cell below it of its interpreter family and connection runs this prelude",
                    p.id
                ),
            )
        } else {
            continue;
        };
        lints.lints.push(crate::lint::Lint {
            severity: crate::lint::Severity::Warning,
            code: code.into(),
            cell: Some(p.id.clone()),
            line: p.line,
            message,
        });
    }
}

/// A prelude that cannot run keeps every cell it runs in from running: add an error to each.
pub fn block_after_preludes(
    book: &Runbook,
    commands: &BTreeMap<String, Command>,
    lints: &mut Lints,
) {
    for cmd in commands.values() {
        let Some(bad) = cmd.prelude.iter().find(|p| lints.blocked.contains(*p)) else {
            continue;
        };
        if lints.blocked.insert(cmd.cell.clone()) {
            lints.lints.push(crate::lint::Lint {
                severity: crate::lint::Severity::Error,
                code: "prelude".into(),
                cell: Some(cmd.cell.clone()),
                line: book.cell(&cmd.cell).map(|c| c.line).unwrap_or(0),
                message: format!("#{}: its prelude #{bad} has an error", cmd.cell),
            });
        }
    }
}

/// The raw script `cmd` runs: the bodies of its preludes, then its own body, one newline between
/// each. Substitute it ([`params::subst`]) to get the display, hash or exec form.
pub fn script(book: &Runbook, cmd: &Command) -> String {
    let mut out = String::new();
    for id in &cmd.prelude {
        if let Some(prelude) = book.cell(id) {
            out.push_str(&prelude.body);
            if !out.ends_with('\n') {
                out.push('\n');
            }
        }
    }
    if let Some(cell) = book.cell(&cmd.cell) {
        out.push_str(&cell.body);
    }
    out
}

/// Every cell's current command, on this machine, assuming every interpreter it names exists.
pub fn commands(book: &Runbook, bindings: &Bindings) -> BTreeMap<String, Command> {
    commands_on(book, bindings, crate::shell::Os::current(), &|_| true)
}

/// Every cell's current command on a target of `os`, where `exists` says which interpreters are
/// installed ([`crate::shell::interpreter`]).
pub fn commands_on(
    book: &Runbook,
    bindings: &Bindings,
    os: crate::shell::Os,
    exists: &dyn Fn(&str) -> bool,
) -> BTreeMap<String, Command> {
    let target_of = |c: &crate::model::Cell| {
        crate::shell::Target::parse(c.target.as_deref().or(book.front.target.as_deref()))
    };
    // The runbook settings an approval binds. Empty for a runbook with no `env:` and no
    // `secrets:`, so its hashes stay as they were.
    let settings = {
        let mut secrets = book.front.secrets.clone();
        secrets.sort();
        let env: Vec<String> = book
            .front
            .env
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect();
        if env.is_empty() && secrets.is_empty() {
            String::new()
        } else {
            format!("|env:{}|secrets:{}", env.join(","), secrets.join(","))
        }
    };
    book.cells
        .iter()
        .map(|cell| {
            // A remote target's interpreter is chosen for its OS, and its existence is not this
            // host's to answer.
            let target = target_of(cell);
            let shell_of = |c: &crate::model::Cell| match &target {
                crate::shell::Target::Ssh { .. } | crate::shell::Target::Connection(_) => {
                    crate::shell::interpreter(&c.lang, c.shell.as_deref(), target.os(), &|p| {
                        p == "pwsh"
                    })
                }
                _ => crate::shell::interpreter(&c.lang, c.shell.as_deref(), os, exists),
            };
            let shell = shell_of(cell);
            let command = if cell.kind == CellKind::Manual {
                Command {
                    cell: cell.id.clone(),
                    shell,
                    display: cell.body.clone(),
                    hash: params::short_hash(cell.body.as_bytes()),
                    unbound: vec![],
                    target: None,
                    prelude: vec![],
                    is_prelude: false,
                }
            } else {
                // Every prelude above this cell, of its interpreter family and on its target,
                // judged on this cell's target. A cell of an unknown interpreter takes none.
                let family = crate::shell::prelude_family(&shell);
                let prelude: Vec<String> = match family {
                    Some(family) if !cell.prelude => book
                        .preludes()
                        .filter(|p| p.block < cell.block && target_of(p) == target)
                        .filter(|p| crate::shell::prelude_family(&shell_of(p)) == Some(family))
                        .map(|p| p.id.clone())
                        .collect(),
                    _ => vec![],
                };
                let mut command = Command {
                    cell: cell.id.clone(),
                    shell: shell.clone(),
                    display: String::new(),
                    hash: String::new(),
                    unbound: vec![],
                    target: None,
                    prelude,
                    is_prelude: cell.prelude,
                };
                let raw = script(book, &command);
                let (display, unbound) = params::subst(&raw, bindings, Form::Display);
                let target = match &target {
                    crate::shell::Target::Local => None,
                    _ => cell.target.clone().or_else(|| book.front.target.clone()),
                };
                let bound_to = match &target {
                    Some(t) => format!("{t}|{shell}{settings}"),
                    None => format!("{shell}{settings}"),
                };
                // The approval binds the whole script: an edit to a prelude moves this hash too.
                command.hash = params::command_hash(
                    &bound_to,
                    &crate::shell::normalise(&params::subst(&raw, bindings, Form::Hash).0),
                );
                command.display = display;
                command.unbound = unbound;
                command.target = target;
                command
            };
            (cell.id.clone(), command)
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CheckView {
    pub cell: String,
    pub manual: bool,
    pub state: CheckState,
}

/// One step as the viewer and the agent see it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StepView {
    pub cell: String,
    pub state: StepState,
    pub needs: Vec<String>,
    /// The needs that are not done, when it is waiting.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub waits_on: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checks: Vec<CheckView>,
    /// The latest attempt of the step itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest: Option<u64>,
    pub runs: u32,
    /// The proof a dependent records: `a<attempt>`, `s<skip>`, `o<override>`; empty when the step
    /// does not satisfy.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub proof: String,
}

/// The whole graph's states.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct States {
    pub steps: Vec<StepView>,
}

impl States {
    pub fn step(&self, id: &str) -> Option<&StepView> {
        self.steps.iter().find(|s| s.cell == id)
    }

    /// What can run now: ready steps, stale steps whose needs are done, and pending automatic
    /// checks of succeeded steps.
    pub fn ready(&self) -> Vec<String> {
        let mut out = Vec::new();
        for step in &self.steps {
            match step.state {
                StepState::Ready => out.push(step.cell.clone()),
                StepState::Stale if step.waits_on.is_empty() => out.push(step.cell.clone()),
                StepState::Checking => out.extend(
                    step.checks
                        .iter()
                        .filter(|c| !c.manual && c.state == CheckState::Pending)
                        .map(|c| c.cell.clone()),
                ),
                _ => {}
            }
        }
        out
    }

    /// The proofs of `cell`'s needs, as an attempt of it records them at start.
    pub fn proofs_for(&self, needs: &[String]) -> Vec<Proof> {
        needs
            .iter()
            .map(|n| Proof {
                cell: n.clone(),
                token: self.step(n).map(|s| s.proof.clone()).unwrap_or_default(),
            })
            .collect()
    }
}

fn outcome_state(outcome: &Outcome) -> StepState {
    match outcome {
        Outcome::Exit { code: 0 } => StepState::Done,
        Outcome::Exit { .. } | Outcome::Error { .. } => StepState::Failed,
        Outcome::Cancelled => StepState::Cancelled,
        Outcome::TimedOut => StepState::TimedOut,
        Outcome::Interrupted => StepState::Interrupted,
    }
}

/// Derive every step's state.
pub fn states(
    book: &Runbook,
    commands: &BTreeMap<String, Command>,
    evidence: &Evidence,
    lints: &Lints,
) -> States {
    let needs = resolved_needs(book);
    let attempts = evidence.attempts();
    let by_cell = |cell: &str| -> Vec<&Attempt> {
        attempts.iter().filter(|a| a.started.cell == cell).collect()
    };
    let hash = |cell: &str| commands.get(cell).map(|c| c.hash.as_str()).unwrap_or("");
    let mut done: HashMap<String, StepView> = HashMap::new();
    let mut order: Vec<String> = Vec::new();

    // Topological by repeated passes: document order, each step once its needs are computed (or
    // unknown, or blocked by a cycle).
    let steps: Vec<_> = book.steps().collect();
    let mut remaining: Vec<_> = steps.clone();
    while !remaining.is_empty() {
        let before = remaining.len();
        let mut next = Vec::new();
        for step in remaining {
            let own = needs.get(&step.id).cloned().unwrap_or_default();
            let computable = lints.blocked.contains(&step.id)
                || own
                    .iter()
                    .all(|n| done.contains_key(n) || book.cell(n).is_none_or(|c| !c.is_step()));
            if !computable {
                next.push(step);
                continue;
            }
            let view = step_view(&step.id, own, book, &by_cell, &hash, evidence, lints, &done);
            order.push(step.id.clone());
            done.insert(step.id.clone(), view);
        }
        if next.len() == before {
            // Only cycle members left, which lints already block.
            for step in next {
                let own = needs.get(&step.id).cloned().unwrap_or_default();
                done.insert(
                    step.id.clone(),
                    StepView {
                        cell: step.id.clone(),
                        state: StepState::Invalid,
                        needs: own,
                        waits_on: vec![],
                        checks: vec![],
                        latest: None,
                        runs: 0,
                        proof: String::new(),
                    },
                );
                order.push(step.id.clone());
            }
            break;
        }
        remaining = next;
    }
    let steps = steps.iter().filter_map(|s| done.remove(&s.id)).collect();
    States { steps }
}

#[allow(clippy::too_many_arguments)]
fn step_view<'a>(
    id: &str,
    needs: Vec<String>,
    book: &Runbook,
    by_cell: &dyn Fn(&str) -> Vec<&'a Attempt>,
    hash: &dyn Fn(&str) -> &'a str,
    evidence: &Evidence,
    lints: &Lints,
    done: &HashMap<String, StepView>,
) -> StepView {
    let current = hash(id).to_string();
    let own = by_cell(id);
    let runs = own.len() as u32;
    let latest = own.last().map(|a| a.id());
    let waits_on: Vec<String> = needs
        .iter()
        .filter(|n| !done.get(*n).is_some_and(|v| v.state.satisfies()))
        .cloned()
        .collect();
    let proofs: Vec<Proof> = needs
        .iter()
        .map(|n| Proof {
            cell: n.clone(),
            token: done.get(n).map(|v| v.proof.clone()).unwrap_or_default(),
        })
        .collect();
    let checks_of: Vec<_> = book.checks_of(id).collect();
    let mut view = StepView {
        cell: id.to_string(),
        state: StepState::Ready,
        needs: needs.clone(),
        waits_on: vec![],
        checks: checks_of
            .iter()
            .map(|c| CheckView {
                cell: c.id.clone(),
                manual: c.kind == CellKind::Manual,
                state: CheckState::Waiting,
            })
            .collect(),
        latest,
        runs,
        proof: String::new(),
    };
    if lints.blocked.contains(id) {
        view.state = StepState::Invalid;
        return view;
    }

    let decision = evidence
        .decisions(id)
        .into_iter()
        .filter(|d| d.kind != DecisionKind::AcceptReadonly)
        .rfind(|d| d.hash == current)
        .cloned();
    let check_running = checks_of
        .iter()
        .any(|c| by_cell(&c.id).iter().any(|a| a.finished.is_none()));
    if own.last().is_some_and(|a| a.finished.is_none()) || check_running {
        view.state = StepState::Running;
        if own.last().is_some_and(|a| a.finished.is_none()) {
            return view;
        }
    }
    // A fresh skip wins over everything recorded before it.
    if let Some(d) = &decision
        && d.kind == DecisionKind::Skip
        && latest.is_none_or(|a| d.id > a)
    {
        view.state = StepState::Skipped;
        view.proof = format!("s{}", d.id);
        return view;
    }
    let overridden = |after: Option<u64>| {
        decision
            .as_ref()
            .filter(|d| d.kind == DecisionKind::Override && after.is_none_or(|a| d.id > a))
    };

    let finished = own.iter().rev().find(|a| a.finished.is_some());
    let Some(attempt) = finished else {
        if let Some(d) = overridden(None) {
            view.state = StepState::Overridden;
            view.proof = format!("o{}", d.id);
        } else if !waits_on.is_empty() {
            view.state = StepState::Waiting;
            view.waits_on = waits_on;
        } else {
            view.state = StepState::Ready;
        }
        return view;
    };
    let fresh = attempt.started.hash == current && same_proofs(&attempt.started.prereqs, &proofs);
    let outcome = &attempt.finished.as_ref().expect("finished").outcome;
    let mut state = if !fresh {
        StepState::Stale
    } else {
        outcome_state(outcome)
    };
    if state == StepState::Done {
        // The checks judge this attempt only.
        let mut any_failed = false;
        let mut any_pending = false;
        for (check, cv) in checks_of.iter().zip(view.checks.iter_mut()) {
            let chash = hash(&check.id);
            cv.state = if check.kind == CellKind::Manual {
                match evidence
                    .verdicts(&check.id)
                    .into_iter()
                    .rfind(|v| v.of == Some(attempt.id()) && v.hash == chash)
                {
                    Some(v) if v.pass => CheckState::Passed,
                    Some(_) => CheckState::Failed,
                    None => CheckState::Pending,
                }
            } else {
                let mine: Vec<_> = by_cell(&check.id)
                    .into_iter()
                    .filter(|a| a.started.of == Some(attempt.id()) && a.started.hash == chash)
                    .collect();
                match mine.last() {
                    Some(a) if a.finished.is_none() => CheckState::Running,
                    Some(a) if a.passed() => CheckState::Passed,
                    Some(_) => CheckState::Failed,
                    None => CheckState::Pending,
                }
            };
            any_failed |= cv.state == CheckState::Failed;
            any_pending |= matches!(cv.state, CheckState::Pending | CheckState::Running);
        }
        state = if any_failed {
            StepState::Failed
        } else if any_pending {
            StepState::Checking
        } else {
            StepState::Done
        };
    }
    if state == StepState::Done {
        view.proof = format!("a{}", attempt.id());
    } else if let Some(d) = overridden(Some(attempt.id())) {
        state = StepState::Overridden;
        view.proof = format!("o{}", d.id);
    }
    if view.state == StepState::Running && state != StepState::Done {
        // A check is running: say so, but keep the checks' states.
        return view;
    }
    view.state = state;
    if state == StepState::Stale {
        view.waits_on = waits_on;
    }
    view
}

fn same_proofs(recorded: &[Proof], now: &[Proof]) -> bool {
    let mut a: Vec<_> = recorded.iter().map(|p| (&p.cell, &p.token)).collect();
    let mut b: Vec<_> = now.iter().map(|p| (&p.cell, &p.token)).collect();
    a.sort();
    b.sort();
    a == b
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::evidence::{Decision, Finished, LOCAL_USER, Record, Started, Verdict};
    use crate::lint::lint;

    /// A small in-memory runner over the pure functions: start and finish attempts the way the
    /// worker does, so the tests read as scenarios.
    struct Sim {
        text: String,
        ev: Evidence,
    }

    impl Sim {
        fn new(text: &str) -> Sim {
            Sim {
                text: text.into(),
                ev: Evidence::default(),
            }
        }
        fn book(&self) -> Runbook {
            Runbook::parse(&self.text)
        }
        fn states(&self) -> States {
            let book = self.book();
            let cmds = commands(&book, &Bindings::default());
            states(&book, &cmds, &self.ev, &lint(&book, None))
        }
        fn state(&self, id: &str) -> StepState {
            self.states().step(id).unwrap().state
        }
        fn start(&mut self, cell: &str) -> u64 {
            let book = self.book();
            let cmds = commands(&book, &Bindings::default());
            let st = self.states();
            let c = book.cell(cell).unwrap();
            let (of, prereqs) = match &c.check_of {
                Some(step) if !c.is_step() => (st.step(step).and_then(|s| s.latest), vec![]),
                _ => (None, st.proofs_for(&st.step(cell).unwrap().needs)),
            };
            let id = self.ev.next_id();
            self.ev.records.push(Record::Started(Started {
                attempt: id,
                cell: cell.into(),
                run: 1,
                prev: None,
                by: LOCAL_USER.into(),
                at: "t".into(),
                shell: "sh".into(),
                target: None,
                command: cmds[cell].display.clone(),
                hash: cmds[cell].hash.clone(),
                of,
                prereqs,
                forced: false,
                request: None,
                log: String::new(),
            }));
            id
        }
        fn finish(&mut self, id: u64, outcome: Outcome) {
            let passed = outcome == Outcome::Exit { code: 0 };
            self.ev.records.push(Record::Finished(Finished {
                attempt: id,
                at: "t".into(),
                outcome,
                passed,
                took_ms: 1,
                lines: 0,
                bytes: 0,
                truncated: false,
                excerpt: String::new(),
            }));
        }
        fn run(&mut self, cell: &str, code: i32) {
            let id = self.start(cell);
            self.finish(id, Outcome::Exit { code });
        }
        fn verdict(&mut self, cell: &str, pass: bool) {
            let book = self.book();
            let step = book.cell(cell).unwrap().check_of.clone().unwrap();
            let of = self.states().step(&step).unwrap().latest;
            let hash = commands(&book, &Bindings::default())[cell].hash.clone();
            let id = self.ev.next_id();
            self.ev.records.push(Record::Verdict(Verdict {
                id,
                cell: cell.into(),
                pass,
                note: String::new(),
                by: LOCAL_USER.into(),
                at: "t".into(),
                of,
                hash,
            }));
        }
        fn decide(&mut self, cell: &str, kind: DecisionKind) {
            let book = self.book();
            let hash = commands(&book, &Bindings::default())[cell].hash.clone();
            let id = self.ev.next_id();
            self.ev.records.push(Record::Decision(Decision {
                id,
                cell: cell.into(),
                kind,
                reason: "because".into(),
                by: LOCAL_USER.into(),
                at: "t".into(),
                hash,
            }));
        }
    }

    const LINEAR: &str = "```sh {#a}\ntrue\n```\n```sh {#b}\ntrue\n```\n";

    #[test]
    fn a_linear_runbook_waits_then_readies_then_is_done() {
        let mut s = Sim::new(LINEAR);
        assert_eq!(s.state("a"), StepState::Ready);
        assert_eq!(s.state("b"), StepState::Waiting);
        assert_eq!(s.states().step("b").unwrap().waits_on, ["a"]);
        let id = s.start("a");
        assert_eq!(s.state("a"), StepState::Running);
        s.finish(id, Outcome::Exit { code: 0 });
        assert_eq!(s.state("a"), StepState::Done);
        assert_eq!(s.states().ready(), ["b"]);
    }

    #[test]
    fn failure_cancel_timeout_and_interrupt_are_distinct_and_block() {
        for (outcome, want) in [
            (Outcome::Exit { code: 2 }, StepState::Failed),
            (Outcome::Cancelled, StepState::Cancelled),
            (Outcome::TimedOut, StepState::TimedOut),
            (Outcome::Interrupted, StepState::Interrupted),
        ] {
            let mut s = Sim::new(LINEAR);
            let id = s.start("a");
            s.finish(id, outcome);
            assert_eq!(s.state("a"), want);
            assert_eq!(s.state("b"), StepState::Waiting);
        }
    }

    /// The S1 done-when scenario: two parallel branches and a join, each step with a check; a
    /// failing check blocks the join; a fix step added before it lets it through.
    #[test]
    fn parallel_branches_join_and_a_failing_check_blocks_the_join() {
        let text = "\
```sh {#prep needs=}\ntrue\n```\n\
```sh {#prep-ok check-of=prep}\ntrue\n```\n\
```sh {#left needs=prep}\ntrue\n```\n\
```sh {#left-ok check-of=left}\ntrue\n```\n\
```sh {#right needs=prep}\ntrue\n```\n\
```check {#right-ok check-of=right manual}\n- [ ] looks right\n```\n\
```sh {#join needs=left,right}\ntrue\n```\n\
```sh {#join-ok check-of=join}\ntrue\n```\n";
        let mut s = Sim::new(text);
        assert_eq!(s.states().ready(), ["prep"]);
        s.run("prep", 0);
        assert_eq!(s.state("prep"), StepState::Checking);
        assert_eq!(s.state("left"), StepState::Waiting);
        assert_eq!(s.states().ready(), ["prep-ok"]);
        s.run("prep-ok", 0);
        assert_eq!(s.state("prep"), StepState::Done);
        // Two parallel paths.
        assert_eq!(s.states().ready(), ["left", "right"]);
        s.run("left", 0);
        s.run("right", 0);
        s.run("left-ok", 1);
        assert_eq!(s.state("left"), StepState::Failed);
        s.verdict("right-ok", true);
        assert_eq!(s.state("right"), StepState::Done);
        let join = s.states().step("join").unwrap().clone();
        assert_eq!(join.state, StepState::Waiting);
        assert_eq!(join.waits_on, ["left"]);

        // The agent adds a fix step before `left`, which now needs it: `left` is stale (its proofs
        // changed) and waits on the fix.
        s.text = text.replace(
            "```sh {#left needs=prep}",
            "```sh {#fix needs=prep}\necho fix\n```\n```sh {#left needs=fix}",
        );
        assert_eq!(s.state("fix"), StepState::Ready);
        assert_eq!(s.state("left"), StepState::Stale);
        s.run("fix", 0);
        assert_eq!(s.states().ready(), ["left"]);
        s.run("left", 0);
        s.run("left-ok", 0);
        assert_eq!(s.state("left"), StepState::Done);
        // `right` and its manual verdict are untouched by the fix.
        assert_eq!(s.state("right"), StepState::Done);
        assert_eq!(s.state("join"), StepState::Ready);
        s.run("join", 0);
        s.run("join-ok", 0);
        assert_eq!(s.state("join"), StepState::Done);
    }

    #[test]
    fn editing_or_rerunning_a_prerequisite_makes_dependents_and_verdicts_stale() {
        let text = "```sh {#a}\ntrue\n```\n```sh {#b}\ntrue\n```\n```check {#b-ok check-of=b manual}\n- [ ] ok\n```\n";
        let mut s = Sim::new(text);
        s.run("a", 0);
        s.run("b", 0);
        s.verdict("b-ok", true);
        assert_eq!(s.state("b"), StepState::Done);
        // Rerun the prerequisite: b's evidence no longer proves anything.
        s.run("a", 0);
        assert_eq!(s.state("b"), StepState::Stale);
        s.run("b", 0);
        // The old verdict judged the old attempt.
        assert_eq!(s.state("b"), StepState::Checking);
        s.verdict("b-ok", true);
        assert_eq!(s.state("b"), StepState::Done);
        // Edit the prerequisite's text: a is stale, and b with it.
        s.text = s
            .text
            .replace("```sh {#a}\ntrue", "```sh {#a}\ntrue # edited");
        assert_eq!(s.state("a"), StepState::Stale);
        assert_eq!(s.state("b"), StepState::Stale);
        // Editing the checklist retires its verdict.
        let mut s2 = Sim::new(text);
        s2.run("a", 0);
        s2.run("b", 0);
        s2.verdict("b-ok", true);
        s2.text = s2.text.replace("- [ ] ok", "- [ ] ok, for two minutes");
        assert_eq!(s2.state("b"), StepState::Checking);
    }

    #[test]
    fn override_and_skip_satisfy_and_an_edit_retires_them() {
        let mut s = Sim::new(LINEAR);
        s.run("a", 1);
        assert_eq!(s.state("a"), StepState::Failed);
        s.decide("a", DecisionKind::Override);
        assert_eq!(s.state("a"), StepState::Overridden);
        assert_eq!(s.state("b"), StepState::Ready);
        // A retry after the override is judged on its own.
        s.run("a", 1);
        assert_eq!(s.state("a"), StepState::Failed);

        let mut s = Sim::new(LINEAR);
        s.decide("a", DecisionKind::Skip);
        assert_eq!(s.state("a"), StepState::Skipped);
        assert_eq!(s.state("b"), StepState::Ready);
        s.text = s.text.replacen("true", "false", 1);
        assert_eq!(s.state("a"), StepState::Ready);
    }

    #[test]
    fn a_lint_error_makes_a_step_invalid_and_its_dependents_wait() {
        let s = Sim::new("```sh {#a timeout=soon}\ntrue\n```\n```sh {#b}\ntrue\n```\n");
        assert_eq!(s.state("a"), StepState::Invalid);
        assert_eq!(s.state("b"), StepState::Waiting);
    }

    const PRELUDED: &str = "```sh {#setup prelude}\nset -e\nalias ll='ls -l'\n```\n```pwsh {#ps prelude}\n$ErrorActionPreference = 'Stop'\n```\n```sh {#a}\nll {{dir}}\n```\n```bash {#b}\ntrue\n```\n```pwsh {#c}\nGet-Date\n```\n";

    #[test]
    fn a_prelude_is_no_step_and_runs_first_in_cells_of_its_family() {
        let mut s = Sim::new(PRELUDED);
        let book = s.book();
        assert_eq!(
            book.preludes().map(|c| c.id.as_str()).collect::<Vec<_>>(),
            ["setup", "ps"]
        );
        let st = s.states();
        assert!(st.step("setup").is_none() && st.step("ps").is_none());
        // `a` needs no prelude: the previous step of `b` is `a`, not a prelude.
        assert_eq!(st.ready(), ["a"]);
        let cmds = commands(&book, &Bindings::default());
        assert_eq!(cmds["a"].prelude, ["setup"]);
        assert_eq!(cmds["b"].prelude, ["setup"]);
        assert_eq!(cmds["c"].prelude, ["ps"]);
        assert!(cmds["setup"].is_prelude && cmds["setup"].prelude.is_empty());
        assert_eq!(
            script(&book, &cmds["a"]),
            "set -e\nalias ll='ls -l'\nll {{dir}}\n"
        );
        assert!(cmds["c"].display.starts_with("$ErrorActionPreference"));
        // Editing a prelude moves the hash of every cell of its family, and only those.
        s.run("a", 0);
        assert_eq!(s.state("a"), StepState::Done);
        s.text = s.text.replace("set -e", "set -eu");
        let edited = commands(&s.book(), &Bindings::default());
        assert_ne!(edited["a"].hash, cmds["a"].hash);
        assert_ne!(edited["b"].hash, cmds["b"].hash);
        assert_eq!(edited["c"].hash, cmds["c"].hash);
        assert_eq!(s.state("a"), StepState::Stale);
    }

    #[test]
    fn a_cell_with_no_prelude_keeps_its_hash_and_a_bad_prelude_blocks_its_cells() {
        let plain = "```sh {#a}\ntrue\n```\n";
        let with = format!("```pwsh {{#ps prelude}}\nx\n```\n{plain}");
        let one = commands(&Runbook::parse(plain), &Bindings::default());
        let two = commands(&Runbook::parse(&with), &Bindings::default());
        assert_eq!(one["a"].hash, two["a"].hash);

        let book =
            Runbook::parse("```sh {#p prelude timeout=soon}\nx\n```\n```sh {#a}\ntrue\n```\n");
        let cmds = commands(&book, &Bindings::default());
        let mut lints = lint(&book, None);
        block_after_preludes(&book, &cmds, &mut lints);
        assert!(lints.blocked.contains("a"));
        assert!(lints.lints.iter().any(|l| l.code == "prelude"));
    }

    #[test]
    fn a_mid_prelude_applies_only_below_and_only_on_its_connection() {
        let text = "---\nconnections: [db]\n---\n```sh {#top prelude}\nset -e\n```\n```sh {#a}\ntrue\n```\n```sh {#mid prelude}\ncd /srv\n```\n```sh {#remote prelude target=db}\ncd /var\n```\n```sh {#b}\ntrue\n```\n```sh {#c target=db}\ntrue\n```\n```sh {#d target=local}\ntrue\n```\n";
        let book = Runbook::parse(text);
        let cmds = commands(&book, &Bindings::default());
        assert_eq!(
            cmds["a"].prelude,
            ["top"],
            "a prelude below a cell is not in it"
        );
        assert_eq!(cmds["b"].prelude, ["top", "mid"]);
        assert_eq!(
            cmds["c"].prelude,
            ["remote"],
            "only the preludes of its connection"
        );
        assert_eq!(cmds["d"].prelude, ["top", "mid"]);
        assert_eq!(cmds["c"].target.as_deref(), Some("db"));
        assert_eq!(cmds["d"].target, None);
        let mut lints = lint(&book, None);
        lint_preludes(&book, &cmds, &mut lints);
        assert!(lints.lints.is_empty(), "{:?}", lints.lints);

        // A prelude with no cell below it on its connection is unused.
        let book = Runbook::parse("```sh {#a}\ntrue\n```\n```sh {#late prelude}\nset -e\n```\n");
        let cmds = commands(&book, &Bindings::default());
        let mut lints = Lints::default();
        lint_preludes(&book, &cmds, &mut lints);
        assert_eq!(lints.lints[0].code, "unused-prelude");
    }

    #[test]
    fn connections_keep_every_hash_and_env_or_secrets_move_them() {
        let body = "```sh {#setup prelude}\nset -e\n```\n```sh {#a}\ntrue\n```\n";
        let hash = |text: &str| {
            commands(&Runbook::parse(text), &Bindings::default())["a"]
                .hash
                .clone()
        };
        let plain = hash(body);
        assert_eq!(plain, hash(&format!("---\nrunbook: x\n---\n{body}")));
        assert_eq!(plain, hash(&format!("---\nconnections: [db]\n---\n{body}")));
        let env = hash(&format!("---\nenv: {{ A: \"1\" }}\n---\n{body}"));
        let secret = hash(&format!("---\nsecrets: [PW]\n---\n{body}"));
        assert_ne!(plain, env);
        assert_ne!(plain, secret);
        assert_ne!(env, secret);
        assert_ne!(env, hash(&format!("---\nenv: {{ A: \"2\" }}\n---\n{body}")));
        // The order of `secrets:` is not part of the hash.
        assert_eq!(
            hash(&format!("---\nsecrets: [A, B]\n---\n{body}")),
            hash(&format!("---\nsecrets: [B, A]\n---\n{body}"))
        );
    }

    #[test]
    fn only_known_shells_share_a_prelude() {
        let text = "```sh {#setup prelude}\nset -e\n```\n```sh {#py prelude shell=python3}\nimport os\n```\n```cmd {#c prelude}\n@echo off\n```\n```sh {#a}\ntrue\n```\n```sh {#b shell=python3}\nprint(1)\n```\n```sh {#f shell=fish}\necho\n```\n```zsh {#z}\ntrue\n```\n";
        let book = Runbook::parse(text);
        let cmds = commands(&book, &Bindings::default());
        assert_eq!(
            cmds["a"].prelude,
            ["setup"],
            "no python prelude in a sh cell"
        );
        assert!(
            cmds["b"].prelude.is_empty(),
            "no sh prelude in a python cell"
        );
        assert!(cmds["f"].prelude.is_empty());
        assert_eq!(cmds["z"].prelude, ["setup"], "zsh is posix");
        let mut lints = Lints::default();
        lint_preludes(&book, &cmds, &mut lints);
        let codes: Vec<_> = lints
            .lints
            .iter()
            .map(|l| (l.cell.clone().unwrap(), l.code.as_str()))
            .collect();
        assert_eq!(
            codes,
            [
                ("py".to_string(), "prelude-shell"),
                ("c".to_string(), "unused-prelude")
            ]
        );
        assert!(lints.blocked.is_empty(), "warnings block nothing");
    }
}
