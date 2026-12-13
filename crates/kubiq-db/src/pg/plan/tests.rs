use super::*;
use crate::pg::version::PgVersion;
use crate::plan::ExplainOptions;
use crate::sql::Dialect;

const ORDERS: &str = include_str!("fixtures/orders_by_customer.json");
const NESTED: &str = include_str!("fixtures/nested_loop.json");
const MISC: &str = include_str!("fixtures/misc.json");
const ESTIMATE: &str = include_str!("fixtures/estimate_only.json");
const CTE: &str = include_str!("fixtures/cte.json");

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.01
}

fn node<'a>(a: &'a Analysis, label: &str) -> &'a PgNode {
    a.plan
        .nodes()
        .into_iter()
        .find(|n| n.label() == label)
        .unwrap_or_else(|| panic!("no node {label}"))
}

fn rules_on(a: &Analysis, n: &PgNode) -> Vec<(Rule, Severity)> {
    a.on_node(n.calc.id).map(|f| (f.rule, f.severity)).collect()
}

fn find(a: &Analysis, rule: Rule) -> Option<&Finding> {
    a.findings.iter().find(|f| f.rule == rule)
}

#[test]
fn reads_every_field_and_keeps_unknown_ones() {
    let a = analyze(ORDERS).unwrap();
    let p = &a.plan;
    assert_eq!(p.planning_ms, Some(4.1));
    assert_eq!(p.execution_ms, Some(812.0));
    assert_eq!(p.nodes().len(), 6);
    let scan = node(&a, "Parallel Seq Scan on orders o");
    assert_eq!(scan.filter.as_deref(), Some("(o.customer_id = 4711)"));
    assert_eq!(scan.removed_by_filter, Some(810634.0));
    assert_eq!(
        scan.extra.get("Some Future Field"),
        Some(&serde_json::json!(7))
    );
    assert!(p.extra.contains_key("Planning"));
    assert_eq!(
        p.settings.as_ref().unwrap().get("work_mem"),
        Some(&serde_json::json!("4MB"))
    );
    let fields = scan.fields();
    assert!(
        fields
            .iter()
            .any(|(g, k, v)| *g == Group::Rows && k == "Rows Removed by Filter" && v == "810634")
    );
    assert!(
        fields
            .iter()
            .any(|(g, k, _)| *g == Group::Other && k == "Some Future Field")
    );
    let hash = node(&a, "Hash");
    assert_eq!(hash.hash_batches, Some(2.0));
    assert_eq!(
        node(&a, "Sort").sort_key.as_deref(),
        Some(&["o.created_at DESC".to_string()][..])
    );
}

#[test]
fn parse_accepts_the_object_and_refuses_junk() {
    let one: serde_json::Value = serde_json::from_str(ORDERS).unwrap();
    assert!(PgPlan::parse(&one[0].to_string()).is_ok());
    assert!(
        PgPlan::parse("not json")
            .unwrap_err()
            .starts_with("plan is not JSON")
    );
    assert_eq!(
        PgPlan::parse("[]").unwrap_err(),
        "no plan in the EXPLAIN output"
    );
    assert_eq!(
        PgPlan::parse("[{\"x\":1}]").unwrap_err(),
        "no plan in the EXPLAIN output"
    );
}

#[test]
fn exclusive_time_counts_loops_and_workers() {
    let a = analyze(ORDERS).unwrap();
    let scan = node(&a, "Parallel Seq Scan on orders o");
    // 774 ms per loop × 3 loops ÷ (2 workers + leader)
    assert_eq!(scan.calc.processes, 3.0);
    assert!(close(scan.calc.total_ms.unwrap(), 774.0));
    assert!(close(scan.calc.exclusive_ms.unwrap(), 774.0));
    assert!(close(
        scan.calc.exclusive_pct.unwrap(),
        774.0 / 812.0 * 100.0
    ));
    let join = node(&a, "Hash Join");
    assert!(close(
        join.calc.exclusive_ms.unwrap(),
        795.0 - 774.0 - 0.1 - 3.0
    ));
    let gather = node(&a, "Gather");
    assert_eq!(gather.calc.processes, 1.0);
    assert!(close(gather.calc.exclusive_ms.unwrap(), 13.0));
    assert!(close(node(&a, "Sort").calc.exclusive_ms.unwrap(), 4.0));
    assert!(close(node(&a, "Hash").calc.exclusive_ms.unwrap(), 0.1));
    assert_eq!(a.plan.summary.slowest, Some(scan.calc.id));
    assert!(a.plan.summary.analyzed);
}

#[test]
fn gather_workers_divide_only_their_own_subtree() {
    let a = analyze(MISC).unwrap();
    let t3 = node(&a, "Parallel Seq Scan on t3");
    // 4 workers planned, 1 launched: 2 loops over the worker and the leader
    assert_eq!(t3.calc.processes, 2.0);
    assert!(close(t3.calc.total_ms.unwrap(), 18.0 * 2.0 / 2.0));
    assert!(close(
        node(&a, "Gather").calc.exclusive_ms.unwrap(),
        20.0 - 18.0
    ));
    // the Memoize's child ran 90 loops of 0.01 ms
    assert!(close(
        node(&a, "Seq Scan on t4").calc.total_ms.unwrap(),
        0.9
    ));
    assert!(close(node(&a, "Memoize").calc.exclusive_ms.unwrap(), 0.1));
}

#[test]
fn a_cte_counts_once() {
    let a = analyze(CTE).unwrap();
    let root = node(&a, "CTE Scan on w");
    // 50 ms, of which the CTE's own plan took 45 ms
    assert!(close(root.calc.exclusive_ms.unwrap(), 5.0));
    assert!(close(
        node(&a, "Seq Scan on big").calc.exclusive_ms.unwrap(),
        45.0
    ));
    let gap = find(&a, Rule::UnaccountedTime).unwrap();
    assert_eq!(gap.severity, Severity::Medium);
    assert_eq!(gap.node, None);
}

#[test]
fn a_cte_read_by_two_scans_is_subtracted_once() {
    let raw = r#"[{"Plan": {"Node Type": "Append", "Actual Total Time": 60.0, "Actual Loops": 1,
      "Shared Hit Blocks": 100,
      "Plans": [
        {"Node Type": "Seq Scan", "Parent Relationship": "InitPlan", "Subplan Name": "CTE w",
         "Relation Name": "big", "Actual Total Time": 40.0, "Actual Loops": 1, "Shared Hit Blocks": 80},
        {"Node Type": "CTE Scan", "CTE Name": "w", "Alias": "a", "Actual Total Time": 45.0,
         "Actual Loops": 1, "Shared Hit Blocks": 80},
        {"Node Type": "CTE Scan", "CTE Name": "w", "Alias": "b", "Actual Total Time": 10.0,
         "Actual Loops": 1, "Shared Hit Blocks": 0}
      ]}}]"#;
    let a = analyze(raw).unwrap();
    let first = node(&a, "CTE Scan on w a");
    assert!(close(first.calc.exclusive_ms.unwrap(), 5.0));
    assert!(first.calc.buffers.is_zero());
    assert!(close(
        node(&a, "CTE Scan on w b").calc.exclusive_ms.unwrap(),
        10.0
    ));
    let root = node(&a, "Append");
    assert!(close(root.calc.exclusive_ms.unwrap(), 5.0));
    assert_eq!(root.calc.buffers.shared_hit, 20.0);
    assert_eq!(a.plan.summary.buffers.shared_hit, 100.0);
}

#[test]
fn node_by_id_matches_the_pre_order() {
    for raw in [ORDERS, NESTED, MISC, CTE] {
        let a = analyze(raw).unwrap();
        let nodes = a.plan.nodes();
        for (id, n) in nodes.iter().enumerate() {
            assert!(std::ptr::eq(a.plan.node(id).unwrap(), *n));
        }
        assert!(a.plan.node(nodes.len()).is_none());
    }
}

#[test]
fn a_deep_plan_reads_up_to_the_limit() {
    let deep = |levels: usize| {
        let mut s = String::from(r#"{"Node Type": "Result"}"#);
        for _ in 0..levels {
            s = format!(r#"{{"Node Type": "Limit", "Total Cost": 1.0, "Plans": [{s}]}}"#);
        }
        format!(r#"[{{"Plan": {s}}}]"#)
    };
    let a = analyze(&deep(490)).unwrap();
    assert_eq!(a.plan.nodes().len(), 491);
    assert!(analyze(&deep(510)).unwrap_err().contains("nested deeper"));
}

#[test]
fn buffers_and_cost_are_exclusive() {
    let a = analyze(ORDERS).unwrap();
    let join = node(&a, "Hash Join");
    assert!(join.calc.buffers.is_zero());
    let scan = node(&a, "Parallel Seq Scan on orders o");
    assert_eq!(scan.calc.buffers.shared_read, 52736.0);
    assert_eq!(node(&a, "Hash").calc.buffers.temp_written, 256.0);
    assert_eq!(a.plan.summary.buffers.shared_read, 52736.0);
    assert_eq!(a.plan.summary.buffers.shared_hit, 2816.0);
    assert!(close(
        join.calc.exclusive_cost.unwrap(),
        60395.1 - 60300.0 - 12.4
    ));
    assert!(a.plan.summary.has_buffers);
    assert!(!a.plan.summary.io_timing);
}

#[test]
fn estimate_factor_and_direction() {
    let a = analyze(ORDERS).unwrap();
    let est = node(&a, "Parallel Seq Scan on orders o")
        .calc
        .estimate
        .unwrap();
    assert_eq!(est.direction, Direction::Over);
    assert!(close(est.factor, 32667.0 / 401.0));
    let join = node(&a, "Hash Join").calc.estimate.unwrap();
    assert_eq!(join.direction, Direction::Under);
    let c = node(&a, "Seq Scan on customers c").calc.estimate.unwrap();
    assert_eq!((c.factor, c.direction), (1.0, Direction::Exact));
    // a node that never ran has no estimate
    let m = analyze(MISC).unwrap();
    assert!(node(&m, "Seq Scan on t5").calc.estimate.is_none());
}

#[test]
fn orders_findings() {
    let a = analyze(ORDERS).unwrap();
    let scan = node(&a, "Parallel Seq Scan on orders o");
    let on = rules_on(&a, scan);
    assert!(on.contains(&(Rule::RowsRemoved, Severity::High)));
    assert!(on.contains(&(Rule::TimeHotspot, Severity::High)));
    assert!(on.contains(&(Rule::Misestimate, Severity::Low)));
    assert!(on.contains(&(Rule::CacheMisses, Severity::Low)));
    let removed = a
        .on_node(scan.calc.id)
        .find(|f| f.rule == Rule::RowsRemoved)
        .unwrap();
    assert_eq!(removed.title, "Rows removed by filter 99.9 %");
    assert_eq!(
        removed.suggestion,
        Some(Suggestion::CreateIndex(
            "CREATE INDEX ON public.orders (customer_id);".into()
        ))
    );
    let mis = a
        .on_node(scan.calc.id)
        .find(|f| f.rule == Rule::Misestimate)
        .unwrap();
    assert_eq!(mis.title, "Misestimate ×81 over");
    assert_eq!(
        mis.suggestion,
        Some(Suggestion::Analyze("public.orders".into()))
    );
    let hash = node(&a, "Hash");
    assert_eq!(rules_on(&a, hash), vec![(Rule::HashSpill, Severity::Low)]);
    assert_eq!(a.worst(scan.calc.id), Some(Severity::High));
    assert!(find(&a, Rule::IoTimingOff).is_some());
    // sorted: High first, Info last
    assert_eq!(a.findings.first().unwrap().severity, Severity::High);
    assert_eq!(a.findings.last().unwrap().severity, Severity::Info);
    // no rule fires on the sort, which stayed in memory
    assert!(rules_on(&a, node(&a, "Sort")).is_empty());
    assert!(find(&a, Rule::PlanningTime).is_none());
    assert!(find(&a, Rule::WorkerShortfall).is_none());
}

#[test]
fn nested_loop_names_the_inner_index() {
    let a = analyze(NESTED).unwrap();
    let nl = find(&a, Rule::NestedLoop).unwrap();
    assert_eq!(nl.severity, Severity::Medium);
    assert_eq!(nl.node, Some(0));
    assert_eq!(
        nl.suggestion,
        Some(Suggestion::CreateIndex(
            "CREATE INDEX ON items (a_id);".into()
        ))
    );
    let inner = node(&a, "Seq Scan on items b");
    assert!(close(inner.calc.total_ms.unwrap(), 900.0));
    assert!(close(
        node(&a, "Nested Loop").calc.exclusive_ms.unwrap(),
        30.0
    ));
}

#[test]
fn misc_rules() {
    let a = analyze(MISC).unwrap();
    let sev = |r: Rule| find(&a, r).map(|f| f.severity);
    assert_eq!(sev(Rule::SortSpill), Some(Severity::Medium));
    assert_eq!(
        find(&a, Rule::SortSpill).unwrap().suggestion,
        Some(Suggestion::Setting {
            name: "work_mem".into(),
            value: Some("64MB".into())
        })
    );
    // the sort's temp files are the spill, not a second finding
    assert_eq!(sev(Rule::TempIo), None);
    assert_eq!(sev(Rule::HighStartupCost), Some(Severity::Low));
    assert_eq!(
        find(&a, Rule::HighStartupCost).unwrap().node,
        Some(node(&a, "Sort").calc.id)
    );
    assert_eq!(sev(Rule::HeapFetches), Some(Severity::Medium));
    assert_eq!(
        find(&a, Rule::HeapFetches).unwrap().suggestion,
        Some(Suggestion::Vacuum("t1".into()))
    );
    assert_eq!(sev(Rule::LossyBitmap), Some(Severity::Low));
    assert_eq!(sev(Rule::WorkerShortfall), Some(Severity::Low));
    assert_eq!(sev(Rule::MemoizeMisses), Some(Severity::Low));
    assert_eq!(sev(Rule::DisabledNode), Some(Severity::Info));
    assert_eq!(
        find(&a, Rule::DisabledNode).unwrap().node,
        Some(node(&a, "Seq Scan on t4").calc.id)
    );
    assert_eq!(sev(Rule::Jit), Some(Severity::Medium));
    assert_eq!(sev(Rule::PlanningTime), Some(Severity::Low));
    assert_eq!(sev(Rule::Triggers), Some(Severity::Low));
    assert_eq!(sev(Rule::UnaccountedTime), None);
    // the node that never ran fires nothing
    assert!(rules_on(&a, node(&a, "Seq Scan on t5")).is_empty());
    assert_eq!(a.plan.jit_ms(), Some(150.0));
    assert_eq!(a.plan.trigger_ms(), 40.0);
}

#[test]
fn an_estimated_plan_has_costs_and_no_measured_findings() {
    let a = analyze(ESTIMATE).unwrap();
    let s = &a.plan.summary;
    assert!(!s.analyzed);
    assert_eq!(s.execution_ms, None);
    assert_eq!(s.slowest, None);
    assert_eq!(s.costliest, Some(node(&a, "Seq Scan on orders o").calc.id));
    assert!(a.findings.is_empty());
    let d = digest(&a, 2);
    assert_eq!(d["analyzed"], false);
    assert_eq!(d["slowest"][0]["label"], "Seq Scan on orders o");
}

#[test]
fn columns_come_only_from_the_plan() {
    assert_eq!(
        columns_in_("(o.customer_id = 4711)", "orders", Some("o")),
        ["customer_id"]
    );
    assert_eq!(
        columns_in_("((o.status)::text = 'x'::text)", "orders", Some("o")),
        ["status"]
    );
    assert_eq!(
        columns_in_(
            "((lower(email) = $1) AND (created_at > now()))",
            "users",
            None
        ),
        ["created_at"]
    );
    // a plain index on email does not serve lower(email): no column, no suggestion
    assert!(
        columns_in_(
            "(lower((c.email)::text) = 'a'::text)",
            "customers",
            Some("c")
        )
        .is_empty()
    );
    assert_eq!(
        columns_in_("(id = ANY ('{1,2}'::integer[]))", "t", None),
        ["id"]
    );
    assert_eq!(columns_in_("(\"order\" IS NULL)", "t", None), ["order"]);
    // another relation's column is not this one's
    assert_eq!(columns_in_("(b.a_id = a.id)", "items", Some("b")), ["a_id"]);
    assert!(columns_in_("(NOT (hashed SubPlan 1))", "t", None).is_empty());
    assert_eq!(findings::ident("Order"), "\"Order\"");
    assert_eq!(findings::ident("order_id"), "order_id");
    assert_eq!(findings::ident("order"), "\"order\"");
}

fn columns_in_(cond: &str, rel: &str, alias: Option<&str>) -> Vec<String> {
    findings::columns_in(cond, rel, alias)
}

#[test]
fn labels_and_details() {
    let a = analyze(MISC).unwrap();
    let ios = node(&a, "Index Only Scan using t1_v_idx on t1");
    assert_eq!(ios.detail(), None);
    assert_eq!(node(&a, "Sort").detail().as_deref(), Some("t1.v"));
    assert_eq!(
        node(&a, "Bitmap Heap Scan on t2").detail().as_deref(),
        Some("(t2.k > 5)")
    );
    let o = analyze(ORDERS).unwrap();
    assert_eq!(
        node(&o, "Hash Join").detail().as_deref(),
        Some("(o.customer_id = c.id)")
    );
}

#[test]
fn explain_options_by_version() {
    let both = ExplainOptions {
        analyze: true,
        buffers: true,
        ..Default::default()
    };
    let plain = ExplainOptions::default();
    let v = |n: u32| Some(PgVersion::major(n));
    assert_eq!(
        explain_options(v(16), both),
        "(FORMAT JSON, ANALYZE, BUFFERS, VERBOSE, SETTINGS, WAL)"
    );
    assert_eq!(
        explain_options(v(16), plain),
        "(FORMAT JSON, VERBOSE, SETTINGS)"
    );
    assert_eq!(
        explain_options(v(11), both),
        "(FORMAT JSON, ANALYZE, BUFFERS, VERBOSE)"
    );
    let buffers_only = ExplainOptions {
        buffers: true,
        ..Default::default()
    };
    assert_eq!(
        explain_options(v(12), buffers_only),
        "(FORMAT JSON, VERBOSE, SETTINGS)"
    );
    assert_eq!(
        explain_options(v(13), buffers_only),
        "(FORMAT JSON, BUFFERS, VERBOSE, SETTINGS)"
    );
    assert_eq!(explain_options(None, plain), "(FORMAT JSON, VERBOSE)");
}

#[test]
fn explain_option_gates() {
    use super::capture::ExplainGates;
    let v = |n: u32| Some(PgVersion::major(n));
    let all = |analyze: bool| ExplainOptions {
        analyze,
        generic_plan: true,
        memory: true,
        serialize: true,
        timing_off: true,
        ..Default::default()
    };
    // a plain plan: GENERIC_PLAN from 16, MEMORY from 17, never SERIALIZE or TIMING
    assert_eq!(
        explain_options(v(17), all(false)),
        "(FORMAT JSON, VERBOSE, SETTINGS, GENERIC_PLAN, MEMORY)"
    );
    assert_eq!(
        explain_options(v(16), all(false)),
        "(FORMAT JSON, VERBOSE, SETTINGS, GENERIC_PLAN)"
    );
    assert_eq!(
        explain_options(v(15), all(false)),
        "(FORMAT JSON, VERBOSE, SETTINGS)"
    );
    // an analyze: never GENERIC_PLAN, SERIALIZE from 17, TIMING OFF on every version
    assert_eq!(
        explain_options(v(17), all(true)),
        "(FORMAT JSON, ANALYZE, VERBOSE, SETTINGS, WAL, MEMORY, SERIALIZE, TIMING OFF)"
    );
    assert_eq!(
        explain_options(v(12), all(true)),
        "(FORMAT JSON, ANALYZE, VERBOSE, SETTINGS, TIMING OFF)"
    );
    let g = ExplainGates::of(v(16), true);
    assert!(!g.generic_plan && !g.memory && !g.serialize && g.timing);
    assert_eq!(ExplainGates::of(None, false), ExplainGates::default());
}

#[test]
fn analyze_classification() {
    let c = |s: &str| classify(s, Dialect::Postgres);
    assert_eq!(
        c("SELECT * FROM orders WHERE id = 1").class,
        WriteClass::ReadOnly
    );
    assert!(!c("SELECT 1").needs_confirm());
    let w = c("UPDATE public.orders SET total = 0");
    assert_eq!(w.class, WriteClass::Write);
    assert_eq!(w.kind, "UPDATE");
    assert!(w.needs_confirm());
    assert!(w.question().contains("rolled back"));
    assert_eq!(c("DELETE FROM orders").class, WriteClass::Write);
    assert_eq!(c("CREATE TABLE t (a int)").class, WriteClass::Write);
    assert_eq!(
        c("WITH d AS (DELETE FROM orders RETURNING *) SELECT * FROM d").class,
        WriteClass::Write
    );
    let f = c("SELECT my_func(1)");
    assert_eq!(f.class, WriteClass::MayWrite);
    assert!(!f.reasons.is_empty());
    assert_eq!(c("SELECT nextval('s')").class, WriteClass::MayWrite);
    assert_eq!(c("SELEC oops").class, WriteClass::Unknown);
}

#[test]
fn digest_names_the_slowest_nodes_and_numbers_the_findings() {
    let a = analyze(ORDERS).unwrap();
    let d = digest(&a, 5);
    assert_eq!(d["execution_ms"], 812.0);
    assert_eq!(d["nodes"], 6);
    assert_eq!(d["slowest"][0]["label"], "Parallel Seq Scan on orders o");
    assert_eq!(d["slowest"].as_array().unwrap().len(), 5);
    assert_eq!(d["findings"][0]["severity"], "high");
    assert_eq!(d["findings"][0]["id"], 0);
    assert_eq!(d["findings"][1]["id"], 1);
    assert!(
        d["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["suggestion"] == "CREATE INDEX ON public.orders (customer_id);")
    );
}

#[test]
fn formats() {
    assert_eq!(findings::count(2431902.0), "2,431,902");
    assert_eq!(findings::count(12.0), "12");
    assert_eq!(findings::blocks(52736.0), "412 MB");
    assert_eq!(findings::bytes(212.0 * 1024.0), "212 kB");
    assert_eq!(findings::ms(774.0), "774.0 ms");
    assert_eq!(model::number(3.0), "3");
    assert_eq!(model::number(401.33), "401.33");
}

#[test]
fn the_compare_summary_names_what_changed() {
    let (before, after) = (analyze(ORDERS).unwrap(), analyze(ESTIMATE).unwrap());
    let text = compare::summary(&compare::compare(&before, &after));
    assert!(text.contains("Total cost: "), "{text}");
    assert!(text.contains(" → "), "{text}");
    assert!(text.contains("Findings gone:\n- "), "{text}");
    let same = compare::summary(&compare::compare(&before, &before));
    assert_eq!(same, "No total changed.");
}
