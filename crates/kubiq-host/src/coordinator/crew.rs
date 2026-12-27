//! Agents that work with other agents, as the coordinator runs them (`D319`): the acts of the
//! `kubiq-agents` tools, the approvals, the delivery of mail and the automatic reports. The state
//! is in [`crate::crew`].

use serde_json::{Value, json};

use super::*;
use crate::crew::{self, Action, Choice, Crew, Start};
use crate::mcp::agents::Act;
use kubiq_proto::messages::{AgentDefinition, AgentReach};
use kubiq_proto::work::AgentControl;

/// What an agent reads when the user must approve its action.
const FILED: &str = "The user must accept this. The card opens when your turn ends, so end your \
                     turn. The result arrives as your next message. Do not call this tool again \
                     for the same action.";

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
        }
    }

    /// Run the action when a lease covers it. If none does, arm the card.
    fn approve_or_run(
        &mut self,
        client: ClientId,
        caller: AgentId,
        action: Action,
    ) -> Result<Value, String> {
        if self.crew.allows(caller, &action.scope(), now_ms()) {
            return self.run_action(client, caller, action);
        }
        if self.crew.pending_of(caller) >= crew::MAX_PENDING {
            return Err(format!(
                "{} actions already wait for the user. End your turn.",
                crew::MAX_PENDING
            ));
        }
        let (what, again, body) = self.describe(caller, &action);
        let ask = self.armed.arm(caller, vec![crew::card(what, &again, &body)]);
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
                    format!("{from} wants to send a message to {to_name} (project {project})."),
                    format!("messages from {from} to {to_name}"),
                    text.clone(),
                )
            }
            Action::Start(start) => {
                let project = self.name_of_project(start.project);
                let mut what = format!(
                    "{from} wants to start an agent from the definition \u{201c}{}\u{201d} in \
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
        }
    }

    /// The user's answers to the cards of one batch, done in order. The text is for the agent that
    /// asked. `None` when no card of the batch is one of these.
    pub(super) fn settle_actions(
        &mut self,
        client: ClientId,
        caller: AgentId,
        asks: &[AskId],
    ) -> Option<String> {
        let decided = self.crew.take(asks);
        if decided.is_empty() {
            return None;
        }
        let mut lines = Vec::new();
        for (action, choice) in decided {
            let (_, again, _) = self.describe(caller, &action);
            let about = match &action {
                Action::Start(start) => format!("the start of \u{201c}{}\u{201d}", start.definition),
                Action::Message { to, .. } => format!("the message to {}", self.handle_of(*to)),
            };
            if let Choice::No { said } = &choice {
                let said = said
                    .as_deref()
                    .map(|it| format!(" The user wrote: {it}"))
                    .unwrap_or_default();
                lines.push(format!("- The user did not accept {about}.{said}"));
                continue;
            }
            if let Choice::For { minutes } = choice {
                let until = now_ms() + minutes * 60_000;
                let mut shown = again;
                if let Some(first) = shown.get(..1) {
                    shown = format!("{}{}", first.to_uppercase(), &shown[1..]);
                }
                self.crew.grant(caller, action.scope(), shown, until);
            }
            lines.push(match self.run_action(client, caller, action) {
                Ok(result) => format!("- The user accepted {about}. {result}"),
                Err(error) => format!("- The user accepted {about}, but it failed: {error}"),
            });
        }
        self.publish_control(caller);
        Some(format!("[Kubiq] Your actions:\n{}", lines.join("\n")))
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
        let note = if member.held {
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
            .filter(|id| self.takes_mail(*id))
            .collect();
        for agent in ready {
            let Some((client, _)) = self.conversation_owners.get(&agent).copied() else {
                continue;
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
                // The window has the error. The mail stays for the user's next prompt.
                self.crew.change(agent, |member| {
                    member.inbox = mail;
                    member.held = true;
                });
                self.report_for(agent, "it could not start", None);
            }
            self.publish_control(agent);
        }
    }

    /// Whether a turn can open now on this conversation. A message never goes into a running turn,
    /// and it never closes a question that the user must answer.
    fn takes_mail(&self, agent: AgentId) -> bool {
        self.pending_conversations.contains_key(&agent)
            && !self.armed.waits_for(agent)
            && !self.held_answers.contains_key(&agent)
            && self
                .conversations
                .get(&agent)
                .is_none_or(|it| !it.busy() && !it.ended())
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
            if digest.turn_since.is_some() {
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
        if member.parent.is_some() || !member.inbox.is_empty() || self.has_children(agent) {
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
        let mut found: Vec<ProjectId> = match wide {
            true => self
                .held_projects
                .values()
                .flatten()
                .map(|id| self.projects.project_of(*id))
                .filter(|id| named(*id))
                .collect(),
            false => Vec::new(),
        };
        found.sort();
        found.dedup();
        match found.as_slice() {
            [one] => Ok((*one, *one)),
            [] => Err(format!("no open project '{name}' in your reach")),
            _ => Err(format!("'{name}' names several open projects: use the id")),
        }
    }

    /// Whether the caller may ask for this start at all.
    fn may_start(&mut self, caller: AgentId, start: &Start) -> Result<(), String> {
        let (_, home) = self.conversation_owners[&caller];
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
        let cap = self
            .agents
            .mcp_agents()
            .facts(&caller.to_string())
            .map(|facts| facts.reach)
            .unwrap_or_default();
        let child = AgentId::generate();
        self.crew.change(child, |member| {
            member.parent = Some(caller);
            member.background = start.background;
            member.cap = Some(cap);
            member.owes = start.background;
        });
        self.dispatch(
            owner,
            Message::StartConversation {
                agent_id: child,
                project_id: start.root,
                session_id: session,
                rel_path: None,
                agent_type: definition.agent_type.clone(),
                account: definition.account.clone(),
                definition: Some(definition.id.clone()),
                model: definition.model.clone(),
                thinking: definition.thinking.clone(),
                mode: definition.mode.clone(),
                mcps: Vec::new(),
                skills: Vec::new(),
                spawned_by: Some(caller),
                grants: Vec::new(),
                policies: definition.policies.clone(),
                remote: None,
                workspace: None,
                system_prompt: None,
            },
        );
        if !self.pending_conversations.contains_key(&child) {
            self.crew.deleted(child);
            return Err("the harness refused the start, and the window shows why".to_string());
        }
        if let Some(title) = start.title {
            self.rename_conversation(owner, child, title);
        }
        if let Some(task) = start.task {
            self.dispatch(
                owner,
                Message::AssignAgent {
                    project_id: start.project,
                    agent_id: child,
                    task_id: Some(task),
                },
            );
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

    /// A definition as a run in `project` finds it: the project's own first, then the global one.
    fn definition_for(&self, project: ProjectId, id: &str) -> Option<AgentDefinition> {
        let local = self.local_agents(project);
        self.agents
            .project_definitions(project, local.as_deref())
            .unwrap_or_default()
            .into_iter()
            .chain(self.agents.definitions().unwrap_or_default())
            .find(|definition| definition.id == id)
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
