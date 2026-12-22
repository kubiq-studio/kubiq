//! Where a figure goes in its conversation's transcript.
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

use std::collections::HashMap;

use kubiq_proto::conversation::{ConvUpdate, Subagent, ToolKind};
use kubiq_proto::figure::{FigureBlock, FigureId};

use super::Figures;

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

/// Whether a tool call can be the one that drew a figure its result names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Claim {
    /// Its title names the tool.
    Draws,
    /// Its title does not say. A delegate is one: a harness can hide what its subagent called.
    Maybe,
    /// It is another tool.
    Never,
}

/// The claim of a call, from its title and its kind.
fn claim(title: &str, kind: ToolKind) -> Claim {
    if title.contains(crate::mcp::catalogue::DRAW_FIGURE) {
        Claim::Draws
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

/// A figure on screen: at which version, and where.
struct Placed {
    /// `None` until it was sent once: a card that waits for a background agent is at version zero.
    version: Option<u64>,
    tool_call: Option<String>,
    subagent: Option<Subagent>,
}

/// One run's placements, held by its pump.
pub struct Placing {
    feed: FigureFeed,
    calls: HashMap<String, Call>,
    placed: HashMap<FigureId, Placed>,
}

impl Placing {
    pub fn new(feed: FigureFeed) -> Self {
        Self {
            feed,
            calls: HashMap::new(),
            placed: HashMap::new(),
        }
    }

    /// Read one update of the stream. `named` is every figure id its tool result names. Answers the
    /// figures to send right after it.
    pub fn after(&mut self, update: &ConvUpdate, named: Vec<FigureId>) -> Vec<ConvUpdate> {
        let call_id = match update {
            ConvUpdate::ToolCall(record) => {
                self.calls.insert(
                    record.id.clone(),
                    Call {
                        kind: record.kind,
                        claim: claim(&record.title, record.kind),
                        subagent: record.subagent.clone(),
                    },
                );
                &record.id
            }
            ConvUpdate::ToolCallUpdate(patch) => {
                if let Some(call) = self.calls.get_mut(&patch.id)
                    && call.claim != Claim::Draws
                    && (patch.title.is_some() || patch.kind.is_some())
                {
                    call.kind = patch.kind.unwrap_or(call.kind);
                    // A kind alone says nothing new about the title it already read.
                    call.claim = match (&patch.title, call.claim) {
                        (None, Claim::Never) => Claim::Never,
                        (title, _) => claim(title.as_deref().unwrap_or_default(), call.kind),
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

    /// The figures drawn in the turn that no result claimed, to send before its end.
    pub fn at_turn_end(&mut self) -> Vec<ConvUpdate> {
        let fresh = self.feed.figures.take_fresh(&self.feed.agent);
        fresh
            .into_iter()
            .filter_map(|id| self.place(id, None, None))
            .collect()
    }

    /// The stored figures that a replayed history did not name, to send at its end.
    pub fn at_history_end(&mut self) -> Vec<ConvUpdate> {
        let ids = self.feed.figures.ids(&self.feed.agent);
        // Held back in a turn that Kubiq did not see end.
        self.feed.figures.release(&self.feed.agent, &ids);
        ids.into_iter()
            .filter_map(|id| self.place(id, None, None))
            .collect()
    }

    /// Send a figure, unless this version of it was sent. The first place it went to holds.
    fn place(
        &mut self,
        id: FigureId,
        tool_call: Option<String>,
        subagent: Option<Subagent>,
    ) -> Option<ConvUpdate> {
        let (figure, version) = self.feed.figures.shown(&self.feed.agent, &id)?;
        self.feed.figures.placed(&self.feed.agent, &id);
        let placed = self.placed.entry(id).or_insert(Placed {
            version: None,
            tool_call,
            subagent,
        });
        if placed.version.is_some_and(|sent| sent >= version) {
            return None;
        }
        placed.version = Some(version);
        Some(ConvUpdate::Figure(Box::new(FigureBlock {
            figure,
            tool_call: placed.tool_call.clone(),
            subagent: placed.subagent.clone(),
        })))
    }
}
