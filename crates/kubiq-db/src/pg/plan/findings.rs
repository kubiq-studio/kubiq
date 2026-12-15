//! The rule engine: one [`Finding`] per rule that fires on a node or on the whole plan.
//!
//! Each rule reads only enriched figures and the JSON fields it names, and is skipped when they are
//! missing. The bands are pev2's (`src/node.ts`) where pev2 has one. A [`Suggestion`] is a
//! candidate only: nothing applies it. A `CreateIndex` names only columns the plan itself names.

use std::ops::ControlFlow;

use serde::{Deserialize, Serialize};
use sqlparser::ast::{Expr, visit_expressions};
use sqlparser::dialect::PostgreSqlDialect;
use sqlparser::parser::Parser;

use super::enrich::Direction;
use super::model::{PgNode, PgPlan, number};

/// How much a finding matters. Ordered: `Info` is the least.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Info,
    Low,
    Medium,
    High,
}

impl Severity {
    pub fn label(self) -> &'static str {
        match self {
            Severity::Info => "Info",
            Severity::Low => "Low",
            Severity::Medium => "Medium",
            Severity::High => "High",
        }
    }
}

/// Which rule fired.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rule {
    TimeHotspot,
    Misestimate,
    RowsRemoved,
    HeapFetches,
    HashSpill,
    SortSpill,
    TempIo,
    CacheMisses,
    SlowIo,
    IoTimingOff,
    NestedLoop,
    WorkerShortfall,
    LossyBitmap,
    MemoizeMisses,
    Jit,
    PlanningTime,
    Triggers,
    UnaccountedTime,
    DisabledNode,
    HighStartupCost,
    // the rules of a showplan (`crate::mssql::plan::findings`)
    MissingIndex,
    TypeConversion,
    NoJoinPredicate,
    TempdbSpill,
    MissingStatistics,
    KeyLookup,
}

/// A candidate change. Nothing applies it on its own.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Suggestion {
    CreateIndex(String),
    Analyze(String),
    Vacuum(String),
    Setting { name: String, value: Option<String> },
    Rewrite(String),
}

impl Suggestion {
    /// One line: the SQL, or what to change.
    pub fn text(&self) -> String {
        match self {
            Suggestion::CreateIndex(sql) => sql.clone(),
            Suggestion::Analyze(t) => format!("ANALYZE {t};"),
            Suggestion::Vacuum(t) => format!("VACUUM (ANALYZE) {t};"),
            Suggestion::Setting {
                name,
                value: Some(v),
            } => format!("SET {name} = '{v}';"),
            Suggestion::Setting { name, value: None } => format!("Raise {name}."),
            Suggestion::Rewrite(note) => note.clone(),
        }
    }
}

/// One thing the rules found.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Finding {
    pub rule: Rule,
    pub severity: Severity,
    /// The node id; `None` for the whole plan.
    pub node: Option<usize>,
    pub title: String,
    /// One or two sentences: what happened and why it matters.
    pub hint: String,
    /// The fields the rule read, and their values.
    pub evidence: Vec<(String, String)>,
    pub suggestion: Option<Suggestion>,
}

/// Every rule over the enriched plan, sorted by severity (highest first), then by node.
pub fn findings(plan: &PgPlan) -> Vec<Finding> {
    let mut out = Vec::new();
    for n in plan.nodes() {
        node_rules(plan, n, &mut out);
    }
    plan_rules(plan, &mut out);
    out.sort_by(|a, b| {
        b.severity.cmp(&a.severity).then(
            a.node
                .unwrap_or(usize::MAX)
                .cmp(&b.node.unwrap_or(usize::MAX)),
        )
    });
    out
}

fn band(value: f64, low: f64, medium: f64, high: f64) -> Option<Severity> {
    if value > high {
        Some(Severity::High)
    } else if value > medium {
        Some(Severity::Medium)
    } else if value > low {
        Some(Severity::Low)
    } else {
        None
    }
}

/// A count with thousands separators: `2,431,902`.
pub fn count(v: f64) -> String {
    let s = format!("{:.0}", v.round().abs());
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    if v < 0.0 { format!("-{out}") } else { out }
}

/// Milliseconds: `0.31 ms`, `12.3 ms`, `1.25 s`.
pub fn ms(v: f64) -> String {
    if v >= 1000.0 {
        format!("{:.2} s", v / 1000.0)
    } else if v >= 10.0 {
        format!("{v:.1} ms")
    } else {
        format!("{v:.2} ms")
    }
}

/// 8 kB blocks as a size: `412 MB`. PostgreSQL's default block size is assumed.
pub fn blocks(v: f64) -> String {
    bytes(v * 8192.0)
}

pub fn bytes(v: f64) -> String {
    const UNITS: [&str; 5] = ["B", "kB", "MB", "GB", "TB"];
    let mut v = v;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 || v >= 10.0 {
        format!("{v:.0} {}", UNITS[u])
    } else {
        format!("{v:.1} {}", UNITS[u])
    }
}

fn pct(v: f64) -> String {
    if (99.0..100.0).contains(&v) {
        // truncated, so 99.95 % does not read as 100 %
        format!("{:.1} %", (v * 10.0).floor() / 10.0)
    } else {
        format!("{v:.0} %")
    }
}

/// `work_mem` large enough for `kb` kilobytes, rounded up to a power of two in MB, at least 4 MB.
fn work_mem_for(kb: f64) -> String {
    let mb = (kb / 1024.0).ceil().max(4.0) as u64;
    format!("{}MB", mb.next_power_of_two())
}

fn table_of(n: &PgNode) -> Option<String> {
    let rel = n.relation.as_deref()?;
    Some(match n.schema.as_deref() {
        Some(s) => format!("{}.{}", ident(s), ident(rel)),
        None => ident(rel),
    })
}

/// An identifier as SQL: the shared rule of `pg::quote_ident` (key words are quoted too).
pub fn ident(name: &str) -> String {
    crate::pg::quote_ident(name)
}

/// The columns of `relation` (or its `alias`) a condition compares directly, in order, without
/// repeats. A column only inside a function call (`lower(email) = $1`) is not one: a plain index
/// on it does not serve the condition. A cast around the column (`(status)::text`) is looked
/// through. Empty when the condition does not parse: the rule never guesses a column.
pub fn columns_in(cond: &str, relation: &str, alias: Option<&str>) -> Vec<String> {
    let Ok(mut parser) = Parser::new(&PostgreSqlDialect {}).try_with_sql(cond) else {
        return Vec::new();
    };
    let Ok(expr) = parser.parse_expr() else {
        return Vec::new();
    };
    let mut out: Vec<String> = Vec::new();
    let mut col = |e: &Expr| {
        let mut e = e;
        while let Expr::Nested(inner) | Expr::Cast { expr: inner, .. } = e {
            e = inner;
        }
        let name = match e {
            Expr::Identifier(id) => Some(&id.value),
            Expr::CompoundIdentifier(parts) if parts.len() >= 2 => {
                let qual = &parts[parts.len() - 2].value;
                (qual == relation || Some(qual.as_str()) == alias)
                    .then(|| &parts[parts.len() - 1].value)
            }
            _ => None,
        };
        if let Some(c) = name
            && !out.contains(c)
        {
            out.push(c.clone());
        }
    };
    // a bare boolean column is a condition too
    col(&expr);
    let _ = visit_expressions(&expr, |e: &Expr| {
        use sqlparser::ast::BinaryOperator as Op;
        match e {
            Expr::BinaryOp { left, op, right }
                if matches!(
                    op,
                    Op::Eq | Op::NotEq | Op::Lt | Op::LtEq | Op::Gt | Op::GtEq | Op::PGLikeMatch
                ) =>
            {
                col(left);
                col(right);
            }
            Expr::InList { expr, .. }
            | Expr::InSubquery { expr, .. }
            | Expr::Between { expr, .. }
            | Expr::Like { expr, .. }
            | Expr::IsNull(expr)
            | Expr::IsNotNull(expr) => col(expr),
            Expr::AnyOp { left, .. } | Expr::AllOp { left, .. } => col(left),
            _ => {}
        }
        ControlFlow::<()>::Continue(())
    });
    out
}

/// `CREATE INDEX ON <table> (<cols>);` from the columns `conds` name, at most three. `None` when
/// the node has no relation or no condition names a column of it.
fn index_for(n: &PgNode, conds: &[Option<&String>]) -> Option<Suggestion> {
    let rel = n.relation.as_deref()?;
    let mut cols: Vec<String> = Vec::new();
    for c in conds.iter().flatten() {
        for col in columns_in(c, rel, n.alias.as_deref()) {
            if !cols.contains(&col) {
                cols.push(col);
            }
        }
    }
    if cols.is_empty() {
        return None;
    }
    cols.truncate(3);
    let list: Vec<String> = cols.iter().map(|c| ident(c)).collect();
    Some(Suggestion::CreateIndex(format!(
        "CREATE INDEX ON {} ({});",
        table_of(n)?,
        list.join(", ")
    )))
}

struct Out<'a> {
    node: &'a PgNode,
    out: &'a mut Vec<Finding>,
}

impl Out<'_> {
    fn add(
        &mut self,
        rule: Rule,
        severity: Severity,
        title: String,
        hint: String,
        evidence: Vec<(&str, String)>,
        suggestion: Option<Suggestion>,
    ) {
        self.out.push(Finding {
            rule,
            severity,
            node: Some(self.node.calc.id),
            title,
            hint,
            evidence: evidence
                .into_iter()
                .map(|(k, v)| (k.to_string(), v))
                .collect(),
            suggestion,
        });
    }
}

/// The rows a scan read before its filter: at least this many make a relation "large".
const LARGE_SCAN_ROWS: f64 = 10_000.0;
/// Reads at least this many blocks (10 MB) before a cache miss is worth a finding.
const LARGE_READ_BLOCKS: f64 = 1280.0;
/// Inner loops above this many make a nested loop worth a look.
const MANY_LOOPS: f64 = 1000.0;

fn node_rules(plan: &PgPlan, n: &PgNode, out: &mut Vec<Finding>) {
    if !n.executed() {
        return;
    }
    let c = &n.calc;
    let label = n.label();
    let mut o = Out { node: n, out };

    // Time hotspot
    if let (Some(p), Some(ex)) = (c.exclusive_pct, c.exclusive_ms)
        && let Some(sev) = band(p, 10.0, 40.0, 90.0)
    {
        o.add(
            Rule::TimeHotspot,
            sev,
            format!("Time hotspot {}", pct(p)),
            format!(
                "{label} spends {} of {} itself.",
                ms(ex),
                ms(plan.summary.execution_ms.unwrap_or(ex))
            ),
            vec![("Exclusive time", ms(ex))],
            None,
        );
    }

    // Misestimate
    if let Some(est) = c.estimate
        && let Some(sev) = band(est.factor, 10.0, 100.0, 1000.0)
    {
        let way = match est.direction {
            Direction::Over => "over",
            _ => "under",
        };
        o.add(
            Rule::Misestimate,
            sev,
            format!("Misestimate ×{:.0} {way}", est.factor),
            format!(
                "The planner expected {} rows and got {}. Fresh statistics, or extended \
                 statistics on the filtered columns, can correct the estimate.",
                count(n.plan_rows.unwrap_or(0.0)),
                count(n.actual_rows.unwrap_or(0.0)),
            ),
            vec![
                ("Plan Rows", number(n.plan_rows.unwrap_or(0.0))),
                ("Actual Rows", number(n.actual_rows.unwrap_or(0.0))),
            ],
            table_of(n).map(Suggestion::Analyze),
        );
    }

    // Rows removed
    if let (Some(p), Some(removed)) = (c.removed_pct, c.removed)
        && let Some(sev) = band(p, 50.0, 50.0, 90.0)
    {
        let read = removed + c.rows.unwrap_or(0.0);
        let seq = n.kind() == "Seq Scan";
        let suggestion = (seq && read >= LARGE_SCAN_ROWS)
            .then(|| index_for(n, &[n.filter.as_ref()]))
            .flatten();
        let what = if n.removed_by_join_filter.is_some() && n.removed_by_filter.is_none() {
            "join filter"
        } else if n.removed_by_recheck.is_some() && n.removed_by_filter.is_none() {
            "index recheck"
        } else {
            "filter"
        };
        o.add(
            Rule::RowsRemoved,
            sev,
            format!("Rows removed by {what} {}", pct(p)),
            format!(
                "{} rows read and discarded to return {}.{}",
                count(removed),
                count(c.rows.unwrap_or(0.0)),
                if suggestion.is_some() {
                    " An index on the filter columns reads only the matching rows."
                } else {
                    ""
                }
            ),
            vec![("Rows removed", count(removed))],
            suggestion,
        );
    }

    // Heap fetches
    if n.kind() == "Index Only Scan"
        && let Some(fetches) = n.heap_fetches.filter(|f| *f > 0.0)
    {
        let p = (fetches / n.actual_rows.unwrap_or(0.0).max(1.0) * 100.0).min(100.0);
        let sev = band(p, 0.0, 40.0, 90.0).unwrap_or(Severity::Low);
        o.add(
            Rule::HeapFetches,
            sev,
            format!("Heap fetches {}", pct(p)),
            "The index-only scan visited the table for rows the visibility map does not mark \
             all-visible. A vacuum updates the map."
                .into(),
            vec![("Heap Fetches", number(fetches))],
            table_of(n).map(Suggestion::Vacuum),
        );
    }

    // Hash spill
    if let Some(batches) = n.hash_batches.filter(|b| *b > 1.0) {
        let original = n.original_hash_batches.unwrap_or(batches);
        let grew = original < batches;
        let need = n.peak_memory_kb.unwrap_or(0.0) * batches;
        o.add(
            Rule::HashSpill,
            if grew {
                Severity::Medium
            } else {
                Severity::Low
            },
            if grew {
                format!(
                    "Hash batches grew {} → {}",
                    number(original),
                    number(batches)
                )
            } else {
                format!("Hash batches {}", number(batches))
            },
            format!(
                "The hash table did not fit in work_mem and spilled to disk in {} batches.",
                number(batches)
            ),
            vec![
                ("Hash Batches", number(batches)),
                ("Original Hash Batches", number(original)),
            ],
            Some(Suggestion::Setting {
                name: "work_mem".into(),
                value: (need > 0.0).then(|| work_mem_for(need)),
            }),
        );
    }

    // Sort spill
    let disk = n.sort_space_type.as_deref() == Some("Disk")
        || n.sort_method
            .as_deref()
            .is_some_and(|m| m.contains("external"));
    if disk {
        let used = n.sort_space_used.unwrap_or(0.0);
        o.add(
            Rule::SortSpill,
            Severity::Medium,
            format!("Sort spilled to disk ({})", bytes(used * 1024.0)),
            "The sort did not fit in work_mem. A larger work_mem, or an index on the sort key, \
             avoids the disk."
                .into(),
            vec![
                ("Sort Method", n.sort_method.clone().unwrap_or_default()),
                ("Sort Space Used", number(used)),
            ],
            Some(Suggestion::Setting {
                name: "work_mem".into(),
                value: (used > 0.0).then(|| work_mem_for(used * 2.0)),
            }),
        );
    }

    // Temp I/O (not when a spill rule already names it)
    let temp = c.buffers.temp();
    let spilled = disk || n.hash_batches.is_some_and(|b| b > 1.0);
    if temp > 0.0 && !spilled {
        o.add(
            Rule::TempIo,
            Severity::Low,
            format!("Temp I/O {}", blocks(temp)),
            "The node wrote or read temporary files.".into(),
            vec![
                ("Temp Read Blocks", number(c.buffers.temp_read)),
                ("Temp Written Blocks", number(c.buffers.temp_written)),
            ],
            Some(Suggestion::Setting {
                name: "work_mem".into(),
                value: None,
            }),
        );
    }

    // Cache misses
    let b = c.buffers;
    if b.shared_read > b.shared_hit && b.shared_read >= LARGE_READ_BLOCKS {
        o.add(
            Rule::CacheMisses,
            Severity::Low,
            format!("Cache misses {} read", blocks(b.shared_read)),
            format!(
                "Most blocks came from disk ({} read, {} hit). The cache was cold, or the \
                 relation is larger than memory.",
                blocks(b.shared_read),
                blocks(b.shared_hit)
            ),
            vec![
                ("Shared Read Blocks", number(b.shared_read)),
                ("Shared Hit Blocks", number(b.shared_hit)),
            ],
            None,
        );
    }

    // Slow I/O
    if let (Some(io), Some(ex)) = (c.io_ms, c.exclusive_ms)
        && ex >= 1.0
        && io > ex * 0.4
    {
        o.add(
            Rule::SlowIo,
            Severity::Medium,
            format!("Slow I/O {}", pct((io / ex * 100.0).min(100.0))),
            format!("{} of the node's {} went to I/O.", ms(io), ms(ex)),
            vec![("I/O time", ms(io))],
            None,
        );
    }

    // Nested loop
    if n.kind() == "Nested Loop"
        && let Some(inner) = n.plans.get(1)
        && inner.actual_loops.is_some_and(|l| l > MANY_LOOPS)
        && let (Some(inner_ms), Some(total)) = (inner.calc.total_ms, c.total_ms)
        && total > 0.0
        && inner_ms > total * 0.5
    {
        let suggestion = (inner.index.is_none())
            .then(|| index_for(inner, &[inner.filter.as_ref(), n.join_filter.as_ref()]))
            .flatten();
        o.add(
            Rule::NestedLoop,
            Severity::Medium,
            format!(
                "Nested loop ran its inner side {} times",
                count(inner.actual_loops.unwrap_or(0.0))
            ),
            format!(
                "The inner side ({}) takes {} of the loop's {}.",
                inner.label(),
                ms(inner_ms),
                ms(total)
            ),
            vec![("Inner loops", number(inner.actual_loops.unwrap_or(0.0)))],
            suggestion,
        );
    }

    // Worker shortfall
    if let (Some(planned), Some(launched)) = (n.workers_planned, n.workers_launched)
        && launched < planned
    {
        o.add(
            Rule::WorkerShortfall,
            Severity::Low,
            format!("Workers {} of {}", number(launched), number(planned)),
            "Fewer parallel workers started than were planned. The server ran out of worker \
             slots."
                .into(),
            vec![
                ("Workers Planned", number(planned)),
                ("Workers Launched", number(launched)),
            ],
            Some(Suggestion::Setting {
                name: "max_parallel_workers".into(),
                value: None,
            }),
        );
    }

    // Lossy bitmap
    if let Some(lossy) = n.lossy_heap_blocks.filter(|l| *l > 0.0) {
        o.add(
            Rule::LossyBitmap,
            Severity::Low,
            format!("Lossy bitmap {} blocks", count(lossy)),
            "The bitmap did not fit in work_mem, so every row of a lossy block was rechecked."
                .into(),
            vec![("Lossy Heap Blocks", number(lossy))],
            Some(Suggestion::Setting {
                name: "work_mem".into(),
                value: None,
            }),
        );
    }

    // Memoize misses
    if n.kind() == "Memoize" {
        let hits = n.cache_hits.unwrap_or(0.0);
        let misses = n.cache_misses.unwrap_or(0.0);
        let evictions = n.cache_evictions.unwrap_or(0.0);
        let overflows = n.cache_overflows.unwrap_or(0.0);
        if misses > hits || evictions > 0.0 || overflows > 0.0 {
            o.add(
                Rule::MemoizeMisses,
                Severity::Low,
                format!(
                    "Memoize hit rate {}",
                    pct(hits / (hits + misses).max(1.0) * 100.0)
                ),
                "The cache saved few lookups, or ran out of room.".into(),
                vec![
                    ("Cache Hits", number(hits)),
                    ("Cache Misses", number(misses)),
                    ("Cache Evictions", number(evictions)),
                    ("Cache Overflows", number(overflows)),
                ],
                None,
            );
        }
    }

    // Disabled node
    let child_disabled: f64 = n.plans.iter().filter_map(|c| c.disabled_nodes).sum();
    if n.disabled == Some(true) || n.disabled_nodes.is_some_and(|d| d > child_disabled) {
        o.add(
            Rule::DisabledNode,
            Severity::Info,
            "Disabled node".into(),
            "An enable_* setting is off, and the planner used this node anyway.".into(),
            vec![],
            None,
        );
    }

    // High startup cost under a Limit
    if n.kind() == "Limit"
        && let Some(child) = n.plans.first()
        && let (Some(start), Some(total)) = (child.startup_cost, child.total_cost)
        && total > 0.0
        && start > total * 0.5
    {
        o.out.push(Finding {
            rule: Rule::HighStartupCost,
            severity: Severity::Low,
            node: Some(child.calc.id),
            title: format!("High startup cost {}", pct(start / total * 100.0)),
            hint: "The node under the Limit does most of its work before its first row, so the \
                   Limit saves little."
                .into(),
            evidence: vec![
                ("Startup Cost".into(), number(start)),
                ("Total Cost".into(), number(total)),
            ],
            suggestion: None,
        });
    }
}

fn whole(
    out: &mut Vec<Finding>,
    rule: Rule,
    severity: Severity,
    title: String,
    hint: &str,
    evidence: Vec<(&str, String)>,
    suggestion: Option<Suggestion>,
) {
    out.push(Finding {
        rule,
        severity,
        node: None,
        title,
        hint: hint.to_string(),
        evidence: evidence
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
        suggestion,
    });
}

fn plan_rules(plan: &PgPlan, out: &mut Vec<Finding>) {
    let s = &plan.summary;
    let exec = plan.execution_ms.filter(|e| *e > 0.0);

    if let (Some(jit), Some(exec)) = (plan.jit_ms(), exec)
        && let Some(sev) = band(jit / exec * 100.0, 10.0, 40.0, 90.0)
    {
        whole(
            out,
            Rule::Jit,
            sev,
            format!("JIT {}", pct(jit / exec * 100.0)),
            "JIT compilation took a large share of the execution. For a short query it costs more \
             than it saves.",
            vec![("JIT total", ms(jit))],
            Some(Suggestion::Setting {
                name: "jit".into(),
                value: Some("off".into()),
            }),
        );
    }

    if let (Some(planning), Some(exec)) = (plan.planning_ms, exec)
        && planning > exec
    {
        whole(
            out,
            Rule::PlanningTime,
            Severity::Low,
            format!("Planning {} over execution {}", ms(planning), ms(exec)),
            "Planning took longer than execution. A prepared statement plans once.",
            vec![("Planning Time", ms(planning))],
            None,
        );
    }

    let triggers = plan.trigger_ms();
    if let Some(exec) = exec
        && let Some(sev) = band(triggers / exec * 100.0, 10.0, 40.0, 100.0)
    {
        whole(
            out,
            Rule::Triggers,
            sev,
            format!("Triggers {}", pct(triggers / exec * 100.0)),
            "Triggers took a large share of the execution. Their time is outside the plan tree.",
            vec![("Trigger time", ms(triggers))],
            None,
        );
    }

    if let (Some(exec), Some(root)) = (exec, plan.root.calc.total_ms) {
        let gap = exec - root - triggers - plan.jit_ms().unwrap_or(0.0);
        if gap >= 10.0 && gap >= exec * 0.25 {
            whole(
                out,
                Rule::UnaccountedTime,
                Severity::Medium,
                format!("Unaccounted time {}", ms(gap)),
                "The plan tree does not account for this time. Lock waits are the usual cause: \
                 see Activity.",
                vec![("Execution Time", ms(exec)), ("Plan tree", ms(root))],
                None,
            );
        }
    }

    if s.analyzed && s.has_buffers && !s.io_timing && s.buffers.shared_read > 0.0 {
        whole(
            out,
            Rule::IoTimingOff,
            Severity::Info,
            "I/O timing is off".into(),
            "track_io_timing is off, so no rule can say how much time went to reads.",
            vec![],
            None,
        );
    }
}
