//! Where a figure goes in its conversation's transcript. A canvas card (`crate::canvas`) takes its
//! place by the same rules, so what differs between the two is a [`Feed`].
//!
//! An MCP call names the agent and not the tool call, and a guess from the last block can be wrong.
//! So the answer of `draw_figure` carries the figure id, and the conversation's pump finds that id
//! in the tool result, which says the exact call and the exact subagent.
//!
//! - **The first claim wins.** A placed figure never moves, whatever quotes its id later. A new
//!   revision is sent again at the same place.
//! - **A call that cannot be `draw_figure` claims nothing.** A file read, a search or a command can
//!   print an id ([`Claim`]).
//! - **What no result claimed goes to the end of the turn.** That covers a harness that shows no
//!   result text, and a figure that was held back and that nothing replaced.
//! - **A replayed history takes the same path**, so a resumed conversation draws its figures again.
//!   One that the history does not name goes to the end of the history.

use std::collections::{HashMap, HashSet};
use std::hash::Hash;

use agent_manager::io::{AgentEvent, Content, ToolContent};
use kubiq_proto::conversation::{ConvUpdate, Subagent, ToolKind};
use kubiq_proto::figure::{FigureBlock, FigureId};
use serde_json::Value;

use super::Figures;

/// The cards of one conversation, as its pump asks for them.
pub trait Feed: Send + 'static {
    type Id: Clone + Eq + Hash + Send;
    /// The name in the title of the tool whose answer names a card.
    const TOOL: &'static str;
    /// Every id that a text names.
    fn find(text: &str) -> Vec<Self::Id>;
    /// The cards of the turn that ends, which nothing placed.
    fn take_fresh(&self) -> Vec<Self::Id>;
    /// Every stored card, oldest first.
    fn all(&self) -> Vec<Self::Id>;
    /// This card has its place now.
    fn placed(&self, id: &Self::Id);
    /// The card at a place, with its version. `None` for a card that must not show.
    fn card(
        &self,
        id: &Self::Id,
        tool_call: Option<String>,
        subagent: Option<Subagent>,
    ) -> Option<(ConvUpdate, u64)>;
}

/// One conversation's way into the store.
#[derive(Clone)]
pub struct FigureFeed {
    figures: Figures,
    agent: String,
}

impl FigureFeed {
    pub(super) fn new(figures: Figures, agent: String) -> Self {
        Self { figures, agent }
    }
}

impl Feed for FigureFeed {
    type Id = FigureId;
    const TOOL: &'static str = crate::mcp::catalogue::DRAW_FIGURE;

    fn find(text: &str) -> Vec<FigureId> {
        FigureId::find_all(text)
    }

    fn take_fresh(&self) -> Vec<FigureId> {
        self.figures.take_fresh(&self.agent)
    }

    fn all(&self) -> Vec<FigureId> {
        let ids = self.figures.ids(&self.agent);
        // Held back in a turn that Kubiq did not see end.
        self.figures.release(&self.agent, &ids);
        ids
    }

    fn placed(&self, id: &FigureId) {
        self.figures.placed(&self.agent, id);
    }

    fn card(
        &self,
        id: &FigureId,
        tool_call: Option<String>,
        subagent: Option<Subagent>,
    ) -> Option<(ConvUpdate, u64)> {
        let (figure, version) = self.figures.shown(&self.agent, id)?;
        let block = FigureBlock {
            figure,
            tool_call,
            subagent,
        };
        Some((ConvUpdate::Figure(Box::new(block)), version))
    }
}

/// Whether a tool call can be the one that made a card its result names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Claim {
    /// Its title names the tool.
    Makes,
    /// Its title does not say. A delegate is one: a harness can hide what its subagent called.
    Maybe,
    /// It is another tool.
    Never,
}

/// The claim of a call, from its title and its kind.
fn claim(tool: &str, title: &str, kind: ToolKind) -> Claim {
    if title.contains(tool) {
        Claim::Makes
    } else if !matches!(kind, ToolKind::Other | ToolKind::Delegate) || title.starts_with("mcp__") {
        Claim::Never
    } else {
        Claim::Maybe
    }
}

/// A call the stream announced. A patch carries neither the subagent nor, mostly, the title.
struct Call {
    kind: ToolKind,
    claim: Claim,
    subagent: Option<Subagent>,
}

/// A card on screen: at which version, and where.
struct Placed {
    version: u64,
    tool_call: Option<String>,
    subagent: Option<Subagent>,
}

/// What a pump asks of each kind of card.
pub trait Place: Send {
    /// Read one event of the harness. Answers the cards to send before it. `replaying` says that
    /// the event is history.
    fn before(&mut self, event: &AgentEvent, replaying: bool) -> Vec<ConvUpdate>;
    /// Read the update that this event became. Answers the cards to send right after it.
    fn after(&mut self, update: &ConvUpdate) -> Vec<ConvUpdate>;
    /// The cards of the turn that no result claimed, to send before its end.
    fn at_turn_end(&mut self) -> Vec<ConvUpdate>;
}

/// Every kind of card that one conversation has.
#[derive(Default)]
pub struct Cards(Vec<Box<dyn Place>>);

impl Cards {
    pub fn and(mut self, feed: impl Feed) -> Self {
        self.0.push(Box::new(Placing::new(feed)));
        self
    }
}

impl<F: Feed> From<F> for Cards {
    fn from(feed: F) -> Self {
        Self::default().and(feed)
    }
}

impl Place for Cards {
    fn before(&mut self, event: &AgentEvent, replaying: bool) -> Vec<ConvUpdate> {
        let each = self.0.iter_mut();
        each.flat_map(|it| it.before(event, replaying)).collect()
    }

    fn after(&mut self, update: &ConvUpdate) -> Vec<ConvUpdate> {
        self.0.iter_mut().flat_map(|it| it.after(update)).collect()
    }

    fn at_turn_end(&mut self) -> Vec<ConvUpdate> {
        self.0.iter_mut().flat_map(|it| it.at_turn_end()).collect()
    }
}

/// One run's placements of one kind of card.
struct Placing<F: Feed> {
    feed: F,
    calls: HashMap<String, Call>,
    placed: HashMap<F::Id, Placed>,
    /// The ids that the tool result of the event names, until its update is read.
    named: Vec<F::Id>,
}

/// The ids a tool result names: in the text it shows, and in the raw result, because a bridge can
/// leave the text out (Codex states an MCP result only there).
fn named<Id: Clone + Eq + Hash>(event: &AgentEvent, find: impl Fn(&str) -> Vec<Id>) -> Vec<Id> {
    let (content, raw) = match event {
        AgentEvent::ToolCall { call } => (Some(&call.content), &call.raw_output),
        AgentEvent::ToolCallUpdate { update } => (update.content.as_ref(), &update.raw_output),
        _ => return Vec::new(),
    };
    let mut found = Vec::new();
    for item in content.into_iter().flatten() {
        if let ToolContent::Content {
            content: Content::Text { text },
        } = item
        {
            found.extend(find(text));
        }
    }
    let mut values: Vec<&Value> = raw.iter().collect();
    while let Some(value) = values.pop() {
        match value {
            Value::String(text) => found.extend(find(text)),
            Value::Array(items) => values.extend(items),
            Value::Object(fields) => values.extend(
                // Codex's raw result is the whole call, and an argument is not a result.
                fields
                    .iter()
                    .filter(|(key, _)| key.as_str() != "arguments")
                    .map(|(_, value)| value),
            ),
            _ => {}
        }
    }
    let mut seen = HashSet::new();
    found.retain(|id| seen.insert(id.clone()));
    found
}

impl<F: Feed> Place for Placing<F> {
    fn before(&mut self, event: &AgentEvent, replaying: bool) -> Vec<ConvUpdate> {
        self.named.clear();
        match event {
            // What no tool result claimed belongs to the turn that is ending.
            AgentEvent::TurnEnded { .. } => self.at_turn_end(),
            // The history is over, so what it did not name goes here.
            AgentEvent::SessionStarted { .. } if replaying => self.place_all(self.feed.all()),
            _ => {
                self.named = named(event, F::find);
                Vec::new()
            }
        }
    }

    fn after(&mut self, update: &ConvUpdate) -> Vec<ConvUpdate> {
        let named = std::mem::take(&mut self.named);
        let call_id = match update {
            ConvUpdate::ToolCall(record) => {
                self.calls.insert(
                    record.id.clone(),
                    Call {
                        kind: record.kind,
                        claim: claim(F::TOOL, &record.title, record.kind),
                        subagent: record.subagent.clone(),
                    },
                );
                &record.id
            }
            ConvUpdate::ToolCallUpdate(patch) => {
                if let Some(call) = self.calls.get_mut(&patch.id)
                    && call.claim != Claim::Makes
                    && (patch.title.is_some() || patch.kind.is_some())
                {
                    call.kind = patch.kind.unwrap_or(call.kind);
                    // A kind alone says nothing new about the title it already read.
                    call.claim = match (&patch.title, call.claim) {
                        (None, Claim::Never) => Claim::Never,
                        (title, _) => {
                            claim(F::TOOL, title.as_deref().unwrap_or_default(), call.kind)
                        }
                    };
                }
                &patch.id
            }
            _ => return Vec::new(),
        };
        if named.is_empty() {
            return Vec::new();
        }
        let (claim, subagent) = self
            .calls
            .get(call_id)
            .map_or((Claim::Maybe, None), |call| {
                (call.claim, call.subagent.clone())
            });
        if claim == Claim::Never {
            return Vec::new();
        }
        named
            .into_iter()
            .filter_map(|id| self.place(id, Some(call_id.clone()), subagent.clone()))
            .collect()
    }

    fn at_turn_end(&mut self) -> Vec<ConvUpdate> {
        self.place_all(self.feed.take_fresh())
    }
}

impl<F: Feed> Placing<F> {
    fn new(feed: F) -> Self {
        Self {
            feed,
            calls: HashMap::new(),
            placed: HashMap::new(),
            named: Vec::new(),
        }
    }

    fn place_all(&mut self, ids: Vec<F::Id>) -> Vec<ConvUpdate> {
        ids.into_iter()
            .filter_map(|id| self.place(id, None, None))
            .collect()
    }

    /// Send a card, unless this version of it was sent. The first place it went to holds.
    fn place(
        &mut self,
        id: F::Id,
        tool_call: Option<String>,
        subagent: Option<Subagent>,
    ) -> Option<ConvUpdate> {
        let held = self.placed.get(&id);
        let (tool_call, subagent) = held.map_or((tool_call, subagent), |held| {
            (held.tool_call.clone(), held.subagent.clone())
        });
        let sent = held.map(|held| held.version);
        let (update, version) = self.feed.card(&id, tool_call.clone(), subagent.clone())?;
        self.feed.placed(&id);
        if sent.is_some_and(|sent| sent >= version) {
            return None;
        }
        self.placed.insert(
            id,
            Placed {
                version,
                tool_call,
                subagent,
            },
        );
        Some(update)
    }
}
