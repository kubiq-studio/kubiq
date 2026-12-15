//! The enrichment pass, ported from pev2's `plan-service.ts` (`processNode`, `calculateActuals`,
//! `calculateExclusives`, `calculatePlannerEstimate`).
//!
//! - **Time.** PostgreSQL reports `Actual Total Time` per loop, and a parallel node's loops are
//!   spread over the leader and its workers. The node's time is `time × loops ÷ processes`, where
//!   the processes are the `Workers Launched` of the Gather above it (else `Workers Planned`),
//!   plus one. The exclusive time is that minus the time of every direct child, except an
//!   `InitPlan`, whose time PostgreSQL does not add to its parent. Never negative.
//! - **CTE.** A CTE's own plan (`Subplan Name: CTE w`) runs inside the `CTE Scan` nodes that read
//!   it, so their times and buffers include it. Each `CTE Scan on w` subtracts what is left of
//!   the CTE's time, buffers and I/O time, in the order the nodes are processed (children first),
//!   up to its own figure. The first scan usually takes all of it. So the CTE counts once.
//! - **Cost.** The exclusive cost is the node's total cost minus its non-`InitPlan` children's.
//! - **Buffers and I/O time** are cumulative in PostgreSQL's output. The exclusive figure is the
//!   node's minus the sum of its direct children's, except a CTE's own plan (see above).
//! - **Estimate.** Actual rows against planned rows, both per loop. The factor is the larger over
//!   the smaller, so it is at least 1. The direction says whether the planner was over or under.

use std::collections::HashMap;

use super::model::{PgNode, PgPlan};

/// Which way the planner was wrong.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    /// The planner expected more rows than came.
    Over,
    /// The planner expected fewer rows than came.
    Under,
    #[default]
    Exact,
}

/// The planner's estimate against what happened.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Estimate {
    /// At least 1.
    pub factor: f64,
    pub direction: Direction,
}

/// Block counts, one per kind.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Blocks {
    pub shared_hit: f64,
    pub shared_read: f64,
    pub shared_dirtied: f64,
    pub shared_written: f64,
    pub local_hit: f64,
    pub local_read: f64,
    pub local_dirtied: f64,
    pub local_written: f64,
    pub temp_read: f64,
    pub temp_written: f64,
}

impl Blocks {
    fn of(n: &PgNode) -> Blocks {
        let v = |f: Option<f64>| f.unwrap_or(0.0);
        Blocks {
            shared_hit: v(n.shared_hit),
            shared_read: v(n.shared_read),
            shared_dirtied: v(n.shared_dirtied),
            shared_written: v(n.shared_written),
            local_hit: v(n.local_hit),
            local_read: v(n.local_read),
            local_dirtied: v(n.local_dirtied),
            local_written: v(n.local_written),
            temp_read: v(n.temp_read),
            temp_written: v(n.temp_written),
        }
    }

    fn minus(self, o: Blocks) -> Blocks {
        let d = |a: f64, b: f64| (a - b).max(0.0);
        Blocks {
            shared_hit: d(self.shared_hit, o.shared_hit),
            shared_read: d(self.shared_read, o.shared_read),
            shared_dirtied: d(self.shared_dirtied, o.shared_dirtied),
            shared_written: d(self.shared_written, o.shared_written),
            local_hit: d(self.local_hit, o.local_hit),
            local_read: d(self.local_read, o.local_read),
            local_dirtied: d(self.local_dirtied, o.local_dirtied),
            local_written: d(self.local_written, o.local_written),
            temp_read: d(self.temp_read, o.temp_read),
            temp_written: d(self.temp_written, o.temp_written),
        }
    }

    fn min(self, o: Blocks) -> Blocks {
        Blocks {
            shared_hit: self.shared_hit.min(o.shared_hit),
            shared_read: self.shared_read.min(o.shared_read),
            shared_dirtied: self.shared_dirtied.min(o.shared_dirtied),
            shared_written: self.shared_written.min(o.shared_written),
            local_hit: self.local_hit.min(o.local_hit),
            local_read: self.local_read.min(o.local_read),
            local_dirtied: self.local_dirtied.min(o.local_dirtied),
            local_written: self.local_written.min(o.local_written),
            temp_read: self.temp_read.min(o.temp_read),
            temp_written: self.temp_written.min(o.temp_written),
        }
    }

    fn plus(self, o: Blocks) -> Blocks {
        Blocks {
            shared_hit: self.shared_hit + o.shared_hit,
            shared_read: self.shared_read + o.shared_read,
            shared_dirtied: self.shared_dirtied + o.shared_dirtied,
            shared_written: self.shared_written + o.shared_written,
            local_hit: self.local_hit + o.local_hit,
            local_read: self.local_read + o.local_read,
            local_dirtied: self.local_dirtied + o.local_dirtied,
            local_written: self.local_written + o.local_written,
            temp_read: self.temp_read + o.temp_read,
            temp_written: self.temp_written + o.temp_written,
        }
    }

    pub fn temp(&self) -> f64 {
        self.temp_read + self.temp_written
    }

    pub fn is_zero(&self) -> bool {
        *self == Blocks::default()
    }
}

/// What the enrichment computed for one node.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Calc {
    /// The node's index in pre-order; the root is 0.
    pub id: usize,
    pub depth: usize,
    pub parent: Option<usize>,
    /// The processes the node's loops are spread over: the Gather's launched workers (else its
    /// planned workers) plus one.
    pub processes: f64,
    /// Inclusive time, milliseconds, over every loop and divided among the processes.
    pub total_ms: Option<f64>,
    pub exclusive_ms: Option<f64>,
    /// `exclusive_ms` as a percentage of the execution time.
    pub exclusive_pct: Option<f64>,
    pub exclusive_cost: Option<f64>,
    /// Actual rows over every loop.
    pub rows: Option<f64>,
    /// Planned rows over every loop.
    pub plan_rows: Option<f64>,
    pub estimate: Option<Estimate>,
    /// Rows removed by the filter, the join filter and the index recheck, over every loop.
    pub removed: Option<f64>,
    /// `removed` as a percentage of the rows the node read (`removed + rows`).
    pub removed_pct: Option<f64>,
    /// Exclusive blocks.
    pub buffers: Blocks,
    /// Exclusive I/O time, milliseconds.
    pub io_ms: Option<f64>,
}

/// What the enrichment computed for the whole plan.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Summary {
    pub nodes: usize,
    /// The plan carries measured times (`EXPLAIN ANALYZE`).
    pub analyzed: bool,
    /// `Execution Time`, else the root's measured time.
    pub execution_ms: Option<f64>,
    pub slowest: Option<usize>,
    pub costliest: Option<usize>,
    pub largest: Option<usize>,
    pub max_exclusive_ms: f64,
    pub max_exclusive_cost: f64,
    pub max_rows: f64,
    /// The sum of every node's exclusive blocks.
    pub buffers: Blocks,
    /// Some node reports an I/O time (`track_io_timing` was on).
    pub io_timing: bool,
    /// Some node reports buffers (`BUFFERS` was asked).
    pub has_buffers: bool,
}

impl Summary {
    /// Some node has an exclusive time, so time ranks the nodes. Else the cost does: an actual
    /// showplan of an old SQL Server has rows and no times.
    pub fn timed(&self) -> bool {
        self.slowest.is_some()
    }
}

/// Compute every [`Calc`] and the [`Summary`].
pub fn enrich(plan: &mut PgPlan) {
    let mut next = 0;
    let mut ctes = HashMap::new();
    for n in plan.root.walk() {
        if let Some(name) = n
            .subplan_name
            .as_deref()
            .and_then(|s| s.strip_prefix("CTE "))
        {
            ctes.entry(name.to_string()).or_insert_with(|| CteLeft {
                ms: n
                    .actual_total_ms
                    .map_or(0.0, |t| t * n.actual_loops.unwrap_or(1.0)),
                blocks: Blocks::of(n),
                io_ms: n.io_ms().unwrap_or(0.0),
            });
        }
    }
    process(&mut plan.root, None, 0, None, &mut next, &mut ctes);
    let nodes = plan.root.walk();
    let analyzed = nodes.iter().any(|n| n.actual_total_ms.is_some());
    let execution_ms = plan
        .execution_ms
        .or(plan.root.calc.total_ms)
        .filter(|v| *v > 0.0);
    let mut s = Summary {
        nodes: nodes.len(),
        analyzed,
        execution_ms,
        ..Summary::default()
    };
    for n in &nodes {
        let c = &n.calc;
        if let Some(ms) = c.exclusive_ms
            && (s.slowest.is_none() || ms > s.max_exclusive_ms)
        {
            s.max_exclusive_ms = ms;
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
        s.buffers = s.buffers.plus(c.buffers);
        s.io_timing |= n.io_ms().is_some();
        s.has_buffers |= n.shared_hit.is_some() || n.shared_read.is_some();
    }
    drop(nodes);
    if let Some(total) = execution_ms {
        set_pct(&mut plan.root, total);
    }
    plan.summary = s;
}

fn set_pct(n: &mut PgNode, total: f64) {
    n.calc.exclusive_pct = n.calc.exclusive_ms.map(|ms| ms / total * 100.0);
    for c in &mut n.plans {
        set_pct(c, total);
    }
}

/// Children first, so a parent subtracts figures already computed.
fn process(
    n: &mut PgNode,
    parent: Option<usize>,
    depth: usize,
    by_gather: Option<f64>,
    next: &mut usize,
    ctes: &mut HashMap<String, CteLeft>,
) {
    let id = *next;
    *next += 1;
    n.calc.id = id;
    n.calc.depth = depth;
    n.calc.parent = parent;
    let workers = n.workers_launched.or(n.workers_planned).or(by_gather);
    for child in &mut n.plans {
        let shares = !child.is_cte()
            && !matches!(
                child.parent_relationship.as_deref(),
                Some("InitPlan" | "SubPlan")
            );
        let gather = shares.then_some(workers).flatten();
        process(child, Some(id), depth + 1, gather, next, ctes);
    }
    n.calc.processes = by_gather.unwrap_or(0.0) + 1.0;
    estimate(n);
    actuals(n);
    exclusives(n);
    if n.node_type.as_deref() == Some("CTE Scan")
        && let Some(left) = n.cte.as_deref().and_then(|c| ctes.get_mut(c))
    {
        left.take(&mut n.calc);
    }
}

/// What is left of one CTE's figures to subtract from the `CTE Scan` nodes that read it.
struct CteLeft {
    ms: f64,
    blocks: Blocks,
    io_ms: f64,
}

impl CteLeft {
    /// Subtract what is left from one scan's exclusive figures, up to what the scan has.
    fn take(&mut self, c: &mut Calc) {
        if let Some(ms) = &mut c.exclusive_ms {
            let t = self.ms.min(*ms);
            *ms -= t;
            self.ms -= t;
        }
        if let Some(io) = &mut c.io_ms {
            let t = self.io_ms.min(*io);
            *io -= t;
            self.io_ms -= t;
        }
        let taken = self.blocks.min(c.buffers);
        c.buffers = c.buffers.minus(taken);
        self.blocks = self.blocks.minus(taken);
    }
}

fn estimate(n: &mut PgNode) {
    let loops = n.actual_loops.unwrap_or(1.0);
    n.calc.plan_rows = n.plan_rows.map(|r| r * loops.max(1.0));
    let (Some(actual), Some(planned)) = (n.actual_rows, n.plan_rows) else {
        return;
    };
    n.calc.rows = Some(actual * loops);
    if !n.executed() {
        return;
    }
    let a = actual.max(1.0);
    let p = planned.max(1.0);
    let (factor, direction) = if actual > planned {
        (a / p, Direction::Under)
    } else if actual < planned {
        (p / a, Direction::Over)
    } else {
        (1.0, Direction::Exact)
    };
    n.calc.estimate = Some(Estimate { factor, direction });
}

/// The time of every direct child, except `InitPlan` children.
fn children_ms(n: &PgNode) -> f64 {
    n.plans
        .iter()
        .filter(|c| c.parent_relationship.as_deref() != Some("InitPlan"))
        .filter_map(|c| c.calc.total_ms)
        .sum()
}

fn actuals(n: &mut PgNode) {
    let loops = n.actual_loops.unwrap_or(1.0);
    if let Some(t) = n.actual_total_ms {
        let total = t * loops / n.calc.processes;
        n.calc.total_ms = Some(total);
        n.calc.exclusive_ms = Some((total - children_ms(n)).max(0.0));
    }
    if let Some(cost) = n.total_cost {
        let children: f64 = n
            .plans
            .iter()
            .filter(|c| c.parent_relationship.as_deref() != Some("InitPlan"))
            .filter_map(|c| c.total_cost)
            .sum();
        n.calc.exclusive_cost = Some((cost - children).max(0.0));
    }
    let removed = [
        n.removed_by_filter,
        n.removed_by_join_filter,
        n.removed_by_recheck,
    ];
    if removed.iter().any(Option::is_some) {
        let per_loop: f64 = removed.iter().flatten().sum();
        let total = per_loop * loops;
        n.calc.removed = Some(total);
        let read = per_loop + n.actual_rows.unwrap_or(0.0);
        if read > 0.0 {
            n.calc.removed_pct = Some(per_loop / read * 100.0);
        }
    }
}

fn exclusives(n: &mut PgNode) {
    let counted = || n.plans.iter().filter(|c| !c.is_cte());
    let children = counted().fold(Blocks::default(), |acc, c| acc.plus(Blocks::of(c)));
    n.calc.buffers = Blocks::of(n).minus(children);
    if let Some(io) = n.io_ms() {
        let children: f64 = counted().filter_map(PgNode::io_ms).sum();
        n.calc.io_ms = Some((io - children).max(0.0));
    }
}
