//! SQL Server showplan XML (`SET SHOWPLAN_XML`, `SET STATISTICS XML`) read into the plan
//! analyzer's model, so the analyzer draws it with the views of a PostgreSQL plan.
//!
//! - this module: the reader, and the figures of each operator
//! - [`findings`]: the rules of a showplan. The PostgreSQL rules never run on one
//! - [`xml`]: the XML tree, the indented display text, one statement as a showplan of its own
//! - [`redact`]: the literals of a statement and its showplan, replaced by `$n`
//!
//! **The mapping.** One `RelOp` is one [`PgNode`]. The shared fields hold what both engines have:
//! the operator, the object, the estimated rows of one execution, the subtree cost and the
//! executions. [`Operator`] holds the rest, and every field the detail pane shows, under SQL
//! Server's words. One `QueryPlan` is one [`PgPlan`] with [`Engine::SqlServer`], so a batch gives
//! several. [`pg::plan::enrich`](crate::pg::plan::enrich) does not run: its loops, its workers and
//! its cumulative buffers are PostgreSQL's. The figures here follow the showplan:
//!
//! - **Counters are per thread.** Rows, reads, CPU time and executions are summed. The elapsed
//!   time is the slowest thread's.
//! - **Elapsed time.** A row-mode operator's time includes its children. A batch-mode operator's
//!   time is its own. The own time of a row-mode operator is its time minus the inclusive time of
//!   its children, never negative. On both sides of an exchange the threads run at the same time,
//!   so that figure is an approximation in a parallel plan.
//! - **Executions.** Outside the inner side of a loop, each thread of a parallel operator runs it
//!   once, and together they are one execution. `EstimateRows` is for one execution.
//! - **Reads** are the operator's own, in pages of 8 kB.
//! - **An estimated plan** has no rows, no time and no reads: each is `None`. The cost ranks it.

pub mod findings;
pub mod redact;
#[cfg(test)]
mod tests;
pub mod xml;

use crate::pg::plan::enrich::{Calc, Direction, Estimate, Summary};
use crate::pg::plan::findings::{bytes, count, ms};
use crate::pg::plan::model::{Engine, Group, PgNode, PgPlan, number};
use xml::Element;

/// What a showplan says of one operator and PostgreSQL's fields cannot hold.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Operator {
    /// The line under the label.
    pub detail: Option<String>,
    /// Every field, in display form, under SQL Server's words.
    pub fields: Vec<(Group, String, String)>,
    /// It ran in batch mode: its time does not include its children's.
    pub batch: bool,
    /// A lookup of the base table for each row of an index (`Lookup="1"`, or a RID lookup).
    pub lookup: bool,
    /// The estimated executions: the rebinds, the rewinds and the first one.
    pub est_executions: f64,
    /// The executions the counters name, as one for a parallel operator that each thread ran once.
    pub executions: Option<f64>,
    /// The optimizer lowered the estimate because a `TOP` or an `EXISTS` can stop early.
    pub row_goal: bool,
    /// The time the showplan gives, inclusive in row mode and own in batch mode.
    pub elapsed_ms: Option<f64>,
    /// The time with every operator below it.
    inclusive_ms: f64,
    pub reads: Option<Reads>,
    pub output: Vec<String>,
    pub warnings: Vec<Warning>,
}

/// Pages of 8 kB, over every thread.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Reads {
    /// Pages read from the buffer cache, with the ones a physical read put there.
    pub logical: f64,
    /// Pages read from the disk.
    pub physical: f64,
}

/// One `Warnings` entry of an operator or of the statement.
#[derive(Clone, Debug, PartialEq)]
pub struct Warning {
    pub kind: WarningKind,
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WarningKind {
    NoJoinPredicate,
    Spill,
    NoStatistics,
    /// A type conversion. `seek`: it can prevent an index seek, else it affects the row estimate.
    Conversion {
        seek: bool,
        implicit: bool,
    },
    /// Shown as a field. No rule reads it.
    Other,
}

/// What the showplan says of the whole statement.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Statement {
    /// `StatementText`. The server cuts a long one.
    pub text: String,
    pub cpu_ms: Option<f64>,
    /// The degree of parallelism the statement ran with.
    pub dop: Option<f64>,
    pub granted_kb: Option<f64>,
    pub used_kb: Option<f64>,
    /// The reads of every operator. `None` when no operator names any.
    pub reads: Option<Reads>,
    pub missing: Vec<MissingIndex>,
    pub warnings: Vec<Warning>,
}

/// One index the optimizer asked for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MissingIndex {
    /// The optimizer's own figure: how much of the statement's cost the index would save, percent.
    pub impact: f64,
    pub table: String,
    /// The `CREATE INDEX` statement, built from the showplan's columns.
    pub sql: String,
}

/// The text is showplan XML: the analyzer reads it here.
pub fn is_showplan(raw: &str) -> bool {
    xml::document(raw).is_some()
}

/// Every statement with a plan in one showplan document, or in several one after the other.
/// Never an empty list.
pub fn read(raw: &str) -> Result<Vec<PgPlan>, String> {
    let root = xml::parse(raw)?;
    let mut out = Vec::new();
    statements(&root, None, &mut out);
    if out.is_empty() {
        return Err("the showplan has no statement with a plan".into());
    }
    Ok(out)
}

fn statements(e: &Element, stmt: Option<&Element>, out: &mut Vec<PgPlan>) {
    for c in &e.children {
        if c.tag == "QueryPlan" {
            if let Some(root) = c.child("RelOp") {
                out.push(plan(c, root, stmt));
            }
        } else {
            let stmt = if c.tag.starts_with("Stmt") {
                Some(c)
            } else {
                stmt
            };
            statements(c, stmt, out);
        }
    }
}

fn plan(query: &Element, root: &Element, stmt: Option<&Element>) -> PgPlan {
    let mut next = 0;
    let mut root = node(root, None, 0, false, &mut next);
    let times = query.child("QueryTimeStats");
    let memory = query.child("MemoryGrantInfo");
    let kb = |k: &str| memory.and_then(|m| m.num(k));
    let mut st = Statement {
        text: stmt
            .and_then(|s| s.attr("StatementText"))
            .unwrap_or_default()
            .trim()
            .to_string(),
        cpu_ms: times.and_then(|t| t.num("CpuTime")),
        dop: query.num("DegreeOfParallelism"),
        granted_kb: kb("GrantedMemory"),
        used_kb: kb("MaxUsedMemory"),
        reads: None,
        missing: query
            .child("MissingIndexes")
            .map(missing_indexes)
            .unwrap_or_default(),
        warnings: query.child("Warnings").map(warnings).unwrap_or_default(),
    };
    let mut fields = statement_fields(query, stmt, &st);
    if let Some(op) = root.showplan.as_mut() {
        fields.append(&mut op.fields);
        op.fields = fields;
    }
    let mut s = Summary {
        execution_ms: times.and_then(|t| t.num("ElapsedTime")),
        ..Summary::default()
    };
    if s.execution_ms.is_none() {
        s.execution_ms = root
            .showplan
            .as_ref()
            .filter(|o| o.elapsed_ms.is_some())
            .map(|o| o.inclusive_ms);
    }
    s.execution_ms = s.execution_ms.filter(|v| *v > 0.0);
    for n in root.walk() {
        s.nodes += 1;
        s.analyzed |= n.actual_loops.is_some();
        let c = &n.calc;
        if let Some(own) = c.exclusive_ms
            && (s.slowest.is_none() || own > s.max_exclusive_ms)
        {
            s.max_exclusive_ms = own;
            s.slowest = Some(c.id);
        }
        if let Some(cost) = c.exclusive_cost
            && (s.costliest.is_none() || cost > s.max_exclusive_cost)
        {
            s.max_exclusive_cost = cost;
            s.costliest = Some(c.id);
        }
        if let Some(rows) = c.rows.or(c.plan_rows)
            && (s.largest.is_none() || rows > s.max_rows)
        {
            s.max_rows = rows;
            s.largest = Some(c.id);
        }
        if let Some(r) = n.showplan.as_ref().and_then(|o| o.reads) {
            let all = st.reads.get_or_insert_default();
            all.logical += r.logical;
            all.physical += r.physical;
        }
    }
    if let Some(total) = s.execution_ms {
        percent(&mut root, total);
    }
    PgPlan {
        root,
        planning_ms: query.num("CompileTime"),
        execution_ms: s.execution_ms,
        summary: s,
        engine: Engine::SqlServer,
        statement: Some(Box::new(st)),
        ..PgPlan::default()
    }
}

fn percent(n: &mut PgNode, total: f64) {
    n.calc.exclusive_pct = n.calc.exclusive_ms.map(|v| v / total * 100.0);
    for c in &mut n.plans {
        percent(c, total);
    }
}

/// A name without its brackets: `[dbo]` is `dbo`, `[a]]b]` is `a]b`.
fn bare(name: &str) -> String {
    match name.strip_prefix('[').and_then(|n| n.strip_suffix(']')) {
        Some(inner) => inner.replace("]]", "]"),
        None => name.to_string(),
    }
}

/// A `ColumnReference` as `alias.column`, `table.column` or `Expr1002`.
fn column(e: &Element) -> String {
    let name = bare(e.attr("Column").unwrap_or("?"));
    match e.attr("Alias").or(e.attr("Table")) {
        Some(of) => format!("{}.{name}", bare(of)),
        None => name,
    }
}

fn columns(e: &Element) -> Vec<String> {
    e.all("ColumnReference").map(column).collect()
}

/// The text of the expressions directly in `e`.
fn scalar(e: &Element) -> Option<String> {
    let all: Vec<&str> = e
        .all("ScalarOperator")
        .filter_map(|s| s.attr("ScalarString"))
        .collect();
    (!all.is_empty()).then(|| all.join(", "))
}

/// The operators directly below `e`, in order. The elements between two operators are not levels.
fn below<'a>(e: &'a Element, out: &mut Vec<&'a Element>) {
    for c in &e.children {
        if c.tag == "RelOp" {
            out.push(c);
        } else {
            below(c, out);
        }
    }
}

/// The elements of a `RelOp` that are not its physical operator.
const COMMON: &[&str] = &[
    "OutputList",
    "Warnings",
    "MemoryFractions",
    "RunTimeInformation",
    "RunTimePartitionSummary",
    "InternalInfo",
];

/// The sums of one operator's `RunTimeCountersPerThread`.
#[derive(Default)]
struct Counters {
    rows: f64,
    rows_read: Option<f64>,
    executions: f64,
    /// The threads that ran the operator, and the most times one did.
    threads: usize,
    most: f64,
    elapsed: Option<f64>,
    cpu: Option<f64>,
    reads: Option<Reads>,
    ahead: Option<f64>,
    lob: Option<f64>,
    mode: Option<String>,
}

fn counters(e: &Element) -> Option<Counters> {
    let info = e.child("RunTimeInformation")?;
    let mut out = Counters::default();
    let mut any = false;
    let add = |sum: &mut Option<f64>, v: Option<f64>| {
        if let Some(v) = v {
            *sum = Some(sum.unwrap_or(0.0) + v);
        }
    };
    for t in info.all("RunTimeCountersPerThread") {
        any = true;
        out.rows += t.num("ActualRows").unwrap_or(0.0);
        add(&mut out.rows_read, t.num("ActualRowsRead"));
        let runs = t.num("ActualExecutions").unwrap_or(0.0);
        out.executions += runs;
        out.threads += usize::from(runs > 0.0);
        out.most = out.most.max(runs);
        if let Some(v) = t.num("ActualElapsedms") {
            out.elapsed = Some(out.elapsed.map_or(v, |m: f64| m.max(v)));
        }
        add(&mut out.cpu, t.num("ActualCPUms"));
        let (logical, physical) = (t.num("ActualLogicalReads"), t.num("ActualPhysicalReads"));
        if logical.is_some() || physical.is_some() {
            let r = out.reads.get_or_insert_default();
            r.logical += logical.unwrap_or(0.0);
            r.physical += physical.unwrap_or(0.0);
        }
        add(&mut out.ahead, t.num("ActualReadAheads"));
        add(&mut out.lob, t.num("ActualLobLogicalReads"));
        // the thread that coordinates can name no mode, or the plan's
        if runs > 0.0 || out.mode.is_none() {
            out.mode = t
                .attr("ActualExecutionMode")
                .map(str::to_string)
                .or(out.mode.take());
        }
    }
    any.then_some(out)
}

/// The inner side of a loop: the operators that run once for each row of the outer side.
fn is_inner(kind: &str, child: usize) -> bool {
    match kind {
        "Nested Loops" => child >= 1,
        "Adaptive Join" => child >= 2,
        _ => false,
    }
}

fn node(e: &Element, parent: Option<usize>, depth: usize, inner: bool, next: &mut usize) -> PgNode {
    let id = *next;
    *next += 1;
    let physical = e.attr("PhysicalOp").unwrap_or("?").to_string();
    let logical = e.attr("LogicalOp").unwrap_or_default().to_string();
    let mut inputs = Vec::new();
    below(e, &mut inputs);
    let plans: Vec<PgNode> = inputs
        .into_iter()
        .enumerate()
        .map(|(i, c)| {
            let inner = inner || is_inner(&physical, i);
            node(c, Some(id), depth + 1, inner, next)
        })
        .collect();

    let body = e
        .children
        .iter()
        .find(|c| !COMMON.contains(&c.tag.as_str()));
    let object = body.and_then(|b| b.child("Object"));
    let part = |k: &str| object.and_then(|o| o.attr(k)).map(bare);
    let lookup = body.is_some_and(|b| b.flag("Lookup")) || physical == "RID Lookup";
    let kind = if lookup && physical != "RID Lookup" {
        "Key Lookup".to_string()
    } else {
        physical.clone()
    };

    let est_rows = e.num("EstimateRows");
    let est_executions =
        1.0 + e.num("EstimateRebinds").unwrap_or(0.0) + e.num("EstimateRewinds").unwrap_or(0.0);
    let run = counters(e);
    let executions = run.as_ref().map(|r| {
        if !inner && r.threads > 1 && r.most <= 1.0 {
            1.0
        } else {
            r.executions
        }
    });
    let mode = run
        .as_ref()
        .and_then(|r| r.mode.as_deref())
        .or(e.attr("EstimatedExecutionMode"));
    let batch = mode == Some("Batch");
    let elapsed = run.as_ref().and_then(|r| r.elapsed);
    let children_ms: f64 = plans
        .iter()
        .filter_map(|c| c.showplan.as_ref())
        .map(|o| o.inclusive_ms)
        .sum();
    let (own_ms, inclusive_ms) = match elapsed {
        Some(t) if batch => (Some(t), t + children_ms),
        Some(t) => (Some((t - children_ms).max(0.0)), t),
        None => (None, children_ms),
    };
    let cost = e.num("EstimatedTotalSubtreeCost");
    let own_cost =
        cost.map(|c| (c - plans.iter().filter_map(|p| p.total_cost).sum::<f64>()).max(0.0));

    let ran = executions.filter(|x| *x > 0.0);
    let rows = run.as_ref().map(|r| r.rows);
    // A broadcast gives each thread every row, so its rows count each one once per thread: they
    // say nothing of the estimate.
    let broadcast = body.and_then(|b| b.attr("PartitioningType")) == Some("Broadcast");
    let estimate = match (rows, ran, est_rows) {
        (Some(rows), Some(x), Some(est)) if !broadcast => {
            let actual = rows / x;
            let (a, p) = (actual.max(1.0), est.max(1.0));
            Some(if actual > est {
                Estimate {
                    factor: a / p,
                    direction: Direction::Under,
                }
            } else if actual < est {
                Estimate {
                    factor: p / a,
                    direction: Direction::Over,
                }
            } else {
                Estimate {
                    factor: 1.0,
                    direction: Direction::Exact,
                }
            })
        }
        _ => None,
    };
    let removed = run
        .as_ref()
        .and_then(|r| r.rows_read.map(|read| ((read - r.rows).max(0.0), read)));

    let output = e.child("OutputList").map(columns).unwrap_or_default();
    let warned = e.child("Warnings").map(warnings).unwrap_or_default();

    let mut f: Vec<(Group, String, String)> = Vec::new();
    let mut add = |g: Group, k: &str, v: Option<String>| {
        if let Some(v) = v.filter(|v| !v.is_empty()) {
            f.push((g, k.to_string(), v));
        }
    };
    let num = |v: Option<f64>| v.map(count);
    let small = |v: Option<f64>| v.map(cost_text);
    add(Group::General, "Physical operator", Some(physical.clone()));
    add(Group::General, "Logical operator", Some(logical.clone()));
    add(Group::General, "Execution mode", mode.map(str::to_string));
    for k in ["Database", "Schema", "Table", "Index", "Alias", "Storage"] {
        add(Group::General, k, part(k));
    }
    if e.flag("Parallel") {
        add(Group::General, "Parallel", Some("yes".into()));
    }
    add(
        Group::General,
        "Scan direction",
        body.and_then(|b| b.attr("ScanDirection"))
            .map(str::to_string),
    );
    add(
        Group::General,
        "Operator id",
        e.attr("NodeId").map(str::to_string),
    );
    add(Group::Cost, "Own cost", small(own_cost));
    add(Group::Cost, "Subtree cost", small(cost));
    add(Group::Cost, "I/O cost", small(e.num("EstimateIO")));
    add(Group::Cost, "CPU cost", small(e.num("EstimateCPU")));

    let mut detail = None;
    let mut conditions =
        |k: &str, v: Option<String>, add: &mut dyn FnMut(Group, &str, Option<String>)| {
            if detail.is_none() {
                detail.clone_from(&v);
            }
            add(Group::Conditions, k, v);
        };
    if let Some(b) = body {
        let list = |tag: &str| {
            b.child(tag)
                .map(|c| columns(c).join(", "))
                .filter(|s| !s.is_empty())
        };
        let text = |tag: &str| b.child(tag).and_then(scalar);
        let seek = b.child("SeekPredicates").map(seek_text);
        conditions("Seek predicate", seek.filter(|s| !s.is_empty()), &mut add);
        conditions("Build keys", list("HashKeysBuild"), &mut add);
        conditions("Probe keys", list("HashKeysProbe"), &mut add);
        conditions("Outer join columns", list("OuterSideJoinColumns"), &mut add);
        conditions("Inner join columns", list("InnerSideJoinColumns"), &mut add);
        conditions("Predicate", text("Predicate"), &mut add);
        conditions("Build residual", text("BuildResidual"), &mut add);
        conditions("Probe residual", text("ProbeResidual"), &mut add);
        conditions("Residual", text("Residual"), &mut add);
        conditions("Order by", b.child("OrderBy").map(order_text), &mut add);
        conditions("Group by", list("GroupBy"), &mut add);
        conditions("Top", text("TopExpression"), &mut add);
        conditions("Outer references", list("OuterReferences"), &mut add);
        conditions("Partition columns", list("PartitionColumns"), &mut add);
        conditions(
            "Computes",
            b.child("DefinedValues").and_then(computed),
            &mut add,
        );
    }
    add(Group::Conditions, "Output columns", Some(output.join(", ")));

    add(Group::Rows, "Estimated rows, one execution", num(est_rows));
    add(
        Group::Rows,
        "Estimated executions",
        Some(number(est_executions)),
    );
    add(
        Group::Rows,
        "Estimated rows to read",
        num(e.num("EstimatedRowsRead")),
    );
    let row_goal = e.num("EstimateRowsWithoutRowGoal");
    add(
        Group::Rows,
        "Estimated rows without the row goal",
        num(row_goal),
    );
    add(
        Group::Rows,
        "Estimated row size",
        e.num("AvgRowSize").map(bytes),
    );
    if let Some(r) = &run {
        add(Group::Rows, "Actual rows", Some(count(r.rows)));
        add(Group::Rows, "Actual rows read", num(r.rows_read));
        add(
            Group::Rows,
            "Executions, all threads",
            Some(count(r.executions)),
        );
        add(Group::Rows, "Threads", Some(r.threads.to_string()));
        let scope = if batch { "own" } else { "with children" };
        add(Group::Time, &format!("Elapsed, {scope}"), r.elapsed.map(ms));
        add(Group::Time, &format!("CPU, {scope}"), r.cpu.map(ms));
        add(
            Group::Io,
            "Logical reads",
            r.reads.map(|r| pages(r.logical)),
        );
        add(
            Group::Io,
            "Physical reads",
            r.reads.map(|r| pages(r.physical)),
        );
        add(Group::Io, "Read-ahead reads", r.ahead.map(pages));
        add(Group::Io, "LOB logical reads", r.lob.map(pages));
    }
    for w in &warned {
        add(Group::Warnings, "Warning", Some(w.text.clone()));
    }

    let detail = detail.or_else(|| Some(logical).filter(|l| !l.is_empty() && *l != kind));
    PgNode {
        node_type: Some(kind),
        relation: part("Table"),
        schema: part("Schema"),
        alias: part("Alias"),
        index: part("Index"),
        plan_rows: est_rows,
        total_cost: cost,
        actual_loops: run.as_ref().map(|r| r.executions),
        calc: Calc {
            id,
            depth,
            parent,
            processes: 1.0,
            total_ms: elapsed.map(|_| inclusive_ms),
            exclusive_ms: own_ms,
            exclusive_cost: own_cost,
            rows,
            plan_rows: est_rows.map(|r| r * ran.unwrap_or(est_executions)),
            estimate,
            removed: removed.map(|(gone, _)| gone),
            removed_pct: removed
                .filter(|(_, read)| *read > 0.0)
                .map(|(gone, read)| gone / read * 100.0),
            ..Calc::default()
        },
        showplan: Some(Box::new(Operator {
            detail,
            fields: f,
            batch,
            lookup,
            est_executions,
            executions,
            row_goal: row_goal.is_some(),
            elapsed_ms: elapsed,
            inclusive_ms,
            reads: run.as_ref().and_then(|r| r.reads),
            output,
            warnings: warned,
        })),
        plans,
        ..PgNode::default()
    }
}

/// A cost: SQL Server's unit is small, so it keeps four significant digits.
pub fn cost_text(v: f64) -> String {
    if v == 0.0 || v.abs() >= 1000.0 {
        return number(v.round());
    }
    let places = (3 - v.abs().log10().floor() as i32).clamp(0, 9) as usize;
    let s = format!("{v:.places$}");
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        s
    }
}

/// Pages as a count and a size: `1,280 pages · 10 MB`.
pub fn pages(v: f64) -> String {
    if v == 1.0 {
        return format!("1 page · {}", bytes(8192.0));
    }
    format!("{} pages · {}", count(v), bytes(v * 8192.0))
}

/// `SeekPredicates`: `id = (1) AND at >= @from`, one part for each seek, joined with `OR`.
fn seek_text(e: &Element) -> String {
    fn keys(e: &Element, out: &mut Vec<String>) {
        for c in &e.children {
            match c.tag.as_str() {
                "Prefix" | "StartRange" | "EndRange" => {
                    let op = match c.attr("ScanType") {
                        Some("EQ") | None => "=",
                        Some("GE") => ">=",
                        Some("GT") => ">",
                        Some("LE") => "<=",
                        Some("LT") => "<",
                        Some("NE") => "<>",
                        Some(other) => other,
                    };
                    let names = c.child("RangeColumns").map(columns).unwrap_or_default();
                    let values: Vec<&str> = c
                        .child("RangeExpressions")
                        .map(|r| {
                            r.all("ScalarOperator")
                                .filter_map(|s| s.attr("ScalarString"))
                                .collect()
                        })
                        .unwrap_or_default();
                    if names.len() == values.len() {
                        let pairs = names.iter().zip(values);
                        out.extend(pairs.map(|(n, v)| format!("{n} {op} {v}")));
                    } else {
                        out.push(format!("{} {op} {}", names.join(", "), values.join(", ")));
                    }
                }
                "IsNotNull" => {
                    out.extend(columns(c).iter().map(|n| format!("{n} IS NOT NULL")));
                }
                _ => keys(c, out),
            }
        }
    }
    // one `SeekKeys` (or an old `SeekPredicate`) is one seek of the index
    fn seeks(e: &Element, out: &mut Vec<String>) {
        for c in &e.children {
            if matches!(c.tag.as_str(), "SeekKeys" | "SeekPredicate") {
                let mut parts = Vec::new();
                keys(c, &mut parts);
                if !parts.is_empty() {
                    out.push(parts.join(" AND "));
                }
            } else {
                seeks(c, out);
            }
        }
    }
    let mut all = Vec::new();
    seeks(e, &mut all);
    all.join(" OR ")
}

fn order_text(e: &Element) -> String {
    e.all("OrderByColumn")
        .flat_map(|c| {
            let desc = if c.attr("Ascending").is_some() && !c.flag("Ascending") {
                " DESC"
            } else {
                ""
            };
            columns(c).into_iter().map(move |n| format!("{n}{desc}"))
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// The values an operator computes: `Expr1004 = COUNT(*)`.
fn computed(e: &Element) -> Option<String> {
    let all: Vec<String> = e
        .all("DefinedValue")
        .filter_map(|d| Some(format!("{} = {}", columns(d).join(", "), scalar(d)?)))
        .collect();
    (!all.is_empty()).then(|| all.join(", "))
}

fn warnings(e: &Element) -> Vec<Warning> {
    let mut out = Vec::new();
    let mut add = |kind, text: String| out.push(Warning { kind, text });
    if e.flag("NoJoinPredicate") {
        add(
            WarningKind::NoJoinPredicate,
            "The join has no join predicate.".into(),
        );
    }
    if e.flag("UnmatchedIndexes") {
        add(
            WarningKind::Other,
            "A filtered index was not used, because the query has a parameter.".into(),
        );
    }
    for c in &e.children {
        let kb = |k: &str| c.num(k).map(|v| bytes(v * 1024.0));
        match c.tag.as_str() {
            "SpillToTempDb" => {
                let mut text = "The operator spilled to tempdb".to_string();
                if let Some(level) = c.num("SpillLevel") {
                    text.push_str(&format!(", level {}", number(level)));
                }
                if let Some(n) = c.num("SpilledThreadCount") {
                    text.push_str(&format!(", on {} thread(s)", number(n)));
                }
                text.push('.');
                add(WarningKind::Spill, text);
            }
            "SortSpillDetails" | "HashSpillDetails" | "ExchangeSpillDetails" => {
                let what = match c.tag.as_str() {
                    "SortSpillDetails" => "The sort",
                    "HashSpillDetails" => "The hash",
                    _ => "The exchange",
                };
                let mut parts = Vec::new();
                for (k, label) in [
                    ("WritesToTempDb", "written to tempdb"),
                    ("ReadsFromTempDb", "read from tempdb"),
                ] {
                    if let Some(v) = c.num(k) {
                        parts.push(format!("{} {label}", pages(v)));
                    }
                }
                for (k, label) in [
                    ("GrantedMemoryKb", "memory granted"),
                    ("UsedMemoryKb", "memory used"),
                ] {
                    if let Some(v) = kb(k) {
                        parts.push(format!("{v} {label}"));
                    }
                }
                add(
                    WarningKind::Spill,
                    format!("{what} spilled: {}.", parts.join(", ")),
                );
            }
            "ColumnsWithNoStatistics" => add(
                WarningKind::NoStatistics,
                format!("No statistics on {}.", columns(c).join(", ")),
            ),
            "ColumnsWithStaleStatistics" => add(
                WarningKind::Other,
                format!("Old statistics on {}.", columns(c).join(", ")),
            ),
            "PlanAffectingConvert" => {
                let expression = c.attr("Expression").unwrap_or_default();
                let seek = c.attr("ConvertIssue") == Some("Seek Plan");
                let effect = if seek {
                    "can prevent an index seek"
                } else {
                    "can affect the row estimate"
                };
                add(
                    WarningKind::Conversion {
                        seek,
                        implicit: expression.contains("CONVERT_IMPLICIT"),
                    },
                    format!("A type conversion {effect}: {expression}"),
                );
            }
            "MemoryGrantWarning" => {
                let sizes: Vec<String> = [
                    ("RequestedMemory", "requested"),
                    ("GrantedMemory", "granted"),
                    ("MaxUsedMemory", "used at most"),
                ]
                .into_iter()
                .filter_map(|(k, label)| Some(format!("{} {label}", kb(k)?)))
                .collect();
                add(
                    WarningKind::Other,
                    format!(
                        "Memory grant: {} ({}).",
                        c.attr("GrantWarningKind").unwrap_or("warning"),
                        sizes.join(", ")
                    ),
                );
            }
            "Wait" => add(
                WarningKind::Other,
                format!(
                    "The operator waited on {} for {}.",
                    c.attr("WaitType").unwrap_or("?"),
                    ms(c.num("WaitTime").unwrap_or(0.0))
                ),
            ),
            _ => {}
        }
    }
    out
}

fn missing_indexes(e: &Element) -> Vec<MissingIndex> {
    let q = super::quote_ident;
    let mut out = Vec::new();
    for group in e.all("MissingIndexGroup") {
        for index in group.all("MissingIndex") {
            let name = |k: &str| index.attr(k).map(bare);
            let of = |usage: &str| -> Vec<String> {
                index
                    .all("ColumnGroup")
                    .filter(|g| g.attr("Usage") == Some(usage))
                    .flat_map(|g| g.all("Column"))
                    .filter_map(|c| c.attr("Name"))
                    .map(bare)
                    .collect()
            };
            // the equality columns come first in the key, as the optimizer's figures assume
            let mut key = of("EQUALITY");
            key.extend(of("INEQUALITY"));
            let include = of("INCLUDE");
            let Some(table) = name("Table").filter(|_| !key.is_empty()) else {
                continue;
            };
            let list = |c: &[String]| c.iter().map(|c| q(c)).collect::<Vec<_>>().join(", ");
            let full: Vec<String> = [name("Database"), name("Schema"), Some(table.clone())]
                .into_iter()
                .flatten()
                .map(|n| q(&n))
                .collect();
            // SQL Server needs a name, of at most 128 characters
            let index_name: String = format!("IX_{table}_{}", key.join("_"))
                .chars()
                .take(128)
                .collect();
            let mut sql = format!(
                "CREATE NONCLUSTERED INDEX {} ON {} ({})",
                q(&index_name),
                full.join("."),
                list(&key)
            );
            if !include.is_empty() {
                sql.push_str(&format!(" INCLUDE ({})", list(&include)));
            }
            sql.push(';');
            out.push(MissingIndex {
                impact: group.num("Impact").unwrap_or(0.0),
                table,
                sql,
            });
        }
    }
    out
}

/// The statement's own fields, shown on the root operator.
fn statement_fields(
    query: &Element,
    stmt: Option<&Element>,
    st: &Statement,
) -> Vec<(Group, String, String)> {
    let of = |k: &str| stmt.and_then(|s| s.attr(k)).map(str::to_string);
    let kb = |v: f64| bytes(v * 1024.0);
    let mut out = Vec::new();
    let mut add = |k: &str, v: Option<String>| {
        if let Some(v) = v.filter(|v| !v.is_empty()) {
            out.push((Group::Statement, k.to_string(), v));
        }
    };
    add("Statement", Some(st.text.clone()));
    add("Type", of("StatementType"));
    add("Optimization", of("StatementOptmLevel"));
    add("Early stop", of("StatementOptmEarlyAbortReason"));
    add("Estimator version", of("CardinalityEstimationModelVersion"));
    add("CPU", st.cpu_ms.map(ms));
    add("Degree of parallelism", st.dop.map(number));
    add(
        "Not parallel because",
        query.attr("NonParallelPlanReason").map(str::to_string),
    );
    add("Memory granted", st.granted_kb.map(kb));
    add("Memory used", st.used_kb.map(kb));
    if let Some(waits) = query.child("WaitStats") {
        let list: Vec<String> = waits
            .all("Wait")
            .filter_map(|w| {
                Some(format!(
                    "{} {}",
                    w.attr("WaitType")?,
                    ms(w.num("WaitTimeMs")?)
                ))
            })
            .collect();
        add("Waits", Some(list.join(", ")));
    }
    if let Some(list) = query.child("ParameterList") {
        for p in list.all("ColumnReference") {
            let name = bare(p.attr("Column").unwrap_or("?"));
            for (k, label) in [
                ("ParameterCompiledValue", "compiled with"),
                ("ParameterRuntimeValue", "ran with"),
            ] {
                add(&format!("{name} {label}"), p.attr(k).map(str::to_string));
            }
        }
    }
    for w in &st.warnings {
        add("Warning", Some(w.text.clone()));
    }
    out
}
