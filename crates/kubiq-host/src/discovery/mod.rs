//! Project discovery: an agent proposes a project's Kubiq configuration into a host-owned draft,
//! and a person saves it (`_docs/inbox/partial/project-setup-proposal.md`).
//!
//! - **The draft** is per project and per machine: `local/discovery.json` in the project's data
//!   directory under the config root ([`crate::store::project_dir::ProjectData::discovery`]). Each
//!   change is written and told to every window as [`DiscoveryEvent::Draft`].
//! - **The sections** are a seam ([`section::Registry`], `kubiq_app::Contributions::
//!   discovery_sections`). The base has one, the test suites ([`section::TestsSection`]).
//! - **Start** seeds the draft from each section's saved items and detection, before the agent
//!   runs. The coordinator then starts the agent as a `StartConversation` with the
//!   `kubiq-discovery` MCP server added, and sends [`prompt`] as its first turn.
//! - **The agent** reaches the draft through `kubiq-discovery` ([`Discoveries::agent_call`]). It
//!   proposes, withdraws, notes and says it is done. It cannot save.
//! - **A person** decides, edits, tries and saves through [`DiscoveryRequest`]. Try runs on a
//!   thread of its own, so the coordinator's reader never waits. Save writes each section's
//!   accepted items in one write per section. For tests that write records the trust fingerprint
//!   (`D230`).
//! - **One discovery per project at a time.** A start while the draft's agent still runs is
//!   refused.
//!
//! The draft's changes are the seam for news to the agent (phase 2): every person's act goes
//! through [`Discoveries::request`], which knows the bound agent.

pub mod draft;
pub mod section;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use kubiq_proto::bus::Mailbox;
use kubiq_proto::discovery::{
    AgentPick, Decision, DiscoveryEvent, DiscoveryRequest, Draft, NoteKind, Origin, Progress, Trial,
};
use kubiq_proto::ids::ProjectId;
use kubiq_proto::messages::Message;
use kubiq_proto::work::AgentId;
use serde_json::{Value, json};

use crate::atomic::write_atomic;
use crate::store::project_dir::ProjectData;

pub use section::{Ctx, DiscoverySection, Registry};

/// The project discovery service. Cheap to clone: the coordinator holds one and `kubiq-discovery`
/// another.
#[derive(Clone)]
pub struct Discoveries {
    inner: Arc<Inner>,
}

struct Inner {
    /// The config root.
    root: PathBuf,
    sections: Registry,
    tests: crate::tests::Tests,
    everyone: Mailbox,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// Each project's draft, read from disk on first use. `None` is no draft.
    drafts: HashMap<ProjectId, Option<Draft>>,
    /// The agent bound to each running discovery, by its MCP key: its project and the project's
    /// folder. Lost with the process, as the agent is.
    bound: HashMap<String, (ProjectId, PathBuf)>,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Kubiq's discovery prompt: the loop, each section's part, and the person's text.
pub fn prompt(folder: &Path, sections: &[&dyn DiscoverySection], custom: &str) -> String {
    let ids: Vec<&str> = sections.iter().map(|it| it.id()).collect();
    let mut text = format!(
        "This is Kubiq's project discovery for the project at {}. Find the Kubiq configuration \
         this project needs, for these sections: {}.\n\n\
         Use the kubiq-discovery MCP tools. Call discovery_context first: it gives each section's \
         item schema, what is saved, and what Kubiq detected. Then explore the project with your \
         own tools: read its build files and run its commands in your own shell to check your \
         guesses. Propose each item with discovery_propose. It validates the item and answers the \
         errors: fix them and propose again. A proposal with the name of an item replaces it. \
         Withdraw a wrong proposal with discovery_remove. Add what you find, and what you need \
         to ask the person, with discovery_note: ask a question there and in your reply, then \
         wait for the answer. When the draft is complete, call discovery_done with a one-line \
         summary.\n\n\
         You cannot save. The person reviews the draft beside this chat, tries items and saves. \
         Never edit the project's own files to make an item work: say what is missing in a \
         note.\n",
        folder.display(),
        ids.join(", ")
    );
    for section in sections {
        text.push('\n');
        text.push_str(section.prompt());
        text.push('\n');
    }
    let custom = custom.trim();
    if !custom.is_empty() {
        text.push_str("\nThe person adds:\n");
        text.push_str(custom);
        text.push('\n');
    }
    text
}

impl Discoveries {
    pub fn new(
        root: PathBuf,
        sections: Registry,
        tests: crate::tests::Tests,
        everyone: Mailbox,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                root,
                sections,
                tests,
                everyone,
                state: Mutex::new(State::default()),
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.inner.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn ctx<'a>(&'a self, project: ProjectId, folder: &'a Path) -> Ctx<'a> {
        Ctx {
            config_root: &self.inner.root,
            project,
            folder,
            tests: &self.inner.tests,
        }
    }

    fn path(&self, project: ProjectId) -> PathBuf {
        ProjectData::under_config(&self.inner.root, project).discovery()
    }

    /// The project's draft, read from disk on first use.
    fn draft<'s>(&self, state: &'s mut State, project: ProjectId) -> &'s mut Option<Draft> {
        state.drafts.entry(project).or_insert_with(|| {
            std::fs::read_to_string(self.path(project))
                .ok()
                .and_then(|text| serde_json::from_str(&text).ok())
        })
    }

    /// Write the draft (or remove its file) and tell every window.
    fn publish(&self, project: ProjectId, draft: Option<&Draft>) {
        let path = self.path(project);
        let written = match draft {
            Some(draft) => serde_json::to_vec(draft)
                .map_err(std::io::Error::other)
                .and_then(|bytes| write_atomic(&path, &bytes)),
            None => match std::fs::remove_file(&path) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
                _ => Ok(()),
            },
        };
        if let Err(error) = written {
            tracing::warn!(
                "discovery: {} could not be written: {error}",
                path.display()
            );
        }
        self.tell(project, DiscoveryEvent::Draft(draft.cloned().map(Box::new)));
    }

    fn tell(&self, project: ProjectId, event: DiscoveryEvent) {
        self.inner.everyone.send(Message::DiscoveryEvent {
            project_id: project,
            event: Box::new(event),
        });
    }

    /// Change the project's draft and publish it. Fails, changing nothing, when there is none.
    fn change<R>(
        &self,
        project: ProjectId,
        f: impl FnOnce(&mut Draft) -> Result<R, String>,
    ) -> Result<R, String> {
        let mut state = self.lock();
        let slot = self.draft(&mut state, project);
        let Some(draft) = slot.as_mut() else {
            return Err("This project has no discovery.".to_string());
        };
        let mut copy = draft.clone();
        let answer = f(&mut copy)?;
        *draft = copy;
        let published = draft.clone();
        drop(state);
        self.publish(project, Some(&published));
        Ok(answer)
    }

    /// Start a discovery: seed the draft and bind the agent. Answers the agent's first turn, the
    /// discovery prompt. `running` says whether an agent still runs. A refusal carries the draft
    /// when there is one.
    // The refusal carries the whole draft by design, and a refusal is rare.
    #[allow(clippy::result_large_err)]
    pub fn start(
        &self,
        project: ProjectId,
        folder: &Path,
        agent: AgentPick,
        sections: Vec<String>,
        custom: String,
        running: &dyn Fn(&AgentId) -> bool,
    ) -> Result<String, (String, Option<Draft>)> {
        let chosen: Vec<Arc<dyn DiscoverySection>> = if sections.is_empty() {
            self.inner.sections.all().to_vec()
        } else {
            let mut chosen = Vec::new();
            for id in &sections {
                match self.inner.sections.get(id) {
                    Some(section) => chosen.push(section.clone()),
                    None => return Err((format!("No discovery section `{id}`."), None)),
                }
            }
            chosen
        };
        if chosen.is_empty() {
            return Err(("This build has no discovery section.".to_string(), None));
        }
        let ctx = self.ctx(project, folder);
        let mut state = self.lock();
        let held = self.draft(&mut state, project).clone();
        if let Some(draft) = &held
            && let Some(bound) = &draft.agent
            && running(&bound.agent_id)
        {
            return Err((
                "A discovery of this project is already running.".to_string(),
                Some(draft.clone()),
            ));
        }
        // A draft whose agent is gone is kept: the new agent goes on from it.
        let mut draft = held.unwrap_or_else(|| Draft {
            agent: None,
            prompt: String::new(),
            sections: Vec::new(),
            progress: Progress::Exploring,
            summary: None,
            started_ms: now_ms(),
        });
        for section in &chosen {
            if draft.sections.iter().any(|held| held.id == section.id()) {
                continue;
            }
            let saved = section.saved(&ctx).map_err(|error| (error, None))?;
            let detected = section
                .detect(&ctx)
                .into_iter()
                .filter_map(|it| {
                    let payload = section.validate(&ctx, &it.name, &it.payload).ok()?;
                    Some((it.name, payload, it.reason))
                })
                .collect();
            draft.sections.push(draft::seed(
                section.id(),
                section.label(),
                section.can_try(),
                saved,
                detected,
            ));
        }
        if let Some(old) = &draft.agent {
            state.bound.remove(&old.agent_id.to_string());
        }
        state
            .bound
            .insert(agent.agent_id.to_string(), (project, folder.to_path_buf()));
        draft.agent = Some(agent);
        draft.prompt = custom.clone();
        draft.progress = Progress::Exploring;
        draft.summary = None;
        let parts: Vec<&dyn DiscoverySection> = chosen.iter().map(|it| it.as_ref()).collect();
        let text = prompt(folder, &parts, &custom);
        state.drafts.insert(project, Some(draft.clone()));
        drop(state);
        self.publish(project, Some(&draft));
        Ok(text)
    }

    /// A person's request other than [`DiscoveryRequest::Start`], answered to `asker`. A Try runs
    /// on a thread of its own.
    pub fn request(
        &self,
        asker: Mailbox,
        project: ProjectId,
        folder: PathBuf,
        request: DiscoveryRequest,
    ) {
        let refuse = |reason: String| {
            asker.send(Message::DiscoveryEvent {
                project_id: project,
                event: Box::new(DiscoveryEvent::Refused { reason }),
            });
        };
        match request {
            DiscoveryRequest::Start { .. } => {
                refuse("A start goes through the coordinator.".to_string());
            }
            DiscoveryRequest::GetDraft => {
                let draft = {
                    let mut state = self.lock();
                    self.draft(&mut state, project).clone()
                };
                asker.send(Message::DiscoveryEvent {
                    project_id: project,
                    event: Box::new(DiscoveryEvent::Draft(draft.map(Box::new))),
                });
            }
            DiscoveryRequest::Decide {
                section,
                item,
                accepted,
            } => {
                let decided = self.change(project, |draft| {
                    draft::item_mut(draft, &section, &item)?.decision = if accepted {
                        Decision::Accepted
                    } else {
                        Decision::Rejected
                    };
                    Ok(())
                });
                if let Err(reason) = decided {
                    refuse(reason);
                }
            }
            DiscoveryRequest::Edit {
                section,
                item,
                name,
                payload,
            } => {
                let edited = self
                    .valid(project, &folder, &section, &name, &payload)
                    .and_then(|payload| {
                        self.change(project, |draft| {
                            draft::edit(draft, &section, &item, &name, payload)
                        })
                    });
                if let Err(reason) = edited {
                    refuse(reason);
                }
            }
            DiscoveryRequest::Try { section, item } => {
                self.try_item(asker, project, folder, section, item)
            }
            DiscoveryRequest::Save => {
                let event = self.save(project, &folder);
                asker.send(Message::DiscoveryEvent {
                    project_id: project,
                    event: Box::new(event),
                });
            }
            DiscoveryRequest::Discard => {
                let mut state = self.lock();
                if let Some(Some(draft)) = state.drafts.insert(project, None)
                    && let Some(agent) = draft.agent
                {
                    state.bound.remove(&agent.agent_id.to_string());
                }
                drop(state);
                self.publish(project, None);
            }
        }
    }

    /// The payload as `section` stores it, or its errors.
    fn valid(
        &self,
        project: ProjectId,
        folder: &Path,
        section: &str,
        name: &str,
        payload: &Value,
    ) -> Result<Value, String> {
        if name.trim().is_empty() {
            return Err("The item's name is empty.".to_string());
        }
        let found = self
            .inner
            .sections
            .get(section)
            .ok_or_else(|| format!("No discovery section `{section}`."))?;
        found.validate(&self.ctx(project, folder), name, payload)
    }

    fn try_item(
        &self,
        asker: Mailbox,
        project: ProjectId,
        folder: PathBuf,
        section: String,
        item: String,
    ) {
        let Some(found) = self.inner.sections.get(&section).cloned() else {
            asker.send(Message::DiscoveryEvent {
                project_id: project,
                event: Box::new(DiscoveryEvent::Refused {
                    reason: format!("No discovery section `{section}`."),
                }),
            });
            return;
        };
        let payload = self.change(project, |draft| {
            let target = draft::item_mut(draft, &section, &item)?;
            target.trial = Trial::Trying;
            Ok(target.payload.clone())
        });
        let payload = match payload {
            Ok(payload) => payload,
            Err(reason) => {
                asker.send(Message::DiscoveryEvent {
                    project_id: project,
                    event: Box::new(DiscoveryEvent::Refused { reason }),
                });
                return;
            }
        };
        let this = self.clone();
        let spawned = std::thread::Builder::new()
            .name("kubiq-discovery-try".into())
            .spawn(move || {
                let result = found.try_item(&this.ctx(project, &folder), &payload);
                // The item may have changed while it ran: the result is recorded only on the
                // payload it was tried on.
                let _ = this.change(project, |draft| {
                    let target = draft::item_mut(draft, &section, &item)?;
                    if target.payload == payload {
                        target.trial = match &result {
                            Ok(result) => Trial::Tried {
                                result: result.clone(),
                            },
                            Err(error) => Trial::Failed {
                                error: error.clone(),
                            },
                        };
                    }
                    Ok(())
                });
                asker.send(Message::DiscoveryEvent {
                    project_id: project,
                    event: Box::new(DiscoveryEvent::Tried {
                        section,
                        item,
                        result,
                    }),
                });
            });
        if let Err(error) = spawned {
            tracing::error!("discovery: a Try could not start a thread: {error}");
        }
    }

    /// Write every accepted item of every section, then compare the draft again with what is
    /// saved.
    fn save(&self, project: ProjectId, folder: &Path) -> DiscoveryEvent {
        let ctx = self.ctx(project, folder);
        let saved = self.change(project, |draft| {
            let mut written = Vec::new();
            let mut error = None;
            for section in &mut draft.sections {
                let Some(found) = self.inner.sections.get(&section.id) else {
                    continue;
                };
                let items = draft::accepted(section);
                match found.save(&ctx, &items) {
                    Ok(()) => {
                        written.push((section.id.clone(), items.len()));
                        match found.saved(&ctx) {
                            Ok(now) => draft::rebase(section, &now),
                            Err(_) => draft::rebase(section, &items),
                        }
                    }
                    Err(why) => {
                        error = Some(format!("{}: {why}", section.label));
                        break;
                    }
                }
            }
            Ok((written, error))
        });
        match saved {
            Ok((written, error)) => DiscoveryEvent::Saved { written, error },
            Err(reason) => DiscoveryEvent::Refused { reason },
        }
    }

    /// The bound agent's project and folder.
    fn bound(&self, key: &str) -> Result<(ProjectId, PathBuf), String> {
        self.lock().bound.get(key).cloned().ok_or_else(|| {
            "You are not running a project discovery, or it was discarded.".to_string()
        })
    }

    /// A `kubiq-discovery` tool call from the agent whose MCP key is `key`.
    pub fn agent_call(&self, key: &str, tool: &str, args: &Value) -> Result<Value, String> {
        let (project, folder) = self.bound(key)?;
        let str_arg = |name: &str| -> Result<String, String> {
            args.get(name)
                .and_then(Value::as_str)
                .map(str::to_string)
                .ok_or_else(|| format!("`{name}` is required."))
        };
        match tool {
            "discovery_context" => self.context(project, &folder),
            "discovery_propose" => {
                let section = str_arg("section")?;
                let name = str_arg("name")?;
                let payload = args
                    .get("payload")
                    .cloned()
                    .ok_or("`payload` is required.")?;
                let reason = args
                    .get("reason")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let payload = self.valid(project, &folder, &section, &name, &payload)?;
                let change = self.change(project, |draft| {
                    draft::propose(draft, &section, &name, payload, Origin::Agent, reason)?;
                    Ok(draft::item_mut(draft, &section, &name)?.change)
                })?;
                Ok(json!({"ok": true, "change": format!("{change:?}").to_lowercase()}))
            }
            "discovery_remove" => {
                let section = str_arg("section")?;
                let name = str_arg("name")?;
                self.change(project, |draft| draft::remove(draft, &section, &name))?;
                Ok(json!({"ok": true}))
            }
            "discovery_note" => {
                let section = str_arg("section")?;
                let text = str_arg("text")?;
                let kind = match args.get("kind").and_then(Value::as_str) {
                    Some("question") => NoteKind::Question,
                    Some("finding") | None => NoteKind::Finding,
                    Some(other) => {
                        return Err(format!("`kind` `{other}` is not finding or question."));
                    }
                };
                self.change(project, |draft| draft::note(draft, &section, kind, text))?;
                Ok(json!({"ok": true}))
            }
            "discovery_done" => {
                let summary = str_arg("summary")?;
                self.change(project, |draft| {
                    draft.progress = Progress::Done;
                    draft.summary = Some(summary);
                    Ok(())
                })?;
                Ok(json!({"ok": true}))
            }
            other => Err(format!("unknown tool: {other}")),
        }
    }

    /// What `discovery_context` answers: the folder, the person's prompt, and per section its
    /// schema, its saved items, its own facts and the draft's items and notes.
    fn context(&self, project: ProjectId, folder: &Path) -> Result<Value, String> {
        let draft = {
            let mut state = self.lock();
            self.draft(&mut state, project).clone()
        }
        .ok_or("This project has no discovery.")?;
        let ctx = self.ctx(project, folder);
        let sections: Vec<Value> = draft
            .sections
            .iter()
            .map(|held| {
                let found = self.inner.sections.get(&held.id);
                let items: Vec<Value> = held
                    .items
                    .iter()
                    .map(|item| {
                        json!({
                            "name": item.name,
                            "payload": item.payload,
                            "origin": format!("{:?}", item.origin).to_lowercase(),
                            "accepted": item.decision == Decision::Accepted,
                            "change": format!("{:?}", item.change).to_lowercase(),
                            "trial": item.trial,
                        })
                    })
                    .collect();
                json!({
                    "id": held.id,
                    "label": held.label,
                    "schema": found.map(|it| it.schema()),
                    "saved": found.and_then(|it| it.saved(&ctx).ok()).map(|saved| {
                        saved.into_iter().map(|(_, payload)| payload).collect::<Vec<_>>()
                    }),
                    "facts": found.map(|it| it.context(&ctx)),
                    "draft": items,
                    "notes": held.notes,
                })
            })
            .collect();
        Ok(json!({
            "folder": folder.display().to_string(),
            "prompt": draft.prompt,
            "sections": sections,
        }))
    }
}
