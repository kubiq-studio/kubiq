//! What the analyzer's views say in other words for a SQL Server showplan: the column titles, the
//! reads, the cost share and the statistics tiles. The views are the same for both engines.

use gpui::AnyElement;
use kubiq_db::mssql::plan::{Reads, cost_text};
use kubiq_db::pg::plan::findings::{blocks, bytes, count, ms};
use kubiq_db::pg::plan::model::number;
use kubiq_db::pg::plan::{Analysis, Engine, PgNode};

use super::tile;

pub fn is(a: &Analysis) -> bool {
    a.plan.engine == Engine::SqlServer
}

/// A column title or a label of the analyzer, in the plan's own words.
pub fn word(a: &Analysis, postgres: &'static str) -> &'static str {
    if !is(a) {
        return postgres;
    }
    match postgres {
        "Exclusive" if a.plan.summary.timed() => "Own time",
        "Exclusive" => "Own cost",
        "Loops" => "Executions",
        "Buffers" => "Reads",
        "Node type" => "Operator",
        "Relation" => "Table",
        "Shared read" => "Logical reads",
        other => other,
    }
}

/// The share of the statement's cost an operator has itself, percent.
fn cost_share(a: &Analysis, n: &PgNode) -> Option<f64> {
    let total = a.plan.root.total_cost.filter(|t| *t > 0.0)?;
    Some(n.calc.exclusive_cost? / total * 100.0)
}

/// The table's own figure and its share: the time when the plan has times, else the cost.
/// `None` for a PostgreSQL plan.
pub fn own(a: &Analysis, n: &PgNode) -> Option<(String, String)> {
    if !is(a) {
        return None;
    }
    let c = &n.calc;
    let (figure, share) = if a.plan.summary.timed() {
        (c.exclusive_ms.map(ms), c.exclusive_pct)
    } else {
        (c.exclusive_cost.map(cost_text), cost_share(a, n))
    };
    let dash = || "—".to_string();
    Some((
        figure.unwrap_or_else(dash),
        share.map_or_else(dash, |p| format!("{p:.0}")),
    ))
}

/// `cost 0.0033 · 43 %`: an operator with no time. `None` for a PostgreSQL plan.
pub fn cost(a: &Analysis, n: &PgNode) -> Option<String> {
    if !is(a) {
        return None;
    }
    let text = format!("cost {}", cost_text(n.calc.exclusive_cost.unwrap_or(0.0)));
    Some(match cost_share(a, n) {
        Some(p) => format!("{text} · {p:.0} %"),
        None => text,
    })
}

/// `logical 102 MB · physical 120 kB`. `None` for a PostgreSQL node.
pub fn reads(n: &PgNode) -> Option<String> {
    let op = n.showplan.as_ref()?;
    let Some(Reads { logical, physical }) = op.reads.filter(|r| *r != Reads::default()) else {
        return Some("—".into());
    };
    let mut text = format!("logical {}", blocks(logical));
    if physical > 0.0 {
        text.push_str(&format!(" · physical {}", blocks(physical)));
    }
    Some(text)
}

/// The statistics tiles. `None` for a PostgreSQL plan.
pub fn tiles(a: &Analysis) -> Option<Vec<AnyElement>> {
    let p = &a.plan;
    let st = p.statement.as_ref()?;
    let mut out = Vec::new();
    let mut add = |v: Option<String>, caption: &str| {
        if let Some(v) = v {
            out.push(tile(v, caption));
        }
    };
    add(p.execution_ms.map(ms), "Execution");
    add(st.cpu_ms.map(ms), "CPU");
    add(p.planning_ms.map(ms), "Compile");
    add(p.root.total_cost.map(cost_text), "Subtree cost");
    add(st.reads.map(|r| blocks(r.logical)), "Logical reads");
    add(st.reads.map(|r| blocks(r.physical)), "Physical reads");
    add(st.dop.map(number), "Degree of parallelism");
    let kb = |v: f64| bytes(v * 1024.0);
    add(st.granted_kb.map(kb), "Memory granted");
    add(st.used_kb.map(kb), "Memory used");
    add(Some(count(p.summary.nodes as f64)), "Operators");
    Some(out)
}
