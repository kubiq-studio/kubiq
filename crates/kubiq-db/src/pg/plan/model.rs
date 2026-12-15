//! The full JSON model of one PostgreSQL plan: every field a node commonly carries as a typed
//! value, and a map of the rest, so a field a new release adds is kept and shown.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::enrich::{Calc, Summary};

/// The server a plan comes from. It decides the words and the units the analyzer shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Engine {
    #[default]
    Postgres,
    /// A showplan, read by [`crate::mssql::plan`].
    SqlServer,
}

impl Engine {
    pub fn label(self) -> &'static str {
        match self {
            Engine::Postgres => "PostgreSQL",
            Engine::SqlServer => "SQL Server",
        }
    }

    /// A cost as text. SQL Server's costs are often far below 1.
    pub fn cost(self, v: f64) -> String {
        match self {
            Engine::Postgres => number(v.round()),
            Engine::SqlServer => crate::mssql::plan::cost_text(v),
        }
    }

    /// A cost for an agent's answer: two decimals, or six for a showplan.
    pub fn round_cost(self, v: f64) -> f64 {
        let unit = match self {
            Engine::Postgres => 100.0,
            Engine::SqlServer => 1_000_000.0,
        };
        (v * unit).round() / unit
    }
}

/// The group a field is shown under in the node detail.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Group {
    General,
    Conditions,
    Rows,
    Buffers,
    Io,
    Workers,
    SortHash,
    /// The groups a showplan adds.
    Statement,
    Cost,
    Time,
    Warnings,
    /// A field the model does not know.
    Other,
}

impl Group {
    pub fn label(self) -> &'static str {
        match self {
            Group::General => "General",
            Group::Conditions => "Conditions",
            Group::Rows => "Rows",
            Group::Buffers => "Buffers",
            Group::Io => "I/O",
            Group::Workers => "Workers",
            Group::SortHash => "Sort / Hash / Memoize",
            Group::Statement => "Statement",
            Group::Cost => "Cost",
            Group::Time => "Time",
            Group::Warnings => "Warnings",
            Group::Other => "Other",
        }
    }
}

/// A field value in display form.
trait Show {
    fn show(&self) -> String;
}

impl Show for String {
    fn show(&self) -> String {
        self.clone()
    }
}

impl Show for bool {
    fn show(&self) -> String {
        if *self { "true" } else { "false" }.to_string()
    }
}

impl Show for f64 {
    fn show(&self) -> String {
        number(*self)
    }
}

impl Show for Vec<String> {
    fn show(&self) -> String {
        self.join(", ")
    }
}

/// A number as PostgreSQL wrote it: an integer without a fraction, else at most three decimals.
pub fn number(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e15 {
        format!("{v:.0}")
    } else {
        let s = format!("{v:.3}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

macro_rules! pg_node {
    ($($group:ident $key:literal $field:ident : $ty:ty;)*) => {
        /// One plan node. The typed fields are the ones the enrichment and the rules read; every
        /// other field is in `extra`. `calc` is what [`super::enrich`] computed.
        #[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
        pub struct PgNode {
            $(
                #[serde(rename = $key, default, skip_serializing_if = "Option::is_none")]
                pub $field: Option<$ty>,
            )*
            #[serde(rename = "Plans", default, skip_serializing_if = "Vec::is_empty")]
            pub plans: Vec<PgNode>,
            #[serde(flatten)]
            pub extra: BTreeMap<String, Value>,
            #[serde(skip)]
            pub calc: Calc,
            /// The operator of a SQL Server showplan. `None` for a PostgreSQL node.
            #[serde(skip)]
            pub showplan: Option<Box<crate::mssql::plan::Operator>>,
        }

        impl PgNode {
            /// Every field the node carries, typed or not, in display form, in declaration order
            /// and then the unknown fields by name. `Plans` is not a field here. A showplan's
            /// operator gives its own list.
            pub fn fields(&self) -> Vec<(Group, String, String)> {
                if let Some(op) = &self.showplan {
                    return op.fields.clone();
                }
                let mut out = Vec::new();
                $(
                    if let Some(v) = &self.$field {
                        out.push((Group::$group, $key.to_string(), v.show()));
                    }
                )*
                for (k, v) in &self.extra {
                    let text = match v {
                        Value::String(s) => s.clone(),
                        other => other.to_string(),
                    };
                    out.push((Group::Other, k.clone(), text));
                }
                out
            }
        }
    };
}

pg_node! {
    General "Node Type" node_type: String;
    General "Parent Relationship" parent_relationship: String;
    General "Subplan Name" subplan_name: String;
    General "Relation Name" relation: String;
    General "Schema" schema: String;
    General "Alias" alias: String;
    General "Index Name" index: String;
    General "CTE Name" cte: String;
    General "Function Name" function: String;
    General "Join Type" join_type: String;
    General "Strategy" strategy: String;
    General "Partial Mode" partial_mode: String;
    General "Scan Direction" scan_direction: String;
    General "Parallel Aware" parallel_aware: bool;
    General "Async Capable" async_capable: bool;
    General "Inner Unique" inner_unique: bool;
    General "Disabled" disabled: bool;
    General "Disabled Nodes" disabled_nodes: f64;
    General "Startup Cost" startup_cost: f64;
    General "Total Cost" total_cost: f64;
    General "Plan Rows" plan_rows: f64;
    General "Plan Width" plan_width: f64;
    Conditions "Filter" filter: String;
    Conditions "Index Cond" index_cond: String;
    Conditions "Recheck Cond" recheck_cond: String;
    Conditions "Hash Cond" hash_cond: String;
    Conditions "Merge Cond" merge_cond: String;
    Conditions "Join Filter" join_filter: String;
    Conditions "One-Time Filter" one_time_filter: String;
    Conditions "Sort Key" sort_key: Vec<String>;
    Conditions "Presorted Key" presorted_key: Vec<String>;
    Conditions "Group Key" group_key: Vec<String>;
    Conditions "Cache Key" cache_key: String;
    Conditions "Output" output: Vec<String>;
    Rows "Actual Startup Time" actual_startup_ms: f64;
    Rows "Actual Total Time" actual_total_ms: f64;
    Rows "Actual Rows" actual_rows: f64;
    Rows "Actual Loops" actual_loops: f64;
    Rows "Rows Removed by Filter" removed_by_filter: f64;
    Rows "Rows Removed by Join Filter" removed_by_join_filter: f64;
    Rows "Rows Removed by Index Recheck" removed_by_recheck: f64;
    Rows "Heap Fetches" heap_fetches: f64;
    Rows "Exact Heap Blocks" exact_heap_blocks: f64;
    Rows "Lossy Heap Blocks" lossy_heap_blocks: f64;
    Workers "Workers Planned" workers_planned: f64;
    Workers "Workers Launched" workers_launched: f64;
    SortHash "Sort Method" sort_method: String;
    SortHash "Sort Space Used" sort_space_used: f64;
    SortHash "Sort Space Type" sort_space_type: String;
    SortHash "Hash Buckets" hash_buckets: f64;
    SortHash "Original Hash Buckets" original_hash_buckets: f64;
    SortHash "Hash Batches" hash_batches: f64;
    SortHash "Original Hash Batches" original_hash_batches: f64;
    SortHash "Peak Memory Usage" peak_memory_kb: f64;
    SortHash "Cache Mode" cache_mode: String;
    SortHash "Cache Hits" cache_hits: f64;
    SortHash "Cache Misses" cache_misses: f64;
    SortHash "Cache Evictions" cache_evictions: f64;
    SortHash "Cache Overflows" cache_overflows: f64;
    Buffers "Shared Hit Blocks" shared_hit: f64;
    Buffers "Shared Read Blocks" shared_read: f64;
    Buffers "Shared Dirtied Blocks" shared_dirtied: f64;
    Buffers "Shared Written Blocks" shared_written: f64;
    Buffers "Local Hit Blocks" local_hit: f64;
    Buffers "Local Read Blocks" local_read: f64;
    Buffers "Local Dirtied Blocks" local_dirtied: f64;
    Buffers "Local Written Blocks" local_written: f64;
    Buffers "Temp Read Blocks" temp_read: f64;
    Buffers "Temp Written Blocks" temp_written: f64;
    Io "I/O Read Time" io_read_ms: f64;
    Io "I/O Write Time" io_write_ms: f64;
    Io "Shared I/O Read Time" shared_io_read_ms: f64;
    Io "Shared I/O Write Time" shared_io_write_ms: f64;
    Io "Local I/O Read Time" local_io_read_ms: f64;
    Io "Local I/O Write Time" local_io_write_ms: f64;
    Io "Temp I/O Read Time" temp_io_read_ms: f64;
    Io "Temp I/O Write Time" temp_io_write_ms: f64;
    Io "WAL Records" wal_records: f64;
    Io "WAL FPI" wal_fpi: f64;
    Io "WAL Bytes" wal_bytes: f64;
}

impl PgNode {
    /// The node type, `?` when the plan names none.
    pub fn kind(&self) -> &str {
        self.node_type.as_deref().unwrap_or("?")
    }

    /// A short name: `Seq Scan on orders o`, `Index Scan using orders_pkey on orders`,
    /// `Parallel Seq Scan on orders`, `Hash Join`.
    pub fn label(&self) -> String {
        let mut out = String::new();
        if self.parallel_aware == Some(true) {
            out.push_str("Parallel ");
        }
        out.push_str(self.kind());
        if let Some(index) = &self.index {
            out.push_str(" using ");
            out.push_str(index);
        }
        let target = self
            .relation
            .as_deref()
            .or(self.cte.as_deref())
            .or(self.function.as_deref());
        if let Some(target) = target {
            out.push_str(" on ");
            out.push_str(target);
            if let Some(alias) = self.alias.as_deref().filter(|a| *a != target) {
                out.push(' ');
                out.push_str(alias);
            }
        }
        out
    }

    /// The one line under the label: the first condition the node has, else its join type or
    /// strategy.
    pub fn detail(&self) -> Option<String> {
        if let Some(op) = &self.showplan {
            return op.detail.clone();
        }
        let conds = [
            &self.hash_cond,
            &self.merge_cond,
            &self.index_cond,
            &self.recheck_cond,
            &self.join_filter,
            &self.filter,
        ];
        if let Some(c) = conds.into_iter().flatten().next() {
            return Some(c.clone());
        }
        if let Some(keys) = self.sort_key.as_ref().or(self.group_key.as_ref()) {
            return Some(keys.join(", "));
        }
        if let Some(j) = &self.join_type {
            return Some(format!("{j} join"));
        }
        self.strategy.clone()
    }

    /// The node ran at least once, or was never measured. `false` only for a measured node that
    /// never executed (`Actual Loops: 0`).
    pub fn executed(&self) -> bool {
        self.actual_loops.is_none_or(|l| l > 0.0)
    }

    /// The I/O time PostgreSQL reported for this node and its children, summed over the
    /// pre-17 and the 17+ fields. `None` when the node has no I/O timing field.
    pub fn io_ms(&self) -> Option<f64> {
        let parts = [
            self.io_read_ms,
            self.io_write_ms,
            self.shared_io_read_ms,
            self.shared_io_write_ms,
            self.local_io_read_ms,
            self.local_io_write_ms,
            self.temp_io_read_ms,
            self.temp_io_write_ms,
        ];
        parts
            .iter()
            .any(Option::is_some)
            .then(|| parts.iter().flatten().sum())
    }

    /// This node and every descendant, in pre-order.
    pub fn walk(&self) -> Vec<&PgNode> {
        fn go<'a>(n: &'a PgNode, out: &mut Vec<&'a PgNode>) {
            out.push(n);
            for c in &n.plans {
                go(c, out);
            }
        }
        let mut out = Vec::new();
        go(self, &mut out);
        out
    }

    /// Whether this node is a CTE's own plan (`Subplan Name: CTE x`).
    pub fn is_cte(&self) -> bool {
        self.subplan_name
            .as_deref()
            .is_some_and(|n| n.starts_with("CTE "))
    }
}

/// One trigger's line in the top-level `Triggers` list.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PgTrigger {
    #[serde(
        rename = "Trigger Name",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub name: Option<String>,
    #[serde(rename = "Relation", default, skip_serializing_if = "Option::is_none")]
    pub relation: Option<String>,
    #[serde(rename = "Time", default, skip_serializing_if = "Option::is_none")]
    pub time_ms: Option<f64>,
    #[serde(rename = "Calls", default, skip_serializing_if = "Option::is_none")]
    pub calls: Option<f64>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

/// The deepest JSON nesting a plan may have. One plan level is two JSON levels (`Plans`, then
/// the node), so this is about 500 plan levels. serde_json's own limit (128) refuses a plan of
/// about 60 levels, which a real query can reach. The limit here keeps the recursive readers
/// below (serde, the enrichment, the layout) far from a stack overflow.
pub const MAX_JSON_DEPTH: usize = 1000;

/// Read `EXPLAIN` JSON without serde_json's recursion limit, after a check of the nesting
/// against [`MAX_JSON_DEPTH`].
pub fn read_json(raw: &str) -> Result<Value, String> {
    if json_depth(raw) > MAX_JSON_DEPTH {
        return Err(format!(
            "plan is nested deeper than {MAX_JSON_DEPTH} JSON levels"
        ));
    }
    let mut de = serde_json::Deserializer::from_str(raw);
    de.disable_recursion_limit();
    let v = Value::deserialize(&mut de)
        .and_then(|v| de.end().map(|()| v))
        .map_err(|e| format!("plan is not JSON: {e}"))?;
    Ok(v)
}

/// The deepest nesting of `[` and `{` outside strings, without recursion.
pub(crate) fn json_depth(raw: &str) -> usize {
    let (mut depth, mut max, mut in_str, mut esc) = (0usize, 0usize, false, false);
    for b in raw.bytes() {
        if in_str {
            match b {
                _ if esc => esc = false,
                b'\\' => esc = true,
                b'"' => in_str = false,
                _ => {}
            }
            continue;
        }
        match b {
            b'"' => in_str = true,
            b'[' | b'{' => {
                depth += 1;
                max = max.max(depth);
            }
            b']' | b'}' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    max
}

/// One `EXPLAIN (FORMAT JSON)` result: the plan tree and the top-level figures.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PgPlan {
    #[serde(rename = "Plan")]
    pub root: PgNode,
    #[serde(
        rename = "Planning Time",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub planning_ms: Option<f64>,
    #[serde(
        rename = "Execution Time",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub execution_ms: Option<f64>,
    #[serde(rename = "Triggers", default, skip_serializing_if = "Vec::is_empty")]
    pub triggers: Vec<PgTrigger>,
    /// `{Functions, Options, Timing}`; `Timing.Total` is what the JIT rule reads.
    #[serde(rename = "JIT", default, skip_serializing_if = "Option::is_none")]
    pub jit: Option<Value>,
    /// The non-default settings that affect planning (`SETTINGS`, 12+).
    #[serde(rename = "Settings", default, skip_serializing_if = "Option::is_none")]
    pub settings: Option<BTreeMap<String, Value>>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
    /// What [`super::enrich`] computed for the whole plan.
    #[serde(skip)]
    pub summary: Summary,
    #[serde(skip)]
    pub engine: Engine,
    /// The statement of a SQL Server showplan. `None` for a PostgreSQL plan.
    #[serde(skip)]
    pub statement: Option<Box<crate::mssql::plan::Statement>>,
}

impl PgPlan {
    /// Read one `EXPLAIN (FORMAT JSON)` output: the array PostgreSQL returns, or its single
    /// object. Not enriched; [`super::analyze`] reads and enriches.
    pub fn parse(raw: &str) -> Result<PgPlan, String> {
        let v = read_json(raw.trim())?;
        let one = match v {
            Value::Array(mut items) if !items.is_empty() => items.swap_remove(0),
            Value::Object(_) => v,
            _ => return Err("no plan in the EXPLAIN output".into()),
        };
        Self::from_value(one)
    }

    /// Read one plan object (`{"Plan": …}`), as [`super::read`] gives it.
    pub fn from_value(one: Value) -> Result<PgPlan, String> {
        if one.get("Plan").is_none() {
            return Err("no plan in the EXPLAIN output".into());
        }
        serde_json::from_value(one).map_err(|e| format!("plan does not read: {e}"))
    }

    /// Every node in pre-order; a node's index here is its id.
    pub fn nodes(&self) -> Vec<&PgNode> {
        self.root.walk()
    }

    /// The node with this id. Ids are pre-order, so a subtree's ids are one range: the walk goes
    /// down through the last child whose id is not past `id`, without a list of every node.
    /// Needs [`super::enrich`] to have set the ids.
    pub fn node(&self, id: usize) -> Option<&PgNode> {
        let mut n = &self.root;
        while n.calc.id != id {
            let at = n.plans.partition_point(|c| c.calc.id <= id);
            n = n.plans.get(at.checked_sub(1)?)?;
        }
        Some(n)
    }

    /// The total JIT time in milliseconds, when the plan reports one.
    pub fn jit_ms(&self) -> Option<f64> {
        self.jit.as_ref()?.get("Timing")?.get("Total")?.as_f64()
    }

    /// The time every trigger took, in milliseconds.
    pub fn trigger_ms(&self) -> f64 {
        self.triggers.iter().filter_map(|t| t.time_ms).sum()
    }
}
