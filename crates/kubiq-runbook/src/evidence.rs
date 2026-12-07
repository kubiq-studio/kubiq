//! The evidence: an append-only list of records, one JSON object per line on disk. Every state a
//! step shows is derived from these and the current text ([`crate::graph`]); none is stored.
//!
//! An attempt is two records, [`Started`] and [`Finished`], so a host that dies mid-run leaves a
//! start with no finish, which the next open closes as [`Outcome::Interrupted`]. A retry is a new
//! attempt naming the one before it (`prev`); a run never rewrites a record. Two requests of a
//! person rewrite the whole file: deleting runs ([`Evidence::remove_runs`]) and renaming a cell
//! ([`Evidence::rename_cell`]).

use serde::{Deserialize, Serialize};

/// Who did something. `local-user` unless an authenticated identity is known; an agent never
/// appears as the actor of a run or a verdict.
pub const LOCAL_USER: &str = "local-user";

/// What a prerequisite was when an attempt started: the cell and its proof token
/// ([`crate::graph::Proof`]). A different token later makes the attempt stale.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Proof {
    pub cell: String,
    pub token: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Started {
    /// The attempt id, unique within the document's evidence.
    pub attempt: u64,
    pub cell: String,
    /// The run number of this cell: 1 for its first attempt.
    pub run: u32,
    /// The attempt this one retries, when there was one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prev: Option<u64>,
    pub by: String,
    pub at: String,
    pub shell: String,
    /// Where it ran, when not on the host (`ssh:<alias>`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    /// The command after substitution, secrets as `•••`.
    pub command: String,
    pub hash: String,
    /// For a check: the step attempt it checks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub of: Option<u64>,
    /// The prerequisites' proofs at start.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prereqs: Vec<Proof>,
    /// Started on a waiting step after the human confirmed skipping its prerequisites.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub forced: bool,
    /// The pending request this run answered, when it answered one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<u64>,
    /// The log, relative to the document's evidence directory.
    pub log: String,
}

/// How an attempt ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Outcome {
    Exit {
        code: i32,
    },
    /// Stopped by the human.
    Cancelled,
    TimedOut,
    /// The host went away while it ran.
    Interrupted,
    /// It never ran, or capture failed: the reason.
    Error {
        reason: String,
    },
}

impl Outcome {
    pub fn label(&self) -> String {
        match self {
            Outcome::Exit { code } => format!("exit {code}"),
            Outcome::Cancelled => "cancelled".into(),
            Outcome::TimedOut => "timed out".into(),
            Outcome::Interrupted => "interrupted".into(),
            Outcome::Error { reason } => format!("error: {reason}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Finished {
    pub attempt: u64,
    pub at: String,
    pub outcome: Outcome,
    /// Exit 0 for a step; for a check exit 0, or its `expect=` matched.
    pub passed: bool,
    pub took_ms: u64,
    /// What the command printed, whether or not all of it was kept.
    pub lines: u64,
    pub bytes: u64,
    /// The log stopped at its cap.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
    /// The bounded head-and-tail excerpt ([`crate::excerpt`]), already redacted.
    #[serde(default)]
    pub excerpt: String,
}

/// A human's verdict on a manual check.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Verdict {
    pub id: u64,
    pub cell: String,
    pub pass: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    pub by: String,
    pub at: String,
    /// The step attempt it judged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub of: Option<u64>,
    /// The checklist's hash when judged.
    pub hash: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DecisionKind {
    /// Do not run this step; its dependents proceed.
    Skip,
    /// It failed; count it done anyway.
    Override,
    /// A human accepted this cell's `readonly` mark, so `gate: readonly-auto` may run it when an
    /// agent asks. Bound to the command hash: an edit needs a new acceptance.
    AcceptReadonly,
}

/// A human's skip or override, with why.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Decision {
    pub id: u64,
    pub cell: String,
    pub kind: DecisionKind,
    pub reason: String,
    pub by: String,
    pub at: String,
    /// The step's command hash when decided: an edit retires the decision.
    pub hash: String,
}

/// One line of the evidence file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "record", rename_all = "kebab-case")]
pub enum Record {
    Started(Started),
    Finished(Finished),
    Verdict(Verdict),
    Decision(Decision),
}

impl Record {
    /// The id this record introduces (an attempt's on its start).
    pub fn id(&self) -> Option<u64> {
        match self {
            Record::Started(s) => Some(s.attempt),
            Record::Finished(_) => None,
            Record::Verdict(v) => Some(v.id),
            Record::Decision(d) => Some(d.id),
        }
    }
}

/// One attempt, folded from its two records.
#[derive(Debug, Clone, PartialEq)]
pub struct Attempt {
    pub started: Started,
    pub finished: Option<Finished>,
}

impl Attempt {
    pub fn id(&self) -> u64 {
        self.started.attempt
    }
    pub fn passed(&self) -> bool {
        self.finished.as_ref().is_some_and(|f| f.passed)
    }
}

/// Every record of one document, in order.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Evidence {
    pub records: Vec<Record>,
}

impl Evidence {
    /// Read JSON lines. A line that does not parse is skipped and counted.
    pub fn from_jsonl(text: &str) -> (Evidence, usize) {
        let mut records = Vec::new();
        let mut bad = 0;
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            match serde_json::from_str(line) {
                Ok(r) => records.push(r),
                Err(_) => bad += 1,
            }
        }
        (Evidence { records }, bad)
    }

    pub fn line(record: &Record) -> String {
        let mut s = serde_json::to_string(record).unwrap_or_default();
        s.push('\n');
        s
    }

    /// The next free id.
    pub fn next_id(&self) -> u64 {
        self.records
            .iter()
            .filter_map(Record::id)
            .max()
            .unwrap_or(0)
            + 1
    }

    pub fn attempts(&self) -> Vec<Attempt> {
        let mut out: Vec<Attempt> = Vec::new();
        for r in &self.records {
            match r {
                Record::Started(s) => out.push(Attempt {
                    started: s.clone(),
                    finished: None,
                }),
                Record::Finished(f) => {
                    if let Some(a) = out.iter_mut().find(|a| a.id() == f.attempt) {
                        a.finished = Some(f.clone());
                    }
                }
                _ => {}
            }
        }
        out
    }

    pub fn attempt(&self, id: u64) -> Option<Attempt> {
        self.attempts().into_iter().find(|a| a.id() == id)
    }

    /// The attempts of one cell, oldest first.
    pub fn of_cell(&self, cell: &str) -> Vec<Attempt> {
        self.attempts()
            .into_iter()
            .filter(|a| a.started.cell == cell)
            .collect()
    }

    /// Attempts started and not finished.
    pub fn unfinished(&self) -> Vec<Started> {
        self.attempts()
            .into_iter()
            .filter(|a| a.finished.is_none())
            .map(|a| a.started)
            .collect()
    }

    pub fn verdicts(&self, cell: &str) -> Vec<&Verdict> {
        self.records
            .iter()
            .filter_map(|r| match r {
                Record::Verdict(v) if v.cell == cell => Some(v),
                _ => None,
            })
            .collect()
    }

    /// The whole evidence as JSON lines, the shape [`Evidence::from_jsonl`] reads.
    pub fn to_jsonl(&self) -> String {
        self.records.iter().map(Evidence::line).collect()
    }

    /// The highest id any record introduces, 0 when none does.
    pub fn max_id(&self) -> u64 {
        self.records
            .iter()
            .filter_map(Record::id)
            .max()
            .unwrap_or(0)
    }

    /// Whether any record names `cell`: an attempt, a verdict or a decision of it.
    pub fn names(&self, cell: &str) -> bool {
        self.records.iter().any(|r| match r {
            Record::Started(s) => s.cell == cell,
            Record::Verdict(v) => v.cell == cell,
            Record::Decision(d) => d.cell == cell,
            Record::Finished(_) => false,
        })
    }

    /// Remove attempts of `cell` — `attempt`, or every one (`None`) — with both their records.
    /// Verdicts and decisions stay. Returns the starts removed, so their logs can go too.
    ///
    /// **This frees ids.** [`Evidence::next_id`] would hand out a removed id again, and an old
    /// proof (`a<id>`) or check (`of`) would then name the new attempt. A caller keeps its own
    /// floor above [`Evidence::max_id`] as it was before the removal.
    pub fn remove_runs(&mut self, cell: &str, attempt: Option<u64>) -> Vec<Started> {
        let gone: Vec<Started> = self
            .of_cell(cell)
            .into_iter()
            .filter(|a| attempt.is_none_or(|n| a.id() == n))
            .map(|a| a.started)
            .collect();
        let ids: Vec<u64> = gone.iter().map(|s| s.attempt).collect();
        self.records.retain(|r| match r {
            Record::Started(s) => !ids.contains(&s.attempt),
            Record::Finished(f) => !ids.contains(&f.attempt),
            _ => true,
        });
        gone
    }

    /// Re-address every record of cell `from` to `to`: its attempts (and their log names), its
    /// verdicts and decisions, and every prerequisite proof naming it, so a dependent stays fresh.
    /// Returns each log renamed, as (old, new) paths relative to the evidence directory.
    pub fn rename_cell(&mut self, from: &str, to: &str) -> Vec<(String, String)> {
        let mut logs = Vec::new();
        for r in &mut self.records {
            match r {
                Record::Started(s) => {
                    for p in &mut s.prereqs {
                        if p.cell == from {
                            p.cell = to.to_string();
                        }
                    }
                    if s.cell == from {
                        s.cell = to.to_string();
                        let old = format!("logs/{from}-{}.log", s.attempt);
                        if s.log == old {
                            let new = format!("logs/{to}-{}.log", s.attempt);
                            logs.push((old, new.clone()));
                            s.log = new;
                        }
                    }
                }
                Record::Verdict(v) if v.cell == from => v.cell = to.to_string(),
                Record::Decision(d) if d.cell == from => d.cell = to.to_string(),
                _ => {}
            }
        }
        logs
    }

    pub fn decisions(&self, cell: &str) -> Vec<&Decision> {
        self.records
            .iter()
            .filter_map(|r| match r {
                Record::Decision(d) if d.cell == cell => Some(d),
                _ => None,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_round_trip_through_jsonl_and_attempts_fold() {
        let start = Record::Started(Started {
            attempt: 1,
            cell: "a".into(),
            run: 1,
            prev: None,
            by: LOCAL_USER.into(),
            at: "t".into(),
            shell: "sh".into(),
            target: None,
            command: "true".into(),
            hash: "h".into(),
            of: None,
            prereqs: vec![],
            forced: false,
            request: None,
            log: "logs/a-1.log".into(),
        });
        let end = Record::Finished(Finished {
            attempt: 1,
            at: "t2".into(),
            outcome: Outcome::Exit { code: 0 },
            passed: true,
            took_ms: 3,
            lines: 0,
            bytes: 0,
            truncated: false,
            excerpt: String::new(),
        });
        let text = Evidence::line(&start) + &Evidence::line(&end) + "garbage\n";
        let (ev, bad) = Evidence::from_jsonl(&text);
        assert_eq!(bad, 1);
        assert_eq!(ev.records, vec![start, end]);
        assert!(ev.attempts()[0].passed());
        assert_eq!(ev.next_id(), 2);
        assert!(ev.unfinished().is_empty());
    }

    fn start(attempt: u64, cell: &str, prereq: Option<&str>) -> Record {
        Record::Started(Started {
            attempt,
            cell: cell.into(),
            run: 1,
            prev: None,
            by: LOCAL_USER.into(),
            at: "t".into(),
            shell: "sh".into(),
            target: None,
            command: "true".into(),
            hash: "h".into(),
            of: None,
            prereqs: prereq
                .map(|p| {
                    vec![Proof {
                        cell: p.into(),
                        token: "a1".into(),
                    }]
                })
                .unwrap_or_default(),
            forced: false,
            request: None,
            log: format!("logs/{cell}-{attempt}.log"),
        })
    }

    fn finish(attempt: u64) -> Record {
        Record::Finished(Finished {
            attempt,
            at: "t".into(),
            outcome: Outcome::Exit { code: 0 },
            passed: true,
            took_ms: 1,
            lines: 0,
            bytes: 0,
            truncated: false,
            excerpt: String::new(),
        })
    }

    #[test]
    fn runs_are_removed_and_a_cell_renamed_with_its_proofs() {
        let mut ev = Evidence {
            records: vec![
                start(1, "a", None),
                finish(1),
                start(2, "b", Some("a")),
                finish(2),
                start(3, "a", None),
                finish(3),
            ],
        };
        let logs = ev.rename_cell("a", "x");
        assert_eq!(
            logs,
            [
                ("logs/a-1.log".to_string(), "logs/x-1.log".to_string()),
                ("logs/a-3.log".into(), "logs/x-3.log".into())
            ]
        );
        assert!(!ev.names("a") && ev.names("x"));
        assert_eq!(ev.of_cell("b")[0].started.prereqs[0].cell, "x");
        let gone = ev.remove_runs("x", Some(3));
        assert_eq!(gone.len(), 1);
        assert_eq!(ev.max_id(), 2);
        assert_eq!(ev.of_cell("x").len(), 1);
        assert_eq!(ev.remove_runs("x", None).len(), 1);
        assert!(!ev.names("x"));
        let (back, bad) = Evidence::from_jsonl(&ev.to_jsonl());
        assert_eq!((back, bad), (ev, 0));
    }
}
