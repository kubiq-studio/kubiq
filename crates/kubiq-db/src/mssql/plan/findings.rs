//! The rules of a showplan. Each one reads only what the server wrote: the optimizer's missing
//! indexes, the `Warnings` of the operators and of the statement, the key lookups, and the rows
//! expected against the rows that came. The PostgreSQL rules never run on a showplan.

use super::{Operator, Warning, WarningKind};
use crate::pg::plan::enrich::Direction;
use crate::pg::plan::findings::{Finding, Rule, Severity, Suggestion, count};
use crate::pg::plan::model::{PgNode, PgPlan, number};

/// A misestimate on fewer rows than this, expected and actual, is not worth a finding.
const MISESTIMATE_ROWS: f64 = 1000.0;
/// Lookups above this many are worth a finding.
const MANY_LOOKUPS: f64 = 1000.0;

/// Every rule over a showplan's plan, sorted by severity (highest first), then by operator.
pub fn findings(plan: &PgPlan) -> Vec<Finding> {
    let mut out = Vec::new();
    if let Some(st) = &plan.statement {
        for m in &st.missing {
            out.push(Finding {
                rule: Rule::MissingIndex,
                severity: if m.impact >= 75.0 {
                    Severity::High
                } else if m.impact >= 30.0 {
                    Severity::Medium
                } else {
                    Severity::Low
                },
                node: None,
                title: format!("Missing index on {}", m.table),
                hint: format!(
                    "The optimizer estimates that this index lowers the statement's cost by {} %. \
                     It does not count the cost of writes, and it does not look at the indexes \
                     the table has. Check them before you create it.",
                    number(m.impact.round())
                ),
                evidence: vec![("Impact".into(), format!("{} %", number(m.impact)))],
                suggestion: Some(Suggestion::CreateIndex(m.sql.clone())),
            });
        }
        for w in &st.warnings {
            out.extend(warning(None, w));
        }
    }
    for n in plan.nodes() {
        let Some(op) = &n.showplan else {
            continue;
        };
        let spills = spill(n, op);
        out.extend(spills);
        for w in &op.warnings {
            out.extend(warning(Some(n.calc.id), w));
        }
        out.extend(lookup(n, op));
        out.extend(misestimate(n, op));
    }
    out.sort_by(|a, b| {
        b.severity.cmp(&a.severity).then(
            a.node
                .unwrap_or(usize::MAX)
                .cmp(&b.node.unwrap_or(usize::MAX)),
        )
    });
    out
}

/// The spill of one operator: its warnings name it up to twice, the level and the details.
fn spill(n: &PgNode, op: &Operator) -> Option<Finding> {
    let texts: Vec<&str> = op
        .warnings
        .iter()
        .filter(|w| w.kind == WarningKind::Spill)
        .map(|w| w.text.as_str())
        .collect();
    (!texts.is_empty()).then(|| Finding {
        rule: Rule::TempdbSpill,
        severity: Severity::High,
        node: Some(n.calc.id),
        title: "Spill to tempdb".into(),
        hint: format!(
            "{} The memory grant was too small for the rows that came.",
            texts.join(" ")
        ),
        evidence: Vec::new(),
        suggestion: None,
    })
}

fn warning(node: Option<usize>, w: &Warning) -> Option<Finding> {
    let (rule, severity, title, hint) = match w.kind {
        WarningKind::NoJoinPredicate => (
            Rule::NoJoinPredicate,
            Severity::High,
            "No join predicate",
            "Each row of one side is joined with each row of the other. Check that the query does \
             not miss a join condition."
                .to_string(),
        ),
        WarningKind::NoStatistics => (
            Rule::MissingStatistics,
            Severity::Medium,
            "Missing statistics",
            format!("{} The optimizer guessed the number of rows.", w.text),
        ),
        WarningKind::Conversion { seek, implicit } => (
            Rule::TypeConversion,
            if seek { Severity::High } else { Severity::Low },
            if implicit {
                "Implicit conversion"
            } else {
                "Type conversion"
            },
            format!("{}.", w.text),
        ),
        WarningKind::Spill | WarningKind::Other => return None,
    };
    Some(Finding {
        rule,
        severity,
        node,
        title: title.into(),
        hint,
        evidence: Vec::new(),
        suggestion: None,
    })
}

/// A lookup that runs for many rows. Each row of the index is one seek of the base table.
fn lookup(n: &PgNode, op: &Operator) -> Option<Finding> {
    if !op.lookup {
        return None;
    }
    let (times, word) = match op.executions {
        Some(x) => (x, "ran"),
        None => (op.est_executions, "is estimated to run"),
    };
    let severity = if times >= 100_000.0 {
        Severity::High
    } else if times >= 10_000.0 {
        Severity::Medium
    } else if times > MANY_LOOKUPS {
        Severity::Low
    } else {
        return None;
    };
    let reads = if op.output.is_empty() {
        String::new()
    } else {
        format!(" It reads {}.", op.output.join(", "))
    };
    Some(Finding {
        rule: Rule::KeyLookup,
        severity,
        node: Some(n.calc.id),
        title: format!("{} ×{}", n.kind(), count(times)),
        hint: format!(
            "The lookup {word} {} times, once for each row the other index gives.{reads} \
             An index that includes the columns the lookup reads makes it unnecessary.",
            count(times)
        ),
        evidence: vec![("Executions".into(), count(times))],
        suggestion: None,
    })
}

fn misestimate(n: &PgNode, op: &Operator) -> Option<Finding> {
    let est = n.calc.estimate?;
    let (rows, planned) = (n.calc.rows?, n.calc.plan_rows?);
    // fewer rows than expected is what a row goal is for: the operator above stopped early
    if rows.max(planned) < MISESTIMATE_ROWS || (op.row_goal && est.direction == Direction::Over) {
        return None;
    }
    let severity = if est.factor > 1000.0 {
        Severity::High
    } else if est.factor > 100.0 {
        Severity::Medium
    } else if est.factor > 10.0 {
        Severity::Low
    } else {
        return None;
    };
    let way = match est.direction {
        Direction::Over => "over",
        _ => "under",
    };
    Some(Finding {
        rule: Rule::Misestimate,
        severity,
        node: Some(n.calc.id),
        title: format!("Misestimate ×{:.0} {way}", est.factor),
        hint: format!(
            "The optimizer expected {} rows over every execution and got {}.",
            count(planned),
            count(rows)
        ),
        evidence: vec![
            ("Estimated rows".into(), count(planned)),
            ("Actual rows".into(), count(rows)),
        ],
        suggestion: None,
    })
}
