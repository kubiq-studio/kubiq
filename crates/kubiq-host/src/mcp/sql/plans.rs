//! The plans agents can name (`inbox-postgres-advanced.md` §12): a [`DbPlanId`] for each, per
//! project, **in the host's memory only**. A plan comes from `explain`, `analyze_plan`, a
//! `*.pgplan.md` file an agent named, or a plan tab's "Ask agent" (`DbPlanPublish`).
//!
//! The store keeps what agents leave on a plan: the bound agent (the first one that touched it),
//! its notes and its open proposals. The window draws them from `DbPlanAgent`, which carries the
//! whole [`DbPlanAgentState`] each time, so a window that missed one message is right at the next.
//! Only the plan text is left out after the first message, unless the message reveals the plan
//! ([`Plans::for_window`]). A settled proposal is reported to the agent that proposed it.
//! A project keeps at most [`MAX_PLANS`] and [`MAX_PROJECT_BYTES`] of plan text, and one plan at
//! most `MAX_SHARED_PLAN` bytes. The oldest goes first. A forgotten project's plans go.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};

use kubiq_proto::db::{
    DbPlanAgentState, DbPlanNote, DbPlanProposal, DbPlanShared, DbProposalKind, MAX_SHARED_PLAN,
};
use kubiq_proto::ids::{DbPlanId, ProjectId};
use kubiq_proto::work::AgentId;

/// The most plans one project keeps.
pub const MAX_PLANS: usize = 32;
/// The most notes one plan keeps.
pub const MAX_NOTES: usize = 50;
/// The most open proposals one plan keeps.
pub const MAX_PROPOSALS: usize = 20;
/// The most plan text one project keeps, in bytes. The oldest plans go first past it.
pub const MAX_PROJECT_BYTES: usize = 32 * 1024 * 1024;
/// The most plans, and the most plan text in bytes, one space keeps in one project. A space pushes out
/// only its own plans, and never one of the user or of an agent.
pub const MAX_SPACE_PLANS: usize = 8;
pub const MAX_SPACE_BYTES: usize = 2 * MAX_SHARED_PLAN;

struct Entry {
    state: DbPlanAgentState,
    /// The `*.pgplan.md` file it was read from, as its resolved path.
    file: Option<String>,
    /// The key of the space that made it. `None` is the user or an agent.
    owner: Option<String>,
    next_proposal: u32,
    /// A `DbPlanAgent` carried the plan text once: later ones carry only what agents left.
    announced: bool,
}

/// Who acts on a plan: the conversation (none for a terminal pane) and the title.
#[derive(Clone, Debug)]
pub struct Actor {
    pub agent: Option<AgentId>,
    pub title: String,
}

/// A proposal the user settled, and whom to tell: the agent that proposed it.
pub struct Settled {
    /// The plan as a window gets it ([`Plans::for_window`]).
    pub state: DbPlanAgentState,
    pub agent: Option<AgentId>,
    pub proposal: DbPlanProposal,
}

#[derive(Default)]
pub struct Plans {
    rows: Mutex<HashMap<ProjectId, Vec<Entry>>>,
}

impl Plans {
    /// Keep `plan`. A plan with the same id keeps its notes, proposals and agent, and takes the
    /// new text. The id is `plan.id`. A text longer than [`MAX_SHARED_PLAN`] is refused.
    pub fn keep(&self, project: ProjectId, plan: DbPlanShared) -> Result<DbPlanId, String> {
        self.keep_with(project, None, plan, None)
    }

    /// [`Plans::keep`] for a call that a space makes, when `owner` is its key.
    pub fn keep_of(
        &self,
        project: ProjectId,
        owner: Option<&str>,
        plan: DbPlanShared,
    ) -> Result<DbPlanId, String> {
        self.keep_with(project, owner, plan, None)
    }

    /// Keep the plan of a `*.pgplan.md` file: one entry for each file, by its resolved path, its
    /// text replaced. A space has an entry of its own.
    pub fn keep_file(
        &self,
        project: ProjectId,
        owner: Option<&str>,
        file: &str,
        mut plan: DbPlanShared,
    ) -> Result<DbPlanId, String> {
        if let Some(id) = self
            .lock()
            .get(&project)
            .and_then(|list| {
                let mut own = list.iter().filter(|e| e.owner.as_deref() == owner);
                own.find(|e| e.file.as_deref() == Some(file))
            })
            .map(|e| e.state.plan.id)
        {
            plan.id = id;
        }
        self.keep_with(project, owner, plan, Some(file.to_string()))
    }

    fn keep_with(
        &self,
        project: ProjectId,
        owner: Option<&str>,
        plan: DbPlanShared,
        file: Option<String>,
    ) -> Result<DbPlanId, String> {
        if plan.raw.len() > MAX_SHARED_PLAN {
            return Err(format!(
                "the plan is {} bytes, and the host keeps plans of at most {MAX_SHARED_PLAN} bytes",
                plan.raw.len()
            ));
        }
        let id = plan.id;
        let mut rows = self.lock();
        let list = rows.entry(project).or_default();
        match list.iter().position(|e| e.state.plan.id == id) {
            Some(at) => {
                let mut entry = list.remove(at);
                entry.announced &= entry.state.plan.raw == plan.raw;
                entry.state.plan = plan;
                entry.file = file.or(entry.file);
                list.push(entry);
            }
            None => {
                list.push(Entry {
                    state: DbPlanAgentState {
                        plan,
                        agent_title: String::new(),
                        agent: None,
                        notes: Vec::new(),
                        proposals: Vec::new(),
                    },
                    file,
                    owner: owner.map(str::to_string),
                    next_proposal: 1,
                    announced: false,
                });
            }
        }
        // the oldest go first, past the count or the bytes; the newest always stays
        let (most, most_bytes) = match owner {
            Some(_) => (MAX_SPACE_PLANS, MAX_SPACE_BYTES),
            None => (MAX_PLANS, MAX_PROJECT_BYTES),
        };
        loop {
            let own = || list.iter().filter(|e| e.owner.as_deref() == owner);
            let bytes: usize = own().map(|e| e.state.plan.raw.len()).sum();
            let count = own().count();
            if count <= 1 || (count <= most && bytes <= most_bytes) {
                break;
            }
            if let Some(oldest) = list.iter().position(|e| e.owner.as_deref() == owner) {
                list.remove(oldest);
            }
        }
        Ok(id)
    }

    /// Drop every plan of a project the catalogue forgot.
    pub fn forget(&self, project: ProjectId) {
        self.lock().remove(&project);
    }

    /// `state` as a `DbPlanAgent` carries it: the plan text the first time, and when the message
    /// reveals the plan (a window may have closed its tab). Else only what agents left.
    pub fn for_window(
        &self,
        project: ProjectId,
        mut state: DbPlanAgentState,
        reveal: bool,
    ) -> DbPlanAgentState {
        let mut rows = self.lock();
        let entry = rows
            .get_mut(&project)
            .and_then(|list| list.iter_mut().find(|e| e.state.plan.id == state.plan.id));
        if let Some(entry) = entry {
            if entry.announced && !reveal {
                state.plan.raw = String::new();
            }
            entry.announced = true;
        }
        state
    }

    /// The plan as it stands.
    pub fn get(&self, project: ProjectId, id: DbPlanId) -> Option<DbPlanAgentState> {
        self.lock()
            .get(&project)?
            .iter()
            .find(|e| e.state.plan.id == id)
            .map(|e| e.state.clone())
    }

    /// Bind the plan to `who` when no agent is bound yet. The plan as it stands.
    pub fn bind(&self, project: ProjectId, id: DbPlanId, who: &Actor) -> Option<DbPlanAgentState> {
        self.edit(project, id, who, |_| Ok(()))
            .ok()
            .map(|(state, ())| state)
    }

    /// Add `text` as `who`'s note on `node` (`None`: the whole plan).
    pub fn annotate(
        &self,
        project: ProjectId,
        id: DbPlanId,
        who: &Actor,
        node: Option<u32>,
        text: String,
    ) -> Result<DbPlanAgentState, String> {
        let title = who.title.clone();
        self.edit(project, id, who, move |e| {
            if e.state.notes.len() >= MAX_NOTES {
                return Err(format!("this plan has {MAX_NOTES} notes already"));
            }
            e.state.notes.push(DbPlanNote {
                node,
                text,
                agent: title,
            });
            Ok(())
        })
        .map(|(state, ())| state)
    }

    /// Add `who`'s proposal. The plan as it stands, and the proposal's id.
    #[allow(clippy::too_many_arguments)]
    pub fn propose(
        &self,
        project: ProjectId,
        id: DbPlanId,
        who: &Actor,
        kind: DbProposalKind,
        sql: String,
        reason: String,
        findings: Vec<u32>,
    ) -> Result<(DbPlanAgentState, u32), String> {
        let title = who.title.clone();
        let agent_id = who.agent;
        self.edit(project, id, who, move |e| {
            if e.state.proposals.len() >= MAX_PROPOSALS {
                return Err(format!(
                    "this plan has {MAX_PROPOSALS} open proposals already; wait for the user"
                ));
            }
            let n = e.next_proposal;
            e.next_proposal += 1;
            e.state.proposals.push(DbPlanProposal {
                id: n,
                kind,
                sql,
                reason,
                findings,
                agent: title,
                agent_id,
            });
            Ok(n)
        })
    }

    /// The user applied or dismissed proposal `proposal`: it leaves the plan.
    pub fn settle(&self, project: ProjectId, id: DbPlanId, proposal: u32) -> Option<Settled> {
        let mut rows = self.lock();
        let entry = rows
            .get_mut(&project)?
            .iter_mut()
            .find(|e| e.state.plan.id == id)?;
        let at = entry
            .state
            .proposals
            .iter()
            .position(|p| p.id == proposal)?;
        let proposal = entry.state.proposals.remove(at);
        let mut state = entry.state.clone();
        if entry.announced {
            state.plan.raw = String::new();
        }
        entry.announced = true;
        Some(Settled {
            state,
            agent: proposal.agent_id,
            proposal,
        })
    }

    fn edit<T>(
        &self,
        project: ProjectId,
        id: DbPlanId,
        who: &Actor,
        change: impl FnOnce(&mut Entry) -> Result<T, String>,
    ) -> Result<(DbPlanAgentState, T), String> {
        let mut rows = self.lock();
        let entry = rows
            .get_mut(&project)
            .and_then(|list| list.iter_mut().find(|e| e.state.plan.id == id))
            .ok_or_else(|| no_plan(id))?;
        let out = change(entry)?;
        if entry.state.agent_title.is_empty() {
            entry.state.agent = who.agent;
            entry.state.agent_title = who.title.clone();
        }
        Ok((entry.state.clone(), out))
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<ProjectId, Vec<Entry>>> {
        self.rows
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

pub fn no_plan(id: DbPlanId) -> String {
    format!(
        "no plan has the id {id} in this project. explain or analyze_plan gives a plan id, and the \
         host keeps the last {MAX_PLANS} plans"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(id: DbPlanId, raw: &str) -> DbPlanShared {
        DbPlanShared {
            id,
            title: "orders".into(),
            sql: "SELECT 1".into(),
            raw: raw.into(),
            conn: None,
            database: None,
            redacted: false,
        }
    }

    fn who(title: &str) -> Actor {
        Actor {
            agent: Some(AgentId::generate()),
            title: title.into(),
        }
    }

    #[test]
    fn the_first_agent_binds_and_notes_and_proposals_stay_with_a_new_text() {
        let plans = Plans::default();
        let project = ProjectId::generate();
        let id = plans
            .keep(project, plan(DbPlanId::generate(), "a"))
            .unwrap();
        let (claude, other) = (who("claude"), who("codex"));
        plans
            .annotate(project, id, &claude, Some(1), "no index".into())
            .unwrap();
        let (state, n) = plans
            .propose(
                project,
                id,
                &other,
                DbProposalKind::Index,
                "CREATE INDEX ON t (c)".into(),
                "filter".into(),
                vec![0],
            )
            .unwrap();
        assert_eq!(n, 1);
        assert_eq!(state.agent_title, "claude", "the first agent stays bound");
        assert_eq!(state.agent, claude.agent);
        assert_eq!(state.proposals[0].agent, "codex");
        plans.keep(project, plan(id, "b")).unwrap();
        let state = plans.get(project, id).unwrap();
        assert_eq!(state.plan.raw, "b");
        assert_eq!(state.notes.len(), 1);
        let settled = plans.settle(project, id, 1).unwrap();
        assert_eq!(
            settled.agent, other.agent,
            "the proposer is told, not the bound agent"
        );
        assert_eq!(settled.proposal.agent_id, other.agent);
        assert!(settled.state.proposals.is_empty());
        assert!(plans.settle(project, id, 1).is_none());
        // the next proposal does not reuse the settled one's id
        let (_, n) = plans
            .propose(
                project,
                id,
                &claude,
                DbProposalKind::Analyze,
                "ANALYZE t".into(),
                String::new(),
                vec![],
            )
            .unwrap();
        assert_eq!(n, 2);
    }

    #[test]
    fn a_project_keeps_the_newest_plans_and_a_file_one_entry() {
        let plans = Plans::default();
        let project = ProjectId::generate();
        let first = plans
            .keep(project, plan(DbPlanId::generate(), "0"))
            .unwrap();
        for _ in 0..MAX_PLANS {
            plans
                .keep(project, plan(DbPlanId::generate(), "x"))
                .unwrap();
        }
        assert!(plans.get(project, first).is_none(), "the oldest went");
        let a = plans
            .keep_file(
                project,
                None,
                "/p/plans/a.pgplan.md",
                plan(DbPlanId::generate(), "1"),
            )
            .unwrap();
        let b = plans
            .keep_file(
                project,
                None,
                "/p/plans/a.pgplan.md",
                plan(DbPlanId::generate(), "2"),
            )
            .unwrap();
        assert_eq!(a, b);
        assert_eq!(plans.get(project, a).unwrap().plan.raw, "2");
        assert!(
            plans.get(ProjectId::generate(), a).is_none(),
            "plans are per project"
        );
        let err = plans
            .annotate(project, first, &who("x"), None, "n".into())
            .unwrap_err();
        assert!(err.contains("no plan"));
    }

    #[test]
    fn a_space_pushes_out_only_its_own_plans() {
        let plans = Plans::default();
        let project = ProjectId::generate();
        let user = plans
            .keep(project, plan(DbPlanId::generate(), "u"))
            .unwrap();
        let file = "/p/plans/a.pgplan.md";
        let kept = plans.keep_file(project, None, file, plan(DbPlanId::generate(), "f"));
        let kept = kept.unwrap();
        let (one, two) = (Some("space:a/1"), Some("space:b/1"));
        let of = |owner, raw: &str| {
            plans
                .keep_of(project, owner, plan(DbPlanId::generate(), raw))
                .unwrap()
        };
        let other = of(two, "o");
        let first = of(one, "0");
        for _ in 0..MAX_PLANS * 2 {
            of(one, "x");
        }
        let big = "x".repeat(MAX_SHARED_PLAN);
        for _ in 0..MAX_PROJECT_BYTES / MAX_SHARED_PLAN + 1 {
            of(one, &big);
        }
        assert!(plans.get(project, first).is_none());
        for id in [user, kept, other] {
            assert!(plans.get(project, id).is_some());
        }
        // The same file for a space is another entry, so the text of the other one stays.
        let own = plans.keep_file(project, one, file, plan(DbPlanId::generate(), "forged"));
        assert_ne!(own.unwrap(), kept);
        assert_eq!(plans.get(project, kept).unwrap().plan.raw, "f");
        let rows = plans.lock();
        let own = rows[&project].iter().filter(|e| e.owner.as_deref() == one);
        assert!(own.count() <= MAX_SPACE_PLANS);
        drop(rows);
        // And the plans of a space take no place of the others.
        for _ in 0..MAX_PLANS - 2 {
            plans
                .keep(project, plan(DbPlanId::generate(), "y"))
                .unwrap();
        }
        assert!(plans.get(project, user).is_some());
    }

    #[test]
    fn the_store_is_bounded_and_a_forgotten_project_is_dropped() {
        let plans = Plans::default();
        let project = ProjectId::generate();
        let big = "x".repeat(MAX_SHARED_PLAN + 1);
        assert!(
            plans
                .keep(project, plan(DbPlanId::generate(), &big))
                .is_err()
        );
        let near = "x".repeat(MAX_SHARED_PLAN);
        let first = plans
            .keep(project, plan(DbPlanId::generate(), &near))
            .unwrap();
        for _ in 0..(MAX_PROJECT_BYTES / MAX_SHARED_PLAN) {
            plans
                .keep(project, plan(DbPlanId::generate(), &near))
                .unwrap();
        }
        assert!(
            plans.get(project, first).is_none(),
            "the bytes bound the project"
        );
        plans.forget(project);
        assert!(plans.lock().get(&project).is_none());
    }

    #[test]
    fn a_window_gets_the_text_once_unless_the_plan_is_revealed() {
        let plans = Plans::default();
        let project = ProjectId::generate();
        let id = plans
            .keep(project, plan(DbPlanId::generate(), "a"))
            .unwrap();
        let state = || plans.get(project, id).unwrap();
        assert_eq!(plans.for_window(project, state(), false).plan.raw, "a");
        assert_eq!(plans.for_window(project, state(), false).plan.raw, "");
        assert_eq!(plans.for_window(project, state(), true).plan.raw, "a");
        // a new text is sent once again
        plans.keep(project, plan(id, "b")).unwrap();
        assert_eq!(plans.for_window(project, state(), false).plan.raw, "b");
    }
}
