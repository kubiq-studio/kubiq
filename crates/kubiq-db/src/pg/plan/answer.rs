//! The plan tools' answers (`inbox-postgres-advanced.md` §12.1), as JSON values the SQL servers
//! encode as TOON: one node, a subtree, and a comparison. [`super::digest`] is the fourth, the
//! summary `explain` and `analyze_plan` give. All of it is pure.
//!
//! A node is named by its id, the pre-order index the digest and the findings use. A finding is
//! named by its place in [`super::Analysis::findings`], the `id` the digest gives it.

use serde_json::{Value, json};

use super::compare::{Comparison, change};
use super::{Analysis, PgNode, Suggestion};

/// The most nodes a subtree answer lists.
pub const MAX_SUBTREE: usize = 200;
/// The most node pairs a comparison lists.
pub const MAX_PAIRS: usize = 50;

fn round(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// The findings on one node, with their ids.
fn findings_on(a: &Analysis, id: usize) -> Vec<Value> {
    a.findings
        .iter()
        .enumerate()
        .filter(|(_, f)| f.node == Some(id))
        .map(|(at, f)| {
            json!({
                "id": at,
                "severity": f.severity,
                "rule": f.rule,
                "title": f.title,
                "hint": f.hint,
                "suggestion": f.suggestion.as_ref().map(Suggestion::text),
            })
        })
        .collect()
}

/// One node: its figures, every field it carries, its findings and its children's ids.
pub fn node(a: &Analysis, id: usize) -> Result<Value, String> {
    let n = a.plan.node(id).ok_or_else(|| no_node(a, id))?;
    let c = &n.calc;
    let fields: serde_json::Map<String, Value> = n
        .fields()
        .into_iter()
        .map(|(_, k, v)| (k, Value::String(v)))
        .collect();
    Ok(json!({
        "node": c.id,
        "parent": c.parent,
        "label": n.label(),
        "detail": n.detail(),
        "exclusive_ms": c.exclusive_ms.map(round),
        "percent": c.exclusive_pct.map(round),
        "exclusive_cost": c.exclusive_cost.map(|v| a.plan.engine.round_cost(v)),
        "rows": c.rows,
        "plan_rows": c.plan_rows,
        "estimate_factor": c.estimate.as_ref().map(|e| round(e.factor)),
        "loops": n.actual_loops,
        "children": n.plans.iter().map(|k| k.calc.id).collect::<Vec<_>>(),
        "findings": findings_on(a, id),
        "fields": fields,
    }))
}

/// A node and every node under it, one row each, at most [`MAX_SUBTREE`].
pub fn subtree(a: &Analysis, id: usize) -> Result<Value, String> {
    let n = a.plan.node(id).ok_or_else(|| no_node(a, id))?;
    let all = n.walk();
    let rows: Vec<Value> = all
        .iter()
        .take(MAX_SUBTREE)
        .map(|n: &&PgNode| {
            let c = &n.calc;
            json!({
                "node": c.id,
                "parent": c.parent,
                "depth": c.depth,
                "label": n.label(),
                "exclusive_ms": c.exclusive_ms.map(round),
                "percent": c.exclusive_pct.map(round),
                "exclusive_cost": c.exclusive_cost.map(|v| a.plan.engine.round_cost(v)),
                "rows": c.rows,
                "plan_rows": c.plan_rows,
                "findings": a.on_node(c.id).count(),
            })
        })
        .collect();
    Ok(json!({
        "node": id,
        "count": all.len(),
        "cut": all.len() > MAX_SUBTREE,
        "nodes": rows,
    }))
}

fn no_node(a: &Analysis, id: usize) -> String {
    format!(
        "the plan has no node {id}; its nodes are 0 to {}",
        a.plan.summary.nodes.saturating_sub(1)
    )
}

/// Two plans compared: the totals with the change in percent, the node pairs that changed (at
/// most [`MAX_PAIRS`]), and the findings each side has alone.
pub fn comparison(c: &Comparison) -> Value {
    let totals: Vec<Value> = c
        .totals
        .iter()
        .map(|t| {
            json!({
                "total": t.label,
                "before": t.before.map(|v| t.round(v)),
                "after": t.after.map(|v| t.round(v)),
                "change_percent": change(t.before, t.after).map(round),
            })
        })
        .collect();
    let changed: Vec<Value> = c
        .nodes
        .iter()
        .filter(|p| {
            !p.same()
                || p.before.as_ref().and_then(|s| s.exclusive_ms)
                    != p.after.as_ref().and_then(|s| s.exclusive_ms)
        })
        .take(MAX_PAIRS)
        .map(|p| {
            let b = p.before.as_ref();
            let a = p.after.as_ref();
            json!({
                "node": p.id,
                "same_shape": p.same(),
                "before": b.map(|s| s.label.clone()),
                "after": a.map(|s| s.label.clone()),
                "before_ms": b.and_then(|s| s.exclusive_ms).map(round),
                "after_ms": a.and_then(|s| s.exclusive_ms).map(round),
                "before_rows": b.and_then(|s| s.rows),
                "after_rows": a.and_then(|s| s.rows),
            })
        })
        .collect();
    json!({
        "totals": totals,
        "nodes_changed": changed,
        "findings_gone": c.gone,
        "findings_new": c.new,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pg::plan::{analyze, compare::compare};

    const PLAN: &str = r#"[{"Plan": {"Node Type": "Hash Join", "Total Cost": 100.0,
        "Plan Rows": 10, "Plan Width": 4, "Actual Total Time": 10.0, "Actual Rows": 10,
        "Actual Loops": 1, "Plans": [
          {"Node Type": "Seq Scan", "Relation Name": "orders", "Alias": "orders",
           "Parent Relationship": "Outer", "Total Cost": 90.0, "Plan Rows": 1000,
           "Plan Width": 4, "Actual Total Time": 9.0, "Actual Rows": 10, "Actual Loops": 1,
           "Filter": "(customer_id = 7)", "Rows Removed by Filter": 99990}]},
        "Planning Time": 0.5, "Execution Time": 10.2}]"#;

    #[test]
    fn a_node_answer_holds_its_fields_findings_and_children() {
        let a = analyze(PLAN).unwrap();
        let root = node(&a, 0).unwrap();
        assert_eq!(root["children"], json!([1]));
        assert_eq!(root["label"], "Hash Join");
        let scan = node(&a, 1).unwrap();
        assert_eq!(scan["parent"], json!(0));
        assert_eq!(scan["fields"]["Filter"], "(customer_id = 7)");
        let findings = scan["findings"].as_array().unwrap();
        assert!(!findings.is_empty(), "rows removed is found on the scan");
        // the id is the finding's place in the plan's list
        let id = findings[0]["id"].as_u64().unwrap() as usize;
        assert_eq!(a.findings[id].node, Some(1));
        assert!(node(&a, 9).unwrap_err().contains("0 to 1"));
    }

    #[test]
    fn a_subtree_lists_the_node_and_everything_under_it() {
        let a = analyze(PLAN).unwrap();
        let all = subtree(&a, 0).unwrap();
        assert_eq!(all["count"], json!(2));
        assert_eq!(all["cut"], json!(false));
        assert_eq!(subtree(&a, 1).unwrap()["count"], json!(1));
    }

    #[test]
    fn a_comparison_gives_each_totals_change() {
        let before = analyze(PLAN).unwrap();
        let after =
            analyze(&PLAN.replace("\"Execution Time\": 10.2", "\"Execution Time\": 5.1")).unwrap();
        let v = comparison(&compare(&before, &after));
        let exec = &v["totals"][0];
        assert_eq!(exec["total"], "Execution ms");
        assert_eq!(exec["change_percent"], json!(-50.0));
        assert_eq!(v["nodes_changed"], json!([]));
    }
}
