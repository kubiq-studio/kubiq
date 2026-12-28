//! What the host knows about a conversation right now, for `kubiq-agents` to answer.
//!
//! The window draws the transcript and derives an agent's state from it. The host keeps no
//! transcript, so without this it cannot say what an agent does. A [`Digest`] is the small part
//! that a reader needs: the turn, the open tool calls, the to-do list, the context, the spend and
//! the last entries. [`crate::conversation`] feeds it every update it sends to the window, so the
//! two agree.
//!
//! One digest lives as long as its conversation in this run of Kubiq, across an unload and a
//! resume. It is in memory only. A value that no harness reported is absent and never zero.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard};

use kubiq_proto::conversation::{
    ConvUpdate, PlanEntry, RateLimitRecord, StopReason, TokenSpend, ToolKind, ToolStatus,
};

use crate::coordinator::now_ms;

/// The most transcript entries a digest keeps.
pub const MAX_ENTRIES: usize = 60;
/// The most characters one message keeps.
pub const MAX_TEXT: usize = 8_000;
/// The most characters a tool title keeps.
const MAX_TITLE: usize = 300;

/// Who said a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Speaker {
    User,
    Agent,
}

/// One entry of the transcript's tail. No tool output and no reasoning.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Entry {
    Said {
        by: Speaker,
        message_id: Option<String>,
        /// Unix milliseconds. `None` where the source keeps no time.
        at: Option<i64>,
        text: String,
        /// The text was longer than [`MAX_TEXT`].
        cut: bool,
    },
    Tool {
        id: String,
        title: String,
        kind: ToolKind,
        status: ToolStatus,
    },
    Compacted,
}

/// A tool call with no result yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenTool {
    pub id: String,
    pub title: String,
    pub kind: ToolKind,
    pub since: i64,
    /// A spawned subagent made this call.
    pub by_subagent: bool,
}

/// See the module text.
#[derive(Clone, Debug, Default)]
pub struct Digest {
    /// When the harness that runs now, or the last one that ran, said it was up.
    pub started_at: Option<i64>,
    pub model: Option<String>,
    pub mode: Option<String>,
    /// The tools that the harness reported.
    pub tools: Vec<String>,
    /// When the turn in flight started. `None` between turns.
    pub turn_since: Option<i64>,
    /// The turn in flight was prompted, so a harness that starts inside it does not end it.
    prompted: bool,
    pub last_event: Option<i64>,
    pub open: Vec<OpenTool>,
    pub plan: Vec<PlanEntry>,
    /// Tokens in the context, and the size of the window.
    pub context: Option<(u64, u64)>,
    /// Every token spent, subagents included.
    pub spend: Option<TokenSpend>,
    pub cost_usd: Option<f64>,
    pub rate: Option<RateLimitRecord>,
    pub compactions: u32,
    pub last_stop: Option<StopReason>,
    /// Why the last turn or the last start failed. A turn that ends well clears it.
    pub last_error: Option<String>,
    pub entries: VecDeque<Entry>,
}

/// One digest, shared by the pump that writes it and the threads that read it.
#[derive(Clone, Debug, Default)]
pub struct Shared(Arc<Mutex<Digest>>);

impl Shared {
    pub fn lock(&self) -> MutexGuard<'_, Digest> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn snapshot(&self) -> Digest {
        self.lock().clone()
    }
}

fn runs(status: ToolStatus) -> bool {
    matches!(status, ToolStatus::Pending | ToolStatus::InProgress)
}

/// `text` cut at `max` characters, and whether it was cut.
fn cut(text: &str, max: usize) -> (String, bool) {
    match text.char_indices().nth(max) {
        Some((at, _)) => (text[..at].to_string(), true),
        None => (text.to_string(), false),
    }
}

impl Digest {
    /// A prompt goes to the harness. Answers whether it starts a turn: a prompt that steers one
    /// does not restart its clock.
    pub fn prompted(&mut self) -> bool {
        let starts = self.turn_since.is_none();
        self.prompted = true;
        self.turn_since.get_or_insert_with(now_ms);
        // A harness that dies inside the turn must not leave the end of the one before it.
        if starts {
            self.last_stop = None;
        }
        starts
    }

    /// The harness is gone, or never started. `error` is why, when it is a failure.
    pub fn stopped(&mut self, error: Option<String>) {
        self.turn_since = None;
        self.prompted = false;
        self.open.clear();
        if let Some(error) = error {
            self.last_stop = Some(StopReason::Failed);
            self.last_error = Some(error);
        }
    }

    /// Take one update that goes to the window.
    pub fn see(&mut self, update: &ConvUpdate) {
        let now = now_ms();
        match update {
            // A gauge of the account, which a harness can push while the agent does nothing.
            ConvUpdate::RateLimit(rate) => {
                self.rate = Some(rate.clone());
                return;
            }
            // The coordinator says these for a harness that does not run.
            ConvUpdate::ConfigOptions(_) | ConvUpdate::Figure(_) | ConvUpdate::Canvas(_) => return,
            ConvUpdate::Started {
                model, mode, tools, ..
            } => {
                self.started_at = Some(now);
                self.model = model.clone().or(self.model.take());
                self.mode = mode.clone().or(self.mode.take());
                if !tools.is_empty() {
                    self.tools = tools.clone();
                }
                // What came before is history: none of its calls still runs.
                self.open.clear();
                if !self.prompted {
                    self.turn_since = None;
                }
            }
            ConvUpdate::UserChunk {
                content,
                message_id,
                at,
            } => {
                if let Some(text) = content.text() {
                    self.said(Speaker::User, message_id, *at, text);
                }
            }
            ConvUpdate::AgentChunk {
                content,
                message_id,
                subagent,
                at,
            } => {
                if subagent.is_none() {
                    self.turn_since.get_or_insert(now);
                    if let Some(text) = content.text() {
                        self.said(Speaker::Agent, message_id, *at, text);
                    }
                }
            }
            ConvUpdate::ThoughtChunk { subagent, .. } => {
                if subagent.is_none() {
                    self.turn_since.get_or_insert(now);
                }
            }
            ConvUpdate::ToolCall(call) => {
                let by_subagent = call.subagent.is_some();
                let title = cut(&call.title, MAX_TITLE).0;
                self.open.retain(|open| open.id != call.id);
                if runs(call.status) {
                    self.open.push(OpenTool {
                        id: call.id.clone(),
                        title: title.clone(),
                        kind: call.kind,
                        since: now,
                        by_subagent,
                    });
                }
                if !by_subagent {
                    self.turn_since.get_or_insert(now);
                    let entry = Entry::Tool {
                        id: call.id.clone(),
                        title,
                        kind: call.kind,
                        status: call.status,
                    };
                    match self.entry_of(&call.id) {
                        Some(held) => *held = entry,
                        None => self.push(entry),
                    }
                }
            }
            ConvUpdate::ToolCallUpdate(patch) => {
                let new_title = patch.title.as_deref().map(|it| cut(it, MAX_TITLE).0);
                if let Some(open) = self.open.iter_mut().find(|open| open.id == patch.id) {
                    if let Some(title) = &new_title {
                        open.title = title.clone();
                    }
                    open.kind = patch.kind.unwrap_or(open.kind);
                }
                if patch.status.is_some_and(|status| !runs(status)) {
                    self.open.retain(|open| open.id != patch.id);
                }
                if let Some(Entry::Tool {
                    title,
                    kind,
                    status,
                    ..
                }) = self.entry_of(&patch.id)
                {
                    if let Some(new) = new_title {
                        *title = new;
                    }
                    *kind = patch.kind.unwrap_or(*kind);
                    *status = patch.status.unwrap_or(*status);
                }
            }
            ConvUpdate::Plan(plan) => self.plan = plan.clone(),
            ConvUpdate::ModeChanged { mode_id } => self.mode = Some(mode_id.clone()),
            ConvUpdate::Title(_) | ConvUpdate::PermissionRequest { .. } => {}
            ConvUpdate::Compacted => {
                self.compactions += 1;
                self.push(Entry::Compacted);
            }
            ConvUpdate::Usage(usage) => {
                // A subagent has a context window of its own.
                if usage.subagent.is_none() && usage.subagent_id.is_none() {
                    if usage.size > 0 || usage.used > 0 {
                        self.context = Some((usage.used, usage.size));
                    }
                    self.model = usage.model.clone().or(self.model.take());
                }
                if let Some(cost) = usage.cost_usd {
                    *self.cost_usd.get_or_insert(0.0) += cost;
                }
                if let Some(spend) = &usage.spend {
                    let total = self.spend.get_or_insert_default();
                    total.input = total.input.saturating_add(spend.input);
                    total.output = total.output.saturating_add(spend.output);
                    total.thinking = total.thinking.saturating_add(spend.thinking);
                    total.cache_read = total.cache_read.saturating_add(spend.cache_read);
                    total.cache_creation =
                        total.cache_creation.saturating_add(spend.cache_creation);
                }
            }
            ConvUpdate::TurnEnded { stop_reason, error } => {
                self.turn_since = None;
                self.prompted = false;
                // Only a subagent outlives the turn that started it, and a cancel stops those too.
                let cancelled = *stop_reason == StopReason::Cancelled;
                self.open.retain(|open| {
                    !cancelled && (open.by_subagent || open.kind == ToolKind::Delegate)
                });
                self.last_stop = Some(*stop_reason);
                self.last_error = error.clone();
            }
        }
        self.last_event = Some(now);
    }

    /// Whether a subagent that this agent started still runs.
    pub fn awaits_subagent(&self) -> bool {
        self.open
            .iter()
            .any(|open| open.kind == ToolKind::Delegate && !open.by_subagent)
    }

    /// The agent's last message, with no user message after it.
    pub fn last_reply(&self) -> Option<&str> {
        self.entries.iter().rev().find_map(|entry| match entry {
            Entry::Said { by, text, .. } => Some((*by == Speaker::Agent).then_some(text.as_str())),
            _ => None,
        })?
    }

    fn entry_of(&mut self, tool: &str) -> Option<&mut Entry> {
        self.entries
            .iter_mut()
            .rev()
            .find(|entry| matches!(entry, Entry::Tool { id, .. } if id == tool))
    }

    fn said(&mut self, by: Speaker, message_id: &Option<String>, at: Option<i64>, text: &str) {
        if let Some(Entry::Said {
            by: held_by,
            message_id: held_id,
            text: held,
            cut: was_cut,
            ..
        }) = self.entries.back_mut()
            && *held_by == by
            && held_id == message_id
        {
            let room = MAX_TEXT.saturating_sub(held.chars().count());
            let (more, over) = cut(text, room);
            held.push_str(&more);
            *was_cut |= over;
            return;
        }
        let (text, cut) = cut(text, MAX_TEXT);
        self.push(Entry::Said {
            by,
            message_id: message_id.clone(),
            at,
            text,
            cut,
        });
    }

    fn push(&mut self, entry: Entry) {
        if self.entries.len() == MAX_ENTRIES {
            self.entries.pop_front();
        }
        self.entries.push_back(entry);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kubiq_proto::conversation::{ConvContent, ToolCallPatch, ToolCallRecord, UsageRecord};

    fn says(id: &str, text: &str) -> ConvUpdate {
        ConvUpdate::AgentChunk {
            content: ConvContent::Text(text.to_string()),
            message_id: Some(id.to_string()),
            subagent: None,
            at: None,
        }
    }

    fn call(id: &str, kind: ToolKind) -> ConvUpdate {
        ConvUpdate::ToolCall(ToolCallRecord {
            id: id.to_string(),
            title: format!("run {id}"),
            kind,
            status: ToolStatus::InProgress,
            content: Vec::new(),
            locations: Vec::new(),
            subagent: None,
        })
    }

    fn ended(stop_reason: StopReason, error: Option<&str>) -> ConvUpdate {
        ConvUpdate::TurnEnded {
            stop_reason,
            error: error.map(str::to_string),
        }
    }

    #[test]
    fn chunks_of_one_message_are_one_entry_and_a_long_one_is_cut() {
        let mut digest = Digest::default();
        digest.see(&says("a", "one "));
        digest.see(&says("a", "two"));
        digest.see(&says("b", &"é".repeat(MAX_TEXT)));
        digest.see(&says("b", "more"));
        assert_eq!(digest.entries.len(), 2);
        assert!(
            matches!(&digest.entries[0], Entry::Said { text, cut: false, .. } if text == "one two")
        );
        assert!(matches!(&digest.entries[1],
            Entry::Said { text, cut: true, .. } if text.chars().count() == MAX_TEXT));
    }

    #[test]
    fn a_turn_opens_its_tools_and_its_end_closes_all_but_a_subagent() {
        let mut digest = Digest::default();
        digest.prompted();
        assert!(digest.turn_since.is_some());
        digest.see(&call("read", ToolKind::Read));
        digest.see(&call("bash", ToolKind::Execute));
        digest.see(&call("task", ToolKind::Delegate));
        digest.see(&ConvUpdate::ToolCallUpdate(ToolCallPatch {
            id: "read".to_string(),
            status: Some(ToolStatus::Completed),
            ..Default::default()
        }));
        assert_eq!(digest.open.len(), 2);
        digest.see(&ended(StopReason::EndTurn, None));
        assert!(digest.turn_since.is_none());
        assert_eq!(digest.open.len(), 1, "the subagent still runs");
        assert!(digest.awaits_subagent());
        assert!(matches!(
            &digest.entries[0],
            Entry::Tool {
                status: ToolStatus::Completed,
                ..
            }
        ));
        digest.see(&ended(StopReason::Cancelled, None));
        assert!(digest.open.is_empty());
    }

    #[test]
    fn a_harness_that_starts_ends_replayed_history_but_not_the_prompt_in_flight() {
        let mut digest = Digest::default();
        let started = ConvUpdate::Started {
            session_id: None,
            model: Some("m".to_string()),
            mode: None,
            tools: Vec::new(),
            agents: Vec::new(),
            steers: false,
        };
        digest.see(&call("old", ToolKind::Read));
        digest.see(&started);
        assert!(digest.turn_since.is_none() && digest.open.is_empty());
        digest.prompted();
        digest.see(&started);
        assert!(digest.turn_since.is_some());
    }

    #[test]
    fn an_error_holds_until_a_turn_ends_well() {
        let mut digest = Digest::default();
        digest.stopped(Some("no login".to_string()));
        assert_eq!(digest.last_error.as_deref(), Some("no login"));
        digest.see(&ended(StopReason::EndTurn, None));
        assert_eq!(digest.last_error, None);
    }

    #[test]
    fn spend_adds_up_and_the_context_is_the_conversations_own() {
        let report = |used, subagent: Option<&str>| {
            ConvUpdate::Usage(UsageRecord {
                used,
                size: 100,
                cost_usd: Some(0.5),
                model: None,
                spend: Some(TokenSpend {
                    input: 10,
                    ..Default::default()
                }),
                subagent: subagent.map(str::to_string),
                subagent_id: None,
            })
        };
        let mut digest = Digest::default();
        assert!(digest.spend.is_none(), "nothing reported is not zero");
        digest.see(&report(40, None));
        digest.see(&report(90, Some("explorer")));
        assert_eq!(digest.context, Some((40, 100)));
        assert_eq!(digest.spend.unwrap().input, 20);
        assert_eq!(digest.cost_usd, Some(1.0));
    }

    #[test]
    fn the_ring_keeps_the_last_entries() {
        let mut digest = Digest::default();
        for at in 0..MAX_ENTRIES + 5 {
            digest.see(&says(&at.to_string(), &at.to_string()));
        }
        assert_eq!(digest.entries.len(), MAX_ENTRIES);
        assert!(matches!(&digest.entries[0], Entry::Said { text, .. } if text == "5"));
    }
}
