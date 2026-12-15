//! The analyzer tab over a SQL Server showplan. The XML is written by hand from the schema.

use super::*;
use kubiq_db::pg::plan::Suggestion;

const fn statement() -> &'static str {
    "<StmtSimple StatementText=\"SELECT a FROM t WHERE a = 'secret'\" StatementType=\"SELECT\">\
     <QueryPlan CompileTime=\"1\"><MissingIndexes><MissingIndexGroup Impact=\"90\">\
     <MissingIndex Database=\"[d]\" Schema=\"[dbo]\" Table=\"[t]\"><ColumnGroup Usage=\"EQUALITY\">\
     <Column Name=\"[a]\"/></ColumnGroup></MissingIndex></MissingIndexGroup></MissingIndexes>\
     <RelOp NodeId=\"0\" PhysicalOp=\"Table Scan\" LogicalOp=\"Table Scan\" EstimateRows=\"9\" \
     EstimatedTotalSubtreeCost=\"0.0033\"><OutputList/><TableScan><Object Table=\"[t]\"/>\
     </TableScan></RelOp></QueryPlan></StmtSimple>"
}

fn showplan(statements: &str) -> String {
    format!(
        "<ShowPlanXML><BatchSequence><Batch><Statements>{statements}</Statements></Batch>\
         </BatchSequence></ShowPlanXML>"
    )
}

fn second() -> String {
    statement()
        .replace("SELECT a FROM t WHERE a = 'secret'", "SELECT 2")
        .replace("Table=\"[t]\"/>", "Table=\"[u]\"/>")
}

fn tab(raw: &str) -> DbPlanTab {
    let mut t = DbPlanTab::new(
        Some(DbConnId::generate()),
        None,
        "SELECT a FROM t WHERE a = 'secret'".into(),
        raw.into(),
    );
    t.dialect = Dialect::MsSql;
    t
}

#[test]
fn a_showplan_opens_like_a_postgres_plan_and_offers_no_try() {
    let mut t = tab(&showplan(statement()));
    assert_eq!(t.engine(), Engine::SqlServer);
    assert_eq!(
        (t.count, t.format, t.analyze),
        (1, Some(Format::Xml), false)
    );
    assert_eq!((t.layout.len(), t.marks.len()), (1, 1));
    assert_eq!(by_relation(t.analysis.as_ref().unwrap())[0].name, "t");
    // an index to create, and no probe said HypoPG is there
    let f = &t.analysis.as_ref().unwrap().findings[0];
    assert!(matches!(f.suggestion, Some(Suggestion::CreateIndex(_))));
    assert!(!t.can_try());
    let prompt = t.ask_prompt(ProjectId::generate(), DbPlanId::generate(), AskAbout::Plan);
    assert!(prompt.contains("this SQL Server plan"), "{prompt}");
    assert!(
        !prompt.contains("PostgreSQL") && !prompt.contains("HypoPG"),
        "{prompt}"
    );
    // a saved document names none of PostgreSQL's options
    t.analyze = true;
    let saved = t.document(Some("prod".into()), 0);
    assert!(saved.contains("options: [analyze]\n"), "{saved}");
    assert!(t.export().0.ends_with(".xml"));
}

#[test]
fn redact_covers_every_way_out_of_the_tab() {
    let mut t = tab(&showplan(statement()));
    t.redact = true;
    let shared = t.shared(DbPlanId::generate());
    let saved = t.document(None, 0);
    for text in [
        &shared.sql,
        &shared.raw,
        &shared.title,
        &saved,
        &t.export().1,
    ] {
        assert!(!text.contains("secret"), "{text}");
    }
    assert!(kubiq_db::pg::plan::analyze(&shared.raw).is_ok());
}

/// Every text that leaves the tab, the file names too.
fn ways_out(t: &DbPlanTab) -> Vec<String> {
    let s = t.shared(DbPlanId::generate());
    let (export, raw) = t.export();
    vec![
        s.title,
        s.sql,
        s.raw,
        t.document(None, 0),
        t.file_name(),
        export,
        raw,
    ]
}

#[test]
fn redact_covers_the_title_and_the_file_names() {
    // short enough for the whole literal to be in the title
    let sql = "SELECT a FROM t WHERE a='xyz'";
    let pg = "Seq Scan on t  (cost=0.00..1.00 rows=1 width=4)\n  Filter: (a = 'xyz'::text)";
    for raw in [showplan(statement()), pg.to_string()] {
        let mut t = DbPlanTab::new(None, None, sql.into(), raw);
        assert_eq!(t.file_name(), "select-a-from-t-where-a-xyz.pgplan.md");
        assert!(t.analysis.is_some());
        t.redact = true;
        for text in ways_out(&t) {
            assert!(!text.contains("xyz"), "{text}");
        }
        assert!(t.file_name().starts_with("select-a-from-t-where-a"));
        // a title with no statement behind it
        t.sql.clear();
        for text in ways_out(&t) {
            assert!(!text.contains("xyz"), "{text}");
        }
    }
}

#[test]
fn redact_leaves_out_a_plan_that_cannot_be_read() {
    let bad = [
        "no plan, only s1 and 's2'",
        "<ShowPlanXML><A StatementText=\"'s1' s2\"></B>",
        "{\"Plan\": \"s1 s2",
    ];
    for raw in bad {
        for dialect in [Dialect::MsSql, Dialect::Postgres] {
            let mut t = tab(raw);
            t.dialect = dialect;
            assert!(t.analysis.is_none());
            assert_eq!(t.export().1, raw, "Redact is off");
            t.redact = true;
            for text in ways_out(&t) {
                assert!(!text.contains("s1") && !text.contains("s2"), "{text}");
                assert!(!text.contains("secret"), "{text}");
            }
            assert!(t.export().1.contains("left out"));
        }
    }
    // the T-SQL reader takes a SQL Server statement also when its plan is not read
    let mut t = tab("nothing");
    t.sql = "SELECT [it's] FROM t WHERE a = 's1'".into();
    t.redact = true;
    assert_eq!(
        t.shared(DbPlanId::generate()).sql,
        "SELECT [it's] FROM t WHERE a = $1"
    );
    // a new text is checked itself while its read runs
    let mut t = tab(&showplan(statement()));
    t.redact = true;
    let _ = t.job("s1 s2".into(), Before::None);
    assert!(t.analysis.is_some() && !t.export().1.contains("s1"));
}

#[test]
fn a_loop_that_gets_no_new_plan_tells_its_agent() {
    let mut t = tab(&showplan(&format!("{}{}", statement(), second())));
    let (plan, agent) = (DbPlanId::generate(), AgentId::generate());
    t.plan_id = Some(plan);
    assert!(t.end_loop("x").is_none(), "no proposal waits");
    for ran in [true, false] {
        t.applying = Some(Applying {
            proposal: 1,
            kind: "index",
            sql: "CREATE INDEX i ON t (a)".into(),
            agent: Some(agent),
            session: DbSessionId::generate(),
            ran,
        });
        assert!(!t.pick_drops_agents(t.index) && !t.pick_drops_agents(9));
        assert!(t.pick_drops_agents(1));
        let (to, text) = t.end_loop("the user left").unwrap();
        assert_eq!(to, Some(agent));
        assert!(text.contains(&plan.to_string()), "{text}");
        assert!(text.contains("the user left"), "{text}");
        assert_eq!(text.contains("the statement ran"), ran, "{text}");
        assert!(t.applying.is_none());
    }
}

#[test]
fn a_batch_is_not_compared_with_itself_and_agents_get_the_statement_on_screen() {
    let mut t = tab(&showplan(&format!("{}{}", statement(), second())));
    assert_eq!(t.count, 2);
    assert!(
        t.compare.is_none(),
        "two statements are not two plans of one"
    );
    t.plan_id = Some(DbPlanId::generate());
    t.agent_title = "claude".into();
    t.pick(1);
    assert!(t.plan_id.is_none() && t.agent_title.is_empty());
    let shared = t.shared(DbPlanId::generate());
    let a = kubiq_db::pg::plan::analyze(&shared.raw).unwrap();
    assert_eq!(a.plan.root.label(), "Table Scan on u");
    assert_eq!(&a, t.analysis.as_ref().unwrap());
    // two plans of the same statement are compared, as in a PostgreSQL paste
    let twice = format!("{}\n{}", showplan(statement()), showplan(statement()));
    assert!(tab(&twice).compare.is_some());
}
