//! The plan tools (`inbox-postgres-advanced.md` §12.1), on the read server and so on both:
//! `analyze_plan`, `save_plan`, `read_plan`, `compare_plans`, `show_plan`, `annotate_plan`,
//! `propose` and `try_index` (HypoPG). `explain` is in the parent module, with the other tools
//! that reach a server.
//!
//! A plan is named by the [`DbPlanId`] `explain` or `analyze_plan` gave, by the
//! `kubiq://<project>/db/plan/<id>#node=<n>` link of an "Ask agent" prompt, or by a `*.pgplan.md`
//! path in the project. The plans are [`super::plans::Plans`]. A plan captured on a connection
//! is read only by an agent that can see that connection.
//!
//! `show_plan`, `annotate_plan` and `propose` change nothing on a server. Each broadcasts
//! `DbPlanAgent` with the plan as it stands, and the window draws it without taking focus. A
//! proposal is a card the user applies on their own connection. A `rewrite` proposal also opens a
//! shared editor (`open_editor`) on the plan's connection, holding the statement.

use std::time::{SystemTime, UNIX_EPOCH};

use kubiq_db::pg::plan::{Analysis, analyze, answer, compare::compare, doc};
use kubiq_proto::db::{DbPlanAgentState, DbPlanShared, DbProposalKind};
use kubiq_proto::ids::DbPlanId;
use kubiq_proto::messages::Message;
use serde_json::{Map, Value, json};

use super::plans::{Actor, no_plan};
use super::{AgentConn, Args, MAX_NAME, PLAN_TOP, SqlReach, Who, eligible, toon_of};

/// The longest note `annotate_plan` takes, in characters.
pub const MAX_NOTE: usize = 500;
/// The longest proposal statement, in characters.
pub const MAX_PROPOSAL_SQL: usize = 20_000;
/// The longest proposal reason, in characters.
pub const MAX_REASON: usize = 2_000;
/// The most characters of a raw plan `read_plan` returns.
pub const MAX_RAW: usize = 200_000;

pub(super) fn actor(who: &Who) -> Actor {
    Actor {
        agent: who.key.parse().ok(),
        title: who.title.to_string(),
    }
}

/// The space whose plans a call keeps. It has its own few places, beside the ones of the project.
fn owner<'a>(who: &'a Who) -> Option<&'a str> {
    who.space.then_some(who.key)
}

/// `Plan · <first words>`'s words: the statement's first line, at most 48 characters.
pub fn title_of(sql: &str) -> String {
    let line = sql.trim().lines().next().unwrap_or_default().trim();
    if line.is_empty() {
        return "plan".to_string();
    }
    let mut out: String = line.chars().take(48).collect();
    if line.chars().count() > 48 {
        out.push('…');
    }
    out
}

/// Keep a plan just captured or given, bound to the caller. Its id.
pub(super) fn keep(
    reach: &SqlReach,
    who: &Who,
    conn: Option<&AgentConn>,
    database: Option<String>,
    sql: &str,
    raw: String,
) -> Result<DbPlanId, String> {
    let id = reach.plans.keep_of(
        who.project,
        owner(who),
        DbPlanShared {
            id: DbPlanId::generate(),
            title: title_of(sql),
            sql: sql.to_string(),
            raw,
            conn: conn.map(|c| c.id),
            database,
            redacted: false,
        },
    )?;
    reach.plans.bind(who.project, id, &actor(who));
    Ok(id)
}

/// The digest of `explain` and `analyze_plan`: the plan id, the totals, the slowest nodes and the
/// findings. Never the raw plan.
pub(super) fn digest_answer(
    a: &Analysis,
    id: DbPlanId,
    connection: Option<&str>,
) -> Result<Value, String> {
    let mut value = kubiq_db::pg::plan::digest(a, PLAN_TOP);
    if let Value::Object(map) = &mut value {
        let mut out = Map::new();
        out.insert("plan".into(), json!(id.to_string()));
        if let Some(name) = connection {
            out.insert("connection".into(), json!(name));
        }
        out.append(map);
        value = Value::Object(out);
    }
    toon_of(&value)
}

/// What a `plan` argument names: an id (with a node, from a link), or a file in the project.
#[derive(Debug, PartialEq)]
pub enum PlanRef {
    Id(DbPlanId, Option<usize>),
    File(String),
}

pub fn plan_ref(text: &str) -> Result<PlanRef, String> {
    let text = text.trim();
    if doc::is_plan_doc(text) {
        return Ok(PlanRef::File(text.to_string()));
    }
    let (id, node) = match text.strip_prefix("kubiq://") {
        Some(link) => {
            let after = link
                .split_once("/db/plan/")
                .map(|(_, rest)| rest)
                .ok_or_else(|| format!("'{text}' is not a plan link"))?;
            match after.split_once('#') {
                Some((id, frag)) => (id, frag.strip_prefix("node=").and_then(|n| n.parse().ok())),
                None => (after, None),
            }
        }
        None => (text, None),
    };
    id.parse::<DbPlanId>()
        .map(|id| PlanRef::Id(id, node))
        .map_err(|_| {
            format!("'{text}' is not a plan id, a plan link or a *.pgplan.md path in the project")
        })
}

/// The plan an argument names, as it stands, with its node from a link. A plan on a connection
/// the agent cannot see is refused.
pub(super) fn resolve_plan(
    who: &Who,
    args: &Args,
    key: &str,
    reach: &SqlReach,
) -> Result<(DbPlanAgentState, Option<usize>), String> {
    let (id, node) = match plan_ref(args.required_text(key)?)? {
        PlanRef::Id(id, node) => (id, node),
        PlanRef::File(rel) => (from_file(who, reach, &rel)?, None),
    };
    let state = reach
        .plans
        .get(who.project, id)
        .ok_or_else(|| no_plan(id))?;
    let seen = eligible(false, who, reach);
    let conn = |id| seen.iter().find(|c| c.id == id);
    // An agent can have made it on another database of the server.
    if who.space
        && let Some(conn) = state.plan.conn.and_then(conn)
    {
        super::space::same_database(conn, state.plan.database.as_deref())?;
    }
    if state.plan.conn.is_some_and(|id| conn(id).is_none()) {
        return Err(
            "this plan was captured on a connection that is not open to agents. Ask the user to \
             give agents access in the connection's Agents section"
                .to_string(),
        );
    }
    Ok((state, node))
}

/// A `*.pgplan.md` file's first plan, kept under the file's own entry.
fn from_file(who: &Who, reach: &SqlReach, rel: &str) -> Result<DbPlanId, String> {
    let path = crate::files::path::resolve(&who.path, rel)
        .map_err(|e| format!("'{rel}' must name a file inside the project: {e}"))?;
    let len = std::fs::metadata(&path).map_err(|e| e.to_string())?.len();
    if len as usize > kubiq_db::pg::plan::read::MAX_PASTE {
        return Err(format!("'{rel}' is too large to be a plan"));
    }
    let text = std::fs::read_to_string(&path).map_err(|e| format!("'{rel}': {e}"))?;
    let parsed = doc::read(&text);
    let raw = parsed
        .plans
        .first()
        .map(|p| p.raw.clone())
        .ok_or_else(|| format!("'{rel}' has no pgplan block"))?;
    let sql = parsed.sql.unwrap_or_default();
    let title = parsed.title.unwrap_or_else(|| title_of(&sql));
    let id = reach.plans.keep_file(
        who.project,
        owner(who),
        &path.to_string_lossy(),
        DbPlanShared {
            id: DbPlanId::generate(),
            title,
            sql,
            raw,
            conn: None,
            database: parsed.database,
            redacted: false,
        },
    )?;
    Ok(id)
}

fn node_of(args: &Args, linked: Option<usize>) -> Result<Option<usize>, String> {
    Ok(args
        .integer("node", 0, u32::MAX as u64)?
        .map(|n| n as usize)
        .or(linked))
}

fn announce(
    reach: &SqlReach,
    who: &Who,
    state: DbPlanAgentState,
    reveal: bool,
    node: Option<usize>,
) {
    let state = reach.plans.for_window(who.project, state, reveal);
    reach.db.announce(Message::DbPlanAgent {
        project_id: who.project,
        state: Box::new(state),
        reveal,
        node: node.and_then(|n| u32::try_from(n).ok()),
    });
}

/// `analyze_plan`: a plan the agent holds, in any format, analyzed and kept. Runs nothing on a
/// server.
pub(super) fn analyze_plan(who: &Who, args: &Args, reach: &SqlReach) -> Result<Value, String> {
    let raw = args.required_text("plan")?.to_string();
    let sql = args.optional("query")?.unwrap_or_default();
    let a = analyze(&raw)?;
    let id = keep(reach, who, None, None, &sql, raw)?;
    digest_answer(&a, id, None)
}

/// `read_plan`: one node, a subtree, or the raw plan.
pub(super) fn read_plan(who: &Who, args: &Args, reach: &SqlReach) -> Result<Value, String> {
    let (state, linked) = resolve_plan(who, args, "plan", reach)?;
    let node = node_of(args, linked)?.unwrap_or(0);
    let view = args.optional("view")?.unwrap_or_else(|| "node".to_string());
    reach.plans.bind(who.project, state.plan.id, &actor(who));
    let id = state.plan.id.to_string();
    if view == "raw" {
        let raw: String = state.plan.raw.chars().take(MAX_RAW).collect();
        return toon_of(&json!({
            "plan": id,
            "redacted": state.plan.redacted,
            "cut": state.plan.raw.chars().count() > MAX_RAW,
            "raw": raw,
        }));
    }
    let a = analyze(&state.plan.raw)?;
    let mut value = match view.as_str() {
        "node" => answer::node(&a, node)?,
        "subtree" => answer::subtree(&a, node)?,
        other => {
            return Err(format!("'view' is node, subtree or raw, not '{other}'"));
        }
    };
    if let Value::Object(map) = &mut value {
        map.insert("plan".into(), json!(id));
        if view == "node" {
            let notes: Vec<Value> = state
                .notes
                .iter()
                .filter(|n| n.node == u32::try_from(node).ok())
                .map(|n| json!({ "agent": n.agent, "note": n.text }))
                .collect();
            map.insert("notes".into(), json!(notes));
        }
    }
    toon_of(&value)
}

/// `compare_plans`: the delta between two plans.
pub(super) fn compare_plans(who: &Who, args: &Args, reach: &SqlReach) -> Result<Value, String> {
    let (before, _) = resolve_plan(who, args, "before", reach)?;
    let (after, _) = resolve_plan(who, args, "after", reach)?;
    let c = compare(&analyze(&before.plan.raw)?, &analyze(&after.plan.raw)?);
    let mut value = answer::comparison(&c);
    if let Value::Object(map) = &mut value {
        map.insert("before".into(), json!(before.plan.id.to_string()));
        map.insert("after".into(), json!(after.plan.id.to_string()));
    }
    toon_of(&value)
}

/// `try_index`: the plan's statement planned again as if an index existed (HypoPG), without
/// building it. Two plain plans on the plan's connection, both read-only: one as the server
/// stands, one with the hypothetical index. The second is kept under a new plan id. Answers the
/// delta, and whether the planner used the index.
pub(super) fn try_index(who: &Who, args: &Args, reach: &SqlReach) -> Result<Value, String> {
    let (state, _) = resolve_plan(who, args, "plan", reach)?;
    let index = kubiq_db::pg::plan::hypo::check_index(args.required_text("index")?)?;
    let timeout = super::timeout_of(args)?;
    let plan = &state.plan;
    let conn_id = plan
        .conn
        .ok_or("this plan has no connection: it was pasted or read from a file")?;
    if plan.redacted {
        return Err("this plan's statement is redacted, so it cannot be planned again".into());
    }
    if plan.sql.trim().is_empty() {
        return Err("this plan has no statement to plan again".into());
    }
    let conn = eligible(false, who, reach)
        .into_iter()
        .find(|c| c.id == conn_id)
        .ok_or("the plan's connection is not open to agents")?;
    // a `$n` takes a generic plan (PostgreSQL 16+). Older servers answer with the driver's hint.
    let opts = kubiq_db::ExplainOptions {
        generic_plan: kubiq_db::pg::plan::capture::has_parameters(&plan.sql),
        ..Default::default()
    };
    let run = |hypothetical: Option<String>| {
        reach
            .db
            .explain(
                who.key,
                who.project,
                &who.path,
                conn.id,
                plan.database.clone(),
                plan.sql.clone(),
                opts,
                hypothetical,
                true,
                timeout,
            )
            .map_err(|f| super::failure_text(&f))
    };
    let before = run(None)?;
    let after = run(Some(index.clone()))?;
    let c = compare(&analyze(&before.raw)?, &analyze(&after.raw)?);
    // HypoPG names a hypothetical index `<oid>name`
    let used = after.raw.contains("\"Index Name\": \"<");
    let mut shared = plan.clone();
    shared.id = DbPlanId::generate();
    shared.title = title_of(&format!("what-if · {}", plan.title));
    shared.raw = after.raw;
    let id = reach.plans.keep_of(who.project, owner(who), shared)?;
    reach.plans.bind(who.project, id, &actor(who));
    let mut value = answer::comparison(&c);
    if let Value::Object(map) = &mut value {
        map.insert("plan".into(), json!(id.to_string()));
        map.insert("from".into(), json!(plan.id.to_string()));
        map.insert("index".into(), json!(index));
        map.insert("index_used".into(), json!(used));
        map.insert(
            "summary".into(),
            json!("Estimates only: a hypothetical index changes the plan, not the data. Nothing was built. Propose the index if it helps."),
        );
    }
    toon_of(&value)
}

/// `save_plan`: a plan as a new `*.pgplan.md` file in the project.
pub(super) fn save_plan(who: &Who, args: &Args, reach: &SqlReach) -> Result<Value, String> {
    let (state, _) = resolve_plan(who, args, "plan", reach)?;
    let plan = &state.plan;
    let rel = match args.optional("path")? {
        Some(path) => path,
        None => format!("plans/{}", doc::file_name(&plan.title)),
    };
    if !doc::is_plan_doc(&rel) {
        return Err(format!("'path' must end in {}", doc::SUFFIX));
    }
    if std::path::Path::new(&rel)
        .components()
        .any(|c| c.as_os_str() == ".git")
    {
        return Err("'path' must not be inside .git".to_string());
    }
    let path = crate::files::path::resolve_for_create(&who.path, &rel)
        .map_err(|e| format!("'path' must name a file inside the project: {e}"))?;
    if std::fs::symlink_metadata(&path).is_ok() {
        return Err(format!(
            "'{rel}' is there already: save_plan writes a new file only. Name another file."
        ));
    }
    let a = analyze(&plan.raw)?;
    let connection = plan.conn.and_then(|id| {
        eligible(false, who, reach)
            .into_iter()
            .find(|c| c.id == id)
            .map(|c| c.name)
    });
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let mut options = Vec::new();
    if a.plan.summary.analyzed {
        options.push("analyze".to_string());
    }
    if plan.redacted {
        options.push("redacted".to_string());
    }
    let meta = doc::Meta {
        title: plan.title.clone(),
        format: Some(a.format),
        captured: doc::timestamp(now),
        source: "kubiq".into(),
        connection,
        database: plan.database.clone(),
        server_version: None,
        options,
    };
    let sql = (!plan.sql.trim().is_empty()).then_some(plan.sql.as_str());
    let text = doc::write(&meta, sql, &plan.raw);
    std::fs::write(&path, &text).map_err(|e| format!("'{rel}' could not be written: {e}"))?;
    toon_of(&json!({
        "plan": plan.id.to_string(),
        "path": rel,
        "bytes": text.len(),
    }))
}

/// `show_plan`: open or reveal the plan's tab, on a node.
pub(super) fn show_plan(who: &Who, args: &Args, reach: &SqlReach) -> Result<Value, String> {
    let (state, linked) = resolve_plan(who, args, "plan", reach)?;
    let node = node_of(args, linked)?;
    if let Some(n) = node {
        answer::node(&analyze(&state.plan.raw)?, n)?;
    }
    let state = reach
        .plans
        .bind(who.project, state.plan.id, &actor(who))
        .unwrap_or(state);
    let id = state.plan.id.to_string();
    announce(reach, who, state, true, node);
    toon_of(&json!({ "plan": id, "shown": true, "node": node }))
}

/// `annotate_plan`: a short note on a node, or on the whole plan without `node`.
pub(super) fn annotate_plan(who: &Who, args: &Args, reach: &SqlReach) -> Result<Value, String> {
    let (state, linked) = resolve_plan(who, args, "plan", reach)?;
    let node = node_of(args, linked)?;
    let note = args.required_text("note")?.trim().to_string();
    if note.chars().count() > MAX_NOTE {
        return Err(format!("'note' is at most {MAX_NOTE} characters"));
    }
    if let Some(n) = node {
        answer::node(&analyze(&state.plan.raw)?, n)?;
    }
    let state = reach.plans.annotate(
        who.project,
        state.plan.id,
        &actor(who),
        node.and_then(|n| u32::try_from(n).ok()),
        note,
    )?;
    let (id, notes) = (state.plan.id.to_string(), state.notes.len());
    announce(reach, who, state, false, None);
    toon_of(&json!({ "plan": id, "node": node, "notes": notes }))
}

/// `propose`: a proposal card. It changes nothing: the user applies it.
pub(super) fn propose(who: &Who, args: &Args, reach: &SqlReach) -> Result<Value, String> {
    let (state, _) = resolve_plan(who, args, "plan", reach)?;
    let kind: DbProposalKind = serde_json::from_value(json!(args.required_text("kind")?.trim()))
        .map_err(|_| "'kind' is index, rewrite, analyze, vacuum or setting".to_string())?;
    let sql = args.required_text("sql")?.trim().to_string();
    if sql.chars().count() > MAX_PROPOSAL_SQL {
        return Err(format!("'sql' is at most {MAX_PROPOSAL_SQL} characters"));
    }
    let reason = args.optional("reason")?.unwrap_or_default();
    if reason.chars().count() > MAX_REASON {
        return Err(format!("'reason' is at most {MAX_REASON} characters"));
    }
    let count = analyze(&state.plan.raw)?.findings.len();
    let findings: Vec<u32> = match args.0.get("findings") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => items
            .iter()
            .map(|v| {
                v.as_u64()
                    .filter(|n| (*n as usize) < count)
                    .map(|n| n as u32)
                    .ok_or_else(|| {
                        format!(
                            "'findings' holds finding ids, from 0 to {}",
                            count.saturating_sub(1)
                        )
                    })
            })
            .collect::<Result<_, _>>()?,
        Some(_) => return Err("'findings' is a list of finding ids".to_string()),
    };
    let (state, n) = reach.plans.propose(
        who.project,
        state.plan.id,
        &actor(who),
        kind,
        sql.clone(),
        reason,
        findings,
    )?;
    // A rewrite opens beside the original, in a shared editor on the plan's connection.
    let editor = match (kind, state.plan.conn) {
        (DbProposalKind::Rewrite, Some(conn)) => {
            let name: String = format!("rewrite · {}", state.plan.title)
                .chars()
                .take(MAX_NAME)
                .collect();
            reach.db.open_editor(
                who.key,
                who.title,
                who.project,
                &name,
                conn,
                state.plan.database.clone(),
                Some(sql),
            );
            Some(name)
        }
        _ => None,
    };
    let id = state.plan.id.to_string();
    announce(reach, who, state, false, None);
    toon_of(&json!({
        "plan": id,
        "proposal": n,
        "editor": editor,
        "summary": "The proposal is a card in the user's plan analyzer. Nothing ran. The user applies or dismisses it, and you are told.",
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plan_is_named_by_id_link_or_file() {
        let id = DbPlanId::generate();
        assert_eq!(plan_ref(&id.to_string()), Ok(PlanRef::Id(id, None)));
        assert_eq!(
            plan_ref(&format!("kubiq://p/db/plan/{id}#node=3")),
            Ok(PlanRef::Id(id, Some(3)))
        );
        assert_eq!(
            plan_ref(&format!("kubiq://p/db/plan/{id}")),
            Ok(PlanRef::Id(id, None))
        );
        assert_eq!(
            plan_ref("plans/a.pgplan.md"),
            Ok(PlanRef::File("plans/a.pgplan.md".into()))
        );
        assert!(plan_ref("nope").is_err());
        assert!(plan_ref("kubiq://p/db/table/x").is_err());
    }

    #[test]
    fn a_title_is_the_first_line_cut() {
        assert_eq!(title_of("  SELECT 1\nFROM t"), "SELECT 1");
        assert_eq!(title_of(""), "plan");
        assert!(title_of(&"x".repeat(60)).ends_with('…'));
    }
}
