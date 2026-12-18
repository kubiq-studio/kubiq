//! The readers of every format and every paste shape, over real PostgreSQL 16 output.

use super::*;

const JSON: &str = include_str!("fixtures/pg16.json");
const XML: &str = include_str!("fixtures/pg16.xml");
const YAML: &str = include_str!("fixtures/pg16.yaml");
const TEXT: &str = include_str!("fixtures/pg16.txt");
const PSQL_TWO: &str = include_str!("fixtures/paste_psql_two.txt");
const PSQL_YAML: &str = include_str!("fixtures/paste_psql.yaml");
const BORDER: &str = include_str!("fixtures/paste_border.txt");
const LOG: &str = include_str!("fixtures/auto_explain.log");
const LITERAL: &str = include_str!("fixtures/literal_subplan.txt");
const INCREMENTAL: &str = include_str!("fixtures/incremental_sort.txt");

/// One node's figures: label, three numbers and a detail.
type Shape = (
    String,
    Option<f64>,
    Option<f64>,
    Option<f64>,
    Option<String>,
);

/// What every format of one plan must agree on, node by node.
fn shape(a: &Analysis) -> Vec<Shape> {
    a.plan
        .nodes()
        .into_iter()
        .map(|n| {
            (
                n.label(),
                n.plan_rows,
                n.actual_loops,
                n.total_cost,
                n.subplan_name.clone(),
            )
        })
        .collect()
}

fn one(raw: &str) -> (Format, Analysis) {
    let mut all = analyze_as(raw, None).unwrap();
    assert_eq!(all.len(), 1, "one plan");
    let a = all.remove(0);
    (a.format, a)
}

#[test]
fn detects_every_format() {
    assert_eq!(read::detect(JSON), Format::Json);
    assert_eq!(read::detect(XML), Format::Xml);
    assert_eq!(read::detect(YAML), Format::Yaml);
    assert_eq!(read::detect(TEXT), Format::Text);
}

#[test]
fn every_format_reads_the_same_plan() {
    let (_, json) = one(JSON);
    let expected = shape(&json);
    assert_eq!(expected.len(), 13);
    for (raw, format) in [
        (XML, Format::Xml),
        (YAML, Format::Yaml),
        (TEXT, Format::Text),
    ] {
        let (f, a) = one(raw);
        assert_eq!(f, format);
        assert_eq!(shape(&a), expected, "{format:?}");
        assert!(a.plan.summary.analyzed);
        assert!(a.plan.execution_ms.is_some() && a.plan.planning_ms.is_some());
        let sort = &a.plan.root;
        assert_eq!(sort.sort_space_type.as_deref(), Some("Disk"));
        assert_eq!(sort.sort_space_used, Some(8224.0));
        assert_eq!(sort.temp_written, Some(2071.0));
        assert_eq!(sort.output.as_ref().map(Vec::len), Some(5));
        assert_eq!(
            a.plan.settings.as_ref().and_then(|s| s.get("work_mem")),
            Some(&serde_json::json!("1MB"))
        );
        assert!(a.plan.extra.contains_key("Planning"), "{format:?}");
        // the rules see the same plan
        let rules = |a: &Analysis| {
            let mut r: Vec<Rule> = a.findings.iter().map(|f| f.rule).collect();
            r.sort_by_key(|r| format!("{r:?}"));
            r.dedup();
            r
        };
        assert_eq!(rules(&a), rules(&json), "{format:?}");
    }
}

#[test]
fn text_reads_details_workers_and_subplans() {
    let (_, a) = one(TEXT);
    let hash = a
        .plan
        .nodes()
        .into_iter()
        .find(|n| n.kind() == "Hash")
        .unwrap();
    assert_eq!(hash.hash_buckets, Some(2048.0));
    assert_eq!(hash.hash_batches, Some(1.0));
    assert_eq!(hash.peak_memory_kb, Some(74.0));
    let join = a
        .plan
        .nodes()
        .into_iter()
        .find(|n| n.kind() == "Hash Join")
        .unwrap();
    assert_eq!(join.join_type.as_deref(), Some("Inner"));
    assert_eq!(join.inner_unique, Some(true));
    assert_eq!(join.removed_by_join_filter, Some(450.0));
    assert_eq!(join.hash_cond.as_deref(), Some("(o.customer_id = c.id)"));
    let agg = a
        .plan
        .nodes()
        .into_iter()
        .find(|n| n.partial_mode.as_deref() == Some("Partial"))
        .unwrap();
    assert_eq!(agg.strategy.as_deref(), Some("Hashed"));
    let workers = agg.extra.get("Workers").and_then(|w| w.as_array()).unwrap();
    assert_eq!(workers[0]["Worker Number"], 0);
    assert_eq!(workers[0]["Shared Hit Blocks"], 833);
    let scan = a
        .plan
        .nodes()
        .into_iter()
        .find(|n| n.label() == "Parallel Seq Scan on orders")
        .unwrap();
    assert_eq!(scan.schema.as_deref(), Some("public"));
    let sub = a
        .plan
        .nodes()
        .into_iter()
        .find(|n| n.subplan_name.as_deref() == Some("SubPlan 3"))
        .unwrap();
    assert_eq!(sub.parent_relationship.as_deref(), Some("SubPlan"));
    assert_eq!(a.plan.extra["Planning"]["Shared Hit Blocks"], 249);
}

#[test]
fn psql_output_with_two_plans_gives_a_list() {
    let all = analyze_as(PSQL_TWO, None).unwrap();
    assert!(all.iter().all(|a| a.format == Format::Text));
    assert_eq!(all.len(), 2);
    assert_eq!(
        all[0].plan.root.label(),
        "Index Scan using customers_pkey on customers"
    );
    assert_eq!(all[0].plan.root.shared_hit, Some(3.0));
    assert_eq!(all[0].plan.execution_ms, Some(0.043));
    assert_eq!(all[1].plan.summary.nodes, 7);
    assert!(!all[1].plan.summary.analyzed);
    assert_eq!(all[1].plan.root.partial_mode.as_deref(), Some("Finalize"));
}

#[test]
fn psql_yaml_with_continuation_marks() {
    let (f, a) = one(PSQL_YAML);
    assert_eq!(f, Format::Yaml);
    assert_eq!(a.plan.root.kind(), "Sort");
    assert_eq!(a.plan.summary.nodes, 2);
}

#[test]
fn table_borders() {
    let (_, a) = one(BORDER);
    let labels: Vec<String> = a.plan.nodes().iter().map(|n| n.label()).collect();
    assert_eq!(labels, ["Limit", "Sort", "Seq Scan on customers"]);
    assert_eq!(
        a.plan.nodes()[2].filter.as_deref(),
        Some("(region = 'eu'::text)")
    );
}

#[test]
fn auto_explain_log_lines() {
    let all = analyze_as(LOG, None).unwrap();
    assert_eq!(all.len(), 2);
    let first = &all[0].plan;
    assert_eq!(first.root.kind(), "Aggregate");
    assert_eq!(first.root.strategy.as_deref(), Some("Sorted"));
    assert_eq!(first.summary.nodes, 8);
    assert!(
        first.extra["Query Text"]
            .as_str()
            .unwrap()
            .starts_with("SELECT c.region")
    );
    let sort = first
        .nodes()
        .into_iter()
        .find(|n| n.kind() == "Sort")
        .unwrap();
    assert_eq!(sort.sort_space_type.as_deref(), Some("Memory"));
    assert_eq!(sort.extra["Workers"][0]["Sort Method"], "quicksort");
    assert_eq!(all[1].plan.root.index.as_deref(), Some("customers_pkey"));
}

#[test]
fn a_csv_cell_and_quoted_lines() {
    let (_, plain) = one(TEXT);
    let cell = format!("\"{}\"", TEXT.trim_end().replace('"', "\"\""));
    let (_, a) = one(&cell);
    assert_eq!(shape(&a), shape(&plain));
    let lines: String = TEXT
        .lines()
        .map(|l| format!("\"{}\"\n", l.replace('"', "\"\"")))
        .collect();
    let (_, b) = one(&lines);
    assert_eq!(shape(&b), shape(&plain));
}

#[test]
fn force_wrapped_lines() {
    let (_, plain) = one(TEXT);
    let mut wrapped = String::new();
    for line in TEXT.lines() {
        let chars: Vec<char> = line.chars().collect();
        for piece in chars.chunks(70) {
            wrapped.extend(piece);
            wrapped.push('\n');
        }
    }
    assert!(wrapped.lines().count() > TEXT.lines().count());
    let (_, a) = one(&wrapped);
    assert_eq!(shape(&a), shape(&plain));
}

/// A wrap inside an open parenthesis, just before a space: the rest starts with whitespace and
/// still continues the line. Outside a parenthesis, an indented line is a line of its own.
#[test]
fn wrapped_before_a_space_inside_a_parenthesis() {
    let raw = "Seq Scan on t  (cost=0.00..1.00 rows=1 width=4)\n  Filter: ((a = 1) AND\n (b = 2))\n  Rows Removed by Filter: 3\n";
    let (_, a) = one(raw);
    assert_eq!(a.plan.root.filter.as_deref(), Some("((a = 1) AND (b = 2))"));
    assert_eq!(a.plan.root.removed_by_filter, Some(3.0));
}

#[test]
fn a_parenthesis_in_a_literal_and_a_subplan() {
    let (_, a) = one(LITERAL);
    let root = &a.plan.root;
    assert_eq!(
        root.filter.as_deref(),
        Some("((name <> 'a(b'::text) AND (NOT (hashed SubPlan 1)))")
    );
    assert_eq!(root.removed_by_filter, Some(40.0));
    assert_eq!(a.plan.summary.nodes, 2);
    let sub = &root.plans[0];
    assert_eq!(sub.label(), "Seq Scan on lit_u u");
    assert_eq!(sub.subplan_name.as_deref(), Some("SubPlan 1"));
    assert_eq!(sub.parent_relationship.as_deref(), Some("SubPlan"));
    assert_eq!(sub.filter.as_deref(), Some("(id > 10)"));
    assert_eq!(a.plan.execution_ms, Some(0.145));
}

#[test]
fn incremental_sort_groups_nest_as_in_json() {
    let (_, a) = one(INCREMENTAL);
    let sort = &a.plan.root.plans[0];
    assert_eq!(sort.kind(), "Incremental Sort");
    assert_eq!(sort.sort_method, None);
    assert_eq!(
        sort.extra["Full-sort Groups"],
        serde_json::json!({
            "Group Count": 51,
            "Sort Methods Used": ["top-N heapsort", "quicksort"],
            "Sort Space Memory": {"Average Sort Space Used": 27, "Peak Sort Space Used": 27},
        })
    );
    assert_eq!(
        sort.extra["Pre-sorted Groups"]["Sort Space Memory"]["Peak Sort Space Used"],
        28
    );
}

#[test]
fn a_quoted_values_alias() {
    let a = analyze("Values Scan on \"*VALUES*\"  (cost=0.00..0.03 rows=2 width=4)").unwrap();
    assert_eq!(a.plan.root.alias.as_deref(), Some("*VALUES*"));
}

/// A paste that starts with JSON and goes on with a deep text plan: each chunk keeps its format,
/// and the deep one is read on the big stack, not the caller's.
#[test]
fn a_mixed_paste_with_a_deep_text_plan() {
    let json = r#"[{"Plan": {"Node Type": "Result", "Total Cost": 0.01, "Plan Rows": 1}}]"#;
    let mut raw = format!("{json}\n(1 row)\n\n");
    let depth = 400;
    for level in 0..depth {
        raw.push_str(&" ".repeat(level));
        if level > 0 {
            raw.push_str("->  ");
        }
        raw.push_str("Limit  (cost=0.00..1.00 rows=1 width=4)\n");
    }
    let all = analyze_as(&raw, None).unwrap();
    assert_eq!(all.len(), 2);
    assert_eq!((all[0].format, all[1].format), (Format::Json, Format::Text));
    assert_eq!(all[1].plan.summary.nodes, depth);
}

/// Hostile text that was quadratic: lines that each leave a parenthesis open, and a detail line
/// with many gaps and one `: ` at its end. 200 KB of each reads at once.
#[test]
fn hostile_text_reads_in_linear_time() {
    let started = std::time::Instant::now();
    let open = format!(
        "Seq Scan on t  (cost=0.00..1.00 rows=1 width=4)\n{}",
        "(\n".repeat(100_000)
    );
    let _ = analyze_as(&open, Some(Format::Text));
    let gaps = format!(
        "Seq Scan on t  (cost=0.00..1.00 rows=1 width=4)\n  Filter: x{}: y\n",
        "  Ab".repeat(50_000)
    );
    let _ = analyze_as(&gaps, Some(Format::Text));
    let too_big = "a".repeat(text::MAX_TEXT + 1);
    assert!(analyze_as(&too_big, Some(Format::Text)).is_err());
    assert!(
        started.elapsed() < std::time::Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
}

#[test]
fn a_text_plan_without_costs() {
    let raw = "Hash Join\n  Hash Cond: (a.id = b.id)\n  ->  Seq Scan on a\n  ->  Hash\n        ->  Seq Scan on b\n";
    let (_, a) = one(raw);
    assert_eq!(a.plan.summary.nodes, 4);
    assert_eq!(a.plan.nodes()[3].label(), "Seq Scan on b");
}

#[test]
fn junk_and_bombs_are_refused() {
    assert!(analyze("nope").is_err());
    assert!(analyze("").is_err());
    let bomb = "a: &a [x, x, x, x, x, x, x, x, x, x]\nb: &b [*a, *a, *a, *a, *a, *a, *a, *a, *a, *a]\n\
                c: &c [*b, *b, *b, *b, *b, *b, *b, *b, *b, *b]\nd: &d [*c, *c, *c, *c, *c, *c, *c, *c, *c, *c]\n\
                e: &e [*d, *d, *d, *d, *d, *d, *d, *d, *d, *d]\nf: &f [*e, *e, *e, *e, *e, *e, *e, *e, *e, *e]\n\
                Node Type: x\n";
    assert!(analyze_as(bomb, Some(Format::Yaml)).is_err());
    assert!(analyze_as("<explain><Query>", None).is_err());
}

#[test]
fn a_plan_document_round_trips() {
    let meta = doc::Meta {
        title: "orders #2 by customer".into(),
        format: Some(Format::Text),
        captured: doc::timestamp(1_797_072_120),
        source: "paste".into(),
        connection: Some("prod #1".into()),
        options: vec!["analyze".into(), "buffers".into()],
        ..doc::Meta::default()
    };
    let body = "Seq Scan on t\n  Filter: (x = '```')";
    let text = doc::write(&meta, Some("SELECT 1"), body);
    assert!(text.starts_with("---\nkind: pgplan\nformat: text\ncaptured: 2026-12-12T10:42:00Z\n"));
    assert!(text.contains(
        "options: [analyze, buffers]\ntitle: orders #2 by customer\n---\n\n# orders #2 by customer\n"
    ));
    assert!(text.contains("````pgplan\n"));
    let read = doc::read(&text);
    assert_eq!(read.title.as_deref(), Some("orders #2 by customer"));
    assert_eq!(read.format, Some(Format::Text));
    assert_eq!(read.connection.as_deref(), Some("prod #1"));
    assert_eq!(read.sql.as_deref(), Some("SELECT 1"));
    assert_eq!(read.plans.len(), 1);
    assert_eq!(read.plans[0].raw, body);
    assert_eq!(
        doc::file_name("Orders by customer!"),
        "orders-by-customer.pgplan.md"
    );
    assert_eq!(doc::file_name(""), "plan.pgplan.md");
    assert!(doc::is_plan_doc("plans/x.PgPlan.md"));
    let two = "# t\n\n### before\n```pgplan\nA\n```\n### after\n```pgplan\nB\n```\n";
    let read = doc::read(two);
    assert_eq!(read.plans.len(), 2);
    assert_eq!(read.plans[1].heading.as_deref(), Some("after"));
}

#[test]
fn text_parent_relationships_match_json() {
    let rels = |a: &Analysis| -> Vec<Option<String>> {
        a.plan
            .nodes()
            .into_iter()
            .map(|n| n.parent_relationship.clone())
            .collect()
    };
    let (_, json) = one(JSON);
    let (_, text) = one(TEXT);
    assert_eq!(rels(&text), rels(&json));
    assert!(rels(&text).contains(&Some("Inner".into())));
    let append = "Append  (cost=0.00..2.00 rows=2 width=4)\n  ->  Seq Scan on a  (cost=0.00..1.00 rows=1 width=4)\n  ->  Seq Scan on b  (cost=0.00..1.00 rows=1 width=4)\n";
    let (_, a) = one(append);
    assert_eq!(
        rels(&a),
        [None, Some("Member".into()), Some("Member".into())]
    );
}

/// Real PostgreSQL 16 output, `costs off` and with costs: the text's key lines give the
/// `Grouping Sets` that `FORMAT JSON` writes.
#[test]
fn text_grouping_sets_match_json() {
    let sets = |raw: &str| {
        let (_, a) = one(raw);
        a.plan.root.extra.get("Grouping Sets").cloned()
    };
    let mixed = "MixedAggregate  (cost=0.00..28.63 rows=13 width=16)\n  Output: a, b, sum(c)\n  Hash Key: gs.a\n  Hash Key: gs.b\n  Group Key: ()\n  Batches: 1  Memory Usage: 32kB\n  ->  Seq Scan on pg_temp.gs  (cost=0.00..16.00 rows=1000 width=12)\n        Output: a, b, c\n";
    assert_eq!(
        sets(mixed),
        Some(serde_json::json!([
            {"Hash Keys": [["gs.a"]]},
            {"Hash Keys": [["gs.b"]]},
            {"Group Keys": [[]]}
        ]))
    );
    let sorted = "GroupAggregate\n  Group Key: a\n  Group Key: ()\n  Sort Key: b\n    Group Key: b\n  ->  Sort\n        Sort Key: a\n        ->  Seq Scan on gs\n";
    assert_eq!(
        sets(sorted),
        Some(serde_json::json!([
            {"Group Keys": [["a"], []]},
            {"Sort Key": ["b"], "Group Keys": [["b"]]}
        ]))
    );
    let (_, a) = one(sorted);
    assert_eq!(
        a.plan.root.plans[0].sort_key.as_ref().map(Vec::len),
        Some(1)
    );
    // one Group Key stays a plain group key
    let plain = "HashAggregate  (cost=1.00..2.00 rows=1 width=4)\n  Group Key: a, b\n  ->  Seq Scan on t  (cost=0.00..1.00 rows=1 width=4)\n";
    assert_eq!(sets(plain), None);
    let (_, a) = one(plain);
    assert_eq!(a.plan.root.group_key.as_ref().map(Vec::len), Some(2));
}

#[test]
fn auto_explain_in_a_csv_log() {
    let text = "Seq Scan on t  (cost=0.00..1.00 rows=1 width=4) (actual time=0.010..0.011 rows=1 loops=1)\n  Filter: (name = 'a\"b'::text)";
    let json = "{\n  \"Query Text\": \"select 1\",\n  \"Plan\": {\"Node Type\": \"Result\", \"Total Cost\": 0.01}\n}";
    let record = |message: &str| {
        format!(
            "2026-12-12 10:42:00.123 UTC,\"postgres\",\"shop\",1234,\"[local]\",6757a1b2.4d2,1,\"SELECT\",2026-12-12 10:41:00 UTC,3/12,0,LOG,00000,\"{}\",,,,,,,,,\"psql\",\"client backend\",,0\n",
            message.replace('"', "\"\"")
        )
    };
    let log = format!(
        "{}{}{}",
        record(&format!("duration: 0.120 ms  plan:\n{text}")),
        record("connection authorized: user=postgres"),
        record(&format!("duration: 0.050 ms  plan:\n{json}")),
    );
    let all = analyze_as(&log, None).unwrap();
    assert_eq!(all.len(), 2);
    assert_eq!(all[0].format, Format::Text);
    assert_eq!(
        all[0].plan.root.filter.as_deref(),
        Some("(name = 'a\"b'::text)")
    );
    assert_eq!(all[1].format, Format::Json);
    assert_eq!(all[1].plan.root.kind(), "Result");
}

#[test]
fn redaction_replaces_literals_and_keeps_figures() {
    use super::redact::redact;
    let sql = "SELECT * FROM t1 WHERE name = 'a''b' AND id = 42 AND x = $1 -- 7 here\n AND y = 42";
    let plan = "Seq Scan on t1  (cost=0.00..35.50 rows=10 width=4)\n  Filter: ((name = 'a''b'::text) AND (id = 42) AND (z > 1.5e3) AND (NOT (hashed SubPlan 1)))\n  Rows Removed by Filter: 40\n";
    let (s, p) = redact(sql, plan);
    assert_eq!(
        s,
        "SELECT * FROM t1 WHERE name = $2 AND id = $3 AND x = $1 --\n AND y = $3"
    );
    assert_eq!(
        p,
        "Seq Scan on t1  (cost=0.00..35.50 rows=10 width=4)\n  Filter: ((name = $2::text) AND (id = $3) AND (z > $4) AND (NOT (hashed SubPlan 1)))\n  Rows Removed by Filter: 40\n"
    );
    // every format: the figures stay, the expression literals go
    for raw in [JSON, XML, YAML, TEXT] {
        let (_, p) = redact("", raw);
        assert!(!p.contains("'us'"), "{p}");
        assert!(!p.contains("'2000'"), "{p}");
        let (_, before) = one(raw);
        let (_, after) = one(&p);
        assert_eq!(shape(&after), shape(&before));
        assert_eq!(after.plan.execution_ms, before.plan.execution_ms);
    }
    // a one-line JSON plan is pretty-printed first
    let (_, p) = redact(
        "",
        r#"[{"Plan": {"Node Type": "Seq Scan", "Filter": "(a = 5)", "Total Cost": 3.5}}]"#,
    );
    assert!(p.contains("\"Filter\": \"(a = $1)\""), "{p}");
    assert!(p.contains("3.5"), "{p}");
}

#[test]
fn redaction_covers_every_literal_form() {
    use super::redact::{Redactor, redact};
    let mut r = Redactor::new(&[]);
    assert_eq!(
        r.expression("a = $q$it's$q$ AND b = $$x$$"),
        "a = $1 AND b = $2"
    );
    assert_eq!(
        r.expression(r"c = E'a\'b' AND e = 'z'"),
        "c = $3 AND e = $4"
    );
    assert_eq!(
        r.expression("n = 0xFF + 0o17 + 0b1_01 + 1_000"),
        "n = $5 + $6 + $7 + $8"
    );
    assert_eq!(
        r.expression("x /* secret 'q */ = 1 -- token"),
        "x /* */ = $9 --"
    );
    assert_eq!(r.expression("t1.col$2 = $1"), "t1.col$2 = $1");
    // a literal with a line break, in a text plan, and the new keys
    let plan = "Seq Scan on t  (cost=0.00..1.00 rows=1 width=4)\n  Filter: (s = 'line one\nline two'::text)\n  Rows Removed by Filter: 3\nInsert on t\n  Conflict Filter: (v = 17)\nForeign Scan\n  Remote SQL: SELECT a FROM r WHERE (b = 'k')\n";
    let (_, p) = redact("", plan);
    assert!(
        !p.contains("line") && !p.contains("17") && !p.contains("'k'"),
        "{p}"
    );
    assert!(
        p.contains("  Filter: (s = $1::text)\n  Rows Removed by Filter: 3\n"),
        "{p}"
    );
    // a literal that never closes takes the rest
    let (_, p) = redact("", "  Filter: (s = 'open\nstill open\n");
    assert_eq!(p, "  Filter: (s = $1\n");
}

#[test]
fn compare_pairs_nodes_and_findings() {
    use super::compare::{change, compare};
    let (_, before) = one(JSON);
    let after = analyze(
        r#"[{"Plan": {"Node Type": "Result", "Total Cost": 1, "Plan Rows": 1,
            "Actual Total Time": 1, "Actual Rows": 1, "Actual Loops": 1},
            "Execution Time": 2, "Planning Time": 0.5}]"#,
    )
    .unwrap();
    let c = compare(&before, &after);
    assert_eq!(c.nodes.len(), 13);
    assert!(!c.nodes[0].same());
    assert!(c.nodes[1].after.is_none());
    assert_eq!(c.totals[0].label, "Execution ms");
    assert_eq!(c.totals[0].after, Some(2.0));
    assert!(!c.gone.is_empty());
    assert!(c.new.iter().all(|f| !c.gone.contains(f)));
    let same = compare(&before, &before);
    assert!(same.nodes.iter().all(|n| n.same()));
    assert!(same.gone.is_empty() && same.new.is_empty());
    assert_eq!(change(Some(200.0), Some(50.0)), Some(-75.0));
    assert_eq!(change(Some(0.0), Some(50.0)), None);
}
