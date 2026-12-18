//! One plan analyzer tab (`PanelKind::DbPlan`): a PostgreSQL plan or a SQL Server showplan, read
//! by `kubiq_db::pg::plan`, the view it is shown in, the selected node, and the toggles a Re-explain sends.
//!
//! The tab is opened from a SQL tab's plan result ("Open in analyzer") with that plan, and keeps
//! the statement, the connection and the database. Re-explain needs only the SQL tab's read-only
//! lock, read again each time.
//! A plan tab can also hold a pasted plan (any format `EXPLAIN` writes) or a `*.pgplan.md`
//! document's plan. Neither has a connection, so Re-explain is not offered. A document's tab lives
//! in [`PlanDocs`], keyed by the project and the file tab, not in the project's database state.
//! It mints a [`DbSessionId`] of its own: a Re-explain is a `DbQuery` on that session, and the reply
//! is routed here by it. A saved layout keeps the panel's key (`PanelKind::DB_PLAN`), so a mode or
//! project switch puts it back in its place. The plan itself is not saved: after a restart the
//! key names no tab, and the panel stays hidden like any database tab without its state.
//!
//! The graph layout, the key walk and the statistics are pure functions here, tested without a
//! window.
//!
//! **A plan is read off the window's thread.** [`DbPlanTab::job`] marks the tab as reading and
//! gives a [`PlanJob`]. The window runs [`PlanJob::run`] on the background executor and hands the
//! answer to [`DbPlanTab::apply`], which drops an answer a newer job has replaced. The tab keeps
//! the last plan on screen while it reads. [`DbPlanTab::set_plan`] does both on the caller's
//! thread, for a plan the server just sent and for the tests.

use std::collections::HashMap;

use gpui::{App, Entity, Global, ScrollHandle};
use gpui_component::input::TextareaState;
use kubiq_db::pg::plan::capture::ExplainGates;
use kubiq_db::pg::plan::compare::{Comparison, compare};
use kubiq_db::pg::plan::{
    Analysis, AnalyzeCheck, Engine, Format, PgNode, Severity, doc, hypo, redact,
};
use kubiq_db::pg::version::PgVersion;
use kubiq_db::sql::Dialect;
use kubiq_proto::db::{DbPlanAgentState, DbPlanNote, DbPlanProposal, DbPlanShared};
use kubiq_proto::ids::{DbConnId, DbPlanId, DbQueryId, DbSessionId, ProjectId};
use kubiq_proto::work::AgentId;

pub mod raw_text;
#[cfg(test)]
mod showplan_tests;
use raw_text::RawText;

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
    /// Two plans side by side: offered only while the tab holds a comparison.
    Compare,
}

impl PlanView {
    pub const ALL: [PlanView; 5] = [
        PlanView::Graph,
        PlanView::Table,
        PlanView::Stats,
        PlanView::Raw,
        PlanView::Compare,
    ];

    pub fn label(self) -> &'static str {
        match self {
            PlanView::Graph => "Graph",
            PlanView::Table => "Table",
            PlanView::Stats => "Stats",
            PlanView::Raw => "Raw",
            PlanView::Compare => "Compare",
        }
    }
}

/// What the plan a job reads is compared with.
#[derive(Clone, Debug)]
pub enum Before {
    /// Nothing given: a text with two plans or more compares its first two.
    None,
    /// Keep the tab's comparison: another plan of the same text is picked.
    Keep,
    /// A second text, whose first plan is the "after": a document's second `pgplan` block. The
    /// labels are the two blocks' headings.
    Raw(String, [String; 2]),
    /// The plan the new one replaces: a Re-explain.
    Plan(Box<Analysis>),
}

/// One plan read, to run off the window's thread ([`PlanJob::run`]).
#[derive(Clone, Debug)]
pub struct PlanJob {
    pub raw: String,
    /// The plan of the text to show.
    pub index: usize,
    /// The format override, `None` to detect.
    pub format: Option<Format>,
    pub before: Before,
    /// Keep the selected node when it is still in the plan: an edit of a document.
    pub keep_place: bool,
}

/// What a [`PlanJob`] gives: the plan and everything the views cache about it.
#[derive(Clone, Debug)]
pub struct Loaded {
    pub count: usize,
    pub index: usize,
    pub analysis: Analysis,
    pub layout: Vec<(f32, f32)>,
    pub marks: Vec<NodeMarks>,
    pub raw_text: RawText,
    /// `None` with `keep` set: the tab keeps the comparison it has.
    pub compare: Option<(Comparison, [String; 2])>,
    pub keep: bool,
    pub keep_place: bool,
}

impl PlanJob {
    /// Read, enrich, check, lay out and compare. Pure: it runs on any thread.
    pub fn run(self) -> Result<Loaded, String> {
        let mut all = kubiq_db::pg::plan::analyze_as(&self.raw, self.format)?;
        let count = all.len();
        let index = self.index.min(count - 1);
        // Two statements of one SQL Server batch are not two plans of one statement.
        let unlike = matches!(self.before, Before::None)
            && count >= 2
            && all[0].plan.statement.as_ref().map(|s| &s.text)
                != all[1].plan.statement.as_ref().map(|s| &s.text);
        let two = |a: &str, b: &str| [a.to_string(), b.to_string()];
        let (compare, keep) = match self.before {
            Before::Keep => (None, true),
            Before::Plan(old) => (
                Some((compare(&old, &all[index]), two("Before", "After"))),
                false,
            ),
            Before::Raw(text, labels) => (
                kubiq_db::pg::plan::analyze(&text)
                    .ok()
                    .map(|after| (compare(&all[index], &after), labels)),
                false,
            ),
            Before::None if count >= 2 => (
                Some((compare(&all[0], &all[1]), two("Plan 1", "Plan 2"))),
                false,
            ),
            Before::None => (None, false),
        };
        let compare = compare.filter(|_| !unlike);
        let analysis = all.swap_remove(index);
        Ok(Loaded {
            count,
            index,
            layout: layout(&analysis),
            marks: marks(&analysis),
            raw_text: RawText::new(&self.raw),
            analysis,
            compare,
            keep,
            keep_place: self.keep_place,
        })
    }
}

/// A cached detection: text length, text hash, forced format, detected line.
pub type DetectedLine = (usize, u64, Option<Format>, String);

/// The "Analyze a plan" dialog (`inbox-postgres-advanced.md` §11.6): the plan, its format, the
/// statement, and the connection a Re-explain runs on. Only the plan is needed.
pub struct AnalyzeDialog {
    pub plan: Entity<TextareaState>,
    pub query: Entity<TextareaState>,
    /// The format override, `None` to detect.
    pub format: Option<Format>,
    /// The connection for Re-explain. `None`: the tab has no Re-explain.
    pub conn: Option<DbConnId>,
    /// The last [`detected`] line, by the text's length and hash and the forced format. The
    /// dialog draws every frame, and the detection reads the whole text.
    pub line: std::cell::RefCell<Option<DetectedLine>>,
}

impl AnalyzeDialog {
    /// [`detected`] for `text`, read again only when the text or the format changed.
    pub fn line(&self, text: &str) -> String {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        text.hash(&mut h);
        let key = (text.len(), h.finish(), self.format);
        let mut cached = self.line.borrow_mut();
        match cached.as_ref() {
            Some((len, hash, format, line)) if (*len, *hash, *format) == key => line.clone(),
            _ => {
                let line = detected(text, self.format);
                *cached = Some((key.0, key.1, key.2, line.clone()));
                line
            }
        }
    }
}

/// The dialog's line under the plan field: the format detected, or the one forced.
pub fn detected(plan: &str, forced: Option<Format>) -> String {
    let t = plan.trim();
    if forced.is_none() && kubiq_db::mssql::plan::is_showplan(t) {
        return "Detected: SQL Server showplan.".into();
    }
    if t.is_empty() {
        return "Paste EXPLAIN output: JSON, XML, YAML or text.".into();
    }
    match forced {
        Some(f) => format!("Read as {}.", f.name()),
        None => {
            let chunks = kubiq_db::pg::plan::read::chunks(t);
            let first = chunks.first().map_or(t, String::as_str);
            let f = kubiq_db::pg::plan::read::detect(first);
            match chunks.len() {
                0 | 1 => format!("Detected: {}.", f.name()),
                n => format!("Detected: {}, {n} plans.", f.name()),
            }
        }
    }
}

/// What an "Ask agent" is about (§12.2): the plan (from the toolbar or the SQL tab's plan
/// summary), one node (its context menu) or one finding (by its place in the findings).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AskAbout {
    Plan,
    Node(usize),
    Finding(usize),
}

/// The send panel of an "Ask agent" with no bound agent (§12.2), drawn at the top of the plan
/// tab: what is asked, the running agents the user can pick, and the one picked (`None`: a new
/// agent).
#[derive(Clone, Debug, PartialEq)]
pub struct AskDialog {
    pub about: AskAbout,
    /// The running agents of the project, by id and title.
    pub targets: Vec<(AgentId, String)>,
    pub pick: Option<AgentId>,
    /// The connection's name and whether agents can see it, `None` for a plan with no connection.
    pub conn: Option<(DbConnId, String, bool)>,
}

impl AskDialog {
    /// The connection is closed to agents: the dialog sends nothing and offers its Agents section.
    pub fn no_access(&self) -> bool {
        self.conn.as_ref().is_some_and(|(_, _, open)| !open)
    }
}

/// A proposal the user applied (§12.3): its SQL is in a SQL tab, and the loop waits for it to run
/// there. Then the plan tab explains again and reports the delta to the agent that proposed it.
#[derive(Clone, Debug, PartialEq)]
pub struct Applying {
    pub proposal: u32,
    pub kind: &'static str,
    pub sql: String,
    /// The agent to report to: the proposer, else the plan's agent.
    pub agent: Option<AgentId>,
    /// The SQL tab the statement went to.
    pub session: DbSessionId,
    /// The statement ran, and the Re-explain is out: the report goes when the new plan is read.
    pub ran: bool,
}

/// The report to the agent once an applied proposal ran and the plan was explained again
/// (§12.3): what ran, and the delta from `kubiq_db::pg::plan::compare::summary`.
pub fn loop_report(applying: &Applying, plan: DbPlanId, comparison: &Comparison) -> String {
    format!(
        "The user ran your {} proposal {} on plan {plan}:\n{}\nKubiq explained the statement \
         again. Plan {plan} now holds the new plan. The change:\n{}\nAnswer in one or two \
         sentences whether it helped. Read the new plan with read_plan if you need more.",
        applying.kind,
        applying.proposal,
        applying.sql.trim(),
        kubiq_db::pg::plan::compare::summary(comparison),
    )
}

/// The report when an applied proposal failed in its SQL tab.
pub fn loop_failed(applying: &Applying, plan: DbPlanId, error: &str) -> String {
    format!(
        "The user ran your {} proposal {} on plan {plan}, and it failed: {error}\nNothing \
         changed in the plan.",
        applying.kind, applying.proposal,
    )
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
    /// `None` for a pasted plan or a document's: nothing to re-explain on.
    pub conn: Option<DbConnId>,
    /// The connection's SQL dialect. It decides the toggles Re-explain offers and how a
    /// statement is classed before an analyze. PostgreSQL for a plan with no connection.
    pub dialect: Dialect,
    pub database: Option<String>,
    /// The statement the plan is of.
    pub sql: String,
    /// The statement came redacted, so Re-explain cannot run it. SQL Server reads a `$1` as
    /// money, and would plan another statement without an error.
    pub sql_redacted: bool,
    /// The tab label: `Plan · <first words>`.
    pub title: String,
    /// The plan as read, `None` while the first one is out or when it did not read.
    pub analysis: Option<Analysis>,
    /// The plan as it came, in its own format.
    pub raw: String,
    /// The format the shown plan was read in: its own chunk's, in a paste that mixes formats.
    pub format: Option<Format>,
    /// The plan shown, when the text holds several (a paste of several statements).
    pub index: usize,
    /// How many plans the text holds.
    pub count: usize,
    /// The `*.pgplan.md` tab this plan is drawn in, by its file key.
    pub file: Option<String>,
    /// The last Re-explain failed, or the plan did not read.
    pub error: Option<String>,
    pub view: PlanView,
    /// The selected node's id.
    pub selected: usize,
    /// Whether the node detail pane is open.
    pub detail: bool,
    pub analyze: bool,
    pub buffers: bool,
    /// The version-gated toggles ([`ExplainGates`]). `timing` on is the default `TIMING`.
    pub generic_plan: bool,
    pub memory: bool,
    pub serialize: bool,
    pub timing: bool,
    /// The connection's server, when it was connected as the tab opened or re-explained. It
    /// gates the toggles and goes into a saved document's `server_version`.
    pub version: Option<PgVersion>,
    /// The format the text is read as, `None` to detect each chunk's ("Analyze a plan").
    pub forced: Option<Format>,
    /// The job reading the plan now. The tab draws "Reading…" while it runs.
    pub reading: Option<u64>,
    /// The last job's number.
    pub generation: u64,
    /// The Raw view's text, made with the plan.
    pub raw_text: RawText,
    /// The plan compared with another, and the two sides' labels.
    pub compare: Option<(Comparison, [String; 2])>,
    /// Save plan… replaces the literals with `$n` placeholders (§12.2).
    pub redact: bool,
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
    /// The id the host keeps this plan under for agents (§12): minted by the first "Ask agent",
    /// or the host's for a plan an agent showed.
    pub plan_id: Option<DbPlanId>,
    /// The agent bound to the plan (the first that touched it) and its title. The tab is marked
    /// agent-controlled while one is.
    pub agent: Option<AgentId>,
    pub agent_title: String,
    /// The agents' notes on the nodes, and their open proposals, as the host last sent them.
    pub notes: Vec<DbPlanNote>,
    pub proposals: Vec<DbPlanProposal>,
    /// HypoPG is installed in the plan's database: **Try** is offered. `None` until the probe
    /// answers ([`hypo::PROBE`]).
    pub hypopg: Option<bool>,
    /// The HypoPG probe in flight.
    pub probe: Option<DbQueryId>,
    /// The what-if plan in flight, and the index it tries.
    pub trying: Option<(DbQueryId, String)>,
    /// The index the Compare view's "after" side has as a hypothetical one, when it shows a Try.
    pub what_if: Option<String>,
    /// An applied proposal the loop waits on (§12.3).
    pub applying: Option<Applying>,
    /// A node's context menu: the node and where the pointer went down.
    pub menu: Option<(usize, (f32, f32))>,
    /// The "Ask agent" send panel, while it is up.
    pub ask: Option<AskDialog>,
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
    /// A tab over `raw`, read on the caller's thread.
    pub fn new(conn: Option<DbConnId>, database: Option<String>, sql: String, raw: String) -> Self {
        let mut tab = Self::empty(conn, database, sql);
        tab.set_plan(raw);
        tab
    }

    /// A tab with no plan yet: [`Self::job`] reads one.
    pub fn empty(conn: Option<DbConnId>, database: Option<String>, sql: String) -> Self {
        let session = DbSessionId::generate();
        Self {
            key: db_plan_key(session),
            session,
            conn,
            dialect: Dialect::Postgres,
            database,
            title: plan_title(&sql),
            sql,
            sql_redacted: false,
            analysis: None,
            raw: String::new(),
            format: None,
            index: 0,
            count: 0,
            file: None,
            error: None,
            view: PlanView::Graph,
            selected: 0,
            detail: true,
            analyze: false,
            buffers: true,
            generic_plan: false,
            memory: false,
            serialize: false,
            timing: true,
            version: None,
            forced: None,
            reading: None,
            generation: 0,
            raw_text: RawText::default(),
            compare: None,
            redact: false,
            source: None,
            read_only: false,
            query: None,
            confirm: None,
            scroll: ScrollHandle::new(),
            layout: Vec::new(),
            marks: Vec::new(),
            plan_id: None,
            agent: None,
            agent_title: String::new(),
            notes: Vec::new(),
            proposals: Vec::new(),
            hypopg: None,
            probe: None,
            trying: None,
            what_if: None,
            applying: None,
            menu: None,
            ask: None,
        }
    }

    /// The plan as the host keeps it for agents, under `id`: redacted when Redact literals is on.
    pub fn shared(&self, id: DbPlanId) -> DbPlanShared {
        // The plan tools read the first plan of a text. Of a batch's showplan they get the
        // statement on screen, so a node id means the same on both sides.
        let one = (self.count > 1 && self.engine() == Engine::SqlServer)
            .then(|| kubiq_db::mssql::plan::xml::one_statement(&self.raw, self.index))
            .flatten();
        let (title, sql, raw) = self.outgoing(one.as_ref().unwrap_or(&self.raw));
        DbPlanShared {
            id,
            title,
            sql,
            raw,
            conn: self.conn,
            database: self.database.clone(),
            redacted: self.redact,
        }
    }

    /// The title, the statement and the plan as they leave the tab: every way out takes them from
    /// here. With [`Self::redact`], each is redacted, and a plan that cannot be read is left out.
    fn outgoing(&self, raw: &str) -> (String, String, String) {
        if !self.redact {
            return (
                self.short_title().to_string(),
                self.sql.clone(),
                raw.to_string(),
            );
        }
        // `raw` is newer than `analysis` while a read runs.
        let readable = if self.reading.is_some() {
            kubiq_db::pg::plan::analyze_as(raw, self.forced).is_ok()
        } else {
            self.analysis.is_some()
        };
        let (sql, raw) = if readable {
            redact::redact(&self.sql, raw)
        } else {
            use kubiq_db::mssql::plan::redact as tsql;
            let sql = if self.dialect == Dialect::MsSql || raw.contains("ShowPlanXML") {
                tsql::redact(&self.sql, "").0
            } else {
                redact::redact(&self.sql, "").0
            };
            let left = if raw.trim().is_empty() {
                ""
            } else {
                tsql::LEFT_OUT
            };
            (sql, left.to_string())
        };
        // The tab's title holds the statement's first words: it is made again from the redacted
        // statement, so no literal leaves in it.
        let title = if sql.trim().is_empty() {
            redact::redact(self.short_title(), "").0
        } else {
            short(&plan_title(&sql)).to_string()
        };
        (title, sql, raw)
    }

    /// The `*.pgplan.md` name [`Self::document`] saves under, made from the title that leaves.
    pub fn file_name(&self) -> String {
        doc::file_name(&self.outgoing(&self.raw).0)
    }

    /// Picking `index` takes the plan away from its agents: they hold one statement of a showplan
    /// ([`Self::shared`]), and another one is another plan.
    pub fn pick_drops_agents(&self, index: usize) -> bool {
        index < self.count && index != self.index && self.engine() == Engine::SqlServer
    }

    /// Stop waiting on an applied proposal that gets no new plan: the agent to tell, and the
    /// text. `None` when the tab waits on none.
    pub fn end_loop(&mut self, why: &str) -> Option<(Option<AgentId>, String)> {
        let plan = self.plan_id?;
        let applying = self.applying.take()?;
        let why = if applying.ran {
            format!("the statement ran, but {why}")
        } else {
            format!("the result of the statement is not known, because {why}")
        };
        Some((applying.agent, loop_failed(&applying, plan, &why)))
    }

    /// The server the plan on screen comes from.
    pub fn engine(&self) -> Engine {
        self.analysis
            .as_ref()
            .map(|a| a.plan.engine)
            .unwrap_or_default()
    }

    /// Take what agents left on the plan.
    pub fn adopt(&mut self, state: &DbPlanAgentState) {
        self.plan_id = Some(state.plan.id);
        if !state.agent_title.is_empty() {
            self.agent = state.agent;
            self.agent_title = state.agent_title.clone();
        }
        self.notes = state.notes.clone();
        self.proposals = state.proposals.clone();
    }

    /// The "Ask agent" prompt (§12.2): short, with a link the agent reads through `read_plan`.
    /// It never pastes the plan. A finding is named by its id and title, which the agent's
    /// `read_plan` gives too.
    pub fn ask_prompt(&self, project: ProjectId, id: DbPlanId, about: AskAbout) -> String {
        let redacted = if self.redact {
            " Its literals are redacted to $n placeholders."
        } else {
            ""
        };
        let engine = self.engine().label();
        let finding = |i: usize| {
            self.analysis
                .as_ref()
                .and_then(|a| a.findings.get(i))
                .map(|f| (f.title.clone(), f.node))
        };
        let (question, node) = match about {
            AskAbout::Plan => (
                format!("Why is this {engine} plan slow, and what would make it faster?"),
                self.selected,
            ),
            AskAbout::Node(n) => (
                format!("Why is node {n} of this {engine} plan slow, and what would help it?"),
                n,
            ),
            AskAbout::Finding(i) => {
                let (title, node) = finding(i).unwrap_or_default();
                (
                    format!("Fix finding {i} (\"{title}\") of this {engine} plan."),
                    node.unwrap_or(self.selected),
                )
            }
        };
        let hypo = if self.hypopg == Some(true) {
            " HypoPG is installed: try_index tests an index without building it."
        } else {
            ""
        };
        format!(
            "{question}\n\n\
             Plan: kubiq://{project}/db/plan/{id}#node={node}\n\n\
             Read it with read_plan on kubiq-sql-read (the link's node is the one I am looking \
             at).{redacted} Put short notes on nodes with annotate_plan and changes with \
             propose.{hypo} Do not apply anything."
        )
    }

    /// The index statement **Try** runs for a finding, by its place in the findings: its
    /// `CreateIndex` suggestion, which Kubiq built from the plan.
    pub fn finding_index(&self, finding: usize) -> Option<String> {
        let f = self.analysis.as_ref()?.findings.get(finding)?;
        hypo::of_suggestion(f.suggestion.as_ref()?).map(str::to_string)
    }

    /// **Try** is offered: HypoPG is there, the tab has a connection and a statement, and nothing
    /// runs.
    pub fn can_try(&self) -> bool {
        self.hypopg == Some(true)
            && self.conn.is_some()
            && !self.sql.trim().is_empty()
            && !self.is_running()
    }

    /// The notes on one node.
    pub fn notes_on(&self, node: usize) -> impl Iterator<Item = &DbPlanNote> {
        self.notes
            .iter()
            .filter(move |n| n.node.is_some_and(|id| id as usize == node))
    }

    /// A pasted plan, with no connection and no plan yet: `Plan · pasted`.
    pub fn pasted() -> Self {
        let mut tab = Self::empty(None, None, String::new());
        tab.title = "Plan · pasted".into();
        tab
    }

    /// The toggles the tab's server takes, with the Analyze toggle as it is.
    pub fn gates(&self) -> ExplainGates {
        ExplainGates::of(self.version, self.analyze)
    }

    /// Start reading `raw`: the tab is marked as reading, and keeps the text for Save plan….
    /// Run the job, then hand its answer to [`Self::apply`] with the number this gives.
    pub fn job(&mut self, raw: String, before: Before) -> (u64, PlanJob) {
        self.generation += 1;
        self.reading = Some(self.generation);
        self.raw = raw.clone();
        let job = PlanJob {
            raw,
            index: self.index,
            format: self.forced,
            before,
            keep_place: false,
        };
        (self.generation, job)
    }

    /// A job's answer. An answer of an older job is dropped. A plan selects its slowest node
    /// (else the costliest), unless the job keeps the place, and sets the Analyze toggle from
    /// what the plan holds.
    pub fn apply(&mut self, generation: u64, read: Result<Loaded, String>) {
        if self.reading != Some(generation) {
            return;
        }
        self.reading = None;
        match read {
            Ok(l) => {
                let s = &l.analysis.plan.summary;
                if !l.keep_place || self.selected >= s.nodes {
                    self.selected = s.slowest.or(s.costliest).unwrap_or(0);
                }
                self.analyze = s.analyzed;
                self.count = l.count;
                self.index = l.index;
                self.format = Some(l.analysis.format);
                self.layout = l.layout;
                self.marks = l.marks;
                self.raw_text = l.raw_text;
                if !l.keep {
                    self.compare = l.compare;
                    self.what_if = None;
                }
                self.analysis = Some(l.analysis);
                self.error = None;
            }
            Err(e) => {
                self.count = 0;
                self.analysis = None;
                self.layout.clear();
                self.marks.clear();
                self.raw_text = RawText::default();
                self.compare = None;
                self.error = Some(format!("Plan not read: {e}"));
            }
        }
        if self.compare.is_none() && self.view == PlanView::Compare {
            self.view = PlanView::Graph;
        }
    }

    /// A plan arrived: read it on this thread.
    pub fn set_plan(&mut self, raw: String) {
        self.index = 0;
        let (generation, job) = self.job(raw, Before::None);
        self.apply(generation, job.run());
    }

    /// Show another of the plans the text holds, on this thread. The window runs the same job
    /// off its thread (`AppState::db_plan_pick`).
    pub fn pick(&mut self, index: usize) {
        if let Some((generation, job)) = self.pick_job(index) {
            self.apply(generation, job.run());
        }
    }

    /// The job that shows another plan of the text, if `index` is another one.
    pub fn pick_job(&mut self, index: usize) -> Option<(u64, PlanJob)> {
        if index >= self.count || index == self.index {
            return None;
        }
        let drops = self.pick_drops_agents(index);
        self.index = index;
        if drops {
            self.plan_id = None;
            self.agent = None;
            self.agent_title.clear();
            self.notes.clear();
            self.proposals.clear();
        }
        let raw = self.raw.clone();
        Some(self.job(raw, Before::Keep))
    }

    /// The text of Export: the plan alone, verbatim, and a file name with its format's
    /// extension (`.json`, `.xml`, `.yaml`, `.txt`). With [`Self::redact`], its literals are
    /// `$n` placeholders, numbered as in [`Self::document`].
    pub fn export(&self) -> (String, String) {
        let ext = match self.format.unwrap_or_default() {
            Format::Json => "json",
            Format::Xml => "xml",
            Format::Yaml => "yaml",
            Format::Text => "txt",
        };
        let (title, _, raw) = self.outgoing(&self.raw);
        let name = doc::file_name(&title);
        let stem = name.strip_suffix(doc::SUFFIX).unwrap_or(&name);
        (format!("{stem}.{ext}"), raw)
    }

    /// The title without `Plan · ` and without a trailing `…`. Not redacted: what leaves the tab
    /// takes its title from [`Self::outgoing`].
    fn short_title(&self) -> &str {
        short(&self.title)
    }

    /// The `*.pgplan.md` text this plan saves as (§11.7): the plan verbatim, the statement, and
    /// the front matter. `connection` is the connection's name. With [`Self::redact`], the
    /// literals of the statement and the plan are `$n` placeholders (§12.2).
    pub fn document(&self, connection: Option<String>, now_secs: u64) -> String {
        let mut options = Vec::new();
        if self.conn.is_some() && self.dialect != Dialect::Postgres {
            if self.analyze {
                options.push("analyze".to_string());
            }
        } else if self.conn.is_some() {
            let gates = self.gates();
            for (on, name) in [
                (self.analyze, "analyze"),
                (self.buffers, "buffers"),
                (self.generic_plan && gates.generic_plan, "generic_plan"),
                (self.memory && gates.memory, "memory"),
                (self.serialize && gates.serialize, "serialize"),
                (!self.timing && gates.timing, "timing_off"),
            ] {
                if on {
                    options.push(name.to_string());
                }
            }
        }
        if self.redact {
            options.push("redacted".to_string());
        }
        let (title, sql, raw) = self.outgoing(&self.raw);
        let meta = doc::Meta {
            title,
            format: self.format,
            captured: doc::timestamp(now_secs),
            source: if self.conn.is_some() {
                "kubiq"
            } else {
                "paste"
            }
            .into(),
            connection,
            database: self.database.clone(),
            server_version: self.version.map(|v| v.0),
            options,
        };
        let sql = (!sql.trim().is_empty()).then_some(sql.as_str());
        doc::write(&meta, sql, &raw)
    }

    /// The run in flight: a plan, or a **Try**. Stop cancels it.
    pub fn running(&self) -> Option<DbQueryId> {
        self.query.or(self.trying.as_ref().map(|(q, _)| *q))
    }

    pub fn is_running(&self) -> bool {
        self.running().is_some()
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

/// The plan tabs drawn inside `*.pgplan.md` file tabs, by the project and the file tab's key. The
/// viewer (`ui::db::plan_doc`) builds one when it first draws the file, and again when the text
/// moves. The editor drops the entry when the file tab closes or takes another path
/// ([`PlanDocs::forget`]).
#[derive(Default)]
pub struct PlanDocs {
    pub tabs: HashMap<(ProjectId, String), PlanDoc>,
}

/// One document's plan tab, and the text it was read from.
pub struct PlanDoc {
    pub text: String,
    pub tab: DbPlanTab,
}

impl Global for PlanDocs {}

pub fn plan_docs(cx: &mut App) -> &mut PlanDocs {
    cx.default_global::<PlanDocs>()
}

impl PlanDocs {
    /// The document plan tab a plan key names.
    pub fn by_key_mut(&mut self, key: &str) -> Option<&mut DbPlanTab> {
        self.tabs
            .values_mut()
            .map(|d| &mut d.tab)
            .find(|t| t.key == key)
    }

    /// Drop a file tab's plan tab: the tab closed, or Save as moved it to another path.
    pub fn forget(&mut self, project: ProjectId, file: &str) {
        self.tabs.remove(&(project, file.to_string()));
    }
}

/// A plan tab for a `*.pgplan.md` text, and the job that reads its first `pgplan` block. The
/// document's second block, if any, is what Compare shows the first one against. `previous`
/// keeps the view, the selection, the picked plan and the plan on screen across an edit, until
/// the job answers. No job when the document has no `pgplan` block.
pub fn doc_tab(
    file: &str,
    text: &str,
    previous: Option<DbPlanTab>,
) -> (DbPlanTab, Option<(u64, PlanJob)>) {
    let read = doc::read(text);
    let keep_place = previous.is_some();
    let mut tab = match previous {
        Some(mut t) => {
            t.sql = read.sql.clone().unwrap_or_default();
            t
        }
        None => DbPlanTab::empty(
            None,
            read.database.clone(),
            read.sql.clone().unwrap_or_default(),
        ),
    };
    tab.title = read
        .title
        .map_or_else(|| "Plan".into(), |t| format!("Plan · {t}"));
    tab.file = Some(file.to_string());
    let Some(first) = read.plans.first() else {
        tab.reading = None;
        tab.analysis = None;
        tab.compare = None;
        tab.error = Some("No `pgplan` block in this document.".into());
        return (tab, None);
    };
    let before = match read.plans.get(1) {
        Some(second) => {
            let label = |p: &doc::DocPlan, n: usize| {
                p.heading.clone().unwrap_or_else(|| format!("Plan {n}"))
            };
            Before::Raw(second.raw.clone(), [label(first, 1), label(second, 2)])
        }
        None => Before::None,
    };
    let (generation, mut job) = tab.job(first.raw.clone(), before);
    job.keep_place = keep_place;
    (tab, Some((generation, job)))
}

fn short(title: &str) -> &str {
    title
        .strip_prefix("Plan · ")
        .unwrap_or(title)
        .trim_end_matches('…')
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
    /// Shared blocks read, exclusive. The logical reads of a showplan.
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
        r.read += match &n.showplan {
            Some(op) => op.reads.map_or(0.0, |r| r.logical),
            None => n.calc.buffers.shared_read,
        };
    }
    let analyzed = a.plan.summary.timed();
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
        DbPlanTab::new(
            Some(DbConnId::generate()),
            None,
            "SELECT 1".into(),
            PLAN.into(),
        )
    }

    #[test]
    fn ask_agent_shares_a_redacted_plan_and_links_it_without_pasting_it() {
        let mut t = DbPlanTab::new(
            Some(DbConnId::generate()),
            None,
            "SELECT * FROM orders WHERE note = 'secret'".into(),
            PLAN.replace(
                "\"Relation Name\": \"orders\"",
                "\"Relation Name\": \"orders\",\n \"Filter\": \"(note = 'secret'::text)\"\n",
            ),
        );
        t.redact = true;
        let (project, id) = (ProjectId::generate(), DbPlanId::generate());
        let shared = t.shared(id);
        assert!(shared.redacted);
        assert!(!shared.sql.contains("secret"), "{}", shared.sql);
        assert!(!shared.raw.contains("secret"), "{}", shared.raw);
        assert_eq!(shared.conn, t.conn);
        assert!(!shared.title.contains("secret"), "{}", shared.title);
        let prompt = t.ask_prompt(project, id, AskAbout::Plan);
        assert!(prompt.contains(&format!("kubiq://{project}/db/plan/{id}#node=1")));
        assert!(prompt.contains("redacted"));
        assert!(
            !prompt.contains("orders"),
            "the prompt never pastes the plan"
        );
        let node = t.ask_prompt(project, id, AskAbout::Node(3));
        assert!(
            node.contains("node 3") && node.contains("#node=3"),
            "{node}"
        );
        assert!(!node.contains("try_index"), "no HypoPG, no try_index");
        t.hypopg = Some(true);
        assert!(
            t.ask_prompt(project, id, AskAbout::Plan)
                .contains("try_index")
        );
        if let Some(first) = t.analysis.as_ref().unwrap().findings.first().cloned() {
            let fix = t.ask_prompt(project, id, AskAbout::Finding(0));
            assert!(
                fix.contains(&format!("Fix finding 0 (\"{}\")", first.title)),
                "{fix}"
            );
            assert!(
                fix.contains(&format!("#node={}", first.node.unwrap_or(1))),
                "{fix}"
            );
        }
    }

    #[test]
    fn try_needs_hypopg_and_takes_a_kubiq_built_index() {
        let mut t = tab();
        assert!(!t.can_try(), "not before the probe");
        t.hypopg = Some(true);
        assert!(t.can_try());
        t.trying = Some((DbQueryId::generate(), "CREATE INDEX ON t (v)".into()));
        assert!(!t.can_try(), "one at a time");
        assert!(
            t.is_running(),
            "a Try blocks Re-explain and Stop cancels it"
        );
        t.trying = None;
        t.conn = None;
        assert!(!t.can_try(), "a pasted plan has nowhere to try");
        let a = t.analysis.as_ref().unwrap();
        let with_index = a.findings.iter().position(|f| {
            matches!(
                f.suggestion,
                Some(kubiq_db::pg::plan::Suggestion::CreateIndex(_))
            )
        });
        if let Some(i) = with_index {
            assert!(t.finding_index(i).unwrap().starts_with("CREATE INDEX"));
        }
        assert_eq!(t.finding_index(999), None);
    }

    #[test]
    fn the_loop_reports_the_delta_to_the_agent() {
        let before = tab();
        let after_raw = PLAN.replace("\"Execution Time\": 51", "\"Execution Time\": 9");
        let after = DbPlanTab::new(None, None, String::new(), after_raw);
        let c = compare(
            before.analysis.as_ref().unwrap(),
            after.analysis.as_ref().unwrap(),
        );
        let applying = Applying {
            proposal: 2,
            kind: "index",
            sql: "CREATE INDEX ON orders (customer_id);".into(),
            agent: None,
            session: DbSessionId::generate(),
            ran: true,
        };
        let id = DbPlanId::generate();
        let text = loop_report(&applying, id, &c);
        assert!(text.contains("index proposal 2"), "{text}");
        assert!(text.contains("Execution ms: 51 → 9"), "{text}");
        assert!(text.contains(&id.to_string()));
        let failed = loop_failed(&applying, id, "permission denied");
        assert!(failed.contains("failed: permission denied"));
    }

    #[test]
    fn a_tab_takes_what_agents_left_and_keeps_the_first_agent() {
        let mut t = tab();
        let id = DbPlanId::generate();
        let agent = AgentId::generate();
        let state = DbPlanAgentState {
            plan: t.shared(id),
            agent_title: "claude".into(),
            agent: Some(agent),
            notes: vec![DbPlanNote {
                node: Some(1),
                text: "no index".into(),
                agent: "claude".into(),
            }],
            proposals: Vec::new(),
        };
        t.adopt(&state);
        assert_eq!(t.plan_id, Some(id));
        assert_eq!(t.agent, Some(agent));
        assert_eq!(t.notes_on(1).count(), 1);
        assert_eq!(t.notes_on(0).count(), 0);
        // a state with no agent yet does not unbind the tab
        t.adopt(&DbPlanAgentState {
            agent_title: String::new(),
            agent: None,
            notes: Vec::new(),
            ..state
        });
        assert_eq!(t.agent_title, "claude");
        assert!(t.notes.is_empty());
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
        let t = DbPlanTab::new(Some(DbConnId::generate()), None, "x".into(), "oops".into());
        assert!(t.analysis.is_none());
        assert_eq!(
            t.error.as_deref(),
            Some("Plan not read: no plan node in the text")
        );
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
    fn a_paste_of_two_plans_picks_and_saves() {
        let text = "Seq Scan on a  (cost=0.00..1.00 rows=1 width=4)\n\nIndex Scan using i on b  (cost=0.00..2.00 rows=1 width=4)\n";
        let mut t = DbPlanTab::pasted();
        t.set_plan(text.into());
        assert_eq!((t.count, t.index, t.format), (2, 0, Some(Format::Text)));
        // two plans: Compare has the first two
        let (c, labels) = t.compare.clone().unwrap();
        assert_eq!(labels, ["Plan 1", "Plan 2"]);
        assert!(!c.nodes[0].same());
        assert!(t.conn.is_none());
        t.pick(1);
        assert_eq!(t.index, 1);
        assert_eq!(
            t.analysis.as_ref().unwrap().plan.root.label(),
            "Index Scan using i on b"
        );
        // picking keeps the comparison
        assert!(t.compare.is_some());
        let saved = t.document(None, 0);
        assert!(saved.starts_with("---\nkind: pgplan\nformat: text\ncaptured: 1970-01-01T00:00:00Z\nsource: paste\ntitle: pasted\n---"));
        let back = doc_now("plans/x.pgplan.md", &saved, None);
        assert_eq!(back.count, 2);
        assert_eq!(back.title, "Plan · pasted");
        assert_eq!(back.file.as_deref(), Some("plans/x.pgplan.md"));
        let kept = doc_now("plans/x.pgplan.md", &saved, Some(t));
        assert_eq!(kept.index, 1);
        assert_eq!(
            t_export(&kept),
            ("pasted.txt".to_string(), kept.raw.clone())
        );
    }

    /// A document's tab, its job run on this thread.
    fn doc_now(file: &str, text: &str, previous: Option<DbPlanTab>) -> DbPlanTab {
        let (mut tab, job) = doc_tab(file, text, previous);
        if let Some((generation, job)) = job {
            assert_eq!(tab.reading, Some(generation));
            tab.apply(generation, job.run());
        }
        tab
    }

    fn t_export(t: &DbPlanTab) -> (String, String) {
        t.export()
    }

    #[test]
    fn a_document_compares_its_first_two_blocks() {
        let text = "# t\n\n### before\n```pgplan\nSeq Scan on a  (cost=0.00..9.00 rows=1 width=4)\n```\n\n### after\n```pgplan\nIndex Scan using i on a  (cost=0.00..1.00 rows=1 width=4)\n```\n";
        let t = doc_now("plans/t.pgplan.md", text, None);
        let (c, labels) = t.compare.as_ref().unwrap();
        assert_eq!(labels, &["before".to_string(), "after".to_string()]);
        assert_eq!(c.totals[2].before, Some(9.0));
        assert_eq!(c.totals[2].after, Some(1.0));
        let none = doc_now("plans/t.pgplan.md", "# t\n", None);
        assert!(none.analysis.is_none() && none.reading.is_none());
        assert_eq!(
            none.error.as_deref(),
            Some("No `pgplan` block in this document.")
        );
    }

    #[test]
    fn an_older_job_is_dropped_and_reading_shows() {
        let mut t = DbPlanTab::pasted();
        let (old, old_job) = t.job(PLAN.into(), Before::None);
        let (new, new_job) = t.job(
            "Seq Scan on a  (cost=0.00..1.00 rows=1 width=4)".into(),
            Before::None,
        );
        assert_eq!(t.reading, Some(new));
        t.apply(old, old_job.run());
        assert!(t.analysis.is_none() && t.reading == Some(new));
        t.apply(new, new_job.run());
        assert_eq!(t.reading, None);
        assert_eq!(t.analysis.as_ref().unwrap().plan.summary.nodes, 1);
        assert!(t.raw_text.exact.starts_with("Seq Scan"));
    }

    #[test]
    fn a_reexplain_compares_with_the_plan_it_replaces() {
        let mut t = tab();
        let old = Box::new(t.analysis.clone().unwrap());
        let (g, job) = t.job(PLAN.into(), Before::Plan(old));
        t.apply(g, job.run());
        let (c, labels) = t.compare.as_ref().unwrap();
        assert_eq!(labels[0], "Before");
        assert!(c.nodes.iter().all(|n| n.same()));
        // a plan that does not read takes the comparison away, and the Compare view with it
        t.view = PlanView::Compare;
        t.set_plan("oops".into());
        assert!(t.compare.is_none());
        assert_eq!(t.view, PlanView::Graph);
        // pretty JSON in the Raw view
        t.set_plan(PLAN.into());
        let raw_text::Shown::Selectable(shown) = &t.raw_text.shown else {
            panic!("a small plan is selectable")
        };
        assert!(shown.contains("\n  {\n    \"Plan\""));
    }

    #[test]
    fn the_toggles_follow_the_server_version() {
        let mut t = tab();
        assert!(!t.gates().memory);
        t.version = PgVersion::from_server_version("17.2");
        t.analyze = false;
        let g = t.gates();
        assert!(g.generic_plan && g.memory && !g.serialize && !g.timing);
        t.analyze = true;
        let g = t.gates();
        assert!(!g.generic_plan && g.serialize && g.timing);
        t.memory = true;
        t.timing = false;
        t.redact = true;
        t.sql = "SELECT * FROM orders WHERE id = 42".into();
        let saved = t.document(Some("prod".into()), 0);
        assert!(saved.contains("server_version: 170002\n"), "{saved}");
        assert!(saved.contains("options: [analyze, buffers, memory, timing_off, redacted]\n"));
        assert!(saved.contains("WHERE id = $1"), "{saved}");
        assert!(!saved.contains("42"));
        t.raw = "Seq Scan on orders\n  Filter: (id = 42)\n".into();
        assert_eq!(t.export().1, "Seq Scan on orders\n  Filter: (id = $1)\n");
    }

    #[test]
    fn the_dialog_says_what_it_detected() {
        assert!(detected("", None).starts_with("Paste"));
        assert_eq!(detected("[{\"Plan\": {}}]", None), "Detected: json.");
        assert_eq!(detected("x", Some(Format::Yaml)), "Read as yaml.");
        let two = "Seq Scan on a  (cost=0.00..1.00 rows=1 width=4)\n(1 row)\nSeq Scan on b  (cost=0.00..1.00 rows=1 width=4)\n(1 row)\n";
        assert_eq!(detected(two, None), "Detected: text, 2 plans.");
    }

    #[test]
    fn titles() {
        assert_eq!(
            plan_title("SELECT *\nFROM orders"),
            "Plan · SELECT * FROM orders"
        );
        assert_eq!(
            plan_title(
                "-- top customers\nSELECT c.name, o.id, o.total, o.created_at FROM orders o"
            ),
            "Plan · SELECT c.name, o.id, o.total,…"
        );
        assert_eq!(plan_title("  "), "Plan");
    }
}
