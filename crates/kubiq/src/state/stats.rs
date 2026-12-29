//! What the Control screen is looking at: which of its two tabs is up, how the agent list is
//! filtered, the token range, the activity feed, and the last reading the host answered with.
//!
//! **Nothing here belongs to a project.** Control is the window's dashboard across every project
//! it holds open, so this sits on the window beside the sink's state rather than inside an open
//! project. A window with an empty catalogue can open Control and it still has something true to
//! say.
//!
//! The reading is an [`Option`] and the distinction matters. `None` is "nothing has been asked
//! yet, or nothing has come back", which is not a host using no memory and running no agents. The
//! screen draws the two differently, because a zero that means "we have not asked" is a lie.

use std::collections::{HashMap, HashSet, VecDeque};

use kubiq_proto::conversation::StopReason;
use kubiq_proto::ids::ProjectId;
use kubiq_proto::stats::HostStats;
use kubiq_proto::work::AgentId;

use crate::state::conversation::{ConvBlock, Conversation, Run};
use crate::state::status::{Doing, Lifecycle, Status};
use crate::state::tool_names::plain_title;

/// One page of the Control screen.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum StatsTab {
    /// What runs now and what needs the user: tiles, the live agents, projects, activity.
    #[default]
    Overview,
    /// What the agents have spent, day by day, by project and by model.
    Tokens,
}

impl StatsTab {
    /// The two, in the order the strip draws them.
    pub fn all() -> &'static [StatsTab] {
        &[StatsTab::Overview, StatsTab::Tokens]
    }

    /// What the strip's tab says.
    pub fn label(self) -> &'static str {
        TAB_COPY[self as usize].0
    }

    /// The one line beside the strip: what this page is reporting.
    pub fn note(self) -> &'static str {
        TAB_COPY[self as usize].1
    }
}

/// The tab and the line beside it, one row per [`StatsTab`], in variant order.
const TAB_COPY: [(&str, &str); 2] = [
    ("Overview", "What runs now, and what needs you."),
    ("Token usage", "What the agents have spent, by day."),
];

/// The segmented filter over the running agents list.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum AgentFilter {
    #[default]
    All,
    /// Agents that wait for a permission answer, and agents that failed.
    NeedsYou,
    /// Agents in a turn, agents that wait for their subagents, and agents that are starting.
    Working,
    Idle,
}

impl AgentFilter {
    pub fn all() -> &'static [AgentFilter] {
        &[
            AgentFilter::All,
            AgentFilter::NeedsYou,
            AgentFilter::Working,
            AgentFilter::Idle,
        ]
    }

    pub fn label(self) -> &'static str {
        match self {
            AgentFilter::All => "All",
            AgentFilter::NeedsYou => "Needs you",
            AgentFilter::Working => "Working",
            AgentFilter::Idle => "Idle",
        }
    }
}

/// The span the Token usage tab sums over. The delta compares it with the span of the same length
/// before it.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum TokenRange {
    Week,
    #[default]
    Fortnight,
    Month,
}

impl TokenRange {
    pub fn all() -> &'static [TokenRange] {
        &[TokenRange::Week, TokenRange::Fortnight, TokenRange::Month]
    }

    pub fn days(self) -> usize {
        match self {
            TokenRange::Week => 7,
            TokenRange::Fortnight => 14,
            TokenRange::Month => 30,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            TokenRange::Week => "7d",
            TokenRange::Fortnight => "14d",
            TokenRange::Month => "30d",
        }
    }
}

/// What an activity entry reports. The kind picks the icon and the tone.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FeedKind {
    Started,
    Ready,
    Permission,
    Finished,
    Failed,
    Stopped,
    Allowed,
    Denied,
    Retry,
    MissionCreated,
}

/// One entry of the activity feed. `text` is a finished sentence; a span between backticks is
/// drawn as code.
#[derive(Clone, Debug)]
pub struct FeedItem {
    /// Unix milliseconds.
    pub at: i64,
    pub kind: FeedKind,
    pub text: String,
    pub project: Option<ProjectId>,
    pub agent: Option<AgentId>,
}

/// How many feed entries the window keeps. The screen draws the newest [`FEED_SHOWN`].
pub const FEED_KEPT: usize = 20;
/// How many feed entries the screen draws.
pub const FEED_SHOWN: usize = 7;
/// How many samples of the working count the sparkline keeps.
pub const SAMPLES_KEPT: usize = 20;

/// What the Control screen holds between frames.
#[derive(Default)]
pub struct StatsState {
    pub tab: StatsTab,
    /// The last reading the host answered with. `None` until the first answer arrives — see the
    /// module note: it is not a reading of zero.
    pub host: Option<HostStats>,
    /// Whether a refresh loop is already running for this window. One flag, because opening the
    /// screen twice must not leave two timers asking.
    pub polling: bool,
    pub filter: AgentFilter,
    /// The search text over the agent list, mirrored from its input.
    pub query: String,
    pub range: TokenRange,
    /// Newest first, at most [`FEED_KEPT`].
    pub feed: VecDeque<FeedItem>,
    /// The working count at each poll, oldest first, at most [`SAMPLES_KEPT`].
    pub working: VecDeque<usize>,
    /// The agents whose subagent rows are open. Closed is the resting state.
    pub expanded: HashSet<AgentId>,
    /// The agent the Stop confirm asks about, while it is up.
    pub confirm_stop: Option<(ProjectId, AgentId)>,
    /// The Token usage sums for the current reading and range. Kept here so a frame does not
    /// sum the history again. See [`StatsState::refresh_usage`].
    pub usage: Option<crate::state::token_usage::Usage>,
    /// When a login's plan was last asked for again, in unix seconds, by `(harness, account)`. See
    /// [`StatsState::quota_due`].
    pub quota_asked_at: HashMap<(String, String), i64>,
    pub kubiq: KubiqPage,
}

/// What the Kubiq agent waits for. The agent itself is a conversation of the system project.
#[derive(Clone, Debug, Default)]
pub struct KubiqPage {
    /// The window asked the host for the project, or for a start, and has no answer.
    pub waiting: bool,
    /// The user asked for the agent before the window held its project. The preferences of that
    /// project say whether the agent comes back or starts new.
    pub wake: bool,
    /// Show the agent when it arrives, in the mode on screen.
    pub reveal: bool,
    /// What the user typed for the agent before it ran. It becomes the draft of the agent.
    pub draft: Option<String>,
    /// Why there is no project or no agent.
    pub error: Option<String>,
}

/// How old a plan reading or its error gets before the Dashboard asks the provider again, in
/// seconds. The endpoints are rate-limited, and the shortest window a provider states is hours.
const QUOTA_STALE: i64 = 10 * 60;

impl StatsState {
    /// Whether to ask the provider again about a login that holds a reading made at `read_at`, or
    /// only an error when that is `None`. Notes the time of the ask when it answers yes. An error
    /// carries no time, so it is as old as the first look at it.
    pub fn quota_due(&mut self, login: &(String, String), read_at: Option<i64>, now: i64) -> bool {
        let old = |at: i64| now - at >= QUOTA_STALE;
        let asked_at = self.quota_asked_at.get(login).copied();
        let due = match (read_at, asked_at) {
            (Some(read_at), asked_at) => old(read_at) && asked_at.is_none_or(old),
            (None, Some(asked_at)) => old(asked_at),
            (None, None) => false,
        };
        if due || asked_at.is_none() && read_at.is_none() {
            self.quota_asked_at.insert(login.clone(), now);
        }
        due
    }

    /// Sum the host's usage history again for the current range. Call it when a new reading
    /// arrives or the range changes. A reading every two seconds also moves the local day.
    pub fn refresh_usage(&mut self) {
        let days = self.range.days();
        self.usage = self
            .host
            .as_ref()
            .map(|host| crate::state::token_usage::aggregate(&host.history, days));
    }

    /// Add an entry to the top of the activity feed, and drop the oldest past [`FEED_KEPT`].
    pub fn log(
        &mut self,
        at: i64,
        kind: FeedKind,
        text: impl Into<String>,
        project: Option<ProjectId>,
        agent: Option<AgentId>,
    ) {
        self.feed.push_front(FeedItem {
            at,
            kind,
            text: text.into(),
            project,
            agent,
        });
        self.feed.truncate(FEED_KEPT);
    }

    /// Record one sample of the working count for the sparkline.
    pub fn sample(&mut self, working: usize) {
        self.working.push_back(working);
        while self.working.len() > SAMPLES_KEPT {
            self.working.pop_front();
        }
    }
}

/// The clock the screen dates things by: Unix milliseconds, read on the interface's own machine.
pub fn now_ms() -> i64 {
    web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as i64)
        .unwrap_or(0)
}

/// What one running agent is doing, as the Control screen reads it. The variant order is the
/// order rows take inside a project group: what needs the user first, what rests last.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum AgentState {
    /// It waits for a permission answer.
    Waiting,
    /// It asked something, and the answer is in its chat: a question or an approval.
    Asking,
    /// Its last turn or its start failed.
    Error,
    /// Its harness has not reported `Started` yet.
    Starting,
    /// It is in a turn.
    Running,
    /// Its own turn is over, and subagents it spawned still run. Their results start it again, so
    /// it counts as working.
    Delegating,
    /// It waits for a prompt.
    Idle,
}

impl AgentState {
    /// Read a conversation. `None` is a conversation with no harness behind it: it ended cleanly,
    /// it was stopped, or it was unloaded. Control does not list those.
    pub fn of(conversation: &Conversation) -> Option<AgentState> {
        let failed = conversation.stop_reason == Some(StopReason::Failed);
        if conversation.run == Run::Ended {
            return failed.then_some(AgentState::Error);
        }
        if !conversation.pending.is_empty() {
            return Some(AgentState::Waiting);
        }
        if conversation.needs_you() {
            return Some(AgentState::Asking);
        }
        if conversation.run == Run::Working {
            return Some(AgentState::Running);
        }
        // An unloaded conversation has started before and has no harness now. An unload clears
        // neither `error` nor `stop_reason`, so this check comes before the error check.
        if !conversation.launched && conversation.started_at.is_some() {
            return None;
        }
        if conversation.error.is_some() || failed {
            return Some(AgentState::Error);
        }
        if !conversation.launched {
            // The host launches a new agent at its first prompt. Until that prompt goes, the agent
            // is ready and waits for it.
            return Some(match first_prompt_sent(conversation) {
                true => AgentState::Starting,
                false => AgentState::Idle,
            });
        }
        Some(match conversation.working_subagent_ids().is_empty() {
            true => AgentState::Idle,
            false => AgentState::Delegating,
        })
    }

    /// The pair the hexagon draws: the shared vocabulary every other agent surface uses. A
    /// delegating agent has the outline of a working one and no core, because its own turn is
    /// over.
    pub fn status(self) -> Status {
        match self {
            AgentState::Waiting | AgentState::Asking => {
                Status::new(Lifecycle::Waiting, Doing::NeedsYou)
            }
            AgentState::Error => Status::new(Lifecycle::Ended, Doing::Failed),
            AgentState::Starting => Status::new(Lifecycle::Starting, Doing::Unknown),
            // The three ways of working have one colour, so any of them is the mark.
            AgentState::Running => Status::new(Lifecycle::Working, Doing::Thinking),
            AgentState::Delegating => Status::new(Lifecycle::Working, Doing::Unknown),
            AgentState::Idle => Status::new(Lifecycle::Idle, Doing::Unknown),
        }
    }

    /// The text beside the state mark. Always drawn, so colour is never the only cue.
    pub fn label(self) -> &'static str {
        match self {
            AgentState::Waiting | AgentState::Asking => "Needs you",
            AgentState::Error => "Failed",
            AgentState::Starting => "Starting\u{2026}",
            AgentState::Running => "Working",
            AgentState::Delegating => "Delegating",
            AgentState::Idle => "Idle",
        }
    }

    /// Whether the agent counts as working: in a turn, starting one, or waiting for its subagents.
    pub fn working(self) -> bool {
        matches!(
            self,
            AgentState::Running | AgentState::Delegating | AgentState::Starting
        )
    }

    /// Whether the agent needs the user: a permission to answer, or a failure to look at.
    pub fn needs(self) -> bool {
        matches!(
            self,
            AgentState::Waiting | AgentState::Asking | AgentState::Error
        )
    }

    /// Whether the filter shows an agent in this state.
    pub fn passes(self, filter: AgentFilter) -> bool {
        match filter {
            AgentFilter::All => true,
            AgentFilter::NeedsYou => self.needs(),
            AgentFilter::Working => self.working(),
            AgentFilter::Idle => self == AgentState::Idle,
        }
    }
}

/// The task line of a new agent that waits for its first prompt.
pub const READY_TASK: &str = "Ready \u{2014} waiting for a first message";

/// Whether a not-launched conversation has a first prompt on its way: sent and not echoed yet,
/// or queued.
fn first_prompt_sent(conversation: &Conversation) -> bool {
    conversation.prompt_owed() || !conversation.queued.is_empty()
}

/// What Retry does for a failed agent.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum RetryPlan {
    /// The last turn failed: send its prompt again.
    Resend(String),
    /// The harness is gone: start it again.
    Resume,
    /// The error came from an act that was not a turn (a config change, a cancel, a permission
    /// answer). Nothing is to run again, so only the error is cleared.
    ClearError,
}

impl RetryPlan {
    pub fn of(conversation: &Conversation) -> RetryPlan {
        let alive = conversation.launched && conversation.run != Run::Ended;
        if !alive {
            return RetryPlan::Resume;
        }
        match failed_prompt(conversation) {
            Some(prompt) => RetryPlan::Resend(prompt),
            None => RetryPlan::ClearError,
        }
    }
}

/// The prompt of a turn that failed: the last user block, when nothing the agent said or did
/// comes after it.
fn failed_prompt(conversation: &Conversation) -> Option<String> {
    let last = conversation
        .blocks
        .iter()
        .rposition(|block| !(block.is_product() || matches!(block, ConvBlock::Compacted)))?;
    match &conversation.blocks[last] {
        ConvBlock::User { text, .. } if !text.trim().is_empty() => Some(text.clone()),
        _ => None,
    }
}

/// What Stop does for one agent.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StopPlan {
    /// The agent is not listed any more. Nothing to do.
    Gone,
    /// A harness runs, or is launching for its first prompt: kill it and keep the conversation.
    Abort,
    /// A new agent that never launched and holds nothing: the host holds it only as a launch
    /// recipe, and `EndConversation` is the one message that removes one.
    End,
    /// The harness ended already. Only the window still lists it, so the window lets it go.
    Dismiss,
    /// No harness and no safe way to remove it: a kept or revived conversation not launched yet.
    Keep,
}

impl StopPlan {
    /// `kept` is whether the agent's work record is persistent or restorable: `EndConversation`
    /// deletes the run directory, so it never goes to a conversation that can come back.
    pub fn of(conversation: &Conversation, kept: bool) -> StopPlan {
        if AgentState::of(conversation).is_none() {
            return StopPlan::Gone;
        }
        if conversation.run == Run::Ended {
            return StopPlan::Dismiss;
        }
        if conversation.launched
            || (conversation.error.is_none() && first_prompt_sent(conversation))
        {
            return StopPlan::Abort;
        }
        match !kept && conversation.blocks.is_empty() {
            true => StopPlan::End,
            false => StopPlan::Keep,
        }
    }
}

/// What the agent is doing now: the title of the last tool call in its transcript.
pub fn current_task(conversation: &Conversation) -> Option<String> {
    conversation
        .blocks
        .iter()
        .rev()
        .find_map(|block| match block {
            ConvBlock::Tool { call, .. } if !call.title.trim().is_empty() => {
                Some(plain_title(call.kind, &call.title))
            }
            _ => None,
        })
}

/// Whether the search text matches an agent's name or task. Case is ignored. Empty matches all.
pub fn matches_query(query: &str, name: &str, task: Option<&str>) -> bool {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return true;
    }
    name.to_lowercase().contains(&query)
        || task.is_some_and(|task| task.to_lowercase().contains(&query))
}

/// How long ago something happened, for the activity feed: `now`, `9m`, `1h 5m`.
pub fn relative_time(now: i64, at: i64) -> String {
    let minutes = (now - at).max(0) / 60_000;
    match minutes {
        0 => "now".to_string(),
        1..=59 => format!("{minutes}m"),
        _ => format!("{}h {}m", minutes / 60, minutes % 60),
    }
}

/// How long an agent has run, from a span in milliseconds: `45s`, `18m`, `2h 5m`.
pub fn elapsed(span_ms: i64) -> String {
    let seconds = span_ms.max(0) / 1000;
    match seconds {
        0..=59 => format!("{seconds}s"),
        60..=3599 => format!("{}m", seconds / 60),
        _ => format!("{}h {}m", seconds / 3600, (seconds % 3600) / 60),
    }
}

/// A token count in the short form: `950`, `58.1k`, `1.2M`.
pub fn short_tokens(tokens: u64) -> String {
    match tokens {
        0..=999 => tokens.to_string(),
        // Below 999.95k, so the one-decimal rounding never prints "1000.0k".
        1_000..=999_949 => format!("{:.1}k", tokens as f64 / 1_000.0),
        _ => format!("{:.1}M", tokens as f64 / 1_000_000.0),
    }
}

/// What the newest permission request is about: its tool's title, from the request itself or from
/// the call already in the transcript.
pub fn pending_title(conversation: &Conversation) -> Option<String> {
    let pending = conversation.pending.last()?;
    let block = conversation.tool_block_index(&pending.tool_call.id);
    let call = match block.and_then(|index| conversation.blocks.get(index)) {
        Some(ConvBlock::Tool { call, .. }) => Some(call),
        _ => None,
    };
    let kind = pending.tool_call.kind.or(call.map(|call| call.kind));
    let kind = kind.unwrap_or_default();
    pending
        .tool_call
        .title
        .clone()
        .or_else(|| call.map(|call| call.title.clone()))
        .filter(|title| !title.trim().is_empty())
        .map(|title| plain_title(kind, &title))
}

#[cfg(test)]
mod quota_tests {
    use super::*;

    #[test]
    fn an_old_reading_or_error_is_asked_for_again() {
        let mut stats = StatsState::default();
        let login = ("codex".to_string(), String::new());
        assert!(!stats.quota_due(&login, Some(1_000), 1_000 + QUOTA_STALE - 1));
        assert!(stats.quota_due(&login, Some(1_000), 1_000 + QUOTA_STALE));
        assert!(
            !stats.quota_due(&login, Some(1_000), 1_002 + QUOTA_STALE),
            "the ask that failed is not repeated on the next poll"
        );

        let failed = ("copilot".to_string(), String::new());
        assert!(!stats.quota_due(&failed, None, 5_000), "a new error");
        assert!(!stats.quota_due(&failed, None, 5_002));
        assert!(stats.quota_due(&failed, None, 5_000 + QUOTA_STALE));
    }
}
