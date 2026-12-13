//! The query plan analyzer's engine (`inbox-postgres-advanced.md` §11): one PostgreSQL
//! `EXPLAIN (FORMAT JSON)` output read into a full model, enriched, and checked by rules.
//!
//! - [`model`]: [`PgPlan`] and [`PgNode`], every common field typed, the rest kept in `extra`
//! - [`enrich`]: pev2's pipeline — exclusive time (loops and workers), cost, buffers, I/O time,
//!   the estimate factor, the slowest, costliest and largest nodes
//! - [`findings`]: the rules of §11.4, each with a severity, a title, a hint and a suggestion
//! - [`capture`]: the `EXPLAIN` options by version, and the class of a statement `ANALYZE` runs
//! - [`read`]: every format `EXPLAIN` writes (JSON, XML, YAML, text) and what people paste, read
//!   into the JSON shape; [`text`] is the text reader, a port of pev2's `fromText`
//! - [`doc`]: the `*.pgplan.md` document, a plan kept as a file
//!
//! [`analyze`] reads, enriches and checks in one call. [`digest`] and [`brief`] are what an agent
//! gets: a compact summary for the MCP tools, and the prompt of "Ask agent". All of it is pure: no
//! driver, no server.
//!
//! pev2 is `dalibo/pev2` at `cade6313b56be7dc412b1f413eb4c712cc0c1503`, PostgreSQL License.

pub mod capture;
pub mod doc;
pub mod enrich;
pub mod findings;
pub mod model;
pub mod read;
pub mod text;

#[cfg(test)]
mod read_tests;
#[cfg(test)]
mod tests;

use serde_json::{Value, json};

pub use capture::{AnalyzeCheck, WriteClass, classify, explain_options};
pub use enrich::{Blocks, Calc, Direction, Estimate, Summary};
pub use findings::{Finding, Rule, Severity, Suggestion};
pub use model::{Group, PgNode, PgPlan};
pub use read::Format;

/// One plan, read and checked.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Analysis {
    pub plan: PgPlan,
    /// Sorted by severity, highest first.
    pub findings: Vec<Finding>,
}

impl Analysis {
    /// The findings on one node.
    pub fn on_node(&self, id: usize) -> impl Iterator<Item = &Finding> {
        self.findings.iter().filter(move |f| f.node == Some(id))
    }

    /// The worst severity among a node's findings.
    pub fn worst(&self, id: usize) -> Option<Severity> {
        self.on_node(id).map(|f| f.severity).max()
    }
}

/// Read one `EXPLAIN` output in any format, enrich it and run the rules. A paste with several
/// plans gives the first.
pub fn analyze(raw: &str) -> Result<Analysis, String> {
    analyze_as(raw, None).map(|(_, mut all)| all.swap_remove(0))
}

/// Read every plan in a paste, in the format given or the one detected, and analyze each. The
/// format is the first chunk's. Never an empty list.
pub fn analyze_as(raw: &str, format: Option<Format>) -> Result<(Format, Vec<Analysis>), String> {
    // Reading a node recurses with large frames (serde's `flatten` buffers each node). A deep
    // plan is read on a thread whose stack holds `model::MAX_JSON_DEPTH` levels. A format other
    // than JSON is always read there: its depth is known only once it is read.
    let json = format.unwrap_or_else(|| read::detect(raw.trim_start())) == Format::Json;
    if !json || model::json_depth(raw) > DEEP {
        return std::thread::scope(|s| {
            std::thread::Builder::new()
                .name("kubiq-plan".into())
                .stack_size(DEEP_STACK)
                .spawn_scoped(s, || analyze_here(raw, format))
                .map_err(|e| format!("plan not read: {e}"))?
                .join()
                .map_err(|_| "plan not read: the reader failed".to_string())?
        });
    }
    analyze_here(raw, format)
}

/// The JSON depth above which [`analyze_as`] reads on a thread of its own.
const DEEP: usize = 64;
/// That thread's stack: enough for `model::MAX_JSON_DEPTH` in a debug build.
const DEEP_STACK: usize = 256 * 1024 * 1024;

fn analyze_here(raw: &str, format: Option<Format>) -> Result<(Format, Vec<Analysis>), String> {
    let (format, values) = read::read(raw, format)?;
    let analyses = values
        .into_iter()
        .map(|v| {
            let mut plan = PgPlan::from_value(v)?;
            enrich::enrich(&mut plan);
            let findings = findings::findings(&plan);
            Ok(Analysis { plan, findings })
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok((format, analyses))
}

fn round(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// The compact answer of the `explain` and `analyze_plan` tools: the totals, the `top` slowest
/// nodes (or costliest, when nothing was measured) and every finding. Never the raw plan.
pub fn digest(a: &Analysis, top: usize) -> Value {
    let p = &a.plan;
    let s = &p.summary;
    let mut nodes: Vec<&PgNode> = p.nodes();
    if s.analyzed {
        nodes.sort_by(|x, y| {
            y.calc
                .exclusive_ms
                .unwrap_or(0.0)
                .total_cmp(&x.calc.exclusive_ms.unwrap_or(0.0))
        });
    } else {
        nodes.sort_by(|x, y| {
            y.calc
                .exclusive_cost
                .unwrap_or(0.0)
                .total_cmp(&x.calc.exclusive_cost.unwrap_or(0.0))
        });
    }
    let slowest: Vec<Value> = nodes
        .iter()
        .take(top)
        .map(|n| {
            let c = &n.calc;
            json!({
                "node": c.id,
                "label": n.label(),
                "detail": n.detail(),
                "exclusive_ms": c.exclusive_ms.map(round),
                "percent": c.exclusive_pct.map(round),
                "exclusive_cost": c.exclusive_cost.map(round),
                "rows": c.rows,
                "plan_rows": n.plan_rows,
                "loops": n.actual_loops,
            })
        })
        .collect();
    let findings: Vec<Value> = a
        .findings
        .iter()
        .map(|f| {
            json!({
                "severity": f.severity,
                "rule": f.rule,
                "node": f.node,
                "node_label": f.node.and_then(|id| p.node(id)).map(PgNode::label),
                "title": f.title,
                "hint": f.hint,
                "suggestion": f.suggestion.as_ref().map(Suggestion::text),
            })
        })
        .collect();
    json!({
        "analyzed": s.analyzed,
        "execution_ms": p.execution_ms.map(round),
        "planning_ms": p.planning_ms.map(round),
        "nodes": s.nodes,
        "total_cost": p.root.total_cost,
        "shared_hit_blocks": s.buffers.shared_hit,
        "shared_read_blocks": s.buffers.shared_read,
        "temp_blocks": s.buffers.temp(),
        "io_timing": s.io_timing,
        "slowest": slowest,
        "findings": findings,
    })
}

/// The "Ask agent" prompt: the statement, the totals, the slowest nodes and the findings, in a
/// few lines. It names the SQL read tools to look further.
pub fn brief(sql: &str, connection: &str, a: &Analysis) -> String {
    let p = &a.plan;
    let s = &p.summary;
    let on = match connection {
        "" => String::new(),
        name => format!(" on the connection \"{name}\""),
    };
    let mut out = format!("Help me understand and speed up this PostgreSQL query{on}.\n\n");
    if !sql.trim().is_empty() {
        out.push_str(&format!("```sql\n{}\n```\n\n", sql.trim()));
    }
    let mut totals = Vec::new();
    if let Some(e) = p.execution_ms {
        totals.push(format!("execution {}", findings::ms(e)));
    }
    if let Some(pl) = p.planning_ms {
        totals.push(format!("planning {}", findings::ms(pl)));
    }
    totals.push(format!("{} nodes", s.nodes));
    if !s.analyzed {
        totals.push("estimated only (no ANALYZE)".into());
    }
    out.push_str(&format!("Plan: {}.\n", totals.join(", ")));
    let digest = digest(a, 5);
    if let Some(Value::Array(slowest)) = digest.get("slowest") {
        out.push_str("Slowest nodes:\n");
        for n in slowest {
            let label = n["label"].as_str().unwrap_or("?");
            match n["exclusive_ms"].as_f64() {
                Some(ms) => out.push_str(&format!(
                    "- #{} {label}: {} ({:.0} %)\n",
                    n["node"],
                    findings::ms(ms),
                    n["percent"].as_f64().unwrap_or(0.0)
                )),
                None => out.push_str(&format!(
                    "- #{} {label}: cost {}\n",
                    n["node"],
                    model::number(n["exclusive_cost"].as_f64().unwrap_or(0.0))
                )),
            }
        }
    }
    if a.findings.is_empty() {
        out.push_str("Findings: none.\n");
    } else {
        out.push_str("Findings:\n");
        for f in &a.findings {
            let on = f
                .node
                .and_then(|id| p.node(id))
                .map(|n| format!(" on #{} {}", n.calc.id, n.label()))
                .unwrap_or_default();
            out.push_str(&format!(
                "- {}: {}{on}. {}\n",
                f.severity.label(),
                f.title,
                f.hint
            ));
            if let Some(s) = &f.suggestion {
                out.push_str(&format!("  Candidate: {}\n", s.text()));
            }
        }
    }
    out.push_str(
        "\nUse the kubiq-sql-read tools (explain, describe_table, table_properties) to check. \
         Propose changes. Do not apply them.",
    );
    out
}
