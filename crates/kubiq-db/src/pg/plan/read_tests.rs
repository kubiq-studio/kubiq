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

/// What every format of one plan must agree on, node by node.
fn shape(
    a: &Analysis,
) -> Vec<(
    String,
    Option<f64>,
    Option<f64>,
    Option<f64>,
    Option<String>,
)> {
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
    let (f, mut all) = analyze_as(raw, None).unwrap();
    assert_eq!(all.len(), 1, "one plan");
    (f, all.remove(0))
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
    let (f, all) = analyze_as(PSQL_TWO, None).unwrap();
    assert_eq!(f, Format::Text);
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
    let (_, all) = analyze_as(LOG, None).unwrap();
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
        title: "orders by customer".into(),
        format: Some(Format::Text),
        captured: doc::timestamp(1_797_072_120),
        source: "paste".into(),
        connection: Some("prod-db".into()),
        options: vec!["analyze".into(), "buffers".into()],
        ..doc::Meta::default()
    };
    let body = "Seq Scan on t\n  Filter: (x = '```')";
    let text = doc::write(&meta, Some("SELECT 1"), body);
    assert!(text.starts_with("---\nkind: pgplan\nformat: text\ncaptured: 2026-12-12T10:42:00Z\n"));
    assert!(text.contains(
        "options: [analyze, buffers]\ntitle: orders by customer\n---\n\n# orders by customer\n"
    ));
    assert!(text.contains("````pgplan\n"));
    let read = doc::read(&text);
    assert_eq!(read.title.as_deref(), Some("orders by customer"));
    assert_eq!(read.format, Some(Format::Text));
    assert_eq!(read.connection.as_deref(), Some("prod-db"));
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
