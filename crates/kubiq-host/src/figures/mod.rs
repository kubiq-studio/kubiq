//! Agent figures (`_docs/inbox/agent-figures-proposal.md`): the store of what each agent drew, and
//! where each figure goes in its transcript.
//!
//! - **The store** ([`store`]) is one JSON file per figure, beside the conversation's own record:
//!   `<config root>/sessions/<agent id>/figures/<fig id>.json`. It is not in the run directory, so
//!   a park and the startup sweep leave it alone. A delete of the conversation takes it, and so
//!   does the retention window.
//! - **The tool** is `kubiq-figure`'s `draw_figure` ([`crate::mcp`]). It draws with
//!   [`Figures::draw`] and files the result with [`Figures::accept`].
//! - **A figure with findings is held back once**, so that the agent can correct it. The next
//!   attempt always shows, because a wrong check must not block a figure.
//! - **The transcript** places a figure by the tool result that names its id
//!   ([`placing::Placing`], held by the conversation's pump). An agent in a terminal pane has no
//!   transcript, so its figure goes to every window as [`Message::FigureShow`].
//! - **A brief** is drawn by a background agent ([`illustrator`]).
//! - **The layout engines** are a seam ([`Registry`], `kubiq_app::Contributions::layout_engines`).
//!   `HostSettings::figure_layout` names the preferred one.

pub mod illustrator;
pub mod placing;
pub mod store;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use kubiq_proto::bus::{Mailbox, Voice};
use kubiq_proto::figure::{Drawn, FIGURES_MAX, FigureId, FigureRecord, FigureState, Format};
use kubiq_proto::ids::ProjectId;
use kubiq_proto::messages::Message;
use kubiq_proto::work::AgentId;
use serde_json::Value;

use crate::settings::Settings;
use store::{Store, Stored};

pub use kubiq_figure::layout::{LayoutEngine, Registry};
pub use placing::FigureFeed;

/// The most revisions one figure keeps. The oldest goes first.
pub const REVISIONS_MAX: usize = 20;

/// The figure service. Cheap to clone: the coordinator holds one, `kubiq-figure` another, and each
/// conversation's pump a third.
#[derive(Clone)]
pub struct Figures {
    inner: Arc<Inner>,
}

struct Inner {
    store: Store,
    engines: Registry,
    settings: Arc<Settings>,
    everyone: Mailbox,
    /// The host's own, for a figure that changes outside a call and for waking the run loop.
    voice: Voice,
    /// Held over each read and write of one figure's file, so two calls cannot lose a revision.
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// What this process knows about each agent that drew, or that has a transcript, by its MCP key.
    agents: HashMap<String, Live>,
    /// The conversations the user deleted. A call still in flight must not bring a directory back.
    gone: HashSet<String>,
    /// The background agents that draw from a brief.
    board: illustrator::Board,
}

#[derive(Default)]
struct Live {
    /// It has a transcript: a conversation, not a terminal pane.
    transcript: bool,
    /// Drawn and not yet placed. What is left when the turn ends goes to the end of the turn.
    fresh: Vec<FigureId>,
    /// The attempts that failed since the last figure was filed, and their tokens (proposal, §6).
    failed: u32,
    failed_tokens: u64,
}

/// One figure the tool drew, on its way into the store.
pub struct Attempt {
    pub title: Option<String>,
    pub drawn: Drawn,
    /// The figure this revises. `None` is a new one.
    pub replaces: Option<FigureId>,
    /// The project of the agent, for a pane's [`Message::FigureShow`].
    pub project: Option<ProjectId>,
}

/// What became of an [`Attempt`].
#[derive(Clone, Debug, PartialEq)]
pub enum Filed {
    /// The figure shows. `revision` counts from 1.
    Shown { id: FigureId, revision: u64 },
    /// Held back once for its findings. `earlier` says that an earlier revision still shows.
    Held { id: FigureId, earlier: bool },
}

/// The tokens a source costs, estimated at four bytes each. The harness does not split its count by
/// tool call, so this is an order of magnitude.
pub fn estimated_tokens(source: &str) -> u64 {
    (source.len() as u64).div_ceil(4)
}

impl Figures {
    /// `root` is the config root.
    pub fn new(
        root: PathBuf,
        engines: Registry,
        settings: Arc<Settings>,
        everyone: Mailbox,
        voice: Voice,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                store: Store::new(root.join("sessions")),
                engines,
                settings,
                everyone,
                voice,
                state: Mutex::new(State::default()),
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.inner.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Draw a source, with the preferred engine of the settings. A format the interface draws comes
    /// back as its checked source.
    pub fn draw(&self, format: Format, source: &Value) -> Result<Drawn, String> {
        let options = kubiq_figure::Options {
            engines: self.inner.engines.clone(),
            preferred: self.inner.settings.host_shared().figure_layout.clone(),
        };
        kubiq_figure::draw(format, source, &options)
    }

    /// Whether `agent` may draw one more figure, or revise `replaces`. Asked before the drawing, so
    /// a refusal costs nothing.
    pub fn admits(&self, agent: &str, replaces: Option<&FigureId>) -> Result<(), String> {
        let state = self.lock();
        self.admits_locked(&state, agent, replaces)
    }

    fn admits_locked(
        &self,
        state: &State,
        agent: &str,
        replaces: Option<&FigureId>,
    ) -> Result<(), String> {
        if state.gone.contains(agent) {
            return Err("this conversation was deleted".to_string());
        }
        match replaces {
            Some(id) => match self.load_locked(state, agent, id) {
                None => Err(format!(
                    "`replaces`: this conversation has no figure {id}. Leave `replaces` out to draw a new one."
                )),
                Some(stored) if stored.figure.state == FigureState::Drawing => Err(format!(
                    "`replaces`: figure {id} is still being drawn. Wait until it is ready."
                )),
                Some(_) => Ok(()),
            },
            None if self.inner.store.count(agent) >= FIGURES_MAX => Err(format!(
                "this conversation has {FIGURES_MAX} figures, which is the limit. Use `replaces` to change one of them."
            )),
            None => Ok(()),
        }
    }

    /// File a drawn figure: a new one, or one more revision. Holds it back if it has findings and
    /// its id was never held back before.
    pub fn accept(&self, agent: &str, attempt: Attempt) -> Result<Filed, String> {
        let mut state = self.lock();
        self.admits_locked(&state, agent, attempt.replaces.as_ref())?;
        let held = attempt
            .replaces
            .as_ref()
            .and_then(|id| self.inner.store.load(agent, id));
        let mut stored = match held {
            Some(stored) => stored,
            None => {
                let title = attempt.title.clone().ok_or("`title` is required")?;
                Stored::new(agent, title)
            }
        };
        if let Some(title) = attempt.title {
            stored.figure.title = title;
        }

        let live = state.agents.entry(agent.to_string()).or_default();
        stored.attempts += 1 + std::mem::take(&mut live.failed);
        stored.source_tokens +=
            estimated_tokens(&attempt.drawn.source) + std::mem::take(&mut live.failed_tokens);

        let id = stored.figure.id.clone();
        let hold = !attempt.drawn.findings.is_empty() && !stored.held_back;
        if hold {
            stored.held_back = true;
        } else {
            stored.version += 1;
            stored.figure.state = FigureState::Ready;
            stored.figure.revisions.push(attempt.drawn);
            let over = stored.figure.revisions.len().saturating_sub(REVISIONS_MAX);
            stored.figure.revisions.drain(..over);
        }
        self.inner
            .store
            .save(agent, &stored)
            .map_err(|error| format!("Kubiq could not write the figure: {error}"))?;
        tracing::info!(
            agent,
            figure = %id,
            held_back = hold,
            attempts = stored.attempts,
            source_tokens = stored.source_tokens,
            "a figure was drawn"
        );
        if hold {
            return Ok(Filed::Held {
                id,
                earlier: stored.shown(),
            });
        }
        let revision = stored.version;
        if live.transcript {
            if !live.fresh.contains(&id) {
                live.fresh.push(id.clone());
            }
        } else if let Some(project_id) = attempt.project {
            self.inner.everyone.send(Message::FigureShow {
                project_id,
                figure: Box::new(stored.figure),
            });
        }
        Ok(Filed::Shown { id, revision })
    }

    /// Count an attempt that made no figure. The next figure this agent files carries it.
    pub fn failed(&self, agent: &str, source: &str) {
        let mut state = self.lock();
        let live = state.agents.entry(agent.to_string()).or_default();
        live.failed += 1;
        live.failed_tokens += estimated_tokens(source);
    }

    /// The feed a conversation's pump places its figures from. It also says that this agent has a
    /// transcript, so take it before the harness can call the tool.
    pub fn feed(&self, agent: AgentId) -> FigureFeed {
        self.lock()
            .agents
            .entry(agent.to_string())
            .or_default()
            .transcript = true;
        FigureFeed::new(self.clone(), agent.to_string())
    }

    /// The user deleted this conversation. Its directory goes with the conversation's own.
    pub fn forget(&self, agent: AgentId) {
        let key = agent.to_string();
        let mut state = self.lock();
        state.agents.remove(&key);
        state.gone.insert(key);
    }

    /// Give a forked conversation its own copy of the figures its history names.
    pub fn copy(&self, from: AgentId, to: AgentId) {
        let _state = self.lock();
        self.inner.store.copy(&from.to_string(), &to.to_string());
    }

    /// A figure that may reach a window, with the version it is at. `None` for an id this agent's
    /// store does not hold, and for a figure that is held back.
    fn shown(&self, agent: &str, id: &FigureId) -> Option<(FigureRecord, u64)> {
        let state = self.lock();
        let stored = self.load_locked(&state, agent, id)?;
        stored.shown().then_some((stored.figure, stored.version))
    }

    /// The ids of an agent's figures, oldest first.
    fn ids(&self, agent: &str) -> Vec<FigureId> {
        self.inner.store.ids(agent)
    }

    fn placed(&self, agent: &str, id: &FigureId) {
        if let Some(live) = self.lock().agents.get_mut(agent) {
            live.fresh.retain(|held| held != id);
        }
    }

    fn take_fresh(&self, agent: &str) -> Vec<FigureId> {
        self.lock()
            .agents
            .get_mut(agent)
            .map(|live| std::mem::take(&mut live.fresh))
            .unwrap_or_default()
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use crate::store::memory::MemorySettingsStore;
    use kubiq_proto::bus::{self, To};

    /// A service over a temporary root, and the bus its broadcasts go out on.
    pub(crate) fn figures() -> (Figures, tempfile::TempDir, bus::Hub, bus::HostEnd) {
        let root = tempfile::tempdir().unwrap();
        let (hub, host) = bus::hub();
        let figures = Figures::new(
            root.path().to_path_buf(),
            Registry::with_defaults(),
            Arc::new(Settings::open(Box::new(MemorySettingsStore::new()))),
            host.mailbox(To::Everyone),
            host.voice(),
        );
        (figures, root, hub, host)
    }

    /// A drawing with no findings.
    pub(crate) fn attempt(replaces: Option<FigureId>) -> Attempt {
        Attempt {
            title: Some("A figure".to_string()),
            drawn: Drawn::source_only(Format::Mermaid, "graph TD".to_string()),
            replaces,
            project: None,
        }
    }

    /// The same, with a finding.
    pub(crate) fn flawed(replaces: Option<FigureId>) -> Attempt {
        let mut attempt = attempt(replaces);
        attempt.drawn.findings = vec!["\"A\" overlaps \"B\"".to_string()];
        attempt
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::*;
    use super::*;

    fn shown_id(filed: Filed) -> FigureId {
        match filed {
            Filed::Shown { id, .. } => id,
            other => panic!("expected a shown figure, got {other:?}"),
        }
    }

    #[test]
    fn a_figure_with_findings_is_held_back_once_and_the_second_attempt_shows() {
        let (figures, _root, _hub, _host) = figures();
        let agent = AgentId::generate().to_string();
        let Filed::Held { id, earlier } = figures.accept(&agent, flawed(None)).unwrap() else {
            panic!("the first attempt is held back");
        };
        assert!(!earlier);
        assert!(figures.shown(&agent, &id).is_none());
        // The second attempt still has findings, and it shows.
        let filed = figures.accept(&agent, flawed(Some(id.clone()))).unwrap();
        assert_eq!(
            filed,
            Filed::Shown {
                id: id.clone(),
                revision: 1
            }
        );
        let (record, version) = figures.shown(&agent, &id).unwrap();
        assert_eq!((record.revisions.len(), version), (1, 1));
    }

    #[test]
    fn a_held_revision_leaves_the_earlier_one_on_show() {
        let (figures, _root, _hub, _host) = figures();
        let agent = AgentId::generate().to_string();
        let id = shown_id(figures.accept(&agent, attempt(None)).unwrap());
        assert_eq!(
            figures.accept(&agent, flawed(Some(id.clone()))).unwrap(),
            Filed::Held {
                id: id.clone(),
                earlier: true
            }
        );
        assert_eq!(figures.shown(&agent, &id).unwrap().1, 1);
    }

    #[test]
    fn a_revision_keeps_the_id_and_an_unknown_id_is_refused() {
        let (figures, _root, _hub, _host) = figures();
        let agent = AgentId::generate().to_string();
        let id = shown_id(figures.accept(&agent, attempt(None)).unwrap());
        let mut second = attempt(Some(id.clone()));
        second.title = None;
        assert_eq!(shown_id(figures.accept(&agent, second).unwrap()), id);
        let (record, version) = figures.shown(&agent, &id).unwrap();
        assert_eq!((record.revisions.len(), version), (2, 2));
        assert_eq!(record.title, "A figure", "the title stays");

        // Another agent's id is unknown here.
        let other = AgentId::generate().to_string();
        assert!(figures.accept(&other, attempt(Some(id))).is_err());
    }

    #[test]
    fn the_failed_attempts_are_counted_on_the_next_figure() {
        let (figures, _root, _hub, _host) = figures();
        let agent = AgentId::generate().to_string();
        figures.failed(&agent, "12345678");
        let id = shown_id(figures.accept(&agent, attempt(None)).unwrap());
        let stored = figures.inner.store.load(&agent, &id).unwrap();
        assert_eq!((stored.attempts, stored.source_tokens), (2, 4));
    }

    #[test]
    fn a_figure_keeps_its_latest_revisions_only() {
        let (figures, _root, _hub, _host) = figures();
        let agent = AgentId::generate().to_string();
        let id = shown_id(figures.accept(&agent, attempt(None)).unwrap());
        for _ in 0..REVISIONS_MAX {
            figures.accept(&agent, attempt(Some(id.clone()))).unwrap();
        }
        let (record, version) = figures.shown(&agent, &id).unwrap();
        assert_eq!(record.revisions.len(), REVISIONS_MAX);
        assert_eq!(version, REVISIONS_MAX as u64 + 1);
    }

    #[test]
    fn a_pane_s_figure_is_shown_to_the_windows_and_a_conversation_s_is_not() {
        let (figures, _root, hub, _host) = figures();
        let client = hub.connect();
        let project = ProjectId::generate();
        let agent = AgentId::generate();
        let _feed = figures.feed(agent);
        for key in [agent.to_string(), "01JBTESTAGENTIDULID000000".to_string()] {
            let mut drawn = attempt(None);
            drawn.project = Some(project);
            figures.accept(&key, drawn).unwrap();
        }
        let shown: Vec<Message> = client.from_host().try_iter().collect();
        assert_eq!(shown.len(), 1);
        assert!(
            matches!(&shown[0], Message::FigureShow { project_id, .. } if *project_id == project)
        );
    }

    #[test]
    fn a_deleted_conversation_takes_no_more_figures_and_a_fork_gets_a_copy() {
        let (figures, _root, _hub, _host) = figures();
        let (agent, fork) = (AgentId::generate(), AgentId::generate());
        let id = shown_id(figures.accept(&agent.to_string(), attempt(None)).unwrap());
        figures.copy(agent, fork);
        assert!(figures.shown(&fork.to_string(), &id).is_some());
        figures.forget(agent);
        assert!(figures.accept(&agent.to_string(), attempt(None)).is_err());
    }
}
