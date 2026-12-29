use super::*;
use crate::state::stats::{
    AgentFilter, AgentState, FeedKind, RetryPlan, StopPlan, TokenRange, now_ms,
};
use kubiq_proto::conversation::StopReason;

impl AppState {
    /// Which of the Control screen's two pages is up.
    ///
    /// It starts the refresh loop as well as the tab strip does, so a window restored straight
    /// into Control — where no `set_rail_mode` is ever called — still asks for a reading.
    pub fn set_stats_tab(&mut self, tab: StatsTab, cx: &mut Context<Self>) {
        self.stats.tab = tab;
        self.poll_stats(cx);
        cx.notify();
    }

    /// Ask for the numbers while the Control screen is up, and stop the moment it is not.
    ///
    /// The one place in the interface that polls. Everything else is push, because everything else
    /// changes when something happens; memory and uptime change when nothing does.
    pub(crate) fn poll_stats(&mut self, cx: &mut Context<Self>) {
        if self.stats.polling || self.workbench.rail_mode != RailMode::CONTROL {
            return;
        }
        self.stats.polling = true;
        cx.spawn(async move |this: gpui::WeakEntity<Self>, cx| {
            loop {
                // Three ways out, and all of them are here rather than in the body: the window has
                // gone, the screen has gone, or the mode changed while the timer was running.
                let asked = this.update(cx, |this, cx| {
                    if this.workbench.rail_mode != RailMode::CONTROL {
                        this.stats.polling = false;
                        return false;
                    }
                    this.bus.send(Message::ListStats);
                    this.ask_control_quotas(cx);
                    // A panel that a saved arrangement brought back asks for its agent here.
                    if this.holds_kind(&PanelKind::KubiqAgent, cx) {
                        this.open_kubiq_agent(cx);
                    }
                    true
                });
                if !matches!(asked, Ok(true)) {
                    break;
                }
                cx.background_executor().timer(Duration::from_secs(2)).await;
            }
        })
        .detach();
    }
}

impl AppState {
    /// The logins the Dashboard shows the plan of: every harness entry on offer, then any other one
    /// a listed agent runs on, each once. Only a harness that is installed and reports a quota.
    pub(crate) fn control_logins(&self, rows: &[ControlAgent]) -> Vec<(String, String)> {
        let workbench = &self.workbench;
        let offered = workbench
            .offered_entries(&workbench.settings.accounts)
            .into_iter()
            .map(|(index, account)| (&workbench.agent_types[index], account))
            .filter(|(info, _)| info.available)
            .map(|(info, account)| (info.id.clone(), account.unwrap_or_default()));
        let running = rows
            .iter()
            .map(|row| (row.harness.clone(), row.account.clone()));
        let mut logins: Vec<(String, String)> = Vec::new();
        for login in offered.chain(running) {
            let reports = workbench
                .agent_type(&login.0)
                .is_some_and(|info| info.quota.reports());
            if reports && !logins.contains(&login) {
                logins.push(login);
            }
        }
        logins
    }

    /// Ask what each of [`Self::control_logins`] has left.
    ///
    /// The store is one entry per `(harness, account)`, so four agents on one login are one
    /// question. [`Self::ask_quota`] says when a login is asked about.
    pub(crate) fn ask_control_quotas(&mut self, cx: &App) {
        for (harness, account) in self.control_logins(&self.control_agents(cx)) {
            self.ask_quota(&harness, &account);
        }
    }

    /// Send one `QueryQuota` for `(harness, account)` unless its harness cannot be probed, the
    /// question is already out, or what is held is recent. The first ask takes the host's cached
    /// reading. An old reading or an old error asks the provider again
    /// ([`StatsState::quota_due`](crate::state::stats::StatsState::quota_due)).
    pub(crate) fn ask_quota(&mut self, harness: &str, account: &str) {
        let key = (harness.to_string(), account.to_string());
        let probeable = self
            .workbench
            .agent_type(harness)
            .is_some_and(|info| info.quota.probeable());
        let settings = &mut self.workbench.settings;
        if !probeable || settings.quota_asked.contains(&key) {
            return;
        }
        let read_at = settings.quota(harness, account).map(|it| it.as_of);
        let fresh = read_at.is_some() || settings.quota_error(harness, account).is_some();
        if fresh && !self.stats.quota_due(&key, read_at, now_ms() / 1000) {
            return;
        }
        settings.quota_asked.insert(key);
        self.bus.send(Message::QueryQuota {
            account: account.to_string(),
            harness: harness.to_string(),
            fresh,
        });
    }

    /// Pick the running agents filter.
    pub fn set_control_filter(&mut self, filter: AgentFilter, cx: &mut Context<Self>) {
        self.stats.filter = filter;
        cx.notify();
    }

    /// Mirror the agent search field into the screen's state.
    pub(crate) fn retype_control_query(&mut self, typed: String, cx: &mut Context<Self>) {
        self.stats.query = typed;
        cx.notify();
    }

    /// Clear the search and the filter: the "Show all" answer to an empty list.
    pub fn show_all_control_agents(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.stats.filter = AgentFilter::All;
        self.stats.query.clear();
        self.control_query_input
            .update(cx, |state, cx| state.set_value("", window, cx));
        cx.notify();
    }

    /// Pick the Token usage span.
    pub fn set_token_range(&mut self, range: TokenRange, cx: &mut Context<Self>) {
        self.stats.range = range;
        self.stats.refresh_usage();
        cx.notify();
    }
}

/// One row of the Control screen's running agents list: a conversation with a harness behind it,
/// read once a frame from the project that holds it.
#[derive(Clone, Debug)]
pub(crate) struct ControlAgent {
    pub project: ProjectId,
    pub agent: AgentId,
    pub state: crate::state::stats::AgentState,
    pub name: String,
    pub harness: String,
    /// The identity the agent runs as. Empty is the default one.
    pub account: String,
    pub model: Option<String>,
    pub task: Option<String>,
    pub started_at: Option<i64>,
    pub tokens: Option<u64>,
    /// How full the context window is, where the harness states a window.
    pub context: Option<ContextReading>,
    /// How many of its subagents still run. The rows read the subagents themselves.
    pub subagents: usize,
}

/// One reading of a context window: the tokens in it, its size, and the ratio the ring draws.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ContextReading {
    pub used: u64,
    pub size: u64,
    pub pct: u8,
}

/// What the screen calls an agent: its work record's title, or the harness name when the record
/// has not arrived yet.
pub(crate) fn agent_name(open: &OpenProject, agent: AgentId) -> String {
    open.work
        .agent(agent)
        .map(|record| {
            crate::state::work::AgentLabel::of(record, None)
                .title
                .to_string()
        })
        .filter(|name| !name.is_empty())
        .or_else(|| open.conversations.get(&agent).map(|c| c.harness.clone()))
        .unwrap_or_else(|| "agent".to_string())
}

impl AppState {
    /// Every agent the Control screen lists, in window project order and, inside a project, in
    /// [`crate::state::stats::AgentState`] order. Not filtered.
    pub(crate) fn control_agents(&self, cx: &App) -> Vec<ControlAgent> {
        let mut rows = Vec::new();
        for project in self.held_projects(cx) {
            let Some(open) = self.projects.get(&project) else {
                continue;
            };
            let start = rows.len();
            for agent in &open.agents.live {
                let Some(conversation) = open.conversations.get(agent) else {
                    continue;
                };
                let Some(state) = crate::state::stats::AgentState::of(conversation) else {
                    continue;
                };
                let subagents = conversation.working_subagent_ids().len();
                rows.push(ControlAgent {
                    project,
                    agent: *agent,
                    state,
                    name: agent_name(open, *agent),
                    harness: conversation.harness.clone(),
                    account: conversation.account.clone(),
                    model: conversation.model.as_ref().map(|model| {
                        crate::state::conversation::short_model_label(&conversation.harness, model)
                    }),
                    task: match state {
                        AgentState::Delegating => Some(match subagents {
                            1 => "Waiting for 1 subagent".to_string(),
                            n => format!("Waiting for {n} subagents"),
                        }),
                        _ => crate::state::stats::current_task(conversation).or_else(|| {
                            (!conversation.launched && state == AgentState::Idle)
                                .then(|| crate::state::stats::READY_TASK.to_string())
                        }),
                    },
                    started_at: conversation.started_at,
                    tokens: conversation.total_tokens(),
                    context: conversation.context_pct().map(|pct| ContextReading {
                        used: conversation.tokens(),
                        size: conversation.usage.as_ref().map_or(0, |usage| usage.size),
                        pct,
                    }),
                    subagents,
                });
            }
            // A stable sort: agents in one state keep the order the project lists them in.
            rows[start..].sort_by_key(|row| row.state);
        }
        rows
    }

    /// How many agents are working, for the sparkline's sample.
    pub(crate) fn control_working(&self, cx: &App) -> usize {
        self.control_agents(cx)
            .iter()
            .filter(|row| row.state.working())
            .count()
    }

    /// Answer the oldest permission an agent waits on, in any project this window holds.
    pub fn control_answer(
        &mut self,
        project: ProjectId,
        agent: AgentId,
        allow: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(open) = self.projects.get(&project) else {
            return;
        };
        let name = agent_name(open, agent);
        let Some(pending) = open
            .conversations
            .get(&agent)
            .and_then(|conversation| conversation.oldest_pending())
        else {
            return;
        };
        let Some(option) = pending.option_for(allow) else {
            return;
        };
        let (request_id, option_id) = (pending.request_id.clone(), option.option_id.clone());
        self.answer_permission(agent, request_id, option_id, cx);
        let (kind, text) = match allow {
            true => (FeedKind::Allowed, format!("Allowed `{name}` to continue")),
            false => (FeedKind::Denied, format!("Denied `{name}` permission")),
        };
        self.stats
            .log(now_ms(), kind, text, Some(project), Some(agent));
        cx.notify();
    }

    /// Run a failed agent again — see [`RetryPlan`]. A failed turn gets its prompt again, a
    /// harness that has gone is resumed, and an error from any other act is only cleared.
    pub fn control_retry(&mut self, project: ProjectId, agent: AgentId, cx: &mut Context<Self>) {
        let Some(open) = self.projects.get(&project) else {
            return;
        };
        let name = agent_name(open, agent);
        let Some(plan) = open.conversations.get(&agent).map(RetryPlan::of) else {
            return;
        };
        let text = match plan {
            RetryPlan::Resend(prompt) => {
                self.send_prompt(agent, prompt);
                Some(format!("Sent the last prompt to `{name}` again"))
            }
            RetryPlan::Resume => {
                self.resume_agent(agent, cx);
                Some(format!("Resuming `{name}`"))
            }
            RetryPlan::ClearError => {
                if let Some(conversation) = self
                    .projects
                    .get_mut(&project)
                    .and_then(|open| open.conversations.get_mut(&agent))
                {
                    conversation.error = None;
                    if conversation.stop_reason == Some(StopReason::Failed) {
                        conversation.stop_reason = None;
                    }
                }
                None
            }
        };
        if let Some(text) = text {
            self.stats
                .log(now_ms(), FeedKind::Retry, text, Some(project), Some(agent));
        }
        cx.notify();
    }

    /// Raise the Stop confirm over one agent.
    pub fn ask_stop_agent(&mut self, project: ProjectId, agent: AgentId, cx: &mut Context<Self>) {
        self.stats.confirm_stop = Some((project, agent));
        cx.notify();
    }

    pub fn dismiss_stop_agent(&mut self, cx: &mut Context<Self>) {
        self.stats.confirm_stop = None;
        cx.notify();
    }

    /// The Stop confirm answered yes: take the agent off the live list — see [`StopPlan`]. A
    /// running harness is killed and its transcript kept. An agent that is already gone only
    /// closes the dialog.
    pub fn confirm_stop_agent(&mut self, cx: &mut Context<Self>) {
        let Some((project, agent)) = self.stats.confirm_stop.take() else {
            return;
        };
        let Some(open) = self.projects.get_mut(&project) else {
            cx.notify();
            return;
        };
        let name = agent_name(open, agent);
        let kept = open
            .work
            .agent(agent)
            .is_some_and(|record| record.persistent || record.restorable);
        let Some(conversation) = open.conversations.get_mut(&agent) else {
            cx.notify();
            return;
        };
        match StopPlan::of(conversation, kept) {
            StopPlan::Gone | StopPlan::Keep => {
                cx.notify();
                return;
            }
            // The harness ended with a failure. The host has nothing left to stop, so the window
            // reads the end as a stop and the row leaves the list. The transcript stays.
            StopPlan::Dismiss => conversation.stop_reason = Some(StopReason::Cancelled),
            StopPlan::Abort => self.abort_agent(agent, cx),
            StopPlan::End => self.end_conversation(agent, cx),
        }
        self.stats.log(
            now_ms(),
            FeedKind::Stopped,
            format!("Stopped `{name}`"),
            Some(project),
            Some(agent),
        );
        cx.notify();
    }

    /// Open one agent in the Agents mode.
    pub fn open_control_agent(
        &mut self,
        project: ProjectId,
        agent: AgentId,
        cx: &mut Context<Self>,
    ) {
        self.navigate(Destination::new(project, View::Agents { agent }), cx);
    }

    /// Open one agent in the Agents mode, on the transcript of one of its subagents.
    pub fn open_control_subagent(
        &mut self,
        project: ProjectId,
        agent: AgentId,
        subagent: String,
        cx: &mut Context<Self>,
    ) {
        self.open_control_agent(project, agent, cx);
        self.view_conversation_agent(agent, Some(subagent), cx);
    }

    /// Open or close the subagent rows under one agent.
    pub fn toggle_control_subagents(&mut self, agent: AgentId, cx: &mut Context<Self>) {
        if !self.stats.expanded.remove(&agent) {
            self.stats.expanded.insert(agent);
        }
        cx.notify();
    }

    /// Show one project in a rail mode: a project block's quick links.
    pub fn open_control_project(
        &mut self,
        project: ProjectId,
        mode: RailMode,
        cx: &mut Context<Self>,
    ) {
        if self.project(cx) != Some(project) {
            self.activate_project(project, cx);
        }
        self.set_rail_mode(mode, cx);
        cx.notify();
    }

    /// File one agent event in the activity feed. Called where the wire applies an update.
    pub(crate) fn log_agent_event(&mut self, agent: AgentId, kind: FeedKind, detail: Option<&str>) {
        let Some((project, open)) = self
            .projects
            .iter()
            .find(|(_, open)| open.conversations.contains_key(&agent))
        else {
            return;
        };
        let project = *project;
        let name = agent_name(open, agent);
        let text = match (kind, detail) {
            (FeedKind::Started, _) => format!("`{name}` started"),
            (FeedKind::Permission, Some(tool)) => format!("`{name}` asks permission for `{tool}`"),
            (FeedKind::Permission, None) => format!("`{name}` asks permission to continue"),
            (FeedKind::Finished, _) => format!("`{name}` finished its turn"),
            (FeedKind::Failed, Some(error)) => format!("`{name}` failed: {error}"),
            (_, _) => format!("`{name}` failed"),
        };
        self.stats
            .log(now_ms(), kind, text, Some(project), Some(agent));
    }
}
