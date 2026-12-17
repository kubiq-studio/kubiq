//! The fixtures are written by hand from the showplan schema
//! (`http://schemas.microsoft.com/sqlserver/2004/07/showplan`). No server produced them.

use super::xml::{decode, one_statement, pretty};
use super::{cost_text, is_showplan, read, redact};
use crate::pg::plan::compare::{compare, summary};
use crate::pg::plan::{
    Analysis, Direction, Engine, Finding, Format, Group, PgNode, Rule, Severity, Suggestion,
    analyze, analyze_as, answer, classify, digest,
};
use crate::sql::Dialect;

const ESTIMATED: &str = include_str!("fixtures/estimated.xml");
const PARALLEL: &str = include_str!("fixtures/actual_parallel.xml");
const BATCH_MODE: &str = include_str!("fixtures/batch_mode.xml");
const WARNINGS: &str = include_str!("fixtures/warnings.xml");
const STATEMENTS: &str = include_str!("fixtures/statements.xml");

fn field(n: &PgNode, name: &str) -> Option<String> {
    n.fields()
        .into_iter()
        .find(|(_, k, _)| k == name)
        .map(|(_, _, v)| v)
}

fn of(a: &Analysis, rule: Rule) -> Vec<&Finding> {
    a.findings.iter().filter(|f| f.rule == rule).collect()
}

#[test]
fn an_estimated_plan_has_costs_and_no_times() {
    let a = analyze(ESTIMATED).unwrap();
    assert_eq!(a.format, Format::Xml);
    let p = &a.plan;
    assert_eq!(p.engine, Engine::SqlServer);
    let s = &p.summary;
    assert!(!s.analyzed && !s.timed());
    assert_eq!((s.nodes, s.execution_ms, p.execution_ms), (3, None, None));
    assert_eq!(p.planning_ms, Some(3.0));
    for n in p.nodes() {
        let c = &n.calc;
        assert_eq!(
            (c.total_ms, c.exclusive_ms, c.exclusive_pct),
            (None, None, None)
        );
        assert_eq!((c.rows, n.actual_loops, c.estimate), (None, None, None));
        assert!(n.executed());
        assert!(
            n.fields()
                .iter()
                .all(|(g, ..)| !matches!(g, Group::Time | Group::Io)),
            "no invented times or reads"
        );
    }
    // own cost = subtree cost minus the children's
    let own = p.root.calc.exclusive_cost.unwrap();
    assert!((own - 0.0005).abs() < 1e-9, "{own}");
    assert_eq!(s.costliest, Some(2));

    let seek = p.node(1).unwrap();
    assert_eq!(
        seek.label(),
        "Index Seek using IX_orders_customer on orders o"
    );
    assert_eq!(seek.detail().as_deref(), Some("o.customer_id = (42)"));
    assert_eq!(
        field(seek, "Seek predicate").as_deref(),
        Some("o.customer_id = (42)")
    );
    assert_eq!(field(seek, "Output columns").as_deref(), Some("o.id"));
    assert_eq!(field(seek, "I/O cost").as_deref(), Some("0.003125"));

    // a lookup is named as one, and its estimate is over every execution
    let lookup = p.node(2).unwrap();
    assert_eq!(lookup.label(), "Key Lookup using PK_orders on orders o");
    assert_eq!(
        field(lookup, "Physical operator").as_deref(),
        Some("Clustered Index Seek")
    );
    assert_eq!(lookup.plan_rows, Some(1.0));
    assert_eq!(lookup.calc.plan_rows, Some(2000.0));
    let found = of(&a, Rule::KeyLookup);
    assert_eq!((found.len(), found[0].node), (1, Some(2)));
    assert!(
        found[0].hint.contains("is estimated to run 2,000 times"),
        "{}",
        found[0].hint
    );
    assert!(found[0].hint.contains("o.total"), "{}", found[0].hint);

    // the statement's fields are on the root
    assert!(
        field(&p.root, "Statement")
            .unwrap()
            .starts_with("SELECT o.id")
    );
    assert_eq!(
        field(&p.root, "@p1 compiled with").as_deref(),
        Some("(777)")
    );
}

#[test]
fn a_missing_index_gives_its_create_index() {
    let a = analyze(ESTIMATED).unwrap();
    let m = of(&a, Rule::MissingIndex);
    assert_eq!(m.len(), 1);
    assert_eq!((m[0].severity, m[0].node), (Severity::High, None));
    assert_eq!(
        m[0].suggestion,
        Some(Suggestion::CreateIndex(
            "CREATE NONCLUSTERED INDEX [IX_orders_customer_id_created]]at] ON \
             [shop].[dbo].[orders] ([customer_id], [created]]at]) INCLUDE ([total], [note]);"
                .into()
        ))
    );
}

#[test]
fn a_parallel_plan_sums_rows_and_takes_the_slowest_thread() {
    let a = analyze(PARALLEL).unwrap();
    let p = &a.plan;
    assert!(p.summary.analyzed && p.summary.timed());
    assert_eq!(p.execution_ms, Some(210.0));
    let scan = p.node(1).unwrap();
    let c = &scan.calc;
    assert_eq!(c.rows, Some(5000.0));
    assert_eq!(scan.actual_loops, Some(2.0), "both threads ran it");
    let op = scan.showplan.as_ref().unwrap();
    assert_eq!(op.executions, Some(1.0), "together they are one execution");
    let reads = op.reads.unwrap();
    assert_eq!((reads.logical, reads.physical), (13_000.0, 15.0));
    assert_eq!(op.elapsed_ms, Some(190.0));
    assert_eq!(c.exclusive_ms, Some(190.0));
    // 205 ms with the child, 190 ms in it
    assert_eq!(p.root.calc.total_ms, Some(205.0));
    assert_eq!(p.root.calc.exclusive_ms, Some(15.0));
    let pct = c.exclusive_pct.unwrap();
    assert!((pct - 190.0 / 210.0 * 100.0).abs() < 1e-9);
    assert_eq!(p.summary.slowest, Some(1));
    // 5 000 rows against 50, not against 50 for each thread
    let e = c.estimate.unwrap();
    assert_eq!((e.factor, e.direction), (100.0, Direction::Under));
    assert_eq!(c.plan_rows, Some(50.0));
    assert_eq!(c.removed, Some(895_000.0));
    assert_eq!(of(&a, Rule::Misestimate).len(), 2);
    assert_eq!(
        field(scan, "Logical reads").as_deref(),
        Some("13,000 pages · 102 MB")
    );
    assert_eq!(
        field(scan, "CPU, with children").as_deref(),
        Some("320.0 ms")
    );
    assert_eq!(
        field(&p.root, "Degree of parallelism").as_deref(),
        Some("2")
    );
    assert_eq!(field(&p.root, "Memory granted").as_deref(), Some("2.0 MB"));
    assert_eq!(
        field(&p.root, "Waits").as_deref(),
        Some("CXPACKET 120.0 ms")
    );
    assert!(
        p.summary.buffers.is_zero(),
        "PostgreSQL's blocks stay empty"
    );
}

#[test]
fn a_batch_mode_operators_time_is_its_own() {
    let a = analyze(BATCH_MODE).unwrap();
    let own: Vec<Option<f64>> = a.plan.nodes().iter().map(|n| n.calc.exclusive_ms).collect();
    // the row-mode sort has 100 ms with its children: 30 + 50 ms are below it, through a
    // Compute Scalar with no counters
    assert_eq!(own, [Some(20.0), None, Some(30.0), Some(50.0)]);
    let hash = a.plan.node(2).unwrap();
    assert_eq!(hash.calc.total_ms, Some(80.0));
    assert!(hash.showplan.as_ref().unwrap().batch);
    assert_eq!(field(hash, "Elapsed, own").as_deref(), Some("30.0 ms"));
    assert_eq!(hash.detail().as_deref(), Some("sales.region"));
    assert_eq!(a.plan.root.detail().as_deref(), Some("sales.region DESC"));
    assert_eq!(a.plan.summary.slowest, Some(3));
    assert!(a.findings.is_empty(), "{:?}", a.findings);
}

#[test]
fn warnings_become_findings_and_no_postgres_rule_runs() {
    let a = analyze(WARNINGS).unwrap();
    // rows and no times, as SQL Server 2012 writes it
    assert!(a.plan.summary.analyzed && !a.plan.summary.timed());
    let one = |rule| {
        let f = of(&a, rule);
        assert_eq!(f.len(), 1, "{rule:?}: {f:?}");
        f[0].clone()
    };
    let spill = one(Rule::TempdbSpill);
    assert_eq!((spill.severity, spill.node), (Severity::High, Some(0)));
    assert!(spill.hint.contains("level 2") && spill.hint.contains("1,280 pages · 10 MB"));
    assert_eq!(one(Rule::NoJoinPredicate).node, Some(1));
    let stats = one(Rule::MissingStatistics);
    assert_eq!(stats.node, Some(2));
    assert!(stats.hint.contains("a.code"), "{}", stats.hint);
    let lookup = one(Rule::KeyLookup);
    assert_eq!(
        (lookup.severity, lookup.title.as_str()),
        (Severity::Medium, "RID Lookup ×20,000")
    );
    assert_eq!(one(Rule::MissingIndex).severity, Severity::Medium);
    let conversions = of(&a, Rule::TypeConversion);
    assert_eq!(conversions.len(), 2);
    assert_eq!(conversions[0].title, "Implicit conversion");
    assert_eq!(conversions[0].severity, Severity::High);
    assert_eq!(conversions[1].title, "Type conversion");
    assert_eq!(conversions[1].severity, Severity::Low);
    // 10 rows for each of 20 000 executions: the estimate was right
    let rid = a.plan.node(3).unwrap();
    assert_eq!(rid.calc.estimate.unwrap().direction, Direction::Exact);
    assert_eq!(one(Rule::Misestimate).node, Some(0));
    assert!(a.findings.iter().all(|f| {
        matches!(
            f.rule,
            Rule::TempdbSpill
                | Rule::NoJoinPredicate
                | Rule::MissingStatistics
                | Rule::KeyLookup
                | Rule::MissingIndex
                | Rule::TypeConversion
                | Rule::Misestimate
        )
    }));
    assert!(
        a.findings
            .windows(2)
            .all(|w| w[0].severity >= w[1].severity)
    );
}

#[test]
fn each_statement_with_a_plan_is_one_plan() {
    let all = analyze_as(STATEMENTS, None).unwrap();
    let texts: Vec<&str> = all
        .iter()
        .map(|a| a.plan.statement.as_ref().unwrap().text.as_str())
        .collect();
    assert_eq!(
        texts,
        ["IF EXISTS (SELECT 1 FROM a)", "SELECT 2", "SELECT 3"]
    );
    // each one cut out is a showplan with the same plan
    for (i, a) in all.iter().enumerate() {
        let cut = one_statement(STATEMENTS, i).unwrap();
        assert_eq!(
            analyze_as(&cut, None).unwrap(),
            std::slice::from_ref(a),
            "{cut}"
        );
    }
    assert_eq!(one_statement(STATEMENTS, 3), None);
}

#[test]
fn a_bad_showplan_is_an_error() {
    let head = "<ShowPlanXML><BatchSequence>";
    for bad in [
        head,
        "<ShowPlanXML></Batch>",
        "<ShowPlanXML><A x=></A></ShowPlanXML>",
        "<ShowPlanXML><A x=\"&nope;\"/></ShowPlanXML>",
        "<ShowPlanXML/>",
        &ESTIMATED[..ESTIMATED.len() / 2],
    ] {
        assert!(is_showplan(bad), "{bad}");
        assert!(analyze(bad).is_err(), "{bad}");
    }
    let deep = format!("{head}{}", "<RelOp>".repeat(5000));
    assert!(analyze(&deep).unwrap_err().contains("nested deeper"));
    // a figure that is not a number, and an operator with no attribute, are not a panic
    let odd = "<ShowPlanXML><StmtSimple><QueryPlan><RelOp EstimateRows=\"NaN\" \
               EstimatedTotalSubtreeCost=\"x\"/></QueryPlan></StmtSimple></ShowPlanXML>";
    let a = analyze(odd).unwrap();
    assert_eq!(a.plan.root.label(), "?");
    assert_eq!(a.plan.root.plan_rows, None);
    assert!(!is_showplan("<explain><Query/></explain>"));
}

#[test]
fn redaction_leaves_no_literal() {
    let sql = "SELECT * FROM dbo.[it's] WHERE a = N'secret' AND b = $12.50 AND c = 0xBEEF \
               AND d = \"quoted\" AND e > 1.5e-3 -- hidden\nAND f1 = 7 /* hidden */ AND g = 'open";
    let (sql, _) = redact::redact(sql, "<ShowPlanXML/>");
    assert_eq!(
        sql,
        "SELECT * FROM dbo.[it's] WHERE a = $1 AND b = $2 AND c = $3 AND d = $4 AND e > $5 \
         --\nAND f1 = $6 /* */ AND g = $7"
    );

    let statement = "SELECT o.id FROM dbo.orders o WHERE o.customer_id = 42 AND o.note = \
                     N'it''s [secret]'";
    // the analyzer's entry sends a showplan to the T-SQL reader
    let (sql, plan) = crate::pg::plan::redact::redact(statement, ESTIMATED);
    for leak in ["secret", "42", "777", "778"] {
        assert!(ESTIMATED.contains(leak));
        assert!(
            !sql.contains(leak) && !plan.contains(leak),
            "{leak}: {sql}\n{plan}"
        );
    }
    assert!(sql.contains("customer_id = $1 AND o.note = $2"), "{sql}");
    // the same literal has the same placeholder in the statement and in the plan
    assert!(plan.contains("ScalarString=\"($1)\""), "{plan}");
    assert!(plan.contains("[o].[note]=$2\""), "{plan}");
    assert!(plan.contains("ConstValue=\"$2\""), "{plan}");
    // the figures and the names stay, and the plan still reads
    let (a, b) = (analyze(ESTIMATED).unwrap(), analyze(&plan).unwrap());
    assert_eq!(a.plan.summary, b.plan.summary);
    assert_eq!(a.plan.root.label(), b.plan.root.label());
    assert_eq!(of(&a, Rule::MissingIndex), of(&b, Rule::MissingIndex));

    // free content goes, and a plan that does not read is never given back
    let free = "<ShowPlanXML><!-- s1 --><InternalInfo><X v=\"s2\">s3</X></InternalInfo>\
                <P>s4 &lt; s5</P><Q Other=\"x 's6' [a'b]\"/></ShowPlanXML>";
    let (_, out) = redact::redact("", free);
    assert_eq!(
        out,
        "<ShowPlanXML><P></P><Q Other=\"x $1 [a&apos;b]\"/></ShowPlanXML>"
    );
    let (_, out) = redact::redact("", "<ShowPlanXML><A StatementText=\"'s7'\"></B>");
    assert!(!out.contains("s7") && out.contains("not redacted"), "{out}");
}

#[test]
fn a_paste_with_text_before_the_showplan_opens_and_is_redacted() {
    let paste = format!(
        "Microsoft SQL Server 2005 XML Showplan\n------ it's 'header'\n{ESTIMATED}\n\
         (1 row affected)\n"
    );
    assert!(is_showplan(&paste));
    assert_eq!(read(&paste).unwrap(), read(ESTIMATED).unwrap());
    assert_eq!(
        analyze(&paste).unwrap().plan,
        analyze(ESTIMATED).unwrap().plan
    );
    let (_, out) = crate::pg::plan::redact::redact("", &paste);
    assert!(out.starts_with("<ShowPlanXML "), "{out}");
    for leak in ["secret", "42", "777", "header"] {
        assert!(!out.contains(leak), "{leak}: {out}");
    }
    assert!(is_showplan(
        "<?xml version=\"1.0\" encoding=\"utf-16\"?><p:ShowPlanXML/>"
    ));
    // a rest of a showplan has no root tag: it is not a plan, and it is not given back
    let (_, out) = crate::pg::plan::redact::redact("", "x='s1' s2\" /></ShowPlanXML>");
    assert_eq!(out, redact::LEFT_OUT);
    // the word in a literal leaves a PostgreSQL plan to PostgreSQL's reader
    for plan in [
        "Seq Scan on t  (cost=0.00..1.00 rows=1 width=4)\n  Filter: (a = '<ShowPlanXML>'::text)",
        "[{\"Plan\": {\"Node Type\": \"Seq Scan\", \"Filter\": \"(a = '<ShowPlanXML>'::text)\"}}]",
    ] {
        assert!(!is_showplan(plan));
        assert_eq!(analyze(plan).unwrap().plan.engine, Engine::Postgres);
        let (sql, out) = crate::pg::plan::redact::redact("SELECT $$s1$$", plan);
        assert_eq!(sql, "SELECT $1");
        assert!(out.contains("(a = $2::text)"), "{out}");
    }
}

#[test]
fn a_remote_query_is_one_placeholder() {
    // the linked server's dialect: a T-SQL reader would keep `s1`
    let (_, out) = redact::redact(
        "",
        "<ShowPlanXML><RemoteQuery RemoteQuery=\"SELECT `it's` FROM t WHERE a = $$s1$$\"/>\
         </ShowPlanXML>",
    );
    assert_eq!(
        out,
        "<ShowPlanXML><RemoteQuery RemoteQuery=\"$1\"/></ShowPlanXML>"
    );
}

#[test]
fn a_utf16_file_is_decoded() {
    let text = "<ShowPlanXML A=\"è\"/>";
    let file = |mark: [u8; 2], unit: fn(u16) -> [u8; 2]| -> Vec<u8> {
        mark.into_iter()
            .chain(text.encode_utf16().flat_map(unit))
            .collect()
    };
    assert_eq!(decode(&file([0xff, 0xfe], u16::to_le_bytes)), text);
    assert_eq!(decode(&file([0xfe, 0xff], u16::to_be_bytes)), text);
    assert_eq!(decode(text.as_bytes()), text);
}

#[test]
fn one_statement_is_cut_right_after_a_byte_order_mark() {
    let marked = format!("\u{feff}{STATEMENTS}");
    for i in 0..read(STATEMENTS).unwrap().len() {
        let one = one_statement(STATEMENTS, i).unwrap();
        assert_eq!(one_statement(&marked, i).unwrap(), one);
        assert_eq!(read(&one).unwrap().len(), 1);
    }
}

#[test]
fn a_broadcast_is_not_a_misestimate() {
    let odd = PARALLEL.replacen("EstimateRows=\"50\"", "EstimateRows=\"5\"", 1);
    let on_root = |raw: &str| {
        let a = analyze(raw).unwrap();
        of(&a, Rule::Misestimate).iter().any(|f| f.node == Some(0))
    };
    assert!(on_root(&odd));
    let broadcast = odd.replace(
        "<Parallelism>",
        "<Parallelism PartitioningType=\"Broadcast\">",
    );
    assert!(!on_root(&broadcast));
    let a = analyze(&broadcast).unwrap();
    assert_eq!(a.plan.root.calc.estimate, None);
    assert_eq!(a.plan.root.calc.rows, Some(5000.0));
}

#[test]
fn the_confirm_says_that_a_commit_keeps_the_changes() {
    let c = classify("UPDATE dbo.orders SET total = 0", Dialect::MsSql);
    assert!(c.needs_confirm());
    let q = c.question();
    assert!(q.contains("A COMMIT in the batch") && q.contains("keeps the changes"));
    assert!(!q.contains("dblink"), "{q}");
    let pg = classify("UPDATE orders SET total = 0", Dialect::Postgres).question();
    assert!(pg.contains("dblink") && !pg.contains("COMMIT"), "{pg}");
}

#[test]
fn the_display_text_is_indented_and_the_figures_stay() {
    assert_eq!(ESTIMATED.lines().count(), 1);
    let text = pretty(ESTIMATED);
    assert!(text.starts_with("<ShowPlanXML "), "{}", &text[..40]);
    assert!(text.contains("\n  <BatchSequence>\n    <Batch>\n"));
    assert_eq!(read(&text).unwrap(), read(ESTIMATED).unwrap());
    assert_eq!(pretty("<a><b></a>"), "<a><b></a>");
    assert_eq!(pretty(&text), text);
}

#[test]
fn an_agents_answers_use_sql_server_words() {
    let a = analyze(PARALLEL).unwrap();
    let d = digest(&a, 5);
    assert_eq!(d["engine"], "SQL Server");
    assert_eq!(d["logical_read_pages"], 13_000.0);
    assert_eq!(d["slowest"][0]["node"], 1);
    assert!(d.get("shared_hit_blocks").is_none());
    let n = answer::node(&analyze(ESTIMATED).unwrap(), 0).unwrap();
    assert_eq!(
        n["exclusive_cost"], 0.0005,
        "a small cost is not rounded to 0"
    );
    let c = compare(&analyze(ESTIMATED).unwrap(), &a);
    assert!(c.totals.iter().all(|t| !t.label.contains("hared")));
    assert!(
        summary(&c).contains("Subtree cost: 0.5 → 12.4"),
        "{}",
        summary(&c)
    );
}

#[test]
fn small_costs_keep_their_digits() {
    for (v, text) in [
        (0.0, "0"),
        (0.0032831, "0.003283"),
        (0.5, "0.5"),
        (12.4, "12.4"),
        (999.96, "1000"),
        (45_210.7, "45211"),
    ] {
        assert_eq!(cost_text(v), text);
    }
}
