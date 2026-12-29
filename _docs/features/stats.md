---
id: feat-stats
title: Stats
kind: feature
status: draft
summary: The Dashboard — the window's dashboard across its open projects. Overview shows the live agents, what needs the user, the projects and an activity feed. A button opens the Kubiq agent, the one agent over every open project. Token usage charts what the agents spent.
read_when: you are changing the Dashboard, the usage meter's schema or its buckets, or the one thing the interface polls the host for
updated: 2026-12-29
verified: 2026-12-15
code_anchors: [crates/kubiq-proto/src/stats.rs, crates/kubiq-proto/src/messages.rs, crates/kubiq-host/src/store/usage.rs, crates/kubiq-host/src/coordinator.rs, crates/kubiq-host/src/projects.rs, crates/kubiq/src/state/stats.rs, crates/kubiq/src/state/token_usage.rs, crates/kubiq/src/ui/stats/mod.rs, crates/kubiq/src/ui/stats/overview.rs, crates/kubiq/src/ui/stats/overview_side.rs, crates/kubiq/src/ui/stats/tokens.rs, crates/kubiq/src/ui/stats/kubiq_agent.rs, crates/kubiq/src/app/kubiq_agent.rs, crates/kubiq/src/app/stats.rs, crates/kubiq/src/app/wire.rs, crates/kubiq/src/app/shell.rs, crates/kubiq/src/ui/dock/mod.rs, crates/kubiq/tests/stats.rs, crates/kubiq/tests/control_overview.rs, crates/kubiq/tests/token_usage.rs, crates/kubiq-host/tests/usage.rs]
depends_on: [tech-transport, feat-workbench, tech-structure]
review_cycle: monthly
---

# Stats

## Purpose

Kubiq runs many agents across many projects, and the user needs one place that answers three
questions. What runs now, and does anything need me? How do I start work? What does it cost? The
Dashboard is that place. It is the window's dashboard across every project the window holds
open. The design is [`../inbox/partial/new-dashboard.md`](../inbox/partial/new-dashboard.md).

## Behaviour

**The Dashboard renders the screen directly.** The rail's Dashboard mode fills the centre with this
screen. A header sits above a tab strip with two pages: **Overview** and **Token usage**. Each
scrolls in a centred column at most 1280 px wide. A side panel can stand at the right of them, with the Kubiq
agent.

**It answers whether or not a project is open.** The Dashboard sits under the rail's `APP` group beside
the kitchen sink. The host figures and the token history are facts about the application. A
window with an empty catalogue opens it and still reads something true.

**The header states the live summary and offers the two ways to start work.** The pulse line reads
"x working · y live across n projects · z need you", or "nothing needs you". The "need you" part is
in the warning colour, and its text carries the meaning. **New Agent** is the only primary button
on the screen. **New Mission** is a secondary button. The tooltip of each has its shortcut:
⇧⌘N and ⇧⌘M (Ctrl on Linux and Windows). The shortcuts work from any mode and do nothing while
a dialog, a menu or any other overlay is up.

**Opened from the Dashboard, both dialogs ask for a project.** The New Agent and New Mission dialogs show
a Project field first when the rail mode is the Dashboard, or when the window has no active project. From
a project mode the field is hidden. A start into a project that is not the active one launches
without a switch of project or rail mode, so the window stays on the Dashboard. The dialog documents own
the detail: [`workbench-agents.md`](./workbench-agents.md) and
[`workbench-tasks.md`](./workbench-tasks.md).

**One read gives every count.** `AppState::control_agents` lists the live conversations of every
project in the window, in rail order. The pulse line, the tiles, the list and the project blocks
all count from it, so they agree. A conversation that ended cleanly or was stopped is not listed. A
terminal agent pane is not listed, because a pane carries no state, model or spend.

**The state of an agent is one of seven, and each has a hexagon and a word.** The hexagon is the mark
of the Teams cards and the agent tabs: the outline is the lifecycle and the core is the activity.
Waiting (an open permission request) is amber, "Needs you". Asking (a question or an approval card with
no answer) looks the same, and its row has no **Allow** and **Deny**: the answer is in the chat. Error (a failed run or an error) has a
red core, "Failed". Starting (a first prompt is on its way and the harness has not launched) reads
"Starting…". Running (in a turn) is blue with a core that pulses, "Working". Delegating is a blue
outline with no core, "Delegating". Idle is a green outline, "Idle". A new agent with no first prompt is
Idle, and its task line reads "Ready — waiting for a first message": the host launches the harness
only at the first prompt. The text is always shown, so colour is
never the only cue. The same order sorts the rows inside a project group.

**An agent that waits for its subagents is working, not idle.** Its own turn is over and the
subagents it spawned in the background still run, so it is Delegating. It counts as working in the
pulse line, the tiles and the *Working* filter, and its task line reads "Waiting for n subagents".
A subagent runs while its spawning call is open. After a turn the user cancelled, an open call
proves nothing, so the agent is Idle.

**Overview has four tiles.** *Agents live* shows the live count, "of N this run", the working and
idle split, the count of working subagents when there is one, and a sparkline of the working count over the last twenty polls. *Needs attention*
counts permissions, questions and failures, gets a warning top edge when it is above zero, and its **Show
them** link sets the filter to *Needs you*. At zero it reads "All clear". *Open projects* shows the
count, the colour dots and the names. *Host* shows memory, uptime and the agents spawned this run.

**Running agents groups the rows by project.** A segmented filter (All, Needs you, Working, Idle)
and a search field narrow the list. The search matches the name and the task text, case
insensitive. A row shows the harness icon, the name, the model, the current task (the last tool
call), the state, the time since the conversation started and the tokens it spent. A context ring
with its percentage shows how full the agent's context window is, in the usage tone. An agent whose
harness states no window has no ring. A waiting row
offers **Allow** and **Deny**, a failed row offers **Retry**, and every row has **Stop**. A waiting
row has a soft warning background and a warning left edge. A failed row has a danger left edge.
The name opens the agent in the Agents mode. An empty list offers New Agent. A filter with no
match offers **Show all**, which clears the filter and the search.

**A row opens to show its working subagents.** A row with working subagents shows their count under
its state. A click on the count opens one row for each: the name, the type and the model, the last
activity, the hexagon and its word, and the tokens. The rows are closed at first. A subagent that
ends leaves the list. A click on a subagent row opens the agent in the Agents mode on that
subagent's transcript. A subagent row has no context ring, because no harness reports the window of
a subagent (`G96`).

**Allow and Deny answer across projects.** They answer the oldest open request of that agent
directly, so the agent's project does not need to be the active one.

**Stop asks first.** The confirm reads "Stop *name*? Its current tool run is cancelled. The
conversation is kept, so you can resume it later from the Agents mode." Confirm aborts the harness
process and keeps the transcript. An agent that never launched and has an empty transcript is
ended instead, because the host has no process to abort. An agent whose run ended with a failure has
no process either, so Stop only takes its row off the list. The feed logs "Stopped" only when Stop
did one of these.

**Retry resends, resumes or clears.** If the harness is not up, Retry resumes the conversation.
If the last block of the transcript is a user prompt with no answer after it, the turn failed, and
Retry sends that prompt again. Otherwise the error came from another request, and Retry clears it.

**Quota rings show what each login has left.** The store holds one quota reading for each harness and identity pair, shared by every agent that runs as that identity. Four agents on one login are one entry and one `QueryQuota`. An agent row draws a small `kit::quota_ring` beside its harness icon. The right column starts with a *Limits* block: one ring, the entry's name as Settings writes it, and the readings of the two windows the ring draws, the outer one first. `AppState::control_logins` is the list: each harness entry on offer (installed, not hidden, signed in where it is a named one), then any other login a listed agent runs on. An entry whose harness reports no quota or that has no reading has no line, and the block is absent when no line is left. The poll asks the host for each of these logins that has no reading and no question in flight, and only for harnesses that can be probed. The first ask takes the host's cached reading. A reading or an error that is ten minutes old asks the provider again (`StatsState::quota_due`), so the ring of an idle login moves too. `ConversationStarted` asks the same way for named identities.

**The Kubiq agent is one agent over every open project (`D329`), in a side panel of any mode (`D345`).**
**Kubiq agent**, at the end of the tab strip, and the **Kubiq** entry of the rail open the panel at the right
(`PanelKind::KubiqAgent`). The first
row of the **New Agent** dialog's Project list opens it and starts the agent. The panel closes as any other,
and the agent runs on. The first time that it opens, the host makes a project for the agent, `Kubiq`, in
`<config root>/kubiq-agent/`. No list shows that project: not the rail, the picker, *All projects* or the
*Open projects* tile. With no agent, the panel offers **Start the Kubiq agent**. The start writes the global
definition `Kubiq` if there is none, and the user can change it as any other. **Agent settings…** opens
its page in Settings, from the panel and from the menu of the agent. The page is the editor of the definitions
(`ui/agent_definitions.rs`, `Level::Kubiq`), with **Reset to defaults** in place of **Delete**. It writes the definition
when there is none (`EnsureKubiqDefinition`), so it works before the first start. A change applies to the next
conversation. The definition has the reach *Open projects*, and it may start the definitions that
have the worker tag at that moment. The agent is an ordinary conversation, so its menu, its approval cards and
its restore after a restart are those of a chat. Its row is in *Running agents*, under `Kubiq`, and a click on
its name opens the panel. One window at a time has the agent. In another window the panel offers **Go to it**.
**Agent tasks** and **Agent wiki**, in the menu of the agent, open the board and the wiki that it writes for itself.
Another mode shows the project of the user again (`D336`). With isolation off, only the prompt of the agent
keeps it away from the files of other projects. A start that fails says why in the panel and in the log.

**The right column shows the projects and the activity.** A project block has the colour dot, the
name, "x need you" or "n agents", the branch, the changed-file count or "clean", and links to the
IDE, Git and Agents modes for that project. The activity feed keeps twenty entries and shows the
newest seven, each with a tone icon, a sentence and a relative time. Entries come from the
conversation updates (started, permission requested, finished, failed), from the Dashboard actions
(allowed, denied, stopped, retry) and from a new mission. The feed lives in the window and is lost
when the window closes.

**Token usage sums the meter by local day.** A range switch picks 7, 14 or 30 days, 14 by default.
Four tiles show the total with the change against the previous period of the same length, today
against the daily average, the mix of input, output and the rest, and the messages and tool calls.
A stacked column chart shows the tokens per day by project, in the project colours, with a tooltip
for each day. A bar list shows the share of each model. A table shows the top ten rows by project,
harness, model and subagent. The meter has no agent dimension, so a row names the harness, not one
agent. **No cost is drawn**, because Kubiq has no price table. The page sums the rows once for each reading and for each range change, not for each frame.
Today's column grows while the
agents run, because each poll returns the current hour.

**Spend is what this screen reports; what is left is not on it.** The meter answers "what did the
agents cost", which is a question about the past and the reason it is a database (`D78`). "How much
of the plan is left before I start a long run" is the other direction, an **account** fact rather
than a host one, and it is drawn where an account is — the list of Settings →
Harnesses, under the entry whose plan it is, and the
ring in a conversation's own footer (`D110`). The two rules below govern it just as they govern this
screen, because they are rules about reporting figures and not about this page.

**A figure nobody has stated is an em dash, never a zero.** Before the first reply arrives the
window holds no reading at all, and a zero would be the host claiming it uses no memory and runs no
agents. The same distinction holds one level in: a reading whose memory field is absent is the
platform declining to say, and reads as `unavailable`.

**The meter is written by the conversation pumps, one row per report that carries spend.** A
harness's `UsageUpdate` reaches the pump that reads it, which is the only place the report and the
launch's own dimensions — project, harness, account — are both in hand; the coordinator never sees a
conversation update, so it could not write them. **Occupancy is a level and spend is a flow**: a
report that only moves the context ring writes nothing, because a zero row would claim the harness
said "nothing spent" when it said nothing at all. Claude Code reports spend per model at the end of
a turn, and so does every ACP endpoint that states a token count on its `session/prompt` response —
`claude-code-acp` and `copilot` at `result.usage`, `grok` at `result._meta.usage`. Codex reports
none, an agent that states nothing contributes no rows, and the page draws its empty state rather
than seeding a plausible figure into a screen whose whole job is to report real ones.

**The meter is a database, kept beside the catalogue rather than in the cache.** It lives at
`<config root>/usage.db`. `cache/` is defined as everything that can be re-derived by asking again,
and nobody can ask a harness what it spent last Tuesday — losing this file loses history rather than
costing a re-probe. [`../tech/project-structure.md`](../tech/project-structure.md) owns the config
root's shape.

**Two granularities, and the second one is this run only.** `usage_hour` is durable and accumulates
across every run; `usage_minute` is emptied when the meter opens, which is what makes "this run"
mean what it says and why the table needs no run-id column — its rows were summed into the hourly
table as they were written, so dropping them loses nothing. Both are keyed on
`(bucket, project, harness, account, model, subagent)`, are `WITHOUT ROWID`, and are written with an
accumulating upsert, so a second report for the same six dimensions in the same bucket adds into
the row already there. **`subagent` is a dimension, not a label**: a turn's spend splits between the
conversation (`''`) and the agents it spawned, and the two have to stay separable or the breakdown
is gone for good. Every dimension is `TEXT NOT NULL` with the empty string as "not said":
SQLite treats two `NULL`s as distinct in a key, so a nullable column would silently stop
accumulating.

**A bucket is a floored unix second, in UTC.** The host has no opinion about how an hour is written;
naming it in the reader's zone is the screen's, in the one function that draws it.

**The schema migrates on `PRAGMA user_version`.** The steps are a const array of SQL in the meter's
own module, embedded in the executable, and a step's index is its version — `D78`. There is no
migration crate and no schema table.

**`ListStats` is the one thing the interface polls for.** Every other message in Kubiq is pushed
because something happened; memory and uptime change when nothing happens, so there is no event to
push. The window asks every two seconds while the Dashboard is the rail mode and stops the moment it is
not, and one flag on the screen's state keeps a second timer from starting behind the first.
Entering the mode starts the loop, and so does restoring a project that was left in it, which never
goes through the mode switch.

**The host answers with the last 62 days of hourly rows.** The page reads at most 60 local days, the
range and the period before it, and the two days spare cover the time zone.

**A reply goes only to the window that asked.** Two windows watching the screen take their own
samples, which is what keeps a sample a sample rather than a broadcast of one window's timing.

## Contract

[`Message::ListStats`](../tech/transport-contract.md) and `Message::Stats`, carrying `HostStats`
from `crates/kubiq-proto/src/stats.rs` with its `UsageRow` vectors. Both are documented in
[`../tech/transport-contract.md`](../tech/transport-contract.md)'s project family.

State: `StatsState` in `crates/kubiq/src/state/stats.rs`, on the window rather than on an open
project. It holds the tab, the last reading, the polling flag, the agent filter and search, the token
range, the activity feed, the sparkline samples and the agent that waits for the stop confirm.
`RailMode::Control` is the mode that draws it. The rail and its grouping belong to
[`workbench.md`](./workbench.md). `StartNewAgent` and `StartNewMission` are the two shortcut actions,
bound in the `Workbench` context.

## Implementation

`crates/kubiq/src/ui/stats/mod.rs` draws the header and the tab strip, and holds the figure helpers
`humanise()`, `uptime()` and `count()`. `overview.rs` draws the tiles and the running agents list.
`overview_side.rs` draws the project blocks, the activity feed and the stop confirm, which the shell
mounts at the window root on its own overlay layer, `Layer::StopAgent`. `tokens.rs` draws the Token
usage page: the chart is plain stacked elements, not a canvas, and the sparkline is a canvas path.

`crates/kubiq/src/state/stats.rs` also holds the pure rules of the list: `AgentState::of()` reads a
conversation's state, `AgentState::status()` gives the hexagon its pair, `passes()` applies the filter, `matches_query()` the search, and
`relative_time()`, `elapsed()` and `short_tokens()` format the figures.
`crates/kubiq/src/state/token_usage.rs` is the Token usage arithmetic: `aggregate_in()` cuts the
hourly rows into local days for the range and the previous period, and `axis()`, `x_label()` and
`compact()` shape the chart. It takes the time zone as an argument, so the tests pin it.

`crates/kubiq/src/app/stats.rs` is the refresh loop and the screen's actions: `poll_stats()` spawns
the loop, `set_stats_tab()` starts it too, and it exits when the window has gone, the state has
gone, or the mode has changed. `control_agents()` is the one read behind every count.
`Conversation::working_subagents()` is the list behind a row's count and its subagent rows, and
`StatsState::expanded` holds the open rows. `control_answer()`, `control_retry()`, `ask_stop_agent()`/`confirm_stop_agent()` and
`open_control_agent()` are the row actions, and `log_agent_event()` writes a feed entry.
`crates/kubiq/src/app/wire.rs` takes `Message::Stats`, replaces the reading whole and records a
sparkline sample. It also logs the feed entries for the conversation updates.
`Conversation::started_at` is stamped on each `ConvUpdate::Started`, on the interface clock.

`crates/kubiq-host/src/coordinator.rs` answers: `stats()` samples memory through `memory_stats`,
uptime from the `Instant` the coordinator started, the live conversations it already holds, the
`agents_this_run` counter it bumps as each conversation starts, and
`crates/kubiq-host/src/projects.rs`'s `open_count()`. The two usage vectors come back from the meter.

`crates/kubiq-host/src/store/usage.rs` is the meter, and unlike everything else under `store/` it is
a concrete type rather than a trait: there is one implementation and nothing substitutes it.
`open()` creates the file, sets WAL, migrates, and empties the minute table; `record()` writes one
delta into both tables in one transaction; `history()` and `this_run()` read them back.
`crates/kubiq-host/src/conversation.rs`'s `UsageMeter` is what carries the meter and the launch's
dimensions to the pump, and its `usage_row()` maps one `TokenSpend` onto the columns — `input`,
`output` and `thinking` each to their own, cache read and cache creation together into
`tokens_other`. `msgs_in`/`msgs_out`/`tool_calls` stay zero: the pump sees chunks and tool-call
patches, not the counts a turn's spend belongs to, and a guessed count is worse than an absent one.

`crates/kubiq/tests/stats.rs` covers the rail grouping and the two pages' copy without a frame,
`tests/control_overview.rs` the list rules and `tests/token_usage.rs` the day sums;
`crates/kubiq-host/tests/usage.rs` drives the meter against a real file.

## Failure

| What happens | Result |
|---|---|
| The database cannot be opened — a read-only config root, a corrupt file | The coordinator logs it and carries an absent meter; the session is untouched and the Token usage page is empty |
| A usage read fails | Empty rows and a log line, never a dead screen: a screen reporting on the host's health must not be the thing that takes it down |
| A usage write fails | The pump logs it and carries on — the same bargain `open()` makes: losing token history must never cost the user their session |
| The harness reports occupancy but no spend | Nothing is written, deliberately: a zero row would be a claim nobody made |
| The platform will not report resident memory | The reading is absent and the row says `unavailable`, not zero |
| No reply has arrived yet | Every figure is an em dash, and the agents-live badge is one too |
| The screen is left for another mode | The timer stops on its next tick, and the last reading stays for whenever the screen comes back |
| A harness reports usage with no spend | Nothing is recorded: occupancy is a level, and a level is never accumulated |

## Related docs

- [`workbench.md`](./workbench.md) — the rail, its modes, and the centre panel this screen fills
- [`../tech/transport-contract.md`](../tech/transport-contract.md) — the two message variants and the polling rule
- [`../tech/project-structure.md`](../tech/project-structure.md) — the config root the meter's file sits in
- [`../tech/decisions.md`](../tech/decisions.md) — `D78`, SQLite for the meter and what it costs
- [`../backlog.md`](../backlog.md) — the Dashboard gaps, `G531`–`G544`

## Next steps

- Report cost beside tokens, once a price table exists.
