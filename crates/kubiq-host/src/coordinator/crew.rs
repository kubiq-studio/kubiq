//! Agents that work with other agents, as the coordinator runs them (`D326`): the acts of the
//! `kubiq-agents` tools, the approvals, the delivery of mail and the automatic reports. The state
//! is in [`crate::crew`].

use serde_json::{Value, json};

use super::*;
use crate::crew::{self, Action, Choice, Crew, Start};
use crate::mcp::agents::Act;
use crate::mission::{Launch, LaunchOutcome, Notice, Origin};
use kubiq_proto::ids::TaskId;
use kubiq_proto::messages::{AgentDefinition, AgentReach, SystemPromptPick, agent_preamble};
use kubiq_proto::mission::LaunchRole;
use kubiq_proto::notifications::{Family, KubiqLink, NotificationRequest};
use kubiq_proto::work::{AgentControl, MISSION_PREFIX, mail_sender};

/// What an agent reads when the user must approve its action.
const FILED: &str = "The user must accept this. The card opens when your turn ends, so end your \
                     turn. The result arrives as your next message. Do not call this tool again \
                     for the same action.";

/// Everything that a start needs, whoever asked for it.
struct NewAgent {
    /// The window that runs it.
    owner: ClientId,
    session: SessionId,
    project: ProjectId,
    /// The root of the project that it runs in.
    root: ProjectId,
    definition: AgentDefinition,
    mcps: Vec<String>,
    parent: Option<AgentId>,
    background: bool,
    task: Option<TaskId>,
}

impl Coordinator {
    /// Run one act of a caller, or file it for the user. The caller's thread already checked the
    /// reach. Everything else is checked here.
    pub(super) fn agent_act(&mut self, caller: AgentId, act: Act) -> Result<Value, String> {
        let Some((client, _)) = self.conversation_owners.get(&caller).copied() else {
            return Err(
                "only an agent in a chat can do this: an agent in a terminal pane cannot get an \
                 answer"
                    .to_string(),
            );
        };
        match act {
            Act::Report { status, message } => self.agent_report(caller, &status, &message),
            Act::Stop { agent, unload } => self.agent_stop(caller, agent, unload),
            Act::Send { to, text } => {
                if to == caller {
                    return Err("you cannot send a message to yourself".to_string());
                }
                if !self.conversation_owners.contains_key(&to) {
                    return Err(
                        "that agent runs in a terminal pane, so it cannot get a message"
                            .to_string(),
                    );
                }
                if self.crew.related(caller, to) {
                    return self.agent_mail(caller, to, &text);
                }
                self.approve_or_run(client, caller, Action::Message { to, text })
            }
            Act::Start {
                definition,
                project,
                prompt,
                title,
                background,
                task,
            } => {
                let (project, root) = self.start_place(caller, project.as_deref())?;
                let start = Start {
                    definition,
                    project,
                    root,
                    prompt,
                    title,
                    background,
                    task,
                };
                self.may_start(caller, &start)?;
                self.approve_or_run(client, caller, Action::Start(start))
            }
            Act::Open { project, reason } => self.propose_open(caller, project, reason),
            Act::Create(project) => self.propose_create(caller, project),
        }
    }

    /// Run the action when a lease covers it. If none does, arm the card.
    fn approve_or_run(
        &mut self,
        client: ClientId,
        caller: AgentId,
        action: Action,
    ) -> Result<Value, String> {
        if self.has_lease(caller, &action) {
            let done = self.run_action(client, caller, action.clone())?;
            self.note_leased(caller, &action);
            return Ok(done);
        }
        self.file_action(caller, action)
    }

    /// Write an action that ran under a lease in the notification history, with no sound.
    pub(super) fn note_leased(&mut self, caller: AgentId, action: &Action) {
        let text = format!(
            "Your approval with a time limit allowed {}.",
            self.about(action)
        );
        let request = NotificationRequest::info(Family::Agents, text)
            .with_actor(self.handle_of(caller))
            .with_category("approval")
            .with_link(KubiqLink::Agent(caller))
            .quietly();
        let replies = self.notifications.raise(request);
        self.answer(self.conversation_owners[&caller].0, replies);
    }

    /// An action, as a few words inside a sentence.
    fn about(&self, action: &Action) -> String {
        match action {
            Action::Start(start) => format!("the start of \u{201c}{}\u{201d}", start.definition),
            Action::Message { to, .. } => format!("the message to {}", self.handle_of(*to)),
            Action::Call(call) => {
                format!("{} in {}", call.tool, self.name_of_project(call.project))
            }
            Action::Open { project, .. } => {
                format!("the opening of {}", self.name_of_project(*project))
            }
            Action::Create(new) => format!("the creation of {}", new.name),
        }
    }

    /// Whether an approval with a time limit covers this action. It covers nothing while the user has
    /// the agent stopped: a call that was on its way then shows its card.
    pub(super) fn has_lease(&mut self, caller: AgentId, action: &Action) -> bool {
        !self.crew.member(caller).held
            && action
                .scope()
                .is_some_and(|scope| self.crew.allows(caller, &scope, now_ms()))
    }

    /// Arm the card of an action. The user's choice comes back to [`Self::settle_actions`].
    pub(super) fn file_action(&mut self, caller: AgentId, action: Action) -> Result<Value, String> {
        if self.crew.pending_of(caller) >= crew::MAX_PENDING {
            return Err(format!(
                "{} actions already wait for the user. End your turn.",
                crew::MAX_PENDING
            ));
        }
        let from = self.handle_of(caller);
        let card = match self.proposal_card(&from, &action) {
            Some(card) => card,
            None => {
                let (what, again, body) = self.describe(caller, &action);
                crew::card(what, &again, &body)
            }
        };
        let ask = self.armed.arm(caller, vec![card]);
        let armed = self.armed.clone();
        self.crew.file(ask, caller, action, |id| armed.holds(id));
        Ok(json!({"status": "waiting_for_the_user", "note": FILED}))
    }

    /// The sentence of a card, what a lease of it covers, and the text that goes to the other
    /// agent.
    fn describe(&mut self, caller: AgentId, action: &Action) -> (String, String, String) {
        let from = self.handle_of(caller);
        match action {
            Action::Message { to, text } => {
                let to_name = self.handle_of(*to);
                let project = self.project_name_of(*to);
                (
                    format!(
                        "{from} requires permission: send a message to {to_name} (project {project})."
                    ),
                    format!("messages from {from} to {to_name}"),
                    text.clone(),
                )
            }
            Action::Start(start) => {
                let project = self.name_of_project(start.project);
                let mut what = format!(
                    "{from} requires permission: start an agent from the definition \u{201c}{}\u{201d} in \
                     project {project}.",
                    start.definition
                );
                if let Some(definition) = self.definition_for(start.project, &start.definition) {
                    let mode = definition.mode.as_deref().unwrap_or("the harness's default");
                    what.push_str(&format!(
                        " Harness {}, permission mode {mode}. MCP servers: {}.",
                        definition.agent_type,
                        match definition.mcps.is_empty() {
                            true => "none of its own".to_string(),
                            false => definition.mcps.join(", "),
                        }
                    ));
                }
                what.push_str(match start.background {
                    true => " It works in the background, for that agent.",
                    false => " It works with you.",
                });
                (
                    what,
                    format!(
                        "starts by {from} from \u{201c}{}\u{201d} in {project}",
                        start.definition
                    ),
                    start.prompt.clone(),
                )
            }
            Action::Call(call) => self.describe_call(&from, call),
            // A proposal has a card of its own, and no lease.
            Action::Open { .. } | Action::Create(_) => Default::default(),
        }
    }

    /// Do what the user accepted, or what a lease covers. Checked again, because the world can
    /// change while a card is open.
    fn run_action(
        &mut self,
        client: ClientId,
        caller: AgentId,
        action: Action,
    ) -> Result<Value, String> {
        match action {
            Action::Message { to, text } => self.agent_mail(caller, to, &text),
            Action::Start(start) => {
                self.may_start(caller, &start)?;
                self.start_child(client, caller, start)
            }
            // `settle_actions` does these: their results arrive later.
            Action::Call(_) | Action::Open { .. } | Action::Create(_) => {
                Err("this action needs the user".to_string())
            }
        }
    }

    /// The user's answers to the cards of one batch, done in order. The text is for the agent that
    /// asked, and `None` when there is nothing to say yet. The calls run on the batch's own thread.
    pub(super) fn settle_actions(
        &mut self,
        client: ClientId,
        caller: AgentId,
        asks: &[AskId],
    ) -> (Option<String>, Vec<super::cross::AcceptedCall>) {
        let decided = self.crew.take(asks);
        let mut calls = Vec::new();
        if decided.is_empty() {
            return (None, calls);
        }
        let mut lines = Vec::new();
        for (action, choice) in decided {
            let (_, again, _) = self.describe(caller, &action);
            let about = self.about(&action);
            if let Choice::No { said } = &choice {
                let said = said
                    .as_deref()
                    .map(|it| format!(" The user wrote: {it}"))
                    .unwrap_or_default();
                lines.push(format!("- The user did not accept {about}.{said}"));
                continue;
            }
            if let Choice::For { minutes } = choice
                && let Some(scope) = action.scope()
            {
                let until = now_ms() + minutes * 60_000;
                let mut shown = again;
                if let Some(first) = shown.get(..1) {
                    shown = format!("{}{}", first.to_uppercase(), &shown[1..]);
                }
                self.crew.grant(caller, scope, shown, until);
                // An approval for a time is the user's word that this agent goes on.
                self.crew.user_spoke(caller);
            }
            // A call answers from its thread, and a project when the window has it.
            let done = match action {
                Action::Call(call) => self
                    .accept_call(caller, about.clone(), call)
                    .map(|call| calls.push(call))
                    .map(|()| None),
                Action::Open { project, .. } => {
                    self.open_accepted(client, caller, project).map(|()| None)
                }
                Action::Create(new) => self.create_accepted(client, caller, new).map(|()| None),
                other => self.run_action(client, caller, other).map(Some),
            };
            match done {
                Ok(None) => {}
                Ok(Some(result)) => lines.push(format!("- The user accepted {about}. {result}")),
                Err(error) => {
                    lines.push(format!("- The user accepted {about}, but it failed: {error}"));
                }
            }
        }
        self.publish_control(caller);
        let said = (!lines.is_empty())
            .then(|| format!("[Kubiq] Your actions:\n{}", lines.join("\n")));
        (said, calls)
    }

    // ── messages ────────────────────────────────────────────────────

    fn agent_mail(&mut self, from: AgentId, to: AgentId, text: &str) -> Result<Value, String> {
        let relation = if self.crew.ancestors(to).contains(&from) {
            "the agent that you work for"
        } else if self.crew.ancestors(from).contains(&to) {
            "an agent that you started"
        } else {
            "another agent"
        };
        let letter = crew::letter(
            &self.handle_of(from),
            &self.project_name_of(from),
            relation,
            text,
        );
        let hops = self.crew.member(from).hops;
        self.crew.post(to, hops, letter)?;
        // An answer is due to a parent that gives its background child more work.
        if self.crew.member(to).background && self.crew.member(to).parent == Some(from) {
            self.crew.change(to, |member| member.owes = true);
        }
        self.publish_control(to);
        let member = self.crew.member(to).clone();
        let note = if self.crew.over_budget(to).is_some() {
            "The token budget is used up. That agent gets the message when the user allows more. \
             Tell the user, and stop."
        } else if member.held {
            "The user stopped that agent. It gets the message when the user prompts it."
        } else if !Crew::deliverable(&member) {
            "Agents sent too many messages in a row without the user. That agent gets this one \
             when the user prompts it. Tell the user, and stop."
        } else {
            "The agent gets it between two turns. Its answer, if any, arrives as a message to you: \
             do not wait and do not poll."
        };
        Ok(json!({"status": "queued", "to": self.handle_of(to), "note": note}))
    }

    fn agent_report(
        &mut self,
        caller: AgentId,
        status: &str,
        message: &str,
    ) -> Result<Value, String> {
        let Some(parent) = self.crew.member(caller).parent else {
            return Err(
                "no agent started you, so there is nobody to report to: tell the user".to_string(),
            );
        };
        let sent = self.agent_mail(caller, parent, &format!("Report: {status}\n\n{message}"))?;
        // Progress is not a result: the parent still waits.
        if status != "progress" {
            self.crew.change(caller, |member| member.owes = false);
        }
        Ok(sent)
    }

    fn agent_stop(
        &mut self,
        caller: AgentId,
        agent: AgentId,
        unload: bool,
    ) -> Result<Value, String> {
        if !self.crew.ancestors(agent).contains(&caller) {
            return Err("you can stop only an agent that you started".to_string());
        }
        // The caller knows that it stopped it, so no report is due.
        self.crew.change(agent, |member| {
            member.owes = false;
            member.inbox.clear();
        });
        self.publish_control(agent);
        let Some((client, _)) = self.conversation_owners.get(&agent).copied() else {
            return Err("that agent is not open".to_string());
        };
        if !self.conversations.contains_key(&agent) {
            return Ok(json!({"status": "it does not run"}));
        }
        if unload {
            self.unload_conversation(client, agent);
            return Ok(json!({"status": "unloaded", "note": "A message starts it again."}));
        }
        self.drive(client, agent, |conversation| conversation.cancel());
        Ok(json!({"status": "turn cancelled"}))
    }

    /// Give each agent its mail, when it is between turns. Run on every pass of the loop.
    pub(super) fn flush_mail(&mut self) {
        let ready: Vec<AgentId> = self
            .crew
            .members()
            .filter(|(_, member)| Crew::deliverable(member))
            .map(|(id, _)| id)
            .collect();
        for agent in ready {
            if self.takes_mail(agent) && !self.deliver_mail(agent) {
                self.wake_runner_after(agent);
            }
        }
    }

    /// Give one agent its whole inbox as a turn, and start its harness when it does not run. False
    /// when the harness did not take it. The mail then waits for the user's next prompt.
    fn deliver_mail(&mut self, agent: AgentId) -> bool {
        let Some((client, _)) = self.conversation_owners.get(&agent).copied() else {
            return false;
        };
        let mail = self.crew.take_mail(agent);
        let text = mail
            .iter()
            .map(|it| it.text.as_str())
            .collect::<Vec<_>>()
            .join("\n\n");
        tracing::info!(agent = %agent, messages = mail.len(), "delivering messages of agents");
        conversation_record::append_prompt(&self.sessions(), agent, now_ms(), &text);
        let sent = match self.conversations.get(&agent) {
            Some(conversation) => conversation.prompt(text).is_ok(),
            None => {
                self.launch_pending(client, agent, text);
                self.conversations.contains_key(&agent)
            }
        };
        if !sent {
            // The window has the error.
            self.crew.change(agent, |member| {
                member.inbox = mail;
                member.held = true;
            });
            self.report_for(agent, "it could not start", None);
        }
        self.publish_control(agent);
        sent
    }

    /// Whether a turn can open now on this conversation. A message never goes into a running turn,
    /// and it never closes a question that the user must answer.
    fn takes_mail(&mut self, agent: AgentId) -> bool {
        self.crew.over_budget(agent).is_none()
            && self.pending_conversations.contains_key(&agent)
            && !self.armed.waits_for(agent)
            && !self.held_answers.contains_key(&agent)
            && self
                .conversations
                .get(&agent)
                .is_none_or(|it| !it.busy() && !it.ended())
    }

    // ── budgets (`D330`) ────────────────────────────────────────────

    /// Read the budget of the definition that this launch runs.
    pub(super) fn set_budget(&mut self, agent: AgentId, project: ProjectId, definition: Option<&str>) {
        let budget = definition
            .and_then(|id| self.definition_for(project, id))
            .and_then(|definition| definition.token_budget)
            .filter(|budget| *budget > 0);
        if self.crew.change(agent, |member| member.budget = budget) {
            self.publish_control(agent);
        }
    }

    /// Give the new spend of each agent to the budgets that cover it. Run on every pass of the loop,
    /// before the mail goes out.
    pub(super) fn count_spend(&mut self) {
        let totals: Vec<(AgentId, u64)> = self
            .digests
            .iter()
            .filter_map(|(id, digest)| Some((*id, digest.lock().spend?.total())))
            .collect();
        for (agent, total) in totals {
            for holder in self.crew.count(agent, total) {
                self.publish_control(holder);
            }
        }
    }

    /// The refusal for an agent that wants more agents while a budget over it is used up.
    fn within_budget(&mut self, agent: AgentId) -> Result<(), String> {
        match self.crew.over_budget(agent) {
            Some(holder) => Err(format!(
                "the token budget of {} is used up, so no agent starts until the user allows more. \
                 Tell the user, and end your turn.",
                self.handle_of(holder)
            )),
            None => Ok(()),
        }
    }

    pub(super) fn answer_budget(&mut self, client: ClientId, agent: AgentId, go_on: bool) {
        let member = self.crew.member(agent).clone();
        if !self.drives(client, agent) || !member.budget().is_some_and(|it| it.over()) {
            return;
        }
        self.crew.change(agent, |member| {
            member.stopped = !go_on;
            if go_on {
                member.added = member.spent;
            }
        });
        if !go_on {
            self.hold_family(agent);
        } else if member.stopped {
            for id in self.crew.family(agent) {
                self.user_spoke_to(id);
            }
        }
        self.publish_control(agent);
    }

    pub(super) fn stop_family(&mut self, client: ClientId, agent: AgentId) {
        if self.drives(client, agent) {
            self.hold_family(agent);
        }
    }

    /// Cancel the turns of an agent and of every agent under it. No mail starts one of them again
    /// before the user prompts it.
    fn hold_family(&mut self, agent: AgentId) {
        for id in self.crew.family(agent) {
            self.crew.change(id, |member| {
                member.held = true;
                member.owes = false;
            });
            let owner = self.conversation_owners.get(&id).map(|(client, _)| *client);
            if let Some(client) = owner
                && self.conversations.get(&id).is_some_and(Conversation::busy)
            {
                self.drive(client, id, |conversation| conversation.cancel());
            }
        }
    }

    /// Answer the Info panel. The process table and git are read on a thread of their own, one read
    /// of an agent at a time: git can take longer than the panel waits before it asks again.
    pub(super) fn inspect_agent(&mut self, client: ClientId, agent: AgentId) {
        self.inspections.retain(|_, read| !read.is_finished());
        if !self.drives(client, agent) || self.inspections.contains_key(&agent) {
            return;
        }
        let (_, project) = self.conversation_owners[&agent];
        let id = agent.to_string();
        let Some(row) = self
            .agent_rows(project, false)
            .into_iter()
            .find(|it| it.id == id)
        else {
            return;
        };
        let (asker, _) = self.sinks(client);
        let read = move || {
            asker.send(Message::AgentInspected {
                agent_id: agent,
                inspection: Box::new(crate::mcp::agents::inspection(&row)),
            });
        };
        let named = std::thread::Builder::new().name("kubiq-inspect".to_string());
        match named.spawn(read) {
            Ok(read) => {
                self.inspections.insert(agent, read);
            }
            Err(error) => {
                tracing::warn!("agent {agent}: the inspection did not start: {error}");
            }
        }
    }

    /// Write the report of each background agent that ended its turn without one.
    pub(super) fn report_ended_turns(&mut self) {
        let owing: Vec<AgentId> = self
            .crew
            .members()
            .filter(|(_, member)| {
                member.owes && member.background && member.inbox.is_empty() && !member.held
            })
            .map(|(id, _)| id)
            .collect();
        for agent in owing {
            if self.armed.waits_for(agent)
                || self.held_answers.contains_key(&agent)
                || self.conversations.get(&agent).is_some_and(Conversation::busy)
            {
                continue;
            }
            // Its own children still work for it, and their results open its next turn.
            if self
                .crew
                .members()
                .any(|(_, member)| member.parent == Some(agent) && member.owes)
            {
                continue;
            }
            let Some(digest) = self.digests.get(&agent).map(|it| it.snapshot()) else {
                continue;
            };
            // A subagent outlives the turn that started it, and its answer opens the next turn.
            if digest.turn_since.is_some() || digest.awaits_subagent() {
                continue;
            }
            let how = match digest.last_stop {
                Some(StopReason::EndTurn) => "it finished the turn".to_string(),
                None => "its harness stopped".to_string(),
                Some(StopReason::Cancelled) => "cancelled".to_string(),
                Some(StopReason::Failed) => match &digest.last_error {
                    Some(error) => format!("failed: {error}"),
                    None => "failed".to_string(),
                },
                Some(_) => "the harness stopped it".to_string(),
            };
            self.report_for(agent, &how, digest.last_reply());
        }
    }

    /// The report that the host writes for a background agent.
    fn report_for(&mut self, agent: AgentId, how: &str, last: Option<&str>) {
        let member = self.crew.member(agent).clone();
        self.crew.change(agent, |member| member.owes = false);
        if let Some(parent) = member.parent.filter(|_| member.owes) {
            let text = crew::turn_ended(how, last);
            if let Err(error) = self.agent_mail(agent, parent, &text) {
                tracing::warn!("agent {agent}: the report was not sent: {error}");
            }
        }
    }

    /// The user prompted this agent, or stopped it.
    pub(super) fn user_spoke_to(&mut self, agent: AgentId) {
        if self.crew.user_spoke(agent) {
            self.publish_control(agent);
        }
    }

    pub(super) fn user_stopped(&mut self, agent: AgentId) {
        let member = self.crew.member(agent).clone();
        if member.parent.is_some()
            || !member.inbox.is_empty()
            || self.has_children(agent)
            || !self.crew.leases(agent, now_ms()).is_empty()
        {
            self.report_for(agent, "the user stopped it", None);
            self.crew.change(agent, |member| member.held = true);
        }
    }

    /// The servers that a launch adds. An agent that another one started always has `kubiq-agents`,
    /// or it could not report.
    pub(super) fn family_mcps(&mut self, agent: AgentId, asked: &[String]) -> Vec<String> {
        let server = crate::mcp::catalogue::KUBIQ_AGENTS;
        let mut mcps = asked.to_vec();
        if self.crew.member(agent).parent.is_some() && !mcps.iter().any(|it| it == server) {
            mcps.push(server.to_string());
        }
        // An agent over every project lists them, and proposes to open one.
        let projects = crate::mcp::catalogue::KUBIQ_PROJECTS;
        if self.control_of(agent).reach == AgentReach::Kubiq
            && !mcps.iter().any(|it| it == projects)
        {
            mcps.push(projects.to_string());
        }
        mcps
    }

    fn has_children(&self, agent: AgentId) -> bool {
        self.crew
            .members()
            .any(|(_, member)| member.parent == Some(agent))
    }

    // ── starting ────────────────────────────────────────────────────

    /// The project and the root that a start names. With no name it is where the caller works.
    fn start_place(
        &self,
        caller: AgentId,
        name: Option<&str>,
    ) -> Result<(ProjectId, ProjectId), String> {
        let (_, home) = self.conversation_owners[&caller];
        let here = self
            .pending_conversations
            .get(&caller)
            .map(|pending| self.projects.root_holding(home, &pending.cwd))
            .unwrap_or(home);
        let Some(name) = name else {
            return Ok((home, here));
        };
        let named = |id: ProjectId| id.to_string() == name || self.name_of_project(id) == name;
        if named(home) {
            return Ok((home, here));
        }
        let wide = self
            .agents
            .mcp_agents()
            .facts(&caller.to_string())
            .is_some_and(|facts| facts.reach == AgentReach::Kubiq);
        match wide {
            true => self.open_project(name).map(|id| (id, id)),
            false => Err(format!("no open project '{name}' in your reach")),
        }
    }

    /// Whether the caller may ask for this start at all.
    fn may_start(&mut self, caller: AgentId, start: &Start) -> Result<(), String> {
        let (_, home) = self.conversation_owners[&caller];
        if self.in_mission(caller) {
            return Err(
                "you work in a mission, and only the mission starts its agents. Its coordinator \
                 uses start_task of kubiq-mission."
                    .to_string(),
            );
        }
        self.within_budget(caller)?;
        let allowed = self.delegates_of(caller);
        if !allowed.contains(&start.definition) {
            return Err(match allowed.is_empty() {
                true => "your definition lets you start no agent. The user sets this in the \
                         definition, in \u{201c}Agents it can start\u{201d}."
                    .to_string(),
                false => format!("you can start only: {}", allowed.join(", ")),
            });
        }
        let definition = self
            .definition_for(start.project, &start.definition)
            .ok_or_else(|| format!("there is no definition '{}'", start.definition))?;
        if definition.disabled {
            return Err(format!("the definition '{}' is disabled", start.definition));
        }
        if !self.agents.converses(&definition.agent_type) {
            return Err(format!(
                "'{}' runs only in a terminal pane, so no agent can start it",
                definition.agent_type
            ));
        }
        if start.project != home && !self.is_held(start.project) {
            return Err("that project is not open".to_string());
        }
        // The harness runs here, bound to that machine (`D226`).
        if self.is_remote(start.project) {
            let owner = self.conversation_owners[&caller].0;
            if self.remote_of(owner, start.project).is_none() {
                return Err("that project runs on another machine, and your window is not \
                            connected to it. The user can connect it."
                    .to_string());
            }
        }
        if self.crew.ancestors(caller).len() >= crew::MAX_DEPTH {
            return Err(format!(
                "you are {} levels below the user's agent, and an agent there starts no other",
                crew::MAX_DEPTH
            ));
        }
        let working: Vec<Option<AgentId>> = self
            .crew
            .members()
            .filter(|(id, member)| {
                member.parent.is_some()
                    && self.conversation_owners.contains_key(id)
                    && (self.conversations.contains_key(id) || !member.inbox.is_empty())
                    // The mission's own limit counts these.
                    && !self.in_mission(*id)
            })
            .map(|(_, member)| member.parent)
            .collect();
        let own = working.iter().filter(|it| **it == Some(caller)).count();
        if own >= crew::MAX_CHILDREN {
            return Err(format!(
                "you have {own} loaded agents, and {} is the limit. Unload one with agent_stop.",
                crew::MAX_CHILDREN
            ));
        }
        if working.len() >= crew::MAX_STARTED {
            return Err(format!(
                "agents started {} agents that are loaded, and that is the limit of this host",
                crew::MAX_STARTED
            ));
        }
        if let Some(task) = start.task
            && !self
                .work
                .lock()
                .tasks(start.project)
                .1
                .iter()
                .any(|it| it.id == task)
        {
            return Err("there is no such task in that project".to_string());
        }
        Ok(())
    }

    fn start_child(
        &mut self,
        client: ClientId,
        caller: AgentId,
        start: Start,
    ) -> Result<Value, String> {
        let definition = self
            .definition_for(start.project, &start.definition)
            .ok_or_else(|| format!("there is no definition '{}'", start.definition))?;
        let (_, home) = self.conversation_owners[&caller];
        let session = self
            .work
            .lock()
            .live_agent_mut(home, caller)
            .map(|agent| agent.session)
            .ok_or("you are not open")?;
        // The window that shows the project runs the child: the caller's own when it does.
        let shows = |projects: &Vec<ProjectId>| {
            projects
                .iter()
                .any(|id| self.projects.project_of(*id) == start.project)
        };
        let owner = match start.project == home
            || self.held_projects.get(&client).is_some_and(&shows)
        {
            true => client,
            false => self
                .held_projects
                .iter()
                .find(|(_, projects)| shows(projects))
                .map(|(client, _)| *client)
                .ok_or("that project is not open")?,
        };
        let child = self.start_agent(NewAgent {
            owner,
            session,
            project: start.project,
            root: start.root,
            definition,
            mcps: Vec::new(),
            parent: Some(caller),
            background: start.background,
            task: start.task,
        })?;
        if let Some(title) = start.title {
            self.rename_conversation(owner, child, title);
        }
        let letter = crew::letter(
            &self.handle_of(caller),
            &self.project_name_of(caller),
            "the agent that you work for",
            &crew::briefing(&start.prompt, start.background),
        );
        let hops = self.crew.member(caller).hops;
        self.crew.post(child, hops, letter)?;
        self.publish_control(child);
        Ok(json!({
            "status": "started",
            "agent": self.handle_of(child),
            "id": child.to_string(),
            "note": match start.background {
                true => "Its result arrives as a message to you. Do not wait and do not poll.",
                false => "It works with the user. It reports to you when it chooses to.",
            },
        }))
    }

    /// The one way the host starts an agent: for another agent (`D326`) and for a mission (`D327`).
    /// Its first message goes to its inbox after this.
    fn start_agent(&mut self, new: NewAgent) -> Result<AgentId, String> {
        let agent = AgentId::generate();
        let cap = new.parent.map(|parent| self.control_of(parent).reach);
        self.crew.change(agent, |member| {
            member.parent = new.parent;
            member.background = new.background;
            member.cap = cap;
            member.owes = new.background;
        });
        let remote = self.remote_of(new.owner, new.project);
        let definition = new.definition;
        let prompt = definition.prompt.as_deref().unwrap_or_default();
        let system_prompt = SystemPromptPick::of(
            definition.max_subagents,
            prompt,
            definition.override_system_prompt,
            self.agents.system_prompt_support(&definition.agent_type),
        );
        // A harness that takes no system prompt gets the text with its first message.
        let opening = match system_prompt {
            Some(_) => None,
            None => agent_preamble(definition.max_subagents, prompt),
        };
        self.dispatch(
            new.owner,
            Message::StartConversation {
                agent_id: agent,
                project_id: new.root,
                session_id: new.session,
                rel_path: None,
                agent_type: definition.agent_type,
                account: definition.account,
                definition: Some(definition.id),
                model: definition.model,
                thinking: definition.thinking,
                mode: definition.mode,
                mcps: new.mcps,
                skills: Vec::new(),
                spawned_by: new.parent,
                grants: Vec::new(),
                policies: definition.policies,
                remote,
                workspace: None,
                system_prompt,
            },
        );
        let Some(pending) = self.pending_conversations.get_mut(&agent) else {
            self.crew.deleted(agent);
            return Err("the harness refused the start, and the window shows why".to_string());
        };
        pending.opening = opening;
        if let Some(task) = new.task {
            self.assign(new.owner, new.project, agent, task);
        }
        Ok(agent)
    }

    /// Answer the panel of the Kubiq agent (`D329`).
    pub(super) fn open_kubiq_agent(&mut self, client: ClientId, start: bool) {
        let (project_id, error) = match self.projects.system() {
            Ok((project, replies)) => {
                self.answer(client, replies);
                let started = match start {
                    true => self.start_kubiq_agent(client, project),
                    false => Ok(()),
                };
                (Some(project), started.err())
            }
            Err(error) => (None, Some(error)),
        };
        self.host.send(
            To::Client(client),
            Message::KubiqAgent { project_id, error },
        );
    }

    /// Give the settings page of the Kubiq agent its definition: write the built-in one when there is
    /// none, or over the one there is with `reset` (`D345`). No project is made and no agent starts.
    pub(super) fn ensure_kubiq_definition(&mut self, client: ClientId, reset: bool) {
        let default = self.settings.host().default_agent.clone();
        let written = match reset {
            true => self
                .agents
                .reset_kubiq_definition(default.as_ref())
                .map(|_| ()),
            false => self
                .agents
                .ensure_kubiq_definition(default.as_ref())
                .map(|_| ()),
        };
        match written {
            Ok(()) => self.send_definitions(client),
            Err(error) => self.host.send(
                To::Client(client),
                Message::AccountError {
                    error: format!("{error:#}"),
                },
            ),
        }
    }

    /// It is started as any other agent, with no parent: the user talks to it.
    fn start_kubiq_agent(&mut self, client: ClientId, project: ProjectId) -> Result<(), String> {
        let default = self.settings.host().default_agent.clone();
        let (definition, new) = self
            .agents
            .ensure_kubiq_definition(default.as_ref())
            .map_err(|error| format!("{error:#}"))?;
        if new {
            self.send_definitions(client);
        }
        let session = self
            .window_facts
            .get(&client)
            .map(|(session, _)| *session)
            .ok_or("the window does not hold the project of the Kubiq agent")?;
        self.start_agent(NewAgent {
            owner: client,
            session,
            project,
            root: project,
            definition,
            mcps: Vec::new(),
            parent: None,
            background: false,
            task: None,
        })
        .map(|_| ())
    }

    fn assign(&mut self, owner: ClientId, project: ProjectId, agent: AgentId, task: TaskId) {
        self.dispatch(
            owner,
            Message::AssignAgent {
                project_id: project,
                agent_id: agent,
                task_id: Some(task),
            },
        );
    }

    /// The saved remote that serves a project for this window, when a drone does.
    fn remote_of(&self, client: ClientId, project: ProjectId) -> Option<String> {
        let (_, remotes) = self.window_facts.get(&client)?;
        remotes
            .iter()
            .find(|(id, _)| self.projects.project_of(*id) == project)
            .map(|(_, remote)| remote.clone())
    }

    // ── missions ────────────────────────────────────────────────────

    /// Whether a mission that is still open has this agent.
    pub(super) fn in_mission(&self, agent: AgentId) -> bool {
        self.conversation_owners
            .get(&agent)
            .is_some_and(|(_, project)| self.missions.lock().holds_agent(*project, agent))
    }

    /// Start or bring back the agent that a mission's runner asked for, give it its prompt, and tell
    /// the mission how it went (`D327`).
    pub(super) fn launch_mission_agent(&mut self, client: ClientId, launch: Launch) {
        let (project, mission, id) = (launch.project, launch.mission, launch.id);
        let outcome = match self.start_mission_agent(client, &launch) {
            Ok(agent) => {
                if launch.role == LaunchRole::Planner {
                    self.host.send(
                        To::Client(client),
                        Message::MissionPlannerStarted {
                            project_id: project,
                            task_id: mission,
                            agent_id: agent,
                        },
                    );
                }
                LaunchOutcome::Launched(agent)
            }
            Err(reason) => LaunchOutcome::Failed(reason),
        };
        self.mission_job(client, project, Some(mission), |missions, ctx| {
            missions.launched(project, mission, id, outcome, ctx)
        });
    }

    fn start_mission_agent(
        &mut self,
        client: ClientId,
        launch: &Launch,
    ) -> Result<AgentId, String> {
        let root = launch.root.unwrap_or(launch.project);
        let parent = launch
            .parent
            .filter(|parent| self.pending_conversations.contains_key(parent));
        if let Some(agent) = launch.resume.or(parent) {
            self.within_budget(agent)?;
        }
        let back = launch
            .resume
            .filter(|agent| self.bring_back(client, *agent, launch.project, root));
        let agent = match back {
            Some(agent) => {
                self.assign(client, launch.project, agent, launch.task);
                agent
            }
            None => {
                let definitions = self.definitions_in(launch.project);
                let definition = match launch.definition.as_deref() {
                    Some(id) => definitions
                        .into_iter()
                        .find(|it| it.id == id)
                        .ok_or_else(|| {
                            format!("the agent definition \u{201c}{id}\u{201d} is gone")
                        })?,
                    None => crate::mission::default_definition(&definitions, launch.role)
                        .cloned()
                        .ok_or(
                            "no agent definition is tagged for this role \u{2014} set one in \
                             settings",
                        )?,
                };
                self.start_agent(NewAgent {
                    owner: client,
                    session: self.session_of(client),
                    project: launch.project,
                    root,
                    definition,
                    mcps: launch.mcps.clone(),
                    parent,
                    background: false,
                    task: Some(launch.task),
                })?
            }
        };
        if launch.persistent()
            && let Some((owner, _)) = self.conversation_owners.get(&agent).copied()
        {
            self.set_conversation_persistent(owner, agent, true);
        }
        let name = self.missions.lock().label(launch.project, launch.mission);
        let mut prompt = launch.prompt.clone();
        if parent.is_some() {
            prompt = format!("{}\n\n{}", prompt.trim_end(), crew::COORDINATED);
        }
        self.crew.user_spoke(agent);
        self.crew
            .post_from_host(agent, crew::mission_letter(&name, &prompt));
        // Now, and not on the loop's next pass: the mission reads an agent that does not run as
        // one that is gone.
        if self.takes_mail(agent) {
            self.deliver_mail(agent);
        } else {
            self.publish_control(agent);
        }
        Ok(agent)
    }

    /// Whether this conversation is open, or came back from its record.
    fn bring_back(
        &mut self,
        client: ClientId,
        agent: AgentId,
        project: ProjectId,
        root: ProjectId,
    ) -> bool {
        let open = |this: &Self| {
            this.pending_conversations.contains_key(&agent)
                && this.conversation_owners.contains_key(&agent)
        };
        if open(self) {
            return true;
        }
        if conversation_record::load(&self.sessions(), agent).is_none() {
            return false;
        }
        let message = Message::ReviveConversation {
            source: agent,
            agent_id: agent,
            project_id: root,
            session_id: self.session_of(client),
            remote: self.remote_of(client, project),
        };
        self.dispatch(client, message);
        open(self)
    }

    fn session_of(&self, client: ClientId) -> SessionId {
        match self.window_facts.get(&client) {
            Some((session, _)) => *session,
            None => SessionId::generate(),
        }
    }

    /// Put a message of a mission in the inbox of its agent.
    pub(super) fn mission_mail(&mut self, notice: Notice) {
        let to = notice.to;
        match notice.from {
            Origin::User => {
                self.crew.user_spoke(to);
            }
            Origin::Restart if !self.conversations.contains_key(&to) => {
                self.crew.change(to, |member| member.held = true);
            }
            Origin::Restart | Origin::Runner => {}
        }
        let name = self.missions.lock().label(notice.project, notice.mission);
        self.crew
            .post_from_host(to, crew::mission_letter(&name, &notice.text));
        self.publish_control(to);
    }

    /// A coordinator took over from another one. It gets the agents of the mission, and the mail of
    /// the mission and of those agents. The rest is the old one's own.
    pub(super) fn hand_over(&mut self, old: AgentId, new: AgentId) {
        let children: Vec<AgentId> = self
            .crew
            .members()
            .filter(|(id, member)| member.parent == Some(old) && self.in_mission(*id))
            .map(|(id, _)| id)
            .collect();
        let names: Vec<String> = children.iter().map(|id| self.handle_of(*id)).collect();
        self.crew.hand_over(old, new, &children, |mail| {
            mail.text.starts_with(MISSION_PREFIX)
                || mail_sender(&mail.text).is_some_and(|from| names.iter().any(|it| it == from))
        });
        for agent in children.into_iter().chain([old, new]) {
            self.publish_control(agent);
        }
    }

    /// Drop the mail of an agent that the mission stopped or replaced.
    pub(super) fn forget_mail(&mut self, agent: AgentId) {
        self.crew.change(agent, |member| member.inbox.clear());
        self.publish_control(agent);
    }

    /// The definitions that the caller's own definition lets it start, for `agent_list`.
    pub(super) fn can_start(&self, caller: AgentId) -> Vec<(String, Option<String>)> {
        let Some((_, project)) = self.conversation_owners.get(&caller).copied() else {
            return Vec::new();
        };
        self.delegates_of(caller)
            .into_iter()
            .filter_map(|id| self.definition_for(project, &id))
            .filter(|definition| !definition.disabled)
            .map(|definition| (definition.id, definition.description))
            .collect()
    }

    fn delegates_of(&self, agent: AgentId) -> Vec<String> {
        let Some(pending) = self.pending_conversations.get(&agent) else {
            return Vec::new();
        };
        pending
            .definition
            .as_deref()
            .and_then(|id| self.definition_for(pending.project_id, id))
            .map(|definition| definition.delegates)
            .unwrap_or_default()
    }

    fn definition_for(&self, project: ProjectId, id: &str) -> Option<AgentDefinition> {
        self.definitions_in(project)
            .into_iter()
            .find(|definition| definition.id == id)
    }

    /// The definitions of a project: its own, then the global ones that it takes. The rule of the
    /// interface's `definitions_in`.
    fn definitions_in(&self, project: ProjectId) -> Vec<AgentDefinition> {
        let local = self.local_agents(project);
        let mut found = self
            .agents
            .project_definitions(project, local.as_deref())
            .unwrap_or_default();
        let record = self.projects.owner_record(project);
        for global in self.agents.definitions().unwrap_or_default() {
            let taken = record.is_none_or(|record| {
                record.definitions_use_global || record.definitions_allowed.contains(&global.id)
            });
            if taken && !found.iter().any(|it| it.id == global.id) {
                found.push(global);
            }
        }
        found
    }

    // ── what the windows see ────────────────────────────────────────

    /// The control facts of an agent, as its record carries them.
    pub(super) fn control_of(&mut self, agent: AgentId) -> AgentControl {
        let reach = self
            .pending_conversations
            .get(&agent)
            .map(|pending| (pending.project_id, pending.definition.clone()))
            .map(|(project, definition)| self.run_reach(agent, project, definition.as_deref()))
            .unwrap_or_default();
        let member = self.crew.member(agent);
        AgentControl {
            background: member.background,
            reach,
            waiting: member.inbox.len() as u32,
            budget: member.budget(),
            leases: self.crew.leases(agent, now_ms()),
        }
    }

    /// The reach of a run: what its definition says, and never more than the agent that started it.
    pub(super) fn run_reach(
        &mut self,
        agent: AgentId,
        project: ProjectId,
        definition: Option<&str>,
    ) -> AgentReach {
        let local = self.local_agents(project);
        let reach = definition
            .map(|id| {
                self.agents
                    .definition_reach(id, Some(project), local.as_deref())
            })
            .unwrap_or_default();
        self.crew.member(agent).cap.map_or(reach, |cap| reach.min(cap))
    }

    pub(super) fn publish_control(&mut self, agent: AgentId) {
        let control = self.control_of(agent);
        let parent = self.crew.member(agent).parent;
        let held = self.conversation_owners.get(&agent).and_then(|(_, project)| {
            self.work
                .lock()
                .live_agent_mut(*project, agent)
                .map(|it| (it.control.clone(), it.parent))
        });
        if held.is_some_and(|held| held != (control.clone(), parent)) {
            self.publish_conversation_flags(agent, |it| {
                it.control = control;
                it.parent = parent;
            });
        }
    }

    pub(super) fn set_background(&mut self, client: ClientId, agent: AgentId, background: bool) {
        if !self.drives(client, agent) || self.crew.member(agent).parent.is_none() {
            return;
        }
        self.crew.change(agent, |member| {
            member.background = background;
            member.owes &= background;
        });
        self.publish_control(agent);
    }

    pub(super) fn revoke_leases(&mut self, client: ClientId, agent: AgentId) {
        if self.drives(client, agent) {
            self.crew.revoke(agent);
            self.publish_control(agent);
        }
    }

    fn handle_of(&self, agent: AgentId) -> String {
        self.conversation_owners
            .get(&agent)
            .and_then(|(_, project)| {
                self.work
                    .lock()
                    .live_agent_mut(*project, agent)
                    .map(|it| it.name.clone())
            })
            .unwrap_or_else(|| agent.to_string())
    }

    fn project_name_of(&self, agent: AgentId) -> String {
        self.conversation_owners
            .get(&agent)
            .map(|(_, project)| self.name_of_project(*project))
            .unwrap_or_default()
    }

    pub(super) fn name_of_project(&self, project: ProjectId) -> String {
        self.projects
            .owner_record(project)
            .map(|record| record.name.clone())
            .unwrap_or_default()
    }
}
