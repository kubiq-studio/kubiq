//! Compare (`inbox-postgres-advanced.md` §11.5): two plans of one statement, a "before" and an
//! "after", as totals, a node-by-node table and the findings each side has alone.
//!
//! Nodes are paired by their place in the tree (the pre-order id). A pair whose labels differ is
//! marked: the two plans have another shape there, and the figures are not of the same work.

use super::{Analysis, Engine, PgNode};

/// One total of each side: `Execution`, `Planning`, `Total cost`, the blocks, the node count.
#[derive(Clone, Debug, PartialEq)]
pub struct Total {
    pub label: &'static str,
    pub before: Option<f64>,
    pub after: Option<f64>,
}

/// The total only a showplan has: its figures are small.
const SUBTREE_COST: &str = "Subtree cost";

impl Total {
    /// A figure of this total as text: the small costs of a showplan keep their digits.
    pub fn text(&self, v: f64) -> String {
        if self.label == SUBTREE_COST {
            Engine::SqlServer.cost(v)
        } else {
            super::model::number((v * 100.0).round() / 100.0)
        }
    }

    /// A figure of this total, rounded for an answer.
    pub fn round(&self, v: f64) -> f64 {
        let engine = if self.label == SUBTREE_COST {
            Engine::SqlServer
        } else {
            Engine::Postgres
        };
        engine.round_cost(v)
    }
}

/// One node of each side, at the same place in the tree.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NodePair {
    pub id: usize,
    pub before: Option<Side>,
    pub after: Option<Side>,
}

/// One node's figures in a [`NodePair`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Side {
    pub label: String,
    pub depth: usize,
    /// Exclusive time, when the plan was analyzed.
    pub exclusive_ms: Option<f64>,
    pub exclusive_cost: Option<f64>,
    /// Actual rows over every loop, else the estimate.
    pub rows: Option<f64>,
}

impl NodePair {
    /// Both sides are there and do the same work.
    pub fn same(&self) -> bool {
        match (&self.before, &self.after) {
            (Some(b), Some(a)) => b.label == a.label,
            _ => false,
        }
    }
}

/// Two plans compared.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Comparison {
    pub totals: Vec<Total>,
    pub nodes: Vec<NodePair>,
    /// Findings of the "before" plan that the "after" plan does not have: `title · node`.
    pub gone: Vec<String>,
    /// Findings of the "after" plan that the "before" plan does not have.
    pub new: Vec<String>,
}

fn side(n: &PgNode) -> Side {
    Side {
        label: n.label(),
        depth: n.calc.depth,
        exclusive_ms: n.calc.exclusive_ms,
        exclusive_cost: n.calc.exclusive_cost,
        rows: n.calc.rows.or(if n.showplan.is_some() {
            n.calc.plan_rows
        } else {
            n.plan_rows
        }),
    }
}

fn findings(a: &Analysis) -> Vec<String> {
    a.findings
        .iter()
        .map(|f| {
            let on = f
                .node
                .and_then(|id| a.plan.node(id))
                .map_or_else(|| "whole plan".to_string(), PgNode::label);
            format!("{} · {on}", f.title)
        })
        .collect()
}

/// Compare `before` with `after`.
pub fn compare(before: &Analysis, after: &Analysis) -> Comparison {
    let total = |label, f: &dyn Fn(&Analysis) -> Option<f64>| Total {
        label,
        before: f(before),
        after: f(after),
    };
    let totals =
        if before.plan.engine == Engine::SqlServer || after.plan.engine == Engine::SqlServer {
            let reads = |a: &Analysis| a.plan.statement.as_ref().and_then(|s| s.reads);
            vec![
                total("Execution ms", &|a| a.plan.execution_ms),
                total("Compile ms", &|a| a.plan.planning_ms),
                total("CPU ms", &|a| {
                    a.plan.statement.as_ref().and_then(|s| s.cpu_ms)
                }),
                total(SUBTREE_COST, &|a| a.plan.root.total_cost),
                total("Logical reads, pages", &|a| reads(a).map(|r| r.logical)),
                total("Physical reads, pages", &|a| reads(a).map(|r| r.physical)),
                total("Operators", &|a| Some(a.plan.summary.nodes as f64)),
            ]
        } else {
            vec![
                total("Execution ms", &|a| a.plan.execution_ms),
                total("Planning ms", &|a| a.plan.planning_ms),
                total("Total cost", &|a| a.plan.root.total_cost),
                total("Shared hit blocks", &|a| {
                    Some(a.plan.summary.buffers.shared_hit)
                }),
                total("Shared read blocks", &|a| {
                    Some(a.plan.summary.buffers.shared_read)
                }),
                total("Temp blocks", &|a| Some(a.plan.summary.buffers.temp())),
                total("Nodes", &|a| Some(a.plan.summary.nodes as f64)),
            ]
        };
    let (b, a) = (before.plan.nodes(), after.plan.nodes());
    let nodes = (0..b.len().max(a.len()))
        .map(|id| NodePair {
            id,
            before: b.get(id).map(|n| side(n)),
            after: a.get(id).map(|n| side(n)),
        })
        .collect();
    let (fb, fa) = (findings(before), findings(after));
    Comparison {
        totals,
        nodes,
        gone: fb.iter().filter(|f| !fa.contains(f)).cloned().collect(),
        new: fa.iter().filter(|f| !fb.contains(f)).cloned().collect(),
    }
}

/// The delta in a few lines, for the report to an agent after a proposal ran (§12.3): each total
/// both sides have and that changed, then the findings gone and the new ones.
pub fn summary(c: &Comparison) -> String {
    let fmt = |v: f64| {
        if v.fract() == 0.0 {
            format!("{v:.0}")
        } else {
            format!("{v:.2}")
        }
    };
    let text = |t: &Total, v: f64| {
        if t.label == SUBTREE_COST {
            Engine::SqlServer.cost(v)
        } else {
            fmt(v)
        }
    };
    let mut lines: Vec<String> = c
        .totals
        .iter()
        .filter_map(|t| match (t.before, t.after) {
            (Some(b), Some(a)) if b != a => {
                let pct =
                    change(t.before, t.after).map_or_else(String::new, |p| format!(" ({p:+.0} %)"));
                Some(format!("{}: {} → {}{pct}", t.label, text(t, b), text(t, a)))
            }
            _ => None,
        })
        .collect();
    if lines.is_empty() {
        lines.push("No total changed.".into());
    }
    for (head, list) in [("Findings gone:", &c.gone), ("New findings:", &c.new)] {
        if !list.is_empty() {
            lines.push(head.into());
            lines.extend(list.iter().map(|f| format!("- {f}")));
        }
    }
    lines.join("\n")
}

/// The change from `before` to `after` in percent, when both are there and `before` is not zero.
pub fn change(before: Option<f64>, after: Option<f64>) -> Option<f64> {
    match (before, after) {
        (Some(b), Some(a)) if b != 0.0 => Some((a - b) / b * 100.0),
        _ => None,
    }
}
