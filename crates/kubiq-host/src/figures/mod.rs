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
//!   attempt of that agent always shows, whatever id it names, because a wrong check must not block
//!   a figure. A held drawing that nothing replaced shows at the end of the turn. An agent in a
//!   terminal pane has no turn that Kubiq sees, so nothing of it is held.
//! - **No lock is held over disk work.** `state` holds memory only, because the coordinator takes
//!   it. A read or a write of an agent's files needs its [`Files`], which one thread has at a time.
//!   The coordinator never waits for one: it hands its disk work to a worker ([`Figures::later`]).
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
use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, mpsc};
use std::time::Duration;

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
    /// The interface has an HTML engine.
    html: bool,
    engines: Registry,
    settings: Arc<Settings>,
    everyone: Mailbox,
    /// The host's own, for a figure that changes outside a call and for waking the run loop.
    voice: Voice,
    /// Memory only. Never held over disk work.
    state: Mutex<State>,
    /// An agent's files were given back ([`Files`]).
    free: Condvar,
    /// How many briefs wait or run, so that the run loop can ask without the lock.
    briefs: AtomicUsize,
    /// The disk work of the coordinator, in order.
    work: mpsc::Sender<Work>,
}

type Work = Box<dyn FnOnce() + Send>;

/// The right to read and write the files of one agent, until it is dropped. Two calls that each
/// hold it in turn cannot lose a revision.
struct Files {
    figures: Figures,
    agent: String,
}

impl Drop for Files {
    fn drop(&mut self) {
        self.figures.lock().busy.remove(&self.agent);
        self.figures.inner.free.notify_all();
    }
}

#[derive(Default)]
struct State {
    /// What this process knows about each agent that drew, or that has a transcript, by its MCP key.
    agents: HashMap<String, Live>,
    /// The conversations the user deleted. A call still in flight must not bring a directory back.
    gone: HashSet<String>,
    /// The background agents that draw from a brief.
    board: illustrator::Board,
    /// The agents whose files somebody has ([`Files`]).
    busy: HashSet<String>,
    /// The conversations that a fork's copy reads from.
    copied: Vec<String>,
}

#[derive(Default)]
struct Live {
    /// It has a transcript: a conversation, not a terminal pane.
    transcript: bool,
    /// Drawn and not yet placed. What is left when the turn ends goes to the end of the turn.
    fresh: Vec<FigureId>,
    /// The figures held back in this turn, with their titles.
    held: Vec<(FigureId, String)>,
    /// The last attempt was held back, so the next one shows.
    passes: bool,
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
    /// `root` is the config root. `html` says that the interface has an HTML engine.
    pub fn new(
        root: PathBuf,
        engines: Registry,
        html: bool,
        settings: Arc<Settings>,
        everyone: Mailbox,
        voice: Voice,
    ) -> Self {
        let (work, jobs) = mpsc::channel::<Work>();
        std::thread::Builder::new()
            .name("kubiq-figures".to_string())
            .spawn(move || jobs.into_iter().for_each(|job| job()))
            .expect("the thread that writes figures");
        Self {
            inner: Arc::new(Inner {
                store: Store::new(root.join("sessions")),
                html,
                engines,
                settings,
                everyone,
                voice,
                state: Mutex::new(State::default()),
                free: Condvar::new(),
                briefs: AtomicUsize::new(0),
                work,
            }),
        }
    }

    /// Do disk work on the worker. This is the only way for the coordinator to do any.
    fn later(&self, work: impl FnOnce(&Figures) + Send + 'static) {
        let figures = self.clone();
        let job: Work = Box::new(move || work(&figures));
        if self.inner.work.send(job).is_err() {
            tracing::error!("the thread that writes figures is gone, so a change was lost");
        }
    }

    /// Wait until the worker did what it has, for `bound` at most. For the end of the host.
    pub fn flush(&self, bound: Duration) {
        let (done, wait) = mpsc::channel();
        self.later(move |_| {
            let _ = done.send(());
        });
        if wait.recv_timeout(bound).is_err() {
            tracing::warn!("the figures were not all written before the host stopped");
        }
    }

    /// Take the files of an agent. It waits for whoever has them, so the coordinator must not call
    /// it.
    fn files(&self, agent: &str) -> Files {
        let mut state = self.lock();
        while state.busy.contains(agent) {
            let free = &self.inner.free;
            state = free.wait(state).unwrap_or_else(|e| e.into_inner());
        }
        self.reserve(&mut state, agent)
    }

    fn reserve(&self, state: &mut State, agent: &str) -> Files {
        state.busy.insert(agent.to_string());
        Files {
            figures: self.clone(),
            agent: agent.to_string(),
        }
    }

    /// Write one figure. A conversation that was deleted meanwhile gets no directory back.
    fn save(&self, files: &Files, stored: &mut Stored) -> std::io::Result<()> {
        stored.figure.saves += 1;
        self.inner.store.save(&files.agent, stored)?;
        if self.lock().gone.contains(&files.agent) {
            self.inner.store.remove(&files.agent);
            return Err(std::io::Error::other("this conversation was deleted"));
        }
        Ok(())
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.inner.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The formats this build draws, in the order to prefer them. `html` is the last one.
    pub fn formats(&self) -> impl Iterator<Item = Format> + use<> {
        let html = self.inner.html.then_some(Format::Html);
        crate::mcp::FIGURE_FORMATS.iter().copied().chain(html)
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
        self.admits_in(&self.files(agent), replaces)
    }

    fn admits_in(&self, files: &Files, replaces: Option<&FigureId>) -> Result<(), String> {
        let agent = &files.agent;
        if self.lock().gone.contains(agent) {
            return Err("this conversation was deleted".to_string());
        }
        match replaces {
            Some(id) => match self.load(files, id) {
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

    /// File a drawn figure: a new one, or one more revision. Holds it back if it has findings,
    /// unless its id or the attempt before it was held back.
    ///
    /// An attempt that names no id and has the title of a held figure corrects that figure.
    pub fn accept(&self, agent: &str, attempt: Attempt) -> Result<Filed, String> {
        let files = self.files(agent);
        let replaces = attempt.replaces.or_else(|| {
            let state = self.lock();
            let mut held = state.agents.get(agent)?.held.iter();
            held.find(|(_, title)| Some(title) == attempt.title.as_ref())
                .map(|(id, _)| id.clone())
        });
        self.admits_in(&files, replaces.as_ref())?;
        let held = replaces.as_ref().and_then(|id| self.load(&files, id));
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

        let (transcript, passes) = {
            let mut state = self.lock();
            let live = state.agents.entry(agent.to_string()).or_default();
            stored.attempts += 1 + std::mem::take(&mut live.failed);
            stored.source_tokens +=
                estimated_tokens(&attempt.drawn.source) + std::mem::take(&mut live.failed_tokens);
            (live.transcript, std::mem::take(&mut live.passes))
        };

        let id = stored.figure.id.clone();
        let hold = transcript && !passes && !stored.held_back && !attempt.drawn.findings.is_empty();
        if hold {
            stored.held_back = true;
            stored.held = Some(attempt.drawn);
        } else {
            stored.show(attempt.drawn);
        }
        self.save(&files, &mut stored)
            .map_err(|error| format!("Kubiq could not write the figure: {error}"))?;
        tracing::info!(
            agent,
            figure = %id,
            held_back = hold,
            attempts = stored.attempts,
            source_tokens = stored.source_tokens,
            "a figure was drawn"
        );
        if let Some(live) = self.lock().agents.get_mut(agent) {
            live.held.retain(|(held, _)| *held != id);
            if hold {
                live.held.push((id.clone(), stored.figure.title.clone()));
                live.passes = true;
            } else if transcript && !live.fresh.contains(&id) {
                live.fresh.push(id.clone());
            }
        }
        if hold {
            return Ok(Filed::Held {
                id,
                earlier: stored.shown(),
            });
        }
        let revision = stored.version;
        if transcript {
            // The pump places it.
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

    /// The user deleted this conversation. `remove` takes its directory away: at once, or after a
    /// fork's copy has read it.
    pub fn forget(&self, agent: AgentId, remove: impl FnOnce() + Send + 'static) {
        let key = agent.to_string();
        let mut state = self.lock();
        state.agents.remove(&key);
        let copied = state.copied.contains(&key);
        state.gone.insert(key);
        drop(state);
        if copied {
            self.later(move |_| remove());
        } else {
            remove();
        }
    }

    /// Give a forked conversation its own copy of the figures its history names. The worker makes
    /// the copy. The files of the fork are taken here, so whoever reads or adds a figure of the
    /// fork waits until the copy is complete.
    ///
    /// Best effort: a figure that does not copy is a card the fork's history lacks, not a fork that
    /// fails.
    pub fn copy(&self, from: AgentId, to: AgentId) {
        let from = from.to_string();
        let files = {
            let mut state = self.lock();
            state.copied.push(from.clone());
            self.reserve(&mut state, &to.to_string())
        };
        self.later(move |figures| {
            for id in figures.inner.store.ids(&from) {
                if figures.lock().gone.contains(&files.agent) {
                    break;
                }
                let Some(mut stored) = figures.inner.store.load(&from, &id) else {
                    continue;
                };
                stored.owner = files.agent.clone();
                if let Err(error) = figures.save(&files, &mut stored) {
                    tracing::warn!(figure = %id, "a figure was not copied to the fork: {error}");
                }
            }
            let mut state = figures.lock();
            if let Some(at) = state.copied.iter().position(|it| *it == from) {
                state.copied.remove(at);
            }
        });
    }

    /// A figure that may reach a window, with the version it is at. `None` for an id this agent's
    /// store does not hold, and for a figure that is held back.
    fn shown(&self, agent: &str, id: &FigureId) -> Option<(FigureRecord, u64)> {
        let stored = self.load(&self.files(agent), id)?;
        stored.shown().then_some((stored.figure, stored.version))
    }

    /// The ids of an agent's figures, oldest first.
    fn ids(&self, agent: &str) -> Vec<FigureId> {
        let _files = self.files(agent);
        self.inner.store.ids(agent)
    }

    /// Show the drawings of `ids` that are still held back: nothing replaced them.
    fn release(&self, agent: &str, ids: &[FigureId]) {
        if ids.is_empty() {
            return;
        }
        let files = self.files(agent);
        for id in ids {
            let Some(mut stored) = self.load(&files, id) else {
                continue;
            };
            let Some(drawn) = stored.held.take() else {
                continue;
            };
            stored.show(drawn);
            if let Err(error) = self.save(&files, &mut stored) {
                tracing::warn!(figure = %id, "a held figure was not shown: {error}");
            }
        }
    }

    fn placed(&self, agent: &str, id: &FigureId) {
        if let Some(live) = self.lock().agents.get_mut(agent) {
            live.fresh.retain(|held| held != id);
        }
    }

    /// The figures of the turn that ends and that are not placed. The held ones show from now on.
    fn take_fresh(&self, agent: &str) -> Vec<FigureId> {
        let (mut fresh, held) = match self.lock().agents.get_mut(agent) {
            Some(live) => {
                live.passes = false;
                (
                    std::mem::take(&mut live.fresh),
                    std::mem::take(&mut live.held),
                )
            }
            None => return Vec::new(),
        };
        let held: Vec<FigureId> = held.into_iter().map(|(id, _)| id).collect();
        self.release(agent, &held);
        fresh.extend(held);
        fresh
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use crate::store::memory::MemorySettingsStore;
    use kubiq_proto::bus::{self, To};

    /// A service over a temporary root, and the bus its broadcasts go out on.
    pub(crate) fn figures() -> (Figures, tempfile::TempDir, bus::Hub, bus::HostEnd) {
        figures_with(false)
    }

    /// The same, with an HTML engine in the interface or without one.
    pub(crate) fn figures_with(html: bool) -> (Figures, tempfile::TempDir, bus::Hub, bus::HostEnd) {
        let root = tempfile::tempdir().unwrap();
        let (hub, host) = bus::hub();
        let figures = Figures::new(
            root.path().to_path_buf(),
            Registry::with_defaults(),
            html,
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

    /// The key of an agent that has a transcript.
    fn chat(figures: &Figures) -> String {
        let agent = AgentId::generate();
        let _feed = figures.feed(agent);
        agent.to_string()
    }

    #[test]
    fn a_figure_with_findings_is_held_back_once_and_the_second_attempt_shows() {
        let (figures, _root, _hub, _host) = figures();
        let agent = chat(&figures);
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

    /// An agent that ignores the findings loses nothing, and it is not held back without end.
    #[test]
    fn a_held_figure_that_nothing_replaced_shows_at_the_end_of_the_turn() {
        let (figures, _root, _hub, _host) = figures();
        let agent = chat(&figures);
        let titled = |title: &str| {
            let mut attempt = flawed(None);
            attempt.title = Some(title.to_string());
            attempt
        };
        let Filed::Held { id: first, .. } = figures.accept(&agent, titled("One")).unwrap() else {
            panic!("the first one is held back");
        };
        // Another figure, with no `replaces` and with findings too. It shows.
        let second = shown_id(figures.accept(&agent, titled("Two")).unwrap());
        assert_ne!(first, second);
        assert!(figures.shown(&agent, &first).is_none());

        assert_eq!(figures.take_fresh(&agent), [second, first.clone()]);
        let (record, version) = figures.shown(&agent, &first).unwrap();
        assert_eq!((record.revisions.len(), version), (1, 1));
        assert_eq!(record.revisions[0].findings.len(), 1);
        assert!(figures.take_fresh(&agent).is_empty(), "once");
    }

    /// The same title with no `replaces` is the correction, so there is one card and not two.
    #[test]
    fn a_correction_that_forgets_the_id_replaces_the_held_figure() {
        let (figures, _root, _hub, _host) = figures();
        let agent = chat(&figures);
        let Filed::Held { id, .. } = figures.accept(&agent, flawed(None)).unwrap() else {
            panic!("the first one is held back");
        };
        assert_eq!(shown_id(figures.accept(&agent, flawed(None)).unwrap()), id);
        assert_eq!(figures.shown(&agent, &id).unwrap().1, 1);
        assert_eq!(figures.take_fresh(&agent), [id]);
    }

    /// Kubiq does not see the turn of an agent in a pane end, so a held figure would be lost.
    #[test]
    fn a_figure_of_a_pane_is_never_held_back() {
        let (figures, _root, _hub, _host) = figures();
        let pane = AgentId::generate().to_string();
        let id = shown_id(figures.accept(&pane, flawed(None)).unwrap());
        assert!(figures.shown(&pane, &id).is_some());
    }

    #[test]
    fn a_held_revision_leaves_the_earlier_one_on_show() {
        let (figures, _root, _hub, _host) = figures();
        let agent = chat(&figures);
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

    /// The window orders two records of one figure by this number.
    #[test]
    fn each_save_makes_a_figure_newer() {
        let (figures, _root, _hub, _host) = figures();
        let agent = chat(&figures);
        let id = shown_id(figures.accept(&agent, attempt(None)).unwrap());
        let (first, _) = figures.shown(&agent, &id).unwrap();
        // A revision that is held back changes nothing that shows, and it is a save.
        figures.accept(&agent, flawed(Some(id.clone()))).unwrap();
        figures.take_fresh(&agent);
        let (second, _) = figures.shown(&agent, &id).unwrap();
        assert_eq!((first.saves, second.saves), (1, 3));
        assert!(first.is_older(&second) && !second.is_older(&second));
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
        figures.forget(agent, || {});
        assert!(figures.accept(&agent.to_string(), attempt(None)).is_err());
    }

    /// The fork draws at once, and the user deletes the source at once. The copy is complete all
    /// the same.
    #[test]
    fn the_copy_of_a_fork_is_complete_before_the_fork_draws_and_before_a_delete() {
        let (figures, root, _hub, _host) = figures();
        let (agent, fork) = (AgentId::generate(), AgentId::generate());
        for _ in 0..20 {
            figures.accept(&agent.to_string(), attempt(None)).unwrap();
        }
        let dir = root.path().join("sessions").join(agent.to_string());
        figures.copy(agent, fork);
        let source = dir.clone();
        figures.forget(agent, move || std::fs::remove_dir_all(source).unwrap());
        figures.accept(&fork.to_string(), attempt(None)).unwrap();
        assert_eq!(figures.ids(&fork.to_string()).len(), 21);
        figures.flush(Duration::from_secs(10));
        assert!(!dir.exists());
    }

    /// This thread has the files of the agent, so a call that waits for them never returns.
    #[test]
    fn what_the_coordinator_calls_never_waits_for_the_disk() {
        let (figures, _root, _hub, _host) = figures();
        let agent = AgentId::generate();
        let _feed = figures.feed(agent);
        let id = shown_id(figures.accept(&agent.to_string(), attempt(None)).unwrap());
        let files = figures.files(&agent.to_string());

        let fork = AgentId::generate();
        figures.copy(agent, fork);
        figures.retry(agent, ProjectId::generate(), &id);
        assert!(!figures.illustrating());
        assert!(figures.next_brief().is_none());
        figures.stop_overdue(std::time::Instant::now());
        figures.abandon("01JBTESTAGENTIDULID000000", "it did not start".to_string());
        figures.stop_for(agent, "closed");
        figures.stop_all(None);
        let _feed = figures.feed(fork);
        figures.forget(agent, || {});
        drop(files);
        figures.flush(Duration::from_secs(10));
        assert!(figures.shown(&fork.to_string(), &id).is_some());
    }
}
