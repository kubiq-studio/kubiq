//! One plan analyzer tab (`PanelKind::DbPlan`): a PostgreSQL plan read by `kubiq_db::pg::plan`,
//! the view it is shown in, the selected node, and the toggles a Re-explain sends.
//!
//! The tab is opened from a SQL tab's plan result ("Open in analyzer") with that plan, and keeps
//! the statement, the connection and the database. Re-explain needs only the SQL tab's read-only
//! lock, read again each time.
//! It mints a [`DbSessionId`] of its own: a Re-explain is a `DbQuery` on that session, and the reply
//! is routed here by it. A saved layout keeps the panel's key (`PanelKind::DB_PLAN`), so a mode or
//! project switch puts it back in its place. The plan itself is not saved: after a restart the
//! key names no tab, and the panel stays hidden like any database tab without its state.
//!
//! The graph layout, the key walk and the statistics are pure functions here, tested without a
//! window.

use gpui::ScrollHandle;
use kubiq_db::pg::plan::{Analysis, AnalyzeCheck, PgNode, Severity};
use kubiq_proto::ids::{DbConnId, DbQueryId, DbSessionId};

/// What every plan tab key starts with.
const PREFIX: &str = "dbplan:";

/// The tab key: `dbplan:<session>`.
pub fn db_plan_key(session: DbSessionId) -> String {
    format!("{PREFIX}{session}")
}

/// The session a plan tab key names, if it is one.
pub fn db_plan_from_key(key: &str) -> Option<DbSessionId> {
    key.strip_prefix(PREFIX)?.parse().ok()
}

/// How the plan is shown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PlanView {
    #[default]
    Graph,
    Table,
    Stats,
    Raw,
}

impl PlanView {
    pub const ALL: [PlanView; 4] = [PlanView::Graph, PlanView::Table, PlanView::Stats, PlanView::Raw];

    pub fn label(self) -> &'static str {
        match self {
            PlanView::Graph => "Graph",
            PlanView::Table => "Table",
            PlanView::Stats => "Stats",
            PlanView::Raw => "Raw",
        }
    }
}

/// An arrow key, as the walk reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Up,
    Down,
    Left,
    Right,
}

pub struct DbPlanTab {
    pub key: String,
    pub session: DbSessionId,
    pub conn: DbConnId,
    pub database: Option<String>,
    /// The statement the plan is of.
    pub sql: String,
    /// The tab label: `Plan · <first words>`.
    pub title: String,
    /// The plan as read, `None` while the first one is out or when it did not read.
    pub analysis: Option<Analysis>,
    /// The JSON as the server gave it.
    pub raw: String,
    /// The last Re-explain failed, or the plan did not read.
    pub error: Option<String>,
    pub view: PlanView,
    /// The selected node's id.
    pub selected: usize,
    /// Whether the node detail pane is open.
    pub detail: bool,
    pub analyze: bool,
    pub buffers: bool,
    /// The SQL tab this was opened from. Each Re-explain reads its lock again.
    pub source: Option<DbSessionId>,
    /// The read-only lock a Re-explain runs under: the source SQL tab's (or the connection's)
    /// lock, read again at each Re-explain. The last one read when the SQL tab is gone.
    pub read_only: bool,
    /// The Re-explain in flight.
    pub query: Option<DbQueryId>,
    /// An analyze waiting for a yes: the statement's class and why.
    pub confirm: Option<AnalyzeCheck>,
    pub scroll: ScrollHandle,
    /// Each card's place in the graph, by node id ([`layout`]). Computed when the plan arrives,
    /// not on each frame.
    pub layout: Vec<(f32, f32)>,
    /// The findings on each node, by node id. Computed when the plan arrives.
    pub marks: Vec<NodeMarks>,
}

/// The findings on one node, as the graph and the table draw them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NodeMarks {
    pub worst: Option<Severity>,
    /// Every severity the node has, the worst first, without repeats.
    pub severities: Vec<Severity>,
    pub count: usize,
}

/// The [`NodeMarks`] of every node, in one pass over the findings.
pub fn marks(a: &Analysis) -> Vec<NodeMarks> {
    let mut out = vec![NodeMarks::default(); a.plan.summary.nodes];
    for f in &a.findings {
        let Some(m) = f.node.and_then(|id| out.get_mut(id)) else {
            continue;
        };
        m.count += 1;
        m.worst = m.worst.max(Some(f.severity));
        if !m.severities.contains(&f.severity) {
            m.severities.push(f.severity);
        }
    }
    for m in &mut out {
        m.severities.sort_by(|a, b| b.cmp(a));
    }
    out
}

impl DbPlanTab {
    pub fn new(conn: DbConnId, database: Option<String>, sql: String, raw: String) -> Self {
        let session = DbSessionId::generate();
        let mut tab = Self {
            key: db_plan_key(session),
            session,
            conn,
            database,
            title: plan_title(&sql),
            sql,
            analysis: None,
            raw: String::new(),
            error: None,
            view: PlanView::Graph,
            selected: 0,
            detail: true,
            analyze: false,
            buffers: true,
            source: None,
            read_only: false,
            query: None,
            confirm: None,
            scroll: ScrollHandle::new(),
            layout: Vec::new(),
            marks: Vec::new(),
        };
        tab.set_plan(raw);
        tab
    }

    /// A plan arrived: read it, select the slowest node (else the costliest), and take the
    /// Analyze toggle from what the plan holds.
    pub fn set_plan(&mut self, raw: String) {
        match kubiq_db::pg::plan::analyze(&raw) {
            Ok(analysis) => {
                let s = &analysis.plan.summary;
                self.selected = s.slowest.or(s.costliest).unwrap_or(0);
                self.analyze = s.analyzed;
                self.layout = layout(&analysis);
                self.marks = marks(&analysis);
                self.analysis = Some(analysis);
                self.error = None;
            }
            Err(e) => {
                self.analysis = None;
                self.layout.clear();
                self.marks.clear();
                self.error = Some(format!("Plan not read: {e}"));
            }
        }
        self.raw = raw;
    }

    pub fn is_running(&self) -> bool {
        self.query.is_some()
    }

    pub fn node(&self) -> Option<&PgNode> {
        self.analysis.as_ref()?.plan.node(self.selected)
    }

    /// Move the selection with an arrow key. The graph walks the tree (up to the parent, down to
    /// the first child, left and right among siblings); the table walks the rows.
    pub fn step(&mut self, step: Step) {
        let Some(a) = &self.analysis else {
            return;
        };
        self.selected = match self.view {
            PlanView::Table => {
                let last = a.plan.summary.nodes.saturating_sub(1);
                match step {
                    Step::Up | Step::Left => self.selected.saturating_sub(1),
                    Step::Down | Step::Right => (self.selected + 1).min(last),
                }
            }
            _ => walk(a, self.selected, step),
        };
    }
}

/// The tree walk of [`DbPlanTab::step`].
pub fn walk(a: &Analysis, from: usize, step: Step) -> usize {
    let nodes = a.plan.nodes();
    let Some(node) = nodes.get(from) else {
        return 0;
    };
    let siblings = |parent: Option<usize>| -> Vec<usize> {
        match parent.and_then(|p| nodes.get(p)) {
            Some(p) => p.plans.iter().map(|c| c.calc.id).collect(),
            None => vec![0],
        }
    };
    match step {
        Step::Up => node.calc.parent.unwrap_or(from),
        Step::Down => node.plans.first().map_or(from, |c| c.calc.id),
        Step::Left | Step::Right => {
            let row = siblings(node.calc.parent);
            let at = row.iter().position(|id| *id == from).unwrap_or(0);
            let next = match step {
                Step::Left => at.checked_sub(1),
                _ => Some(at + 1).filter(|n| *n < row.len()),
            };
            next.map_or(from, |n| row[n])
        }
    }
}

/// `Plan · <first words of the statement>`, at most about 32 characters.
pub fn plan_title(sql: &str) -> String {
    let words: Vec<&str> = sql
        .lines()
        .filter(|l| !l.trim_start().starts_with("--"))
        .flat_map(str::split_whitespace)
        .collect();
    let mut head = String::new();
    for w in words.iter() {
        if !head.is_empty() && head.chars().count() + w.chars().count() > 30 {
            head.push('…');
            break;
        }
        if !head.is_empty() {
            head.push(' ');
        }
        head.push_str(w);
    }
    if head.is_empty() {
        "Plan".into()
    } else {
        format!("Plan · {head}")
    }
}

/// The size of one node card at 100% zoom.
pub const CARD: (f32, f32) = (240.0, 100.0);
/// The space between two cards side by side, and between two levels.
pub const GAP: (f32, f32) = (24.0, 48.0);

/// Where each node's card sits (top-left, at 100% zoom), by node id: parents above their children,
/// each leaf in a column of its own, a parent centred over its children.
pub fn layout(a: &Analysis) -> Vec<(f32, f32)> {
    fn place(n: &PgNode, next_leaf: &mut f32, out: &mut Vec<(f32, f32)>) -> f32 {
        let y = n.calc.depth as f32 * (CARD.1 + GAP.1);
        let x = if n.plans.is_empty() {
            let x = *next_leaf;
            *next_leaf += CARD.0 + GAP.0;
            x
        } else {
            let xs: Vec<f32> = n.plans.iter().map(|c| place(c, next_leaf, out)).collect();
            (xs[0] + xs[xs.len() - 1]) / 2.0
        };
        if out.len() <= n.calc.id {
            out.resize(n.calc.id + 1, (0.0, 0.0));
        }
        out[n.calc.id] = (x, y);
        x
    }
    let mut out = Vec::new();
    place(&a.plan.root, &mut 0.0, &mut out);
    out
}

/// One line of the statistics.
#[derive(Clone, Debug, PartialEq)]
pub struct StatRow {
    pub name: String,
    pub count: usize,
    pub exclusive_ms: f64,
    pub exclusive_cost: f64,
    /// Shared blocks read, exclusive.
    pub read: f64,
}

fn group(a: &Analysis, key: impl Fn(&PgNode) -> Option<String>) -> Vec<StatRow> {
    let mut rows: Vec<StatRow> = Vec::new();
    for n in a.plan.nodes() {
        let Some(name) = key(n) else {
            continue;
        };
        let at = match rows.iter().position(|r| r.name == name) {
            Some(at) => at,
            None => {
                rows.push(StatRow {
                    name,
                    count: 0,
                    exclusive_ms: 0.0,
                    exclusive_cost: 0.0,
                    read: 0.0,
                });
                rows.len() - 1
            }
        };
        let r = &mut rows[at];
        r.count += 1;
        r.exclusive_ms += n.calc.exclusive_ms.unwrap_or(0.0);
        r.exclusive_cost += n.calc.exclusive_cost.unwrap_or(0.0);
        r.read += n.calc.buffers.shared_read;
    }
    let analyzed = a.plan.summary.analyzed;
    rows.sort_by(|x, y| {
        let (a, b) = if analyzed {
            (x.exclusive_ms, y.exclusive_ms)
        } else {
            (x.exclusive_cost, y.exclusive_cost)
        };
        b.total_cmp(&a)
    });
    rows
}

/// Time (or cost) per node type, the largest first.
pub fn by_type(a: &Analysis) -> Vec<StatRow> {
    group(a, |n| Some(n.kind().to_string()))
}

/// Time (or cost) per relation, the largest first. Nodes without a relation are left out.
pub fn by_relation(a: &Analysis) -> Vec<StatRow> {
    group(a, |n| {
        let rel = n.relation.as_deref()?;
        Some(match n.schema.as_deref() {
            Some(s) => format!("{s}.{rel}"),
            None => rel.to_string(),
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAN: &str = r#"[{"Plan": {"Node Type": "Hash Join", "Total Cost": 100, "Plan Rows": 10,
        "Actual Total Time": 50, "Actual Rows": 10, "Actual Loops": 1,
        "Plans": [
          {"Node Type": "Seq Scan", "Relation Name": "orders", "Total Cost": 80, "Plan Rows": 10,
           "Actual Total Time": 40, "Actual Rows": 10, "Actual Loops": 1},
          {"Node Type": "Hash", "Total Cost": 10, "Plan Rows": 1,
           "Actual Total Time": 5, "Actual Rows": 1, "Actual Loops": 1,
           "Plans": [{"Node Type": "Seq Scan", "Relation Name": "customers", "Total Cost": 10,
             "Plan Rows": 1, "Actual Total Time": 4, "Actual Rows": 1, "Actual Loops": 1}]}
        ]}, "Execution Time": 51}]"#;

    fn tab() -> DbPlanTab {
        DbPlanTab::new(DbConnId::generate(), None, "SELECT 1".into(), PLAN.into())
    }

    #[test]
    fn opens_on_the_slowest_node() {
        let t = tab();
        assert!(t.analysis.is_some());
        assert_eq!(t.selected, 1);
        assert!(t.analyze);
        assert_eq!(db_plan_from_key(&t.key), Some(t.session));
        assert_eq!(db_plan_from_key("dbsql:x"), None);
    }

    #[test]
    fn a_bad_plan_says_so() {
        let t = DbPlanTab::new(DbConnId::generate(), None, "x".into(), "oops".into());
        assert!(t.analysis.is_none());
        assert!(t.error.as_deref().unwrap().starts_with("Plan not read: plan is not JSON"));
    }

    #[test]
    fn arrows_walk_the_tree_and_the_rows() {
        let mut t = tab();
        t.selected = 0;
        t.step(Step::Down);
        assert_eq!(t.selected, 1);
        t.step(Step::Right);
        assert_eq!(t.selected, 2);
        t.step(Step::Right);
        assert_eq!(t.selected, 2);
        t.step(Step::Down);
        assert_eq!(t.selected, 3);
        t.step(Step::Up);
        assert_eq!(t.selected, 2);
        t.step(Step::Left);
        assert_eq!(t.selected, 1);
        t.step(Step::Up);
        t.step(Step::Up);
        assert_eq!(t.selected, 0);
        t.view = PlanView::Table;
        t.step(Step::Down);
        t.step(Step::Down);
        t.step(Step::Down);
        t.step(Step::Down);
        assert_eq!(t.selected, 3);
        t.step(Step::Up);
        assert_eq!(t.selected, 2);
    }

    #[test]
    fn layout_centres_parents_over_children() {
        let t = tab();
        let at = layout(t.analysis.as_ref().unwrap());
        assert_eq!(at.len(), 4);
        // leaves: orders in column 0, customers in column 1
        assert_eq!(at[1], (0.0, CARD.1 + GAP.1));
        assert_eq!(at[3].0, CARD.0 + GAP.0);
        // the Hash sits over its one child, the join between its two
        assert_eq!(at[2].0, at[3].0);
        assert_eq!(at[0].0, (at[1].0 + at[2].0) / 2.0);
        assert_eq!(at[0].1, 0.0);
    }

    #[test]
    fn marks_match_the_findings() {
        let t = tab();
        let a = t.analysis.as_ref().unwrap();
        assert_eq!(t.layout, layout(a));
        assert_eq!(t.marks.len(), a.plan.summary.nodes);
        for (id, m) in t.marks.iter().enumerate() {
            assert_eq!(m.worst, a.worst(id));
            assert_eq!(m.count, a.on_node(id).count());
        }
    }

    #[test]
    fn statistics_group_and_sort() {
        let t = tab();
        let a = t.analysis.as_ref().unwrap();
        let types = by_type(a);
        assert_eq!(types[0].name, "Seq Scan");
        assert_eq!(types[0].count, 2);
        assert_eq!(types[0].exclusive_ms, 44.0);
        let rels = by_relation(a);
        assert_eq!(rels.len(), 2);
        assert_eq!(rels[0].name, "orders");
    }

    #[test]
    fn titles() {
        assert_eq!(plan_title("SELECT *\nFROM orders"), "Plan · SELECT * FROM orders");
        assert_eq!(
            plan_title("-- top customers\nSELECT c.name, o.id, o.total, o.created_at FROM orders o"),
            "Plan · SELECT c.name, o.id, o.total,…"
        );
        assert_eq!(plan_title("  "), "Plan");
    }
}
