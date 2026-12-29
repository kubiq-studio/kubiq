//! The agents screen's own view of the work: which agents are on screen, how they are spread
//! across the parallel columns, and which of them the user has put back on the bench.
//!
//! **A column is a place to talk to an agent, not a place an agent lives.** The work itself —
//! sessions, agents, tasks — arrives from the host and lives in [`super::work`]; this is the
//! arrangement over it, which is why every reader takes a [`WorkProjection`] as its first
//! parameter rather than holding one. The split is what keeps both halves testable without a
//! frame, and it is the same shape [`super::teams`] and [`super::board`] have.
//!
//! **The arrangement is the interface's own fact.** Nothing outside this window has an opinion
//! about which column an agent's conversation is drawn in, so no message carries it and no drop
//! sends one — the same rule the graph's card positions follow. What *is* the host's is which
//! agents exist and what they are doing, and that is read and never written here.
//!
//! **Closing a tab benches an agent; it does not end it.** A terminal pane's close kills the
//! harness behind it, because a pane *is* the harness's screen. A column tab is a view onto a
//! conversation, so taking it off screen leaves the agent running and puts it on the bench, where
//! the sidebar still lists it and one click brings it back. Nothing on this screen kills an agent.
//!
//! **The screen draws only the agents this window can talk to.** The host's projection can be
//! wider than that, so every reader here goes through [`AgentsView::live_agents`] rather than
//! `work.agents`. The Teams mode narrows the same way, through `state::teams::live_work`, which
//! reads this very list.
//!
//! Nothing here draws and nothing here names a colour — an activity says what it *is*, and
//! `ui::work` decides which token that reads in.

use kubiq_proto::ids::{ProjectId, SessionId, TaskId};
use kubiq_proto::projects::ProjectRecord;
use kubiq_proto::work::{AgentId, Bucket, WorkAgent, WorkSession};
use kubiq_proto::workspace::WorkspaceBinding;

use super::work::WorkProjection;

/// The most columns the screen holds at once.
///
/// A ceiling rather than an unbounded row, for two reasons that point the same way. Each column
/// owns a composer, and a composer is a window entity created before the first frame rather than
/// during one — so the pool of them is fixed and the columns draw from it. And a column narrower
/// than [`COLUMN_MIN_WIDTH`] stops being a conversation, which is the same limit arriving from the
/// other side.
pub const COLUMNS_MAX: usize = 8;

/// The most chat tabs the window hosts at once.
///
/// Same ceiling, for the same reason: a chat tab is a surface that hosts a conversation like a
/// column does, so it needs a composer from the same fixed pool — see [`COMPOSER_SLOTS`] — and
/// the pool is sized before the first frame.
pub const CHATS_MAX: usize = 8;

/// The sink's messages bench types into a composer of its own, at the top of the pool.
///
/// Its own rather than one borrowed from the chat tabs' range: a slot is what addresses a turn —
/// see `AppState::agent_for_slot` — so a bench sharing a tab's slot would send that tab's draft to
/// this page's conversation the moment both were open.
pub const SINK_SLOT: usize = COLUMNS_MAX + CHATS_MAX;

/// The composer slot of the Kubiq agent's page (`D329`), its own for the same reason.
pub const KUBIQ_SLOT: usize = SINK_SLOT + 1;

/// How many composer fields the window builds before its first frame: one per column, one per chat
/// tab, the sink bench's and the Kubiq agent's. Every pool indexed by a slot is this long. Columns allocate from the
/// low range, `0..COLUMNS_MAX` — see [`AgentsView::free_slot`] — chat tabs from the range above it,
/// see `state::chat::free_chat_slot`, and [`SINK_SLOT`] is the one above those. None of them ever
/// crosses into another's range.
pub const COMPOSER_SLOTS: usize = KUBIQ_SLOT + 1;

/// How many rows a composer nobody has resized grows to before it scrolls. What the pool is built
/// with, and what a resized one is reset to.
pub const COMPOSER_ROWS_MAX_DEFAULT: usize = 16;

/// The fewest and the most rows a composer may be dragged to.
///
/// One row is the floor because a field with none is not a field; the ceiling is what leaves a
/// transcript on screen — a composer that could eat the whole view would be a way to lose the
/// conversation you are writing to. Between them the drag is free.
pub const COMPOSER_ROWS_MIN: usize = 1;
pub const COMPOSER_ROWS_MAX: usize = 24;

/// How tall one row of a composer is, in pixels — the line height the field is laid out with, at
/// the conversation family's body size. Kubiq's own constant because the figure the library computes from
/// the font is not reachable from here, and a drag has to turn pixels into rows somehow. Close
/// enough is enough: the drag is answered by the pointer, and a row either fits or the next one
/// does.
pub const COMPOSER_ROW_HEIGHT: f32 = 20.0;

/// The narrowest a column is drawn. Below this a transcript is a word per line, so the row scrolls
/// sideways rather than squeezing further.
pub const COLUMN_MIN_WIDTH: f32 = 360.0;

/// One row of a column's `+` menu, in the order it is drawn — the same list a pick indexes into,
/// so a click can only ever land on the row it drew, decorations counted in.
///
/// **Grouped by availability alone**: the bench, then whatever is already on screen in some other
/// column. That is the one honest split [`WorkAgent`] supports today — it also carries `role` and
/// `task`, but neither is filled from a real run yet (see the backlog row on grouping by them once
/// an `AgentDefinition` does), and a group drawn from a mock value would read as real.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BenchRow {
    /// An agent. Pickable unless `disabled` — already on screen in another column, shown rather
    /// than dropped, because a row that vanished reads as an agent that ended.
    Agent {
        id: AgentId,
        disabled: bool,
    },
    /// A heading: drawn, never picked. Occupies an index like `HarnessChoice::Label` does, for the
    /// same reason — a menu's rows and the pick behind them are matched by position.
    Label(&'static str),
    Separator,
}

/// One column: an ordered set of agent tabs, and which of them is in front.
///
/// A column with more than one tab is **grouped** — several agents stacked in one strip, which is
/// what the header counts and what a tab dragged onto another column produces.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Column {
    /// Which of the window's composers this column owns. Allocated when the column opens and freed
    /// when it closes, and **stable for the column's life** — so what was typed into a column does
    /// not move to a neighbour when a column to its left is closed.
    pub slot: usize,
    pub tabs: Vec<AgentId>,
    pub active: usize,
}

impl Column {
    fn new(slot: usize, agent: AgentId) -> Self {
        Self {
            slot,
            tabs: vec![agent],
            active: 0,
        }
    }

    pub fn active_agent(&self) -> Option<AgentId> {
        self.tabs.get(self.active).copied()
    }

    /// Whether this column is holding more than one agent, which is what "grouped" means.
    pub fn grouped(&self) -> bool {
        self.tabs.len() > 1
    }
}

/// What the agents screen is showing: the columns, which one the sidebar opens into, and what is
/// typed in each.
pub struct AgentsView {
    pub columns: Vec<Column>,
    /// Which column the sidebar's and the keyboard's "here" mean. Clamped by every mutator, so it
    /// always names a live column or is zero on an empty screen.
    pub focus: usize,
    /// The sessions the sidebar has shut. Absent is open, so a session that arrives after the
    /// screen was last looked at arrives expanded rather than hidden.
    pub collapsed: Vec<SessionId>,
    /// The workspace headings the sidebar has shut, by [`WorkspaceGroup::key`]. Absent is open,
    /// as for a session.
    pub collapsed_workspaces: Vec<String>,
    /// The Missions section's rows (by the anchor task they are) expanded to their roster (M14).
    /// Absent is folded — the opposite default from a session, because the section sits above
    /// every one of them and a sidebar that opened every mission's roster on arrival would push
    /// the sessions the sidebar has always led with out of the first screenful.
    pub mission_expanded: Vec<TaskId>,
    /// Whether the Missions section also draws `Completed` and `Abandoned` missions, which it
    /// hides by default — the same "most recently active work" judgement `open_missions` and the
    /// board's mission filter already make.
    pub show_closed_missions: bool,
    /// What is typed in each composer, by slot, mirroring the window's textarea so rendering never
    /// has to read the entity. Always [`COMPOSER_SLOTS`] long; a slot nothing holds is empty.
    pub drafts: Vec<String>,
    /// The tab the pointer is carrying. A tab dropped on another column joins it; dropped past the
    /// last column it opens one of its own.
    pub dragging: Option<AgentId>,
    /// The agents this screen may draw: the ones this window holds a live [`Conversation`] for.
    ///
    /// **The host's projection can be wider than what a column can talk to** — a record with no
    /// conversation in this window behind it would be a transcript with no harness at the other
    /// end. The Teams mode reads this list too, through `state::teams::live_work`.
    ///
    /// Kept here rather than recomputed per reader so the sidebar, the bench and the columns
    /// cannot disagree about which agents exist. `AppState` refreshes it wherever a conversation
    /// is created.
    ///
    /// [`Conversation`]: super::conversation::Conversation
    pub live: Vec<AgentId>,
    /// The agents of another project that a column of this one may show. The Kubiq agent is the one
    /// there is (`D342`): it works over every project, so every project can talk to it. The
    /// project's own work does not name them, so [`Self::prune`] keeps them by this list.
    pub guests: Vec<AgentId>,
    /// Whether the screen has laid itself out from the work yet. The first `WorkList` arranges the
    /// columns once; every later one only prunes, because an arrangement the user has changed is
    /// not something an arriving record may undo.
    pub arranged: bool,
}

impl Default for AgentsView {
    fn default() -> Self {
        Self {
            columns: Vec::new(),
            focus: 0,
            collapsed: Vec::new(),
            collapsed_workspaces: Vec::new(),
            mission_expanded: Vec::new(),
            show_closed_missions: false,
            drafts: vec![String::new(); COMPOSER_SLOTS],
            dragging: None,
            live: Vec::new(),
            guests: Vec::new(),
            arranged: false,
        }
    }
}

impl AgentsView {
    // ── what it holds ───────────────────────────────────────────────

    /// Whether this window can actually talk to that agent — see [`Self::live`].
    pub fn is_live(&self, agent: AgentId) -> bool {
        self.live.contains(&agent)
    }

    /// The agents the screen may draw, in the host's own order. Every reader on this screen goes
    /// through it rather than through `work.agents` directly.
    pub fn live_agents<'a>(&self, work: &'a WorkProjection) -> Vec<&'a WorkAgent> {
        work.agents
            .iter()
            .filter(|agent| self.is_live(agent.id))
            .collect()
    }

    /// Which column and which tab an agent is drawn in, if it is on screen at all.
    pub fn holds(&self, agent: AgentId) -> Option<(usize, usize)> {
        self.columns.iter().enumerate().find_map(|(col, column)| {
            column
                .tabs
                .iter()
                .position(|id| *id == agent)
                .map(|tab| (col, tab))
        })
    }

    pub fn on_screen(&self, agent: AgentId) -> bool {
        self.holds(agent).is_some()
    }

    /// The agent one column is showing.
    pub fn active_agent(&self, column: usize) -> Option<AgentId> {
        self.columns.get(column)?.active_agent()
    }

    /// The agents the host reports that no column is showing. **On the bench, not gone**: each is
    /// still running, still listed in the sidebar, and one click from a column of its own.
    pub fn benched<'a>(&self, work: &'a WorkProjection) -> Vec<&'a WorkAgent> {
        self.live_agents(work)
            .into_iter()
            .filter(|agent| !self.on_screen(agent.id))
            .collect()
    }

    /// The rows a column's `+` menu offers: agents free on the bench, then agents already on
    /// screen in some other column — shown disabled rather than dropped. `query` is matched the
    /// way every filter in this window is, a lowercase substring against the agent's name; a group
    /// left empty by it is omitted whole, heading and separator included.
    pub fn bench_rows(&self, column: usize, work: &WorkProjection, query: &str) -> Vec<BenchRow> {
        let query = query.to_lowercase();
        let matches = |agent: &WorkAgent| {
            query.is_empty() || crate::state::work::AgentLabel::of(agent, None).matches(&query)
        };

        let bench: Vec<AgentId> = self
            .live_agents(work)
            .into_iter()
            .filter(|agent| !self.on_screen(agent.id) && matches(agent))
            .map(|agent| agent.id)
            .collect();
        let elsewhere: Vec<AgentId> = self
            .live_agents(work)
            .into_iter()
            .filter(|agent| {
                self.holds(agent.id).is_some_and(|(col, _)| col != column) && matches(agent)
            })
            .map(|agent| agent.id)
            .collect();

        let mut rows = Vec::new();
        if !bench.is_empty() {
            rows.push(BenchRow::Label("Bench"));
            rows.extend(bench.into_iter().map(|id| BenchRow::Agent {
                id,
                disabled: false,
            }));
        }
        if !elsewhere.is_empty() {
            if !rows.is_empty() {
                rows.push(BenchRow::Separator);
            }
            rows.push(BenchRow::Label("On screen elsewhere"));
            rows.extend(
                elsewhere
                    .into_iter()
                    .map(|id| BenchRow::Agent { id, disabled: true }),
            );
        }
        rows
    }

    /// How many agents are drawn across every column. Not the number the host reports — the bench
    /// is the difference.
    pub fn on_the_field(&self) -> usize {
        self.columns.iter().map(|column| column.tabs.len()).sum()
    }

    /// How many columns hold more than one agent, which is the header's "grouped" count.
    pub fn grouped(&self) -> usize {
        self.columns
            .iter()
            .filter(|column| column.grouped())
            .count()
    }

    /// How many agents on the field are in one bucket — what the status bar counts, and the reason
    /// it counts the field rather than the whole project: the strip reports on what is on screen.
    pub fn count(&self, work: &WorkProjection, bucket: Bucket) -> usize {
        self.columns
            .iter()
            .flat_map(|column| column.tabs.iter())
            .filter_map(|id| work.agent(*id))
            .filter(|agent| agent.activity.bucket() == bucket)
            .count()
    }

    pub fn is_collapsed(&self, session: SessionId) -> bool {
        self.collapsed.contains(&session)
    }

    pub fn is_mission_expanded(&self, task_id: TaskId) -> bool {
        self.mission_expanded.contains(&task_id)
    }

    /// Whether another column can be opened. The screen says so rather than refusing a click with
    /// no explanation: the control is not offered when this is false.
    pub fn has_room(&self) -> bool {
        self.columns.len() < COLUMNS_MAX
    }

    pub fn draft(&self, slot: usize) -> &str {
        self.drafts.get(slot).map(String::as_str).unwrap_or("")
    }

    /// The lowest composer nothing is using. `None` is a full screen.
    fn free_slot(&self) -> Option<usize> {
        (0..COLUMNS_MAX).find(|slot| self.columns.iter().all(|column| column.slot != *slot))
    }

    // ── Mutators ────────────────────────────────────────────────────
    //
    // None of them notifies: they are called from `AppState`, which is what owns the redraw.

    /// Lay the screen out from the work, once.
    ///
    /// **One column per session that has an agent in it, holding every agent in that session, in
    /// the order the host lists them.** It is the arrangement that says the most about a project on
    /// the frame it opens: each column is a piece of work, and a session running several agents
    /// arrives grouped rather than spread across the row. The bench therefore starts empty — it
    /// fills as the user closes tabs, which is the only thing that puts anything on it.
    ///
    /// Sessions past [`COLUMNS_MAX`] have no column, so their agents start benched.
    pub fn arrange(&mut self, work: &WorkProjection) {
        self.columns.clear();
        for session in &work.sessions {
            let members: Vec<AgentId> = self
                .live_agents(work)
                .into_iter()
                .filter(|agent| agent.session == session.id)
                .map(|agent| agent.id)
                .collect();
            if members.is_empty() {
                continue;
            }
            let Some(slot) = self.free_slot() else { break };
            self.columns.push(Column {
                slot,
                tabs: members,
                active: 0,
            });
        }
        self.focus = 0;
        self.arranged = true;
    }

    /// Drop every tab naming an agent the host no longer reports, and the columns that empties.
    ///
    /// Answers whether anything went, so a `WorkList` that changed nothing costs no redraw. A
    /// benched agent that disappears needs nothing done: the bench is computed from the work, so it
    /// simply stops being listed.
    pub fn prune(&mut self, work: &WorkProjection) -> bool {
        let before = self.on_the_field() + self.columns.len();
        // Lifted out and put back so the retain can read it while the columns are held mutably.
        // Narrowed to what the host still reports on the way through: `live` is written where a
        // conversation comes into being and nowhere else, so this is what keeps an agent that has
        // since ended from sitting in it for the life of the window.
        let mut live = std::mem::take(&mut self.live);
        live.retain(|id| work.agent(*id).is_some());
        for column in &mut self.columns {
            column.tabs.retain(|id| {
                self.guests.contains(id) || (work.agent(*id).is_some() && live.contains(id))
            });
            column.active = column.active.min(column.tabs.len().saturating_sub(1));
        }
        self.live = live;
        self.columns.retain(|column| !column.tabs.is_empty());
        self.clamp_focus();
        before != self.on_the_field() + self.columns.len()
    }

    /// Bring an agent of another project to the front, as [`Self::reveal`] does for one of this
    /// project.
    pub fn reveal_guest(&mut self, agent: AgentId) -> bool {
        if !self.guests.contains(&agent) {
            self.guests.push(agent);
        }
        self.reveal(agent)
    }

    /// Keep only the guests in `held`, and take the others off the columns. Answers whether one
    /// went.
    pub fn keep_guests(&mut self, held: &std::collections::HashSet<AgentId>) -> bool {
        let gone: Vec<AgentId> = self
            .guests
            .iter()
            .copied()
            .filter(|id| !held.contains(id))
            .collect();
        for agent in &gone {
            self.bench(*agent);
        }
        self.guests.retain(|id| held.contains(id));
        !gone.is_empty()
    }

    /// Bring an agent to the front: the tab of whatever column holds it, or a column of its own.
    ///
    /// The one thing a click in the sidebar does, and it always does something. An agent on the
    /// field is revealed where it is. A benched one gets a column, and on a full row it is grouped
    /// into the focused column instead — the ceiling is on columns, and "show me this agent" is a
    /// request the screen can honour whatever the row looks like.
    ///
    /// Answers whether it is on screen afterwards. The only `false` is a screen with no columns at
    /// all and no room for one, which [`COLUMNS_MAX`] being greater than zero rules out.
    pub fn reveal(&mut self, agent: AgentId) -> bool {
        if let Some((col, tab)) = self.holds(agent) {
            self.columns[col].active = tab;
            self.focus = col;
            return true;
        }
        if self.open(agent) {
            return true;
        }
        let focus = self.focus;
        self.open_in(focus, agent)
    }

    /// Open an agent in a column of its own, at the end of the row.
    pub fn open(&mut self, agent: AgentId) -> bool {
        if self.on_screen(agent) {
            return true;
        }
        let Some(slot) = self.free_slot() else {
            return false;
        };
        self.columns.push(Column::new(slot, agent));
        self.focus = self.columns.len() - 1;
        true
    }

    /// Add an agent to one column's strip, in front. What the column's `+` does, and what a tab
    /// dragged onto another column produces.
    pub fn open_in(&mut self, column: usize, agent: AgentId) -> bool {
        // Taken off wherever it was first, so an agent is never in two columns at once — and the
        // column it came from goes if that emptied it, which can shift the target's index.
        let column = match self.holds(agent) {
            Some((from, _)) if from == column => return true,
            Some(_) => {
                let target = self.columns.get(column).map(|c| c.slot);
                self.bench(agent);
                match target.and_then(|slot| self.columns.iter().position(|c| c.slot == slot)) {
                    Some(column) => column,
                    None => return self.open(agent),
                }
            }
            None => column,
        };
        let Some(target) = self.columns.get_mut(column) else {
            return self.open(agent);
        };
        target.tabs.push(agent);
        target.active = target.tabs.len() - 1;
        self.focus = column;
        true
    }

    /// Take an agent off the field. The agent keeps running — see the module note — and the column
    /// goes with it when it held nothing else.
    ///
    /// The freed composer's draft is dropped, because a slot is handed to the next column that
    /// opens and what was typed at one agent must not turn up addressed to another.
    pub fn bench(&mut self, agent: AgentId) {
        let Some((col, tab)) = self.holds(agent) else {
            return;
        };
        let column = &mut self.columns[col];
        column.tabs.remove(tab);
        if column.tabs.is_empty() {
            let slot = column.slot;
            self.columns.remove(col);
            self.clear_draft(slot);
        } else {
            column.active = column.active.min(column.tabs.len() - 1);
        }
        self.clamp_focus();
    }

    /// Put a tab in a column of its own, at a position in the row. What dropping a tab past the
    /// last column does.
    pub fn split_off(&mut self, agent: AgentId, at: usize) -> bool {
        // A column already holding only this agent is already the answer, and moving it would be a
        // drag that reads as having done nothing but reorder the row.
        if let Some((col, _)) = self.holds(agent)
            && !self.columns[col].grouped()
        {
            return true;
        }
        // Room is checked **before** the tab is taken off its column. Everything reaching this
        // point is in a grouped column, so benching it frees no slot — and a split that ran out of
        // room after benching would leave the tab neither where it was nor where it was going.
        let Some(slot) = self.free_slot() else {
            return false;
        };
        self.bench(agent);
        let at = at.min(self.columns.len());
        self.columns.insert(at, Column::new(slot, agent));
        self.focus = at;
        true
    }

    /// Which tab of a column is in front.
    pub fn select_tab(&mut self, column: usize, tab: usize) {
        if let Some(held) = self.columns.get_mut(column)
            && tab < held.tabs.len()
        {
            held.active = tab;
            self.focus = column;
        }
    }

    pub fn focus_column(&mut self, column: usize) {
        if column < self.columns.len() {
            self.focus = column;
        }
    }

    pub fn toggle_session(&mut self, session: SessionId) {
        if let Some(ix) = self.collapsed.iter().position(|id| *id == session) {
            self.collapsed.remove(ix);
        } else {
            self.collapsed.push(session);
        }
    }

    pub fn toggle_workspace(&mut self, key: &str) {
        if let Some(ix) = self.collapsed_workspaces.iter().position(|it| it == key) {
            self.collapsed_workspaces.remove(ix);
        } else {
            self.collapsed_workspaces.push(key.to_string());
        }
    }

    pub fn is_workspace_collapsed(&self, key: &str) -> bool {
        self.collapsed_workspaces.iter().any(|it| it == key)
    }

    pub fn toggle_mission_row(&mut self, task_id: TaskId) {
        if let Some(ix) = self.mission_expanded.iter().position(|id| *id == task_id) {
            self.mission_expanded.remove(ix);
        } else {
            self.mission_expanded.push(task_id);
        }
    }

    pub fn toggle_show_closed_missions(&mut self) {
        self.show_closed_missions = !self.show_closed_missions;
    }

    pub fn set_draft(&mut self, slot: usize, text: String) {
        if let Some(draft) = self.drafts.get_mut(slot) {
            *draft = text;
        }
    }

    pub fn clear_draft(&mut self, slot: usize) {
        if let Some(draft) = self.drafts.get_mut(slot) {
            draft.clear();
        }
    }

    fn clamp_focus(&mut self) {
        self.focus = self.focus.min(self.columns.len().saturating_sub(1));
    }
}

/// One workspace heading of the agents sidebar (D254) and the sessions
/// under it.
#[derive(Debug, PartialEq)]
pub struct WorkspaceGroup<'a> {
    /// What the heading's fold is kept under: empty for the main workspace, else the workspace's
    /// name.
    pub key: String,
    /// The root id, where the catalogue knows the workspace. A click on the heading switches to it.
    pub id: Option<ProjectId>,
    /// The branch the heading names.
    pub branch: String,
    /// The task or mission the workspace was made for.
    pub binding: Option<WorkspaceBinding>,
    pub sessions: Vec<&'a WorkSession>,
}

/// The sidebar's sessions grouped by workspace (D252, D254). A session of a linked workspace says so
/// with `worktree`, and its `name` is the workspace's. The main workspace's group comes first, then
/// the linked ones in the catalogue's order.
///
/// `None` while no linked workspace has a session in `sessions`: the sidebar then draws no
/// heading, the look of a project with no workspaces. `main_branch` is the main workspace's branch
/// where the window knows it.
pub fn workspace_groups<'a>(
    sessions: &[&'a WorkSession],
    owner: Option<&ProjectRecord>,
    main_branch: Option<&str>,
) -> Option<Vec<WorkspaceGroup<'a>>> {
    if !sessions.iter().any(|session| session.worktree) {
        return None;
    }
    let mut groups: Vec<WorkspaceGroup<'a>> = Vec::new();
    let main: Vec<&WorkSession> = sessions
        .iter()
        .copied()
        .filter(|session| !session.worktree)
        .collect();
    if !main.is_empty() {
        let branch = main_branch
            .map(str::to_string)
            .or_else(|| {
                main.iter()
                    .map(|session| session.branch.clone())
                    .find(|branch| !branch.is_empty())
            })
            .unwrap_or_else(|| "main".to_string());
        groups.push(WorkspaceGroup {
            key: String::new(),
            id: owner.map(|record| record.id),
            branch,
            binding: None,
            sessions: main,
        });
    }
    let first_linked = groups.len();
    for session in sessions.iter().copied().filter(|session| session.worktree) {
        let key = if session.name.is_empty() {
            session.branch.clone()
        } else {
            session.name.clone()
        };
        if let Some(group) = groups[first_linked..]
            .iter_mut()
            .find(|group| group.key == key)
        {
            group.sessions.push(session);
            continue;
        }
        let record = owner.and_then(|owner| {
            owner.workspaces.iter().find(|ws| {
                ws.name == session.name
                    || (!session.branch.is_empty()
                        && ws.branch.as_deref() == Some(session.branch.as_str()))
            })
        });
        let branch = if session.branch.is_empty() {
            record
                .and_then(|ws| ws.branch.clone())
                .unwrap_or_else(|| key.clone())
        } else {
            session.branch.clone()
        };
        groups.push(WorkspaceGroup {
            key,
            id: record.map(|ws| ws.id),
            branch,
            binding: record.and_then(|ws| ws.binding),
            sessions: vec![session],
        });
    }
    // The catalogue's order; a workspace it does not know yet goes last.
    let rank = |group: &WorkspaceGroup| {
        owner
            .zip(group.id)
            .and_then(|(owner, id)| owner.workspaces.iter().position(|ws| ws.id == id))
            .unwrap_or(usize::MAX)
    };
    groups[first_linked..].sort_by_key(|group| rank(group));
    Some(groups)
}
