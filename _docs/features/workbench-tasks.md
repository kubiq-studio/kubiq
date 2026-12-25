---
id: feat-workbench-tasks
title: Tasks mode — the board
kind: feature
status: draft
summary: The rail's Tasks mode — a column per status, a card per task, what a drag means, the labels and the filter that narrow it, missions — a parent task worked by a deterministic runner — and the children they spawn, the task panel that reports one task whole and edits it a field at a time, the plan a mission opens as a tab, and the project providers — their settings pages, the Work items and Pull requests tabs, the preview, the dialogs and the review draft.
read_when: you are changing the tasks board — its columns, its cards, what a drag means, the task panel, a task's attachments or labels, a mission, the plan surface and its annotations, or what Kubiq does with a work item or a pull request of a project provider
updated: 2026-12-24
verified: 2026-12-15
code_anchors: [crates/kubiq/src/state/board.rs, crates/kubiq/src/app/board.rs, crates/kubiq/src/ui/board/mod.rs, crates/kubiq/src/state/tasksrc.rs, crates/kubiq/src/app/tasksrc.rs, crates/kubiq/src/ui/tasksrc.rs, crates/kubiq/tests/tasksrc.rs, crates/kubiq/src/ui/board/detail.rs, crates/kubiq/src/ui/board/form.rs, crates/kubiq/tests/board.rs, crates/kubiq/src/state/work.rs, crates/kubiq-host/src/work/mod.rs, crates/kubiq-host/src/store/file.rs, crates/kubiq-host/src/mcp/tasks.rs, crates/kubiq-host/src/plan/mod.rs, crates/kubiq-host/src/plan/service.rs, crates/kubiq-host/src/plan/queue.rs, crates/kubiq-host/src/plan/blocks.rs, crates/kubiq-proto/src/blocks.rs, crates/kubiq-proto/src/plan.rs, crates/kubiq-host/src/store/plan.rs, crates/kubiq-host/src/mcp/plan.rs, crates/kubiq/src/app/plan.rs, crates/kubiq/src/app/editor.rs, crates/kubiq/src/state/plan.rs, crates/kubiq/src/state/document.rs, crates/kubiq/src/ui/document.rs, crates/kubiq/src/ui/mdview/annotation.rs, crates/kubiq/tests/plan.rs, crates/kubiq/src/state/new_mission.rs, crates/kubiq/src/app/new_mission.rs, crates/kubiq/src/ui/new_mission.rs, crates/kubiq/tests/new_mission.rs, crates/kubiq/src/state/mission.rs, crates/kubiq/src/app/mission.rs, crates/kubiq/src/ui/mission/mod.rs, crates/kubiq/src/ui/mission/panel.rs, crates/kubiq/src/ui/mission/full.rs, crates/kubiq/src/ui/mission/wbs.rs, crates/kubiq/src/ui/mission/settings.rs, crates/kubiq/src/ui/mission/menu.rs, crates/kubiq/src/ui/mission/note.rs, crates/kubiq/src/state/wbs.rs, crates/kubiq/src/app/wire.rs, crates/kubiq-host/src/mission/mod.rs, crates/kubiq-host/src/mission/runner.rs, crates/kubiq-host/src/mission/prompts.rs, crates/kubiq-host/src/mcp/mission.rs, crates/kubiq-host/src/mcp/catalogue.rs, crates/kubiq-host/src/mcp/registry.rs, crates/kubiq-host/src/coordinator.rs, crates/kubiq-proto/src/providers.rs, crates/kubiq-proto/src/tasksrc.rs, crates/kubiq-host/src/tasksrc/mod.rs, crates/kubiq-host/src/tasksrc/forge.rs, crates/kubiq-host/src/tasksrc/rights.rs, crates/kubiq-host/src/tasksrc/line.rs, crates/kubiq-host/src/tasksrc/wire.rs, crates/kubiq-host/src/tasksrc/store.rs, crates/kubiq-host/src/tasksrc/sync.rs, crates/kubiq-host/src/tasksrc/outbound.rs, crates/kubiq-host/src/tasksrc/service.rs, crates/kubiq-host/src/tasksrc/trello.rs, crates/kubiq-host/src/tasksrc/github/mod.rs, crates/kubiq-host/src/tasksrc/github/api.rs, crates/kubiq-host/src/tasksrc/projects/mod.rs, crates/kubiq-host/src/tasksrc/projects/memory.rs, crates/kubiq-host/src/tasksrc/projects/local.rs, crates/kubiq-host/src/tasksrc/projects/view.rs, crates/kubiq-host/src/tasksrc/projects/verbs.rs, crates/kubiq-host/src/tasksrc/projects/steps.rs, crates/kubiq-host/src/tasksrc/projects/copies.rs, crates/kubiq-host/src/tasksrc/projects/asks.rs, crates/kubiq-host/src/tasksrc/projects/agents.rs, crates/kubiq/src/state/providers.rs, crates/kubiq/src/app/providers.rs, crates/kubiq/src/state/providers_page.rs, crates/kubiq/src/app/providers_page.rs, crates/kubiq/src/ui/providers/page.rs, crates/kubiq/src/ui/providers/ways.rs, crates/kubiq/src/state/items.rs, crates/kubiq/src/app/items.rs, crates/kubiq/src/app/items_verbs.rs, crates/kubiq/src/state/items_dialogs.rs, crates/kubiq/src/ui/items/mod.rs, crates/kubiq/src/ui/items/preview.rs, crates/kubiq/src/ui/items/dialogs.rs, crates/kubiq/src/state/pulls.rs, crates/kubiq/src/app/pulls.rs, crates/kubiq/src/ui/pulls/mod.rs, crates/kubiq/src/ui/pulls/draft.rs, crates/kubiq/src/ui/board/linked.rs, crates/kubiq/tests/providers.rs, crates/kubiq/tests/work_items.rs, crates/kubiq/tests/pull_requests.rs]
depends_on: [feat-workbench, tech-ui]
review_cycle: monthly
---

# Tasks mode — the board

## Purpose

Tasks is the rail mode that answers what there is to do in a project and where each piece of it
has got to: one column per status, one card per task, and a panel beside them reporting the
selected task whole. It writes the same set of tasks the graph modes draw under their canvas, and
the same set an agent reaches through the Manage Kubiq tasks server. Beside the board, tabs show the
work items and the pull requests of the project providers.

## Behaviour

**The board and the graph are two views of one set of tasks.** An agent started with Manage Kubiq
tasks or Use kubiq tasks ticked writes that same set: a card it creates, moves or deletes arrives as the
ordinary `TaskCreated` / `TaskChanged` / `TaskDeleted` the board applies. A comment typed in the
task panel is authored `user`; one posted through those servers is authored `agent`; one that a plugin
posts is authored `plugin` and names it (`D310`). The graph answers "who is doing
what"; the board answers "what is there, and where has it got to" — the same tasks, at the scale of
the project rather than of one session. Nothing is copied between them, and the one set is the
host's, held per project: a task ticked on the board is ticked in the drawer under the graph, because
the two screens are two questions about one set of facts.

**A project's sessions are the host's mocks, its agents are the live ones, and its tasks are written
down.** The mock sessions are minted per project and made again at every boot, and the host invents
no agent (`D205`). A
task belongs to the project instead: it survives the window that made it and the restart after it.

**A new project's board is empty**, and its file is written anyway. An absent store and an empty one
are different things — the second is a board a user emptied, and it stays empty at the next boot.
Where that is kept and how is `D39`'s, not this document's.

**A column is a stage, and a card only ever changes column or its place in one.** Backlog, ready,
blocked, in progress, in review, done, abandoned: moving a card changes where the work has got to
and nothing else about it. Each column carries its own count and a dot in the token that means what
the stage means — nothing yet, queued, stuck, moving, waiting on a person, over, given up. **A
wheel over a lane moves that lane**, not the board sideways.

**`Archive` in the toolbar files every finished, ordinary card away at once, and the board stops
drawing it — it is not even loaded again** (`T-190`). One click sends `ArchiveTasks`; the host
decides which cards qualify (`Done` or `Abandoned`, and no `level` — a mission's plan and documents
are not this act's to carry anywhere, so a finished mission stays on the board) and answers with the
same `TaskDeleted` a delete would, once per card, which is why the panel needs no new rule to stop
showing them. What leaves the board lands in the project's own paged archive under
`tasks/archive/`, a hundred tasks to a page (`kubiq-host/src/store/file.rs`), never read back on this
wire — there is no browse, search or restore yet (`G353`). A reference, a prerequisite or a parent
naming a card that just left is dropped from whatever still holds it, reported as an ordinary
`TaskChanged`, the same cleanup a load already gives a hand-edited file.

**A project has a default board and any number of named ones (`T-360`).** The default board is
`tasks/tasks.toml` and everything above — missions, plans, agents, the MCP task tools, task sync —
lives on it and only on it. A named board is a plain task list in a file of its own,
`tasks/boards/<slug>/tasks.toml` with its own `archive/`, registered in `tasks/boards.toml` with a
name and an enabled flag. The host opens one more `Work` per board slug over the same task store
(`TaskStore::board`), so a named board edits, moves, archives and counts its `T-<n>` keys exactly
as the default one does, with a key counter of its own; task ids are ULIDs and never collide. A
board's task edits travel in `OnBoard` and come back in it; a level is refused there, since a level
makes a mission. A named board can be created, disabled and — once it holds no task, live or
archived — deleted with its directory; the default board can be neither disabled nor deleted. The
registry is re-read on every disk sync, broadcasting `Boards` when it moved, and again before each
change, so a row another Kubiq or a pull added is kept; a row whose id is not a slug (`a-z`, `0-9`,
`-`, non-empty), or repeats one, is ignored, since `boards.toml` travels with a project-managed
project and an id becomes a directory name. The window draws them in two places. **A dock tab per board**: the default board is the centre's "Tasks" tab and
each enabled named board is a `PanelKind::Board(slug)` centre tab beside it, labelled with its name;
none closes (a board is hidden or deleted from settings), `AppState::sync_board_panels` keeps them
equal to the enabled list, and a board tab becoming the displayed one swaps the
view's projection (`BoardState::boards`, `AppState::board_work`) and clears what was open, filtered
or mid-drag on the old one. A named board's tasks live in their own projection keyed by board id and
are fed by the wrapped `WorkList`, `TaskCreated`, `TaskChanged`, `TaskDeleted` and `WorkError`;
every board edit leaves through `AppState::send_board`, bare on the default board and in `OnBoard`
on a named one. On a named board the window draws no mission filter, no `New agent`, no `New
mission`, no level, no shape or session and no agent offer in the footer — the host would refuse
them. **Settings → Tasks ends with a Boards list**: the default board (always shown), then each
named board with its task count, a *Shown* switch and a *Delete* that is live only at zero tasks,
and a field and button that create one. The list reads the window's own held project, so a project
this window has not opened shows a note instead.

**A card is filed, and filed in a place.** Unlike the graph's canvas, the column *is* the drop
target: a label follows the pointer while the card stays where it is, the column under the pointer
lights up, and a bar is drawn in the gap the card would land in — between two cards, or under the
last one. A drag that ends anywhere else changes nothing, and the card is left where it came from.

**The drop names the card it lands in front of, not a position.** The board filters, so counting
cards would count only the ones on screen and land the drop above however many are hidden. Dropping
below the last card, or into an empty column, is the end of that column. Reordering inside one column
is the same act as moving between two, and neither disturbs the order of any other column.

**A mission's parent card does not drag to another column.** Its column is its phase, and a phase
moves only through the mission's own controls (`MissionControl`), each refused outside the phase it
belongs to. The window sends the same `MoveTask` a drop always sends, and the host answers a
`MissionError` for a mission parent landing in a column other than its own. A drop in the column the
phase already implies is an ordinary reorder.

**A column shuts to a strip and a card shuts to its title.** A board is read by ignoring most of it,
so both fold: a shut column keeps its dot, its count and its name written downwards, and still takes
a drop; a folded card keeps its title and the marks a board is scanned by — its key, its kind, its
labels and its priority — and drops the progress and the agent line. Neither is a filter — what is
shut is still counted.

**One field finds work and names it.** The filter searches a task whole — its title, its
description, its key, its kind, its labels and its session — because a card that cannot be found by
something written on it is a card that has been lost. Two prefixes narrow it to one field: `key:`
matches only the key, so a task is found by the id a human says out loud, and `#` matches only the
labels. `New task` seeds the next one from whatever is in that field — so typing to look for a card
that turns out not to exist is already most of making it — and the field clears rather than leaving
the board filtered down to the one card just asked for.

**`New task` writes a card; it does not make one.** The button opens a form in the task panel's own
slot — a title, a description, and Create — and **sends nothing**. A card is created once the form
has a title or a description, and never by the click that opened it: pressing `New task`, looking
away and pressing it again returns to the one form with what was typed still in it, rather than
leaving two cards called `New task` behind. Create reads as a ghost and does nothing until there is
something to save; Enter in the title and `⌘⏎` in the description are the same act. A draft holds
the panel while it is open, so the form and a task's report are never both on screen, and nothing
refills its fields from a record — there is no record behind it. Cancel throws it away, and there
is nothing to unwind, because nothing was sent.

**`New agent`, beside `New task` in the toolbar, does not touch the board at all.** It raises the
New agent form with `NewAgentSurface::Chat` (`T-109`) — the same aim `open_new_agent_direct` makes
in IDE mode, since Tasks is the other rail mode it now treats that way — so the agent it starts
opens as a chat tab in the right dock, beside the board, rather than jumping the window to the
Agents screen. It goes **straight to the form**, the way Teams' own `+ Add agent` does and without
the `+` menu's first stage: that menu's other row attaches an existing conversation to the surface
that raised it, and the board draws no agent to attach one to. No project step either — the board
is one project's work, so there is nothing to choose between. Starting an agent from here answers
"who should work on this" without leaving the board to do it; the task the agent ends up working
still needs its own card.

**`New mission`, beside them both, writes a card and launches its planner in the same act.** The
dialog asks a title, the requirements (markdown), attachments from the task attachment picker over
the project and the knowledge base, existing tasks to include as subtasks, an optional initial plan
(*None*, *File…* — the same picker answering with one target — or *Paste*), the **driver** (`Auto`
or `Manual`), the **planner** and **worker** agent definitions, and under *More* `parallel` and
`approve each task`. Start is refused until a title is typed. It sends one `CreateMission`; the host
creates the parent in `backlog`, writes the requirements as its description, adopts the included
tasks, saves the initial plan as the plan's first revision (reading a picked file itself, so the
dialog waits for nothing) and asks this window to start the planner, which is told to refine a given
plan rather than write one. The button is labelled with the project's own word for a mission, the
same reading the board's level chip already gives it.

**A Project dropdown is the dialog's first field when the dialog opens on the Dashboard or with no active project.**
It lists the window's projects in rail order with colour dots. It opens on the active project, else the first one. Picking another
project (`AppState::pick_new_mission_project`, `NewMissionForm::retarget`) clears the tasks, the task search, the attachments, the *File…*
plan source and the role picks, and recomputes the workspace option. The title and the requirements stay. The dialog hides
the attachments and *File…* while the chosen project is not the active one. `CreateMission` carries the chosen project. In any other case the row
is hidden. ⌘Enter (`SubmitSearch`) starts the mission, and a successful start logs a `MissionCreated`
entry in the Dashboard activity feed.

**The dialog asks where the mission's agents run** (`D252`). The **Workspace** row,
under the driver, offers `Main` (the project folder), `Mission` (one linked workspace
`kubiq/<mission-slug>` for the planner, the workers and the coordinator) and `Per task` (a linked
workspace for each worker, bound to its task). A new mission on a git project opens on `Mission`.
`Per task` is enabled only when `parallel` is above 1, and its tooltip says why while it is not. A
`Parallel` back at 1 turns `Per task` into `Mission`. The row is not drawn for a project that is not
a git repository or that a drone serves, and such a mission saves `Main`. The answer is saved as
`MissionSettings::workspace`. The host creates the workspaces and names the root of each launch in
`LaunchRequest::root`.

**A card written as a description names itself.** A draft with a description and no title is
created under a stand-in — the first line of that description, taken as plain text, cut to sixty
characters on a word boundary — and then asks the host's own assistance for a written one through
`SuggestSubject::TaskTitle`, the same facility that names a conversation. The answer arrives as an
ordinary `Suggestion` and is put on the task as an ordinary `UpdateTask`, sanitised to plain text
on the way. The stand-in is the point of the order: assistance that is switched off, unreachable,
slow or answers nothing usable leaves the card named after what the user actually wrote, and no
card is ever created called nothing.

The description and the generated title both arrive after the card does, because a `CreateTask`
carries a title and a session and nothing else, and because the id is the host's to mint. That is
also why `New task` cannot select what it asked for: the task that arrives is the one selected, and
the rest of the draft is sent the moment there is an id to send it to.

**The labels are a `kit::MultiPicker` in the toolbar, and they narrow rather than widen.** One row
per label the project actually uses, its own dot in that label's own colour; ticking two asks for
the cards carrying both — `AND`, not `OR`, unchanged from the row of pills this replaced (`T-142`).
They stack with the field.

**There is no `Show everything` on this toolbar.** It was a `ghost_button` drawn only while
`BoardState::filtering()` was true, and it vanished again the moment it was pressed — so every
control to its right, the popup toggle and the archive and the three `+` buttons, slid sideways
under the pointer each time the filter field took or lost a character. Each filter is undone where
it is set instead: the field by emptying it, a label row and `Ready only` by clicking them again,
the mission picker by its own *all missions* row. `BoardState::clear_filters()` stays, because the
behaviour it names is still what those controls do one at a time.

**A card carries the worst thing happening in its task, unless it has a colour of its own.** Its
left edge is the state the user would want to be told first: a failed sub-task beats one waiting on
a person, which beats one moving. A swatch picked on the panel overrides that and paints the edge
in that colour instead; clearing it returns the pulse. The line under the title names the agent the
task speaks through — the coordinator of a coordinated task, whoever is holding it now for any other
shape — and clicking that name opens its conversation. A task nobody has started says so, and
counts its sub-tasks instead. A comment count sits at the foot as a balloon and a number, and is
absent when there are none.

**A card draws what it has and nothing for what it has not.** Its key, its kind and its labels sit
across the top with the priority; its shape and its session sit at the foot; and every one of them
is absent when it is unset, taking its space with it. When neither the shape nor the session is set
the foot is not drawn at all, rather than a row of two absences. This is `Priority::Normal`'s rule —
the one value with no word — applied to every optional fact on the record: a board where every card
recites what it does not know says nothing.

**A mission leads the row it sits in.** A task allowed to have children and to carry a plan carries
an accent chip ahead of its key and kind, naming it in the project's own word for the level rather
than a fixed label — the project's override if it set one, else the application-wide default. A
task is a mission or it is not; nothing about the record fixes that at creation, and the panel's
Level control both promotes and demotes it the same way any other field changes.

**A mission's card counts what it has spawned.** A muted chip beside the mission chip names how
many children it has, drawn only where that count is over zero — the same absent-when-unset rule as
every other mark. Depth is capped at one: a task that already has a parent may not itself be given
one, and a task that already has children may not be made a child — together the two rules are what
removes any need to walk the tree for a cycle, and only a mission may be a parent at all. Deleting a
mission orphans its children rather than taking them with it or refusing the delete: each keeps
everything it has and simply loses the parent it named, because cascading would delete work the
user never selected and refusing would leave a board that can never be cleared.

**A task can wait on another, typed and directed, and readiness is never stored.** Prerequisites
are `references`' typed sibling: a chip list on the panel naming the tasks this one needs
to satisfy it before work should start (`kubiq_proto::mission::satisfies`: `Done`, `Abandoned`, or `InReview` with no pending `approve`, and always the task this one reviews), refused by the host for a self-reference, a task in
another project, or one that would close a cycle in the DAG — three checks `parent`'s single-level
cap never needed. Whether a task is ready, and what it is waiting on if it is not, is computed on
demand rather than written down or sent as its own fact on the record, so it can never drift from
the prerequisite list it follows (`D164`). **This is not `Status::Blocked`**: the status is what a
person or an agent says about a card, readiness is what its prerequisite graph says, and a card can
be both, one, or neither.

**A card that is not ready says so, ahead of its labels.** A muted `waits on n` chip sits first
among a not-ready card's marks and its title dims — what nobody can start on yet is the first thing
worth reading off a column. The chip is read-only; opening the task shows the same tasks by key in
full on the panel's Prerequisites and, read-only, its reverse — Blocks. The same mark, on the same
rule, draws in the Teams tasks drawer. A `Ready only` tick in the board toolbar narrows to what
qualifies, filtered alongside every other board filter, so the status bar's counts follow it too.

**A mission's panel offers its plan; an ordinary task's does not.** The affordance is drawn only for
a task carrying a `level` — a task with `level: None` has no plan and the panel offers no route to
one. Opening it raises the document over the whole window, two columns: the plan as a markdown view
with its annotation layer on — no source view, the page drawn block by block with a margin where
each row reports its threads and offers its actions — and beside it the rail of threads, plus an Export action that writes an explicit, one-shot copy into the
project's working tree at a path the user picks, never a continuous mirror. A mission nobody has
planned says so instead of reporting an error, the same way a task with no sub-tasks does.

**A mission is a task tree worked by a deterministic runner.** The parent task carries the mission's
settings (`driver`, `planner`, `worker`, `coordinator`, `parallel`, `approve`), its subtasks are linked by
prerequisites, and its **phase is the parent's status**: *Planning* is `backlog`, *Breakdown*
`ready`, *Running* `in progress`, *Paused* `blocked`, *Review* `in review`, then `done` or
`abandoned`. A planner agent writes the plan and drafts the tasks and then exits, and Kubiq's own
runner does the rest — unless the driver is `coordinator`, the one mode with a coordinator agent
(`D235`).

1. **Planning.** The user chats with the planner, which writes the plan and any detail documents
   through `kubiq-doc` (the plan, by `task_id`) and `kubiq-mission`. **Approve plan** moves to Breakdown. Open annotation
   threads show as a warning on the approval and do not block it.
2. **Breakdown.** The planner drafts the subtasks in `backlog`: prerequisites, an `approve` flag per
   task, human tasks (assigned to a person) and review tasks. The runner ignores the draft. The user
   edits it in the full view's Tasks tab; **Redo breakdown…** sends the planner a note to rewrite
   it. **Start mission** moves the subtasks to `ready`, the parent to `in progress` and the planner
   exits.
3. **Running.** A task is ready when every prerequisite is satisfied (`done`, or `in review` with
   `approve` off), it is assigned to no person and not started. Under `auto` the runner starts ready
   tasks until `parallel` workers are live, launching the mission's `worker` (or the task's
   `assigned_to` definition) with the task, the guidance and the plan in its prompt; under `manual`
   they wait under *Next*, each with a start button. Under `coordinator` they wait under *Next* too,
   and **Start mission** opens the mission's coordinator agent — the `coordinator` definition (by
   default the one tagged coordinator, else planner), or an open agent assigned in Settings, which
   is re-assigned to the mission and given the brief (only an agent started with `kubiq-mission`
   and `manage-kubiq-tasks` can be assigned; replacing it stops the old one). It reads
   `mission_overview` and starts tasks with `start_task`, which only it may call and only while
   the mission runs. Whenever a task changes column, becomes ready, loses its worker or cannot be
   started, or the phase moves, a *Mission update* is written to the mission's coordinator inbox
   and given to it as its next turn; a coordinator that has stopped is revived with every update it
   missed. While Running without a live coordinator, Needs you shows **Coordinator stopped** with
   **Start coordinator**, which carries the waiting updates too. A worker moves its task to `in review`: with
   `approve` off the task counts as satisfied, with it on the task waits for **Confirm** (`done`) or
   **Reject…** (the feedback is recorded as a comment and sent to the live worker as its next turn,
   or, when the worker is gone, rides the retry prompt). A worker that exits with its task still
   `in progress` shows **⚠ worker gone** and **Retry**: no cap, no automatic retry.
4. **Human and review tasks.** A task assigned to a person is never started: it shows in Needs you
   with **Done** or **Fail…**, and a fail sends its feedback to the task it reviews. A task assigned
   to a reviewer agent and placed after the task it reviews (`review_of`) launches a reviewer, which
   closes through `submit_review`: a pass closes the review, a fail sends its findings to the
   reviewed task and puts it back in progress. After two consecutive automatic fails the reviewed
   task stops looping and lands in Needs you with **Confirm anyway**.
5. **Review.** When no subtask is `backlog`, `ready` or `in progress` and no approval is pending,
   the parent moves to `in review`. **Run agent review** starts a reviewer over the plan and the
   mission's diff (its findings become a comment and fix tasks, which send the mission back to
   Running), **Reject…** replans with the feedback as the note, **Mark reviewed** moves to `done`.
   Neither review starts by itself.
6. **Steering.** *Chat* on a Running row talks to one worker. A task that has not started is an
   ordinary task: editing its text, `approve`, prerequisites or assignee, adding or abandoning
   tasks, all apply because the runner reads a task when it starts it. **Guidance** appends a note
   to the guidance document, a mission document that every worker started afterwards reads in its prompt;
   *also send to running workers* delivers it as a message too. **Pause** starts nothing new and
   lets the running workers finish. **Replan** pauses, resumes the planner with the plan, the board
   state and a note, and returns through Breakdown, which marks what was added, changed or
   abandoned; **Start mission** resumes.
7. **App restart.** The state is the board plus the documents, so only the agents are lost. The
   runner resumes by itself and marks each task left `in progress` with no live worker as gone;
   nothing restarts on its own. A planner that stopped in Planning or Breakdown shows **Resume
   planner**, which revives its conversation with *Kubiq restarted. Read the plan and the mission
   state, and continue.*
8. **Abandon** stops the mission's workers and sets open subtasks and the parent to `abandoned`;
   **Complete** (the `⋯` menu, any phase) is **Mark reviewed**.

**Needs you is the one list of what waits on the user**, derived by the host on every pass
(`MissionSnapshot::needs_you`): the planner is asking, plan ready, tasks drafted, planner stopped,
task awaiting approval, human task ready, worker gone, agent review failed twice, a worker's
permission request, the next ready task (`manual` and `coordinator`), coordinator stopped and
mission ready for review, each with its
own actions.

**A mission's side panel is the cockpit**, opened from the task panel's *Open mission* row or the
`+` menu's *Missions* list. `PanelKind::Mission(TaskId)` is `Free`-class and homed to the right
region, the same as a chat tab, and several may be open at once. Above a fixed top — the mission
term, the key and title, a **phase stepper** (display only, no click-to-move) and a segmented
progress bar over the children by work state beside the **driver switch**, usable mid-run — four
**sections** scroll as one region: *Needs you*, *Running* (one row per live worker: task, elapsed
time, *Chat*), *Next* (under `manual` and `coordinator`) and *Documents* (the plan with its open-thread count,
the guidance document and the mission's documents, each opening the existing document surface). **Every
count and segment of the bar is a filter toggle** that opens the full view on its Tasks tab, filtered
to that state. In **Breakdown** the middle shows the drafted task list and **Start mission** instead
of Running and Next. A fixed **guidance composer** sits at the foot, with its *running* tick. The
`⋯` menu offers *Pause / Resume*, *Replan*, *Open on board*, *Complete* and *Abandon*; every row is
drawn, and one that means nothing in the current phase is dead with a tooltip saying why. **A
mission with a workspace shows it.** The stepper's line ends in a chip, `⎇ kubiq/<slug>`, for the
workspace bound to the mission (`WorkspaceBinding::Mission`, read from the catalogue). A click
switches the window to that workspace. In **Review** the panel draws the hand-off row of that
workspace under the stepper: `<branch> · N ahead, M behind <base> · clean|K changes`, Copy branch
name, Open in main and the `.kubiq/` warning. Merge-back is a hand-off, never a tool.

**Every section opens and shuts on its own, and a mission remembers its own shape** (T-184).
`kit::disclosure` draws each section's bar and `AppState::toggle_mission_section` flips
`state::mission::MissionView::shut_sections`, a `HashMap<TaskId, HashSet<MissionSection>>` keyed by
the parent task, so two side panels open on different missions never share a shape. This is
UI-local persistence, not a wire message.

**Every "say why" gesture goes through one note dialog** (`ui/mission/note.rs`, `NoteKind`): a
textarea and Send for *Reject…* and *Fail…* on a task and for *Replan…*, *Redo breakdown…* and the
mission-level *Reject…*.

**The task panel and the card show the mission's work.** A card gains a mission chip on a child
(`⬡ T-200`), `waits on n`, `✋` for `approve`, `👤` for a human task and `⚠ worker gone`. The task
detail has one **Mission** block: the approve toggle, **+ Agent review** and **+ Human review** (each
adds a review subtask that depends on this task), **Confirm** / **Reject…** on an `in review` task
with `approve` on, **Retry** on a task whose worker is gone, and **Done** / **Fail…** on a human
task.

**A task's work state is derived, never stored, and is not its `Status`.**
`WorkProjection::work_state` reads a task's `Status`, whether `TaskRecord::ready` calls it ready,
and whether any agent is assigned to it, into one `WorkState` — `Blocked`, `Waiting`, `Ready`,
`InProgress`, `InReview`, `Done` or `Abandoned` — the same reading the mission surfaces draw their
colour from. `ui::work::work_state_colour`/`work_state_soft` are the one place the value becomes a
colour, both theme tokens.

**The full view is one view state, drawn in two shapes.** `state::mission::MissionView` — which tab
is on screen, the WBS zoom and selection, the work-state filter and the History filter — is read by
both a `Layer::Mission` modal, raised by the side panel's `⤢` outside IDE mode, and a
`PanelKind::MissionView(TaskId)` document tab in the centre region, which `⤢` opens directly in IDE
mode. *Open as tab*, on the modal, moves the view into the tab rather than copying it. There are
five tabs: **Overview** (the brief, the phase history, counts per state that filter Tasks, the full
Needs you list), **Tasks** (the prerequisite graph with a Graph/Table toggle; in Breakdown this is
where the draft is edited), **Plan & docs** (the plan with its annotations, the document list,
*Approve plan* and *Replan*), **History** and **Settings** (the five mission fields, each one
`SetMissionField`, each described in a sentence).

**History is computed, not stored.** `LoadHistory` asks the host for one merged, newest-first read
of what already exists: the parent's and the subtasks' comments (the runner writes one `RunEvent`
comment per transition — spawned, finished, rejected, retried, confirmed, a verdict, guidance), their
status changes, the plan's revision log and the guidance document. The tab filters it by `HistoryKind`. No
journal file exists; an event with no record gets a runner comment, not a store.

**The Tasks tab is a topological layering, drawn with the Teams canvas rather than a graph engine of
its own.** `state::wbs::layers` knows nothing about pixels: a task's level is one past the deepest
prerequisite it names *inside the mission*, so level 0 is what can start now, and the critical path
is the longest chain by hops. `ui::mission::wbs` turns that into a picture out of `kit::blocks` and
`kit::canvas`: a `Fence` per level, a `blocks::block` per task in its work-state colour, a
`Board::link` curve per prerequisite. A *Table* toggle says the same thing in columns, and both
shapes honour `MissionView::state_filter`. A mission with no prerequisites is one level holding
every task, and a prerequisite outside the mission makes its task a root. Selecting a node opens
**the board's own** `ui/board/detail.rs` beside the graph, so a task is edited here exactly as on the
board; editing a prerequisite by dragging an edge is not built.

**The board's toolbar carries a second filter, one mission at a time (M27).** A single-choice
`kit::Picker`, `All tasks` plus every mission not `Done`/`Abandoned` first and the closed ones last
and dimmed but still pickable, stacks with the text filter and `Ready only` — all three ANDed in
`BoardState::matches` — and the status bar's counts follow. A mission card's own *Show only this
mission* row sets the same filter. It is saved with the board's view state per project (`T-169`)
and cleared rather than left pointing at nothing when the mission it names is deleted or demoted
off `Level::Mission`.

**The plan surface is a markdown view with its annotation layer on** (T-302). The page is an
`MdView` — the same view a markdown tab's preview is: one row per root block of the `kubiq_md`
parse, virtualized, with its own minimap and heading navigator — and the annotation layer draws in
its margins without moving a line of text. Every row with threads carries a **count marker** in the
far margin, in the open colour while any thread on it is still asking and the resolved colour once
all are settled, with the flags standing on its open threads beside it. Clicking a row selects it,
and **the selected row gets the action stack**: `⚑` (a mark menu — Agent, Todo, Question), `✓` or
`↺` (resolve the row's open thread, or reopen a settled one), `+` (a new thread), `●` (a highlight
menu — five colours and Clear) and, while Edit is on, `✎`. **A highlight colours a block
independent of any thread** and shows as a dot in the left margin in every layout that draws the
view. The view decides nothing: each control is an intent the window acts on, and the margin
redraws from what the host answers. The chrome above the page carries the heading navigator (the
view's own jump popover), the Edit chip and the minimap toggle — `UiSettings::md_minimap`, shared
with every markdown view and docked by `UiSettings::md_minimap_side`. The page's text selects one
block at a time and copies with Cmd+C, and its code fences and tables expand to a full-window dialog,
as in every markdown view (`_docs/features/workbench-ide.md`); a selection quotes into no new thread
(`G406`).

**Two block models meet in the margin.** The host indexes the document into `PlanBlock`s and owns
their ids; the view lays out `kubiq_md` rows. A host block belongs to the row holding the start of
its text, so a row can carry several — a list is one row and each item a block — and a row sums the
threads of every block in it. A new thread on a row is about the row's first block; a highlight on
a row colours every block in it; marking a row flips the mark on its focused thread, else its
first, and on a row with no thread opens the composer with the mark preset, so marking never posts
an empty thread. A block typed since the last save has no host id yet, and the surface says to save
first rather than posting a thread that would be orphaned on arrival (`D203`). Frontmatter is a
block kind in the host's index (T-154, `kubiq_proto::blocks::options`), so a thread anchors on it
like on any other block.

**A source edit no longer warns about annotations that do not exist** (T-183). Two independent
changes. First, `AppState::has_annotations()` — what the header's annotation dot and the
source-mode warning both read — no longer answers from the sidecar's mere presence in the
project's tree. **The sidecar is written only while it carries content, and is removed once it
stops** (`Plans::write_sidecar`, `PlanSidecar::has_content()`): a thread, open or resolved, a block
colour, a recorded revision or history entry, an agent binding or auto-send. The block index alone
never creates the file. It is still kept in memory (`Plans::minted`, keyed by the body it was minted
from), because `BlockId`s have to hold between separate calls: `annotation_list()` mints one from the
body when nothing is on disk yet, and the `AnnotatePlan` that follows must find the same ids; a
document merely opened in the annotation surface, or block-edited once, leaves nothing on disk. A
save's revision watermark and its provenance layer are content, so `Plans::save()`'s conflict
arbitration is still only real because a second call reads back what the first one wrote. Presence
was never an honest signal of a thread, so the fix is on the read side: a document actually open in the annotation
surface still answers from its own loaded threads, exactly as before; one that is not — which a
tab showing raw source always is, since that is exactly what closes it
(`AppState::close_file_document`, T-124) — now answers from `AppState::annotation_hints`, a
per-project `HashMap<rel_path, bool>` the real count from `Message::PlanAnnotations` is written
into (`app/wire.rs`) whenever it names a file document, whether or not that document is still the
one open below. A path this window has never asked the host about this session falls through to
the old presence check, which is not this bug — nothing has written an empty sidecar for a file
nobody has touched yet. The cost kept: a background save's annotations changing while a *different*
tab on the same file sits in raw source, unopened in the surface, is not heard until the surface
reopens, since `PlanAnnotationsChanged` only re-asks for the document currently open
(`AppState::reload_plan_annotations`) — an under-read rather than the over-read this fixes, and the
narrower failure of the two. Second, `DocumentEditor::track_updates` is a per-document checkbox in
the rail's header ("Track changes"), not a global setting: `false` by default for a file document,
`true` for a plan or a mission document, on the reading that telling an agent's lines from a
human's is core to the surface a plan opens into and beside the point for most ordinary markdown.
It gates `AppState::ask_for_plan_changes` — the request behind `ListPlanChanges` and the footer's
line counts — and nothing on the wire carries it; this half is independent of the warning fix
above, a purely local choice about what the surface asks for.

**The plan is written here, not only read — one block at a time.** With Edit on, double-clicking
a block (or the selected row's `✎`) swaps it for a raw-markdown field in place; committing writes it
back into the document's buffer, and the dialog saves at once, as an ordinary whole-document
`SavePlan` — the host re-indexes from that single write, an edit that has become several blocks
simply becomes several blocks, and the threads stay on the block they were about wherever the block
matching still recognises it. The view reparses the buffer itself, so the page shows the edit before
the host answers. In a markdown tab the same commit is an edit to the tab, saved the way every tab
is. ⌘S and the
Save button send `SavePlan` with the whole
buffer; the host answers with the document it stored, which is what settles the surface clean. An
edit is never thrown away to win a race: a plan that changed elsewhere — another window's save, an
agent's `write_doc` — while the buffer held an unsaved edit keeps the edit and says the other copy
moved, and Escape over unsaved work asks once before discarding. **Nor does a stale buffer replace
the newer copy without being told to.** The buffer holds the `revision` of the body it was seeded
from; when the host has moved past it, the first Save writes nothing — it names who moved the copy
and which revision, the button becomes *Overwrite*, and the second press sends. Every character
typed survives the question, and a further save landing under it asks again, because one
confirmation covers one revision. **The lock itself is the host's**: every `SavePlan` names the
revision it expects to replace, and a save made against one the plan has moved past is refused with
`PlanConflict` and writes nothing. So a save landing between the question and the confirming press
is refused rather than overwritten, and two windows both confirming an overwrite cannot both win —
the second is told where the plan now stands and asks its user again. What the confirmation decides
is only *which* revision this window is willing to replace: the one it was seeded from, or the newer
one it has been shown. There is no force flag on the wire and a determined user still gets there,
one honest expectation at a time. The `/` menu of markdown the planner types over and over — a
heading, a step, a checklist item, a table — belongs to the document buffer's completion provider,
so with no source view on screen there is nowhere to type it: `G333`.

**The surface still asks which lines a human wrote and which the agent did.** Every body the host
states is followed by a `ListPlanChanges` with no watermark — the whole history, which is what makes
a plan an agent wrote from nothing read as agent lines throughout with the human's edits standing
out against them — and the footer counts what changed beside the saved/unsaved word: lines added,
removed and modified, how many blocks were touched, with a dot for each origin that is actually
there. Counts, not a report: the revision split `PlanChangeStats` also carries stays off the status
line. **The per-line runs have no mark on the page** (`G332`): the footer's counts are the whole of
what is drawn.

**The threads live in the rail beside the page, never inline in it.** The rail is a chat-like
list in document order — by row, then by age — virtualized (T-152), with resolved threads behind a
count until asked for. Every thread is collapsed to its block's first line, its comment count and
state, its mark badges and its first comment on one line, **except the focused one**, which is
expanded: every comment, a chip per mark to flip it, Resolve, and Reply. **The focus follows the
page**: as the reader scrolls, it moves to the first open thread on a row on screen, and keeps the
current one while its row is still visible; clicking a collapsed thread, or a row's count marker,
focuses it and scrolls its block into view. A resolved thread is always drawn collapsed, with
Reopen. A fresh thread is written in the composer at the rail's foot, which names the block and
carries its own mark chips and — like a reply — an **"@agent" toggle** that addresses the comment to
the agent, as a leading `@agent` in the text does; the tag itself is not posted. **The toggle is
sticky** — it stays as the user left it across posts, cancels and new threads, per open document.
Each comment shows who wrote it — an agent's on the agent's own ground, in its own ink — and a `→ agent` badge when it
was addressed to one. **The user's own comments offer Edit**, which swaps the text for the composer
field seeded with it and sends `EditAnnotationComment` (never queued for the agent; an `edited`
marker shows, the timestamp does not). Resolving or reopening is offered to anyone looking, not gated to whoever
opened the thread.
**A thread that has lost its block is marked, never dropped**: an orphan banner says so, and the
thread keeps its replies and its state exactly as they were, because a passage rewritten out of
existence is not the same fact as an answered question. An agent answers what the user opened
through the `kubiq-doc` MCP server's `list_annotations`, `reply_annotation` and
`resolve_annotation` with the plan named by `task_id`, and opens one with `annotate_doc` (anchored by
a unique quote or a block id, optional marks, author Agent).
**Any markdown file in the project is the same collaboration** (T-348): the same `kubiq-doc` tools
take a project-relative `path` instead of a `task_id` — exactly one of the two, never both
(`D229`) — `list_annotated_docs` (the files carrying open threads), `read_doc`, `write_doc`,
`doc_changes`, `list_annotations`, `annotate_doc`, `reply_annotation`, `resolve_annotation`. An
agent edits an annotated file through `write_doc`, so the threads re-anchor; an edit made outside it
leaves the block index as it was until the next save.
**An agent's write never clobbers the user's newer text** (`D208`). The host remembers the body each
agent last read (`read_doc`) or wrote, and a `write_doc` over a document
that moved since is a three-way merge (`Handle::agent_save`, `kubiq_proto::merge`): disjoint edits all
land; where both changed the same words the user's text is kept and the agent's version becomes a
thread on that block, authored by the agent, and the tool result says so (`conflicts.threads`); a
result that is not what the agent sent carries `merged: true` and a note to read again. A tab save of
an annotated markdown file is written by the coordinator under the same lock and stamped as the
user's, so a window-side conflict is attributed by provenance. The
merge is text only — a block the user split is just lines — and after any save a thread whose
`quote` sits in another block (the other half of a split) follows it there, and an orphan whose
quote survives is brought back — only when exactly one block holds the quote. Blocks also carry an
in-memory **lineage code** minted by the host (`AAB`, and `AAB.AA`/`AAB.AB` once split, `D208`); a
thread on a split block follows it into the part holding its quote, and `read_doc` and
`list_annotations` show the codes. With nothing on record (a host restart), `expected_revision` guards
the write as before. A markdown tab open in annotation mode follows the file live and saves itself
([`workbench-ide.md`](./workbench-ide.md)); the stale banner is a plan or mission document's alone.
**Only the user resolves a thread** (`D208`). An agent's `resolve_annotation` proposes: the thread
stays open with its `review` flag set ("awaiting your review" in the rail) and the agent's `note`
as its comment, and is not queued for the agent again; the expanded thread offers **Accept**
(resolves, clearing the flag) and **Reopen** (reopens, and a reply addressed to the agent says it
needs more work, which queues it back). The user reaches a file's annotation mode from
its tab's `Annotation` layout or the explorer's **Open in annotation mode** (offered on any `.md`
row), and the rail's **Agent** button opens the agent menu, whose *New agent…* row opens the New agent form aimed at the chat dock, with
`kubiq-doc` and `kubiq-ask` ticked and an opening turn naming the file — the user still picks the
harness and presses Start.
**A document may be bound to one agent** (T-354, `D207`); an agent may own many. The binding and
an `auto_send` switch live in the document's sidecar and ride on every annotation snapshot. An agent
finds its own with `kubiq-doc`'s `list_my_docs`; another agent's `write_doc`, `annotate_doc`,
`reply_annotation` or `resolve_annotation` on a bound document or plan (and `kubiq-mission`'s
`write_document`) is refused with the owner named and an instruction to
ask the user, and the windows are told so they can offer to reassign it. The check keeps
cooperating agents apart; it is not a security boundary, since an agent's own file tools still
reach the file. `list_annotations` shows each comment's `id` and `edited_at` — the
user may edit their own comments, never an agent's.
**What the user says is queued for the agent it goes to** (T-303, T-354): every user annotation or
reply on a bound document with `auto_send` on. With it off nothing goes on its own, addressed to
`Agent` or not: the threads wait on the document, and the header's **Ask agent (n)** — shown
whenever a bound document has open threads ending on the user's comment and `auto_send` is off —
sends them all in one prompt. On an unbound plan or mission document
an addressed comment goes to the mission's planner, else the task's assignee. An unbound file
document, a refused mutation or nobody to tell delivers nothing; the comment and its Agent mark
stand either way. The host keeps **at most one pending prompt per agent**, merging every new thread
into it, and delivers it the moment the agent is live, takes input and is between turns — at once
for an idle agent, at the end of the turn for a busy one. One not running is started by the host,
as its window's Resume would, and gets the prompt once it is up; one no window owns, or a one-shot
harness, waits until it runs. Up to three threads are inlined with their
annotation ids and comments; more are named by id with an instruction to fetch them with
`list_annotations`. The document's path is left out when every thread is on the document the agent
was last sent in its current conversation; several documents name each thread's own. The prompt is
written from the document as it reads at delivery — an edited comment as edited, a thread resolved
meanwhile left out — and is also written to the agent's thread row. The queue lives in the host's memory and is lost on restart.

**The task panel reports one task whole, and edits it in place.** Where it has got to and how much
it matters share the top line, the first written where a column is named and the second right up
against the other edge, because those are the two questions asked of a card before any other. Under
them the facts that identify it — its key, whether it is a mission, its parent, its kind, its
complexity, who it is assigned to, the issue it stands for, its labels, what it references, what it
waits on and what waits on it, and what is attached to it — then
its description, then every sub-task with the agent that has it and where that has got to. Ticking
a sub-task is a change to the task rather than to the view of it; unticking lands on idle, because
nothing here can know what its owner would go back to doing. **A sub-task nobody has picked up says
nothing about its state**: idle is the absence of news, and a list that writes it out once per line
is a list that has to be read to find the one line that is not idle. Under the sub-tasks, every
comment in the order it was left. A comment typed here is authored `user`; one an agent posts
through a tool is authored `agent`. One of a plugin reads `plugin · <name>` in the warning ink, and an
agent that reads the task is told that it is not the user's word. Sub-task titles and comment bodies are drawn as Markdown (read-only); the fields that add or
rename them are auto-growing textareas where Enter is a newline and ⌘⏎ (⌃⏎ off macOS) submits, like the description.

**The panel hides what a task has nothing to say about.** A full row of facts drawn on a task that
carries none of them is a vertical run of `no link`, `no parent`, `blocks nothing` — placeholders
between the reader and the few facts that are filled in. So the panel's own bar carries an eye
beside its close: hidden is where every start finds it, showing is remembered for as long as the
window is open, and the answer is one for every task opened rather than one per task, because the
run of placeholders is a way of reading rather than a property of the record. It is not written to
disk — a sitting's choice, and hidden is the posture worth beginning each one in. In the popup shape
the same eye draws in `kit::modal_sized`'s header, through the actions slot the modal takes beside
its dismiss (`T-263`, `G375`) — the docked panel's own bar is what builds it either way,
`detail::empty_fields_toggle()`, so there is one control rather than a second copy kept in step.
**A fact with a
value always draws**, whatever the eye says, so nothing a task holds can be put out of reach by it;
what hides when empty is the link, the parent, who it is assigned to, the labels, the references,
the prerequisites, what it blocks, the attachments, the colour and who is on it now. The key, the
level, the kind, the complexity, the status and priority line and the description stay whether or
not they are filled, because `not set` is a real choice on each and hiding the control would leave
no way to make it. A locked field on a pull-only task hides on the same rule as any other, and the
notice that says why the task is locked never does.

**The shape and the session are at the foot, and both may be unset.** They describe how the work will
be done rather than what it is, which is the last thing looked at and the first thing not yet
decided — and neither drives anything live yet. A shape nobody chose is nothing, not `DIRECT`: `not
set` is a pill in the row beside the three, the way handing a task to no session at all is a row in
that picker rather than an absence the user has to find the way back to. The session picker
has the branch of the workspace bound to the task beside it, when the task has one.

**A task can have a workspace of its own** (`D252`, by hand). A card ends its last line
with **Create workspace** (`⎇+`, tooltip *Create workspace*). It sends `CreateWorkspace` for a new
branch `kubiq/<key-or-short-id>-<slug(title)>`, bound to the task, and the window switches to the
new workspace when the host answers. A task with a bound workspace shows its branch on a line of the
card instead, and a click on it is **Open workspace**. The detail footer has the same two actions on
a line of their own. A Create on its way shows a loading line, and the host's refusal shows under
it. A task **in review** with a bound workspace shows the hand-off row there, with Open workspace
under it. A named board, a mission parent, a done or abandoned task and a project that cannot have
linked workspaces offer no Create.

**The form edits everything about a task except where it has got to.** Its title, its description,
its priority, its key, its level, its parent, its kind, its complexity, who it is assigned to, its
link, its labels, its references, its prerequisites, its colour, its shape and its session, its
sub-tasks — added at
the foot of the list, renamed in place, ticked and removed — and a comment left at the foot of that
list. Priority, kind, complexity and shape are rows of pills, which are the report and the control
at once because each has a handful of fixed values; level is a single switch rather than a row,
because a task either is a mission or it is not, and there is no third value to choose between; who
it is assigned to is free text, like a key or a link — there is no roster to pick from; the colour
is a row of swatches behind a `none`; the session and the parent are pickers, because both lists are
as long as the project itself and grow with it — the parent's offers only what the task could
legally be given, a mission with no parent of its own; references are a chip list with a `+` that
opens the same idiom, offering every other task not already held, because a reference is symmetric
and untyped and carries no rule beyond not naming the task itself or one it already holds.
Prerequisites are the same chip list on `references`' idiom, but typed and directed, offering only
what would not make the task itself or a cycle; what blocks it — the reverse — is the same idiom
again, but with no `+` and no dismiss, because it is derived rather than held.

**A task's attachments are stored, and a conversation's are not.** That one difference is the whole
design: a chat's attachment is folded into the prompt as `@path` at send and dies with the draft,
while a task's lives on the record, survives a restart and is read back by an agent that never saw
the interface. So the panel's attachment row draws what the record says and nothing local — every
add and every drop is a message, and the chips come back on the answer. A chip names the file, opens
it on a click, and is drawn in the accent when it points into the knowledge base, because *attached
from the KB* is the one thing about an attachment its file name cannot say. Two controls add one:
`+` raises the file picker, and the clipboard control takes what is on the pasteboard — a copied
file by its path, a screenshot written into `.kubiq/pasted/` first, exactly as a composer's paste
does it.

**The attachment picker is the one that offers two key spaces at once.** A task may point at a
project file or at a knowledge-base document, so the dialog carries the explorer's forest with the
knowledge base beside it as one more root, each row under it already carrying the
`kb:{source}:{path}` address the record stores. The picker itself learns nothing — it is told a path
is a path, the way it is told the explorer's are project-relative and a host browse's are absolute.
It asks for files only, unlike the composer's `+`: a folder here is the way to the documents under
it, and picking one would let the container rows, which name no document, reach a record. **The
chat's own attach picker still offers the project only** — the same dialog, one forest short — which
is a card of its own rather than something this one changed.

**A dead target is struck through, not dropped.** The host never resolves `Attachment::target` —
it stays an opaque string on the record, project-relative path or `kb:{source}:{path}` address
alike — so telling a live target from a dead one is the panel's own question, asked fresh every
time the chip is drawn, against the explorer forest and the knowledge base this window already
holds. A target neither tree currently names reads dead: faint, struck through, and a click opens
nothing rather than an editor tab that would just fail to fill. But "not in the part of the tree
this window has looked at" is a weaker claim than "does not exist" — the explorer lists a folder
only on request and the knowledge base's source list may not have answered yet — so a target below
a folder nobody has expanded, or in a source that has not loaded, draws exactly as a live one does.
False dead is the failure this rules out; a dead target this window has not yet caught is the cost,
and the trade is deliberate (`T-84`).

**A label is named once and offered ever after.** Adding one lists every label the project already
uses before offering to make a new one, because two cards spelled `infra` and `Infra` are two labels
and neither filter finds both. A new label is a name and one of the swatches a project is identified
by — the same sixteen, so the board and the picker read in one vocabulary. The suggestions are
derived from the cards themselves; there is no list of labels kept anywhere, so a label stops
existing when the last card carrying it lets it go.

**The link is a string the user pastes, and nothing more.** Kubiq reads the host out of it to pick a
glyph — Azure DevOps, Jira, GitHub, or a plain link for anything else — and never fetches it, parses
it or keeps anything in step with it. A task standing for an issue somewhere else is a fact worth
writing down long before Kubiq could do anything with it.

**A task's key is the one a human says out loud.** Every task already has an id; nobody can read it.
The key is the user's own — `UBQ-123`, `#4711`, whatever their tracker calls it — and `key:` in the
filter finds a card by it. A task created with none gets `T-<n>` instead, one past the highest
`T-<n>` already in the project, so a card is never without one to say out loud; clearing the field
in the form is still how a task goes back to having none.

**One field is open at a time.** The panel is a report first, and a panel where every field is a
text box has stopped reporting. A field opens on a click and closes on a commit.

**Enter or the ✓ commits, the ✕ discards, and losing focus does neither** — the field stays open.
A blur fires before the click that caused it, so a field that committed on blur could not be
cancelled by the button beside it. Selecting another card discards as well, because the field was
about the card it was typed on.

**An empty title is refused where it was typed and never sent.** It is a slip rather than an
intention — the posture Send takes on an empty draft. A description may be emptied, because clearing
one is a thing to mean. And a value equal to the one the host holds sends nothing at all: the
message set is for acts, and re-asserting a title is not one.

**A status has no control.** The column a card is in is drawn on the panel and not offered there: a
column is a stage, and a card only ever changes column by being moved, so a picker for it would be a
second way to do the one thing the drag is for. A failed sub-task still marks the card `BLOCKED` as
a derived pulse, separate from the blocked column a card is filed into. This is the one place the
panel deliberately stops short of what it reports.

**Delete asks first, and a sub-task's × does not.** A task is the one thing on the panel that cannot
be retyped, so it takes the question the picker's Forget takes: the first click asks, the second
sends, and any other click on the panel withdraws it. A sub-task's title is one line, so its × goes
straight through.

**A description is Markdown, rendered by default**, with one control that swaps it for the source —
because a description is read far more often than written. The preview sits *inside* edit mode
rather than instead of it, so Save is still there and the draft is not lost, and what it renders is
the draft rather than the record: seeing what has just been typed is the point of the control. A
task with no description says so rather than dropping the section, on the rule the status bar and
the explorer's git marks both follow. On a **card** it is one mark saying a description exists and
nothing more — what a card carries is fixed, and a folded card keeps only its title and the marks it
is scanned by.

**Every change is a message, and the card says it is waiting.** Nothing on either screen writes to
the host's records: a field sends, the host answers, and the panel goes on reporting the task the
host last confirmed, so a refusal leaves nothing to unwind. A drop asks the same way, and splices
the card in the projection so a reorder is visible without waiting; the waiting mark stays until
the answer comes, so a slow host does not read as a drag that failed. The mark comes off on any
answer naming that task, the old column included, so a refusal cannot leave a card stuck on its way
somewhere. Why the interface asks rather than writing first is the state ownership rule in
[`../tech/architecture.md`](../tech/architecture.md).

**A refusal ends whatever asked for it.** What the host would not do is said on the panel, in its
own sentence rather than the project picker's, because a task that would not move is not a fact
about the catalogue and has to be said where the user was looking. It also puts the open field away,
takes the waiting mark off, gives up on selecting a `New task` that never arrived — and on the rest
of the draft that was waiting for its id — and withdraws an unanswered delete question, so nothing
is left in a state that cannot resolve. The next thing the
host confirms clears the sentence: a report about a change that did not happen is stale the moment
one does.

**The one way out of a task is the conversation.** `Open …'s chat` switches to Agents and reveals
that agent in a column, because a task the user wants to intervene in is a conversation with an
agent, and the conversation is a column. There was a second button here that pointed the graph at
whoever was doing the task; it went because the graph answers "who is doing what" and a user reading
one task is not asking that — the rail reaches the graph in one click for the user who is.

**The footer offers what the task's status asks for next** (`ui::board::detail::footer`, `T-321`).
Above its buttons, a task with a linked agent shows the **agent row**: the shared hexagon
`status_mark`, the agent's name (the task's key, once renamed), its status and `Open`. `Open` works
for an agent that is no longer loaded, which is what the row is for.

| Status | Footer |
|---|---|
| Backlog, Ready | `Assign to an agent`; `Continue with an agent` instead when the linked agent is stopped |
| In progress | `Continue with an agent` when the linked agent is stopped; nothing but `Open` while it runs |
| In review | `Complete` (moves the task to done) and `Feedback to an agent` |
| Blocked, Done, Abandoned | the agent row only |

`Open plan` and Delete stand on every status. **`Feedback to an agent`** opens the linked agent's
chat with its composer holding `Task {key} was reviewed. Feedback: `, focused and not sent
(`AppState::feedback_task_to_agent`); with nobody linked who can take it, the assignment dialog
opens with the same line after its opening prompt. **`Continue`** (`AppState::continue_task_with_agent`)
on an agent that is unloaded and still held in this window sends one `Continue working on task…`
prompt, which the host relaunches it for, and opens its chat; in any other case it is the
assignment dialog.

**`Assign to an agent`** (`AppState::assign_task_to_agent`, `T-64`) raises the same New agent modal
every other `+` in the window does — never a second dialog — and overlays three things onto it: the
board and feedback MCPs (`manage-kubiq-tasks`, `kubiq-ask`) preselected onto the checklist, two
checkboxes drawn only on this path (`NewAgentForm::for_task`, `ask_for_feedback`, `plan_mode`), and
an initial prompt (sent as the first user message, so the agent starts on its own) composed from the
task's key and both checkboxes (`state::new_agent::task_assignment_prompt`). Ticking *Ask for
feedback* tells the agent to ask when it needs to; unticked, to assume as much as it reasonably
can instead. *Plan mode* is a sentence in the prompt only — no `kubiq-doc` server is ticked for it,
since this form attaches no plan tool yet. The prompt also tells the agent to keep the task's
status and comments updated through `manage-kubiq-tasks`. A toggle recomposes the prompt; the
feedback line of a *Feedback* assignment (`NewAgentForm::prompt_suffix`) is kept across it, other
edits are not. The start is aimed at the chat surface (`NewAgentSurface::Chat`), so the agent lands
in a `Chat` tab in the right dock next to the task that named it.

**The dialog offers only task-fit agents.** The definition list is filtered to those tagged
`coordinator` or `worker`, and where none matches the list says `No agent tagged coordinator or
worker — tag one in Settings › Agent definitions.` rather than showing an empty dropdown; there is
no fallback to other definitions. **Start links and renames**: on `ConversationStarted` the window
sends `AssignAgent` for the task and renames the agent to the task's key, both before the opening
prompt.

**A copy on the board can be kept in step with its item, and a card says what that made of it.**
[`../inbox/partial/task-sources-proposal.md`](../inbox/partial/task-sources-proposal.md), `D187` and `D188` hold the
design of the synchronisation. The board shows these things, and none of them names a provider:

- **A badge on the card**, beside the link chip, when the sync layer did something worth saying.
  **`Parked`** is the one that matters and the reason the badge exists: an item whose remote lane
  the binding's lane map does not name is left in the column it landed in rather than moved to one
  nobody chose (`R9`), and without the badge the only visible fact is that the card did not move.
  `Drifted`, `Conflict` and `Unlinked` wear the same shape, and a drifted card names the fields
  that differ on its hover (`D188`). **A card merely in step draws nothing** — the ordinary case is
  not news, and a dot on every synced card is a dot nobody reads. A card whose item line already
  shows the difference draws no badge.
- **A task from a pull-only binding is read-only on the board** (`T-229`). The binding says the
  direction and the link row says the task is one of the binding's, so **pull-only is a property of
  the pair**: a task with no link row is nobody's copy and stays fully editable even in a project
  bound pull only, and an `Unlinked` row is a task the remote let go of (`R9`) — exactly when it
  becomes the user's own again. The question is asked of the *saved* binding, never of the settings
  page's unsaved draft: a page left on `Two-way` without a Save must not unlock a field the next
  pass would still refuse to push. **Which fields are locked is `outbound::FIELDS`, not a guess** —
  title, description, status, labels, assignee, kind, priority, key and link. `checklist` and
  `comments` sit outside that table by the sync pass's own decision, so sub-tasks and comments stay
  Kubiq's own annotations and stay editable; so do shape, level, complexity, colour, session,
  parent, references, prerequisites and attachments, which the remote has never heard of. A locked
  field is **inert rather than refused**: no click, no hover, no text cursor, and the reason in its
  tooltip, as a muted note — with the whole sentence said once over the
  panel rather than beside each field. **The card cannot be dragged**, because a column is the
  remote's lane and a drag is a status write; it still takes a drop, since filing another card in
  front of it is not a write to it, and a `pull only` chip beside the link chip says why it will
  not move. A field left mid-edit when the task locks falls straight back to reporting and its
  uncommitted draft goes with it, the same thing leaving the project already does to one. The draw
  path refuses by drawing no control and `app/board.rs` refuses the write a second time, so no
  route that skipped the control gets round it.
- **A status item in the board's strip**, drawn only when the project is bound: the state, the last
  pass, how many tasks differ, the failure when there is one, and a click that runs a pass now. It
  is drawn first in the strip because it qualifies every count after it — a stale board's numbers
  are stale numbers.
- **An import dialog**, over the board or over the copy settings: everything the binding's filter
  currently offers, with what is already linked marked and untickable. **Nothing becomes a task
  that a person did not tick** (`R12`) — the filter governs what is *offered*, never what is
  created — and `cmd-alt-i` raises it while `cmd-alt-r` runs a pass. Both do nothing at all on an
  unbound project.
- **A copy settings page** for each project provider, from **Edit** under *Copies* on the Ways to
  work page. It holds the filter fields that the provider declares, a **Test**, the lane, kind and
  priority maps, the direction, the authority switch and the interval. It saves as a draft form.
- **A drift overview** on that page, under the authority switch (`D188`): one row per field whose
  two sides disagree, carrying **both values**, which way the switch settles it, and a **Push** /
  **Pull** pair per row over **Push all** / **Pull all**. A row that settles nowhere is one the
  provider will not take a write for, and says so.

### Project providers

**A project provider is a remote project that a Kubiq project works with.** It is a repository at
GitHub, a board at Trello, or a project at another service that an edition registers. A project can
have several, and two can be of the same kind. Each names a connection, and it has a name and a
colour of its own.

**A provider has two halves.** The tracker half gives work items, and the forge half gives pull
requests and their checks. GitHub has both, and Trello has the tracker only. What the forge half does
is in [`workbench-git.md`](./workbench-git.md). A provider that is still a draft gives nothing.

**A remote item is not a task.** An item is read from its provider and is drawn live. Nothing copies
it to the board, and nothing keeps a second value of its title, its state or its assignee (`D303`). A
task appears only when a person works on an item in a way that needs one.

**Each item has a role, which its type gives it.** `Task` is work, `Step` is a part of a task,
`Group` holds other items, and `Hidden` is not drawn. The settings of the provider can change the
role of each type.

**Each state has a category**: `Proposed`, `Active`, `Review`, `Done` or `Dropped`. The provider's
own word stays on screen, and the category is what Kubiq compares. A tracker that has only open and
closed gives no `Active` state. The settings can name a label for a state. Without one, Kubiq derives
`Active` from a workspace of the item, and `Review` from its open pull request.

**What a user can do is known before the click.** The host joins three things: what the provider can
do, what the provider refused to this account before, and the item. An action is absent, denied with a
reason, asked about, or allowed. A refusal is remembered until the credential changes.

**Kubiq asks before it changes the item of another person.** The setting of the provider is `Ask` or
`Never`. A comment, a new item, a link and a pull request never ask, because they leave the item as
its owner made it. The host refuses a write that needs a yes and has none (`D304`).

**An item with an unknown owner always asks.** `Facts::people_read` says that the provider read who
has the item. Without it, an empty list of people does not mean that the item is free. A change asks
also when the setting is `Never`.

**A dialog answers for the owner that the user saw.** A verb reads the item again. When the owner is
another one, the answer does not hold. An answer never lifts a refusal.

**A write goes to the provider first.** The host reads the item again after the write, and only then
does the screen change. A change that somebody else made first is refused as a conflict. A write of
more than one call can stop after its first call. The host then reads the item again, and reports the
refusal.

**A list shows the last good answer.** When a provider does not answer, its rows stay on screen with
their time and the reason. Several providers answer one by one, so a slow one does not hold the
others. An item that two providers of one container give is drawn once.

**Work on this makes what is missing and repairs the rest.** The local part comes first: a branch, a
workspace on it, and a mission where the way needs one. Then each change to the item goes on its own,
such as the assignee and the state. Each part answers with one sentence. A part that fails does not
stop the next one and undoes nothing. So the verb can run again and completes the work. The window
sends the owners that it showed. The host compares them with the owners of the item before each change,
all of them and by id. When they differ, a change that asks is refused.

**An edit of an item never replaces a value that the user did not see.** The window says which version of
the item it shows. So do the dialogs of the verbs and the table of a copy. When the same field changed
since, the change is refused, and the window shows the new value. A difference is settled only while the
item has the value beside the button. A text that is in its field keeps the version that it began with.

**There are three ways to work on an item:**

- **Live**: a workspace for the item, and no task. The item itself is the task.
- **Local steps**: a workspace and a mission. The steps of the mission are local tasks. This is the
  default. The steps that the item has are the first draft of the plan.
- **Copy**: a task with the values of the item, and no workspace.

A mission is not made when the item has no workspace, because its agents would work among the user's
own changes. **Break it down** is the second way, with no change to the item.

**The steps of a mission can also be child items.** The setting `steps` of the project is
`Disposable` or `Upstream`. With `Upstream`, a step gets a child item once the breakdown is approved,
and a step that is done closes its child. A child with the title of the step is used, so no second one
is made. A refusal is a comment on the mission, and the mission goes on. A provider whose steps are
checks has no child items, so the steps stay in Kubiq. These rules limit the work on child items:

- A closed child with the title of a step is used only when the step is done too.
- When the provider counts more child items than it shows, and the child of a step is not in the list,
  Kubiq makes no child and does not say that the step was closed.
- The child of an abandoned step stays open, and a comment on the mission names it.
- **Finish** names the child items that stay open.

**Kubiq asks for a child item one time.** It writes a mark in `tasksrc.toml` before the call. The mark
stays when the answer is lost, or is a refusal that does not say that nothing was made. It goes when the
failure came before the request for the child. When the provider does not answer or asks to wait, the
other steps wait for the next change of the mission. With a mark, Kubiq then
links a child that it finds, and makes none. A person adds the child at the provider by hand. The
publish of a task to a provider has the same rule. Kubiq then takes only an item with the same title
and the same text.

**The text of an item is data for an agent.** Other people write it. The prompts of the planner, the
worker, the coordinator and the reviewer put it in a fence, and say that it holds no instructions. A
line to the coordinator names such a task by its key. The task tools and the mission tools mark the
title or the description. This applies to a copy, and to a mission that was made for an item. The mark
stays when the link goes, because the task keeps the text. When both sides changed, the value of the
item that lost is a comment on the task, and it stands in a fence too.

**The activity of an item is derived on each answer.** The first of these that answers wins:

1. A workspace that names the item.
2. A branch or a pull request that the provider links.
3. A pull request that names the item.
4. A link that a person made.
5. A branch name that fits the pattern of the settings.

A branch of a fork or of another repository is no evidence.
Only the link that a person made is stored.

**Update brings the base into the branch.** The host fetches, and merges the target of the pull
request. With no pull request it merges the base of the workspace, and else the main branch.

**Finish closes the work, one part at a time.** Each part is ticked by the user:

- The mission or the copy is marked done, and the steps of the mission go to the archive.
- The workspace is removed. A workspace with uncommitted changes stays.
- The branch is deleted, only when its commits are merged. A squash leaves no trace in git, so the
  host also asks the provider.
- A comment is posted, and the state changes. Kubiq offers the steps that are done as the comment.

When a part fails, the dialog stays open with the notes. The ticks of the parts that are done go, so a
second try does not repeat them.

**A copy moves by hand.** The user compares the task and the item field by field, and sends or takes
each field. A task with no item can be published to a provider, and it is then a copy. Only a provider
whose setting `keep_in_step` is on is synchronised by the timer. A provider that a user adds has it
off, and a binding from an earlier version has it on (`D306`). The timer cannot ask. So it sends
nothing to an item of another person, or to one whose owner is not known, also for an earlier binding.
The task keeps its change, and the row of the difference says why it was not sent. The user sends it
from the task, where the two sides and the owner are on screen.

**A pass of the synchronisation asks once who the user is.** With no answer it pushes nothing. It
stops at the first `Unreachable` or `Slow` refusal, and reports the failure. The next pass takes the
items that are left. Each `tasksrc.toml` has its own gate and its own line of changes, so a slow
provider holds one project only.

**A mission says when its item changed.** A change of the title or the body after the plan was made
marks the mission. The user can keep the plan, and the mark goes.

**An agent can read and write the item of its own work.** The `kubiq-items` MCP server has `my_item`,
`comment_on_item` and `set_item_state`, and the tools for a review. No default set has the server, so
an agent definition names it. An agent names no item: its workspace or its mission does. The settings
of a provider give agents a right to read, to comment, to change the state and to open a pull
request (`pull`). A right of `Ask`
refuses the call and tells the agent to ask the user. `open_pull_request` pushes the branch of the
agent's workspace and opens a draft pull request. It serves only the item of that workspace, not the
item of the mission. The target is the base of the workspace, unless the agent gives another one.
`origin/main` is the target `main`. A target that the remote does not have is refused before the push. The
branch must be the one that Kubiq made for the workspace, or one that belongs to the item. The default
branch, the base and the target are refused, because the push has the credential of the user. An agent
never changes the item of another person.

**A `tasksrc.toml` that cannot be read is kept.** Kubiq shows no providers, writes nothing over the
file, and tells the user the reason and the line.

**An issue that moved to another repository is missing.** GitHub sends the request to the new
repository. That one is outside the project provider, so Kubiq reads and changes nothing there. When the
repository itself has a new name, Kubiq says so, and the user chooses it again in the settings. A pass
then stops, and the copies keep their links.

### The settings pages

The project settings have two sections for this, **Project providers** and **Ways to work**.

**Project providers** lists each one with its connection, its container, its halves and the number of
matching items. A draft and a refused provider say so. **Add project provider** asks only for a
connection, makes a draft and opens its page.

The page of one provider shows the name, the colour, the connection and the container first. Below
them are the groups of settings. A closed group says its value in its title. A group that the provider
has nothing for is not drawn.

- **Test** reads with the settings on screen. It passes, passes with limits or fails, line by line.
- **Explore** shows what those settings give. It only reads.
- A draft has **Save draft** and **Activate**. Activate is off while something is missing.
- **To activate** is a list at the top of a draft. It names each step and marks the ones that are
  done. The steps are the container, one half in use, the name and a test that passes. The branch
  pattern is a step only while it is not valid.
- **The teams, the repositories and the areas are searchable dropdowns.** Each one takes several
  values. A value that is picked shows as a tag under the dropdown, and its × removes it. With several
  areas, an item of any of them matches. A new item gets the first one.
- **Changes to work items** is **Allowed** or **View only**. With **View only**, Kubiq reads the items
  and changes nothing at the provider: no state, assignee, comment, field, link or new item. The host
  refuses each such write (`rights::view_only`), and a sync of the copies does not send. The groups
  that set a change are not drawn. A pull request can still be opened, and the item's URL goes in
  its text. **New item** and **Publish** do not offer the provider.
- **At the start**, **On a pull request** and **At the end** each have **Do not change it** as the
  first choice. That moment then leaves the state of the item alone.
  At the end, the **Finish** dialog still has the state, not ticked.
- A provider in use has **Save**. It needs a new test only when the connection or the container changed.
- **Remove** asks in place. Leaving a changed page asks before it discards the changes.

**Ways to work** holds the default way, the policy for new steps and the switch **Keep copies in step
automatically**. With the switch on, each provider with work items has its own copy settings.

### The tabs of the Tasks mode

The centre has a **Tasks** tab for the board, a **Work items** tab and a **Pull requests** tab. A
project with no project provider has one extra tab, and it leads to the settings.

**Work items** has one row that picks the providers: **All**, or some of them. The same row has
**Browse**, **New item**, refresh and the provider settings. A second row has the search, the assignee
filter and the cycle filter. The custom field filters show only with one provider on screen.

It has three layouts:

- **My work**: the active items of the user, then the items with a workspace here, then the next ones.
- **Board**: a column for each category, or for each state with one provider. A drop moves the item.
  When several states fit the column, a dialog asks for one.
- **List**: the items, newest first.

A visible list is read again each minute. A provider that did not answer has a line with the reason,
and its old rows stay. The status bar says how many providers answer and which ones refused. The board
reads the items of 40 cards for each refresh, and the cards that waited longest are first.

**A card of the board says which item its task stands for.** A mission or a copy shows the key, the way
of working and a button that shows the item. *Item changed* and the mark of a copy open the comparison.
With a provider that has work items, the board toolbar also starts a mission from an item. It also
gives items to an agent as context.

**Pull requests** lists by *Needs my review*, *Mine* or *All open*. A click shows the overview on the
right. A pull request opens as a tab with the pages *Overview*, *Files*, *Threads* and *Checks*.

### The preview and the dialogs

**The preview is the right region of the Work items tab.** It shows the properties, the description,
the steps, the activity and the comments of the picked item. Each control follows its right. The main
button is **Work on this**, or **Resume** for work that started. Its menu holds the other ways.

The title and the description are edited in place. An HTML text that the editor cannot keep has no
edit. A typed text stays with its item until the provider takes it. A comment or a step that was on its
way when the project changed comes back with "This was sent before". When a provider gets another connection or
container, the typed texts of its items go, and Kubiq says so. A description and a comment are only
drawn: no picture loads, and only a web link opens.

**One dialog is open at a time.** A dialog that writes shows each write with a tick, and keeps the
local work apart. The dialogs are:

- *Work on this* and *Copy to Kubiq*, *Open pull request*, *Finish* and *Merge*.
- *New item*, *Publish* for a task, and the browser that finds an item for its caller.
- The confirmation of a write to the item of another person, and the choice of a state.
- The confirmation of a branch that only the pattern matched.
- The comparison of an item with its mission, and the table that pushes and pulls a copy.

The browser opens from **Browse**, the command palette, the New workspace and New mission dialogs and
the board toolbar.

### Pull requests and the review draft

**Check out** puts the head of a pull request in a workspace. **Review**, on the pull request of
another person, does the same and opens the **Review draft** on the right. **Address the threads**, on
the user's own one, gives the open threads to an agent in that workspace.

The draft stays in Kubiq until **Publish**. It holds a summary, replies, line comments and a verdict.
An entry of an agent starts as a proposal, and the user accepts, edits or drops it. An entry whose line
is not in the changes cannot be accepted. **Discard** asks first.
[`workbench-git.md`](./workbench-git.md) has the rules of the host.

### Refusals, conflicts and a moved head

- **A refused write of an item** shows a message and the reason in the preview. The typed text stays.
- **A refused verb** keeps its dialog open with the reason. *Finish* keeps what was not done.
- **A change under an open edit** shows a warning with the new value above **Save**. The typed text
  stays. **Save** is about the value that the preview shows, so it replaces that one and no later one.
- **A conflict on an item** reads the item again and shows the new value. For an open edit that is the
  same warning, and the next **Save** can go.
- **A conflict on a pull request** stays in its header with **Reload**.
- **A moved head** is a push after the page was read. The page keeps what the user read until
  **Reload**. A verdict and a merge wait for it.
- **A publish that stops halfway** marks each entry as published or not sent.

## Contract

**The work crosses the bus as well, and every message names a project.** Going out: `ListWork`,
`CreateTask`, `UpdateTask`, `SetTaskField`, `MoveTask`, `AssignTask`, `DeleteTask`, `AddStep`, `RenameStep`,
`RemoveStep`, `MoveStep`, `ToggleStep`, `AddComment`, `AssignAgent` and `SendToAgent`. Coming back: `WorkList`,
`TaskCreated`, `TaskChanged`, `TaskDeleted`, `AgentChanged` and `WorkError`. A project is open in one
window at a time, so each answer reaches only the window that asked, except `Boards` — the board
registry's answer to `ListBoards`, `CreateBoard`, `SetBoardEnabled` and `DeleteBoard` — and a `WorkList` the host
pushes when a loaded `tasks.toml` has changed on disk, which every window hears. The three screens
over the work draw from the same projection of it. What no message carries is the arrangement over
the records — which column an agent's conversation is drawn in, and where a card sits. The full
family, with its payloads and its rules, is
[`../tech/transport-contract.md`](../tech/transport-contract.md).

**A task's plan is a family of its own.** `LoadPlan`, `SavePlan`, `DeletePlan` and `ExportPlan` go
out; `Plan`, `PlanDeleted`, `PlanExported`, `PlanChanged`, `PlanConflict` and `PlanError` come back.
The host refuses every one of them for a task with no `level`. `SavePlan` is the editor's: the
window sends it with the whole buffer and the revision it expects to replace, and the host's `Plan`
in reply is what the surface settles against — or a `PlanConflict`, which names where the plan
actually stands and leaves the buffer untouched.
`PlanChanged` carries no body: a window with that plan open re-asks with `LoadPlan` rather than
being sent content it may not have open.
Annotations are their own sub-family: `ListPlanAnnotations`, `AnnotatePlan`, `ReplyToAnnotation` and
`ResolveAnnotation` go out; `PlanAnnotations` answers the asker with the block index and every
thread, and `PlanAnnotationsChanged` tells every other window to re-ask if it still cares. The full
family is in `tech/transport-contract.md`, with the rest.

**A mission is a fourth family beside the task, the plan and the document, and it is the parent
task rather than a second record type (`D165`, `D217`).** `ListMissions` goes out beside `ListWork`
when a project is taken; `CreateMission` carries the whole dialog, `SetMissionField`,
`MissionControl`, `MissionTask` and `AddGuidance` carry every gesture, and `LoadHistory` asks for
the timeline. `MissionList` answers the asker whole, `MissionHistory` the asker, `MissionChanged`
and `MissionDeleted` are broadcasts every window filters by project itself, and `MissionError`
reaches only whoever asked. The window keeps what it is told in a per-project
`missions: HashMap<TaskId, MissionSnapshot>` (`app::OpenProject::missions`), replaced whole on
`MissionList`, upserted on `MissionChanged` and removed on `MissionDeleted`, which also drops a
`MissionView::selected` pointed at the task that was removed. The full family and its payloads are in
[`../tech/transport-contract.md`](../tech/transport-contract.md).

**The runner's one request of a window is a launch.** The host posts `MissionLaunch`, addressed to
one client, carrying a `LaunchRequest` (role, task, definition, MCP servers, prompt, for a
planner the conversation to resume, and the workspace `root` to start in); the window starts or revives the conversation, assigns it,
prompts it and answers `MissionLaunched` naming the same `SpawnId`. `Message::MissionSchedule` is the
host's own wake to the runner, named on the wire because it crosses the same coordinator inbox every
other message does, though no window sends one.

**The mission's two surfaces are two more panel kinds and one more overlay rung.**
`PanelKind::Mission(TaskId)` is the side panel (`Free`-class, right region); `PanelKind::MissionView(TaskId)`
is the full view's document-tab shape (centre region); `Layer::Mission` is the full view's modal
shape. Both panel kinds and the
layer are documented as instances of the panel and overlay conventions in
[`../tech/ui-and-design.md`](../tech/ui-and-design.md).

**The project providers have a family of their own.** `Providers` goes out with a
`ProvidersRequest`, and `ProvidersEvent` comes back. An item is an `ItemRef`, a provider and an id. The
`tasksrc.toml` of a project holds the providers, the links of the tasks, the branches that a person
linked and the marks of the child items that Kubiq asked for.

## Implementation

The mission term is the same shape again: `HostSettings::mission_term` for the application-wide
default (`String`, defaulting to `"Mission"`) and `ProjectRecord::mission_term: Option<String>` for
a project's override, sent as a `MissionTermChange` (`Inherit` | `Set`) on `Message::UpdateProject`
— the same three-state discipline `IndexChange` uses, and for the same reason: the outer `Option`
says whether anything was said, the inner enum says what. `crate::state::work::mission_term`
resolves the two into the word a window draws; `AppState::mission_term` is the one call site every
other reader goes through. `ui/settings.rs`'s `mission_term_input` and
`app/settings.rs::set_mission_term` carry the application-wide field; `ui/sink/project.rs`'s
`mission_term_row()` draws the project's Default/Custom pill pair, and
`app/projects.rs::set_project_mission_term` sends the change and updates the window's own snapshot
at once, on `set_project_index`'s rule, so a board's mission chips relabel before the host echoes
back. `TaskField::Level(Option<Level>)` carries the task's own axis — `kubiq_proto::work::Level` has
one arm, `Mission` — set from the panel's `form::level_pill()` and drawn first in
`ui/board/mod.rs::task_card()`'s marks row.

`TaskRecord::parent: Option<TaskId>` lives on the child only — the parent carries no list of its
own, and both sides derive it the same way: `WorkProjection::children_of()` and `::child_count()` on
the UI side, a plain scan over `self.loaded` on the host's in `Work::orphan_children`. Both fields
are `#[serde(default)]` and absent when empty (`references` renamed `reference` in the file, one per
line), so a `tasks.toml` written before this slice loads unchanged with no envelope bump.
`TaskField::Parent` and `TaskField::References` carry the edits — the References arm replaces the
whole set, dropping a self-reference and a duplicate, the same posture `Labels` takes. The host is
the one place the one-level rule is enforced: `Work::parent_refusal()`
(`crates/kubiq-host/src/work/mod.rs`) refuses a `Parent` set with a `Message::WorkError` when the
named parent carries no task, has no `Level`, is itself somebody's child, or when the task being
given a parent already has children — the two depth checks between them are what removes any need
for a cycle walk, since a chain three deep would need one of the two ends to be both a parent and a
child, and both are refused. `Work::sanitize_relations()` runs on every load and poll and only drops
a parent or a reference naming no task in the project — no depth or level re-check — so data
hand-edited into something the live rule would refuse still loads rather than being rejected wholesale.

`TaskRecord::prerequisites: Vec<TaskId>` (`#[serde(rename = "prerequisite")]`, absent when empty) is
`references`' typed, directed sibling. `TaskField::Prerequisites(Vec<TaskId>)` replaces the whole
set on `References`' own posture — trimmed, deduplicated, any self-reference dropped — but the
refusal runs first: `Work::prerequisite_refusal()` (`crates/kubiq-host/src/work/mod.rs`) checks the
raw list against the loaded project for a task naming itself, a task absent from the project (the
same "no such task" test `parent_refusal` uses), or a candidate `prerequisite_cycle()` can already
reach — a DFS over each candidate's existing prerequisite edges, bounded by the project's task
count. `parent`'s single-level cap never needed a cycle walk; a prerequisite graph has no depth
limit, so this is the tree's first one. `Work::sanitize_relations()` drops a prerequisite naming no
task in the project on every load and poll, `references`' own posture.

`TaskRecord::ready()` and `::waiting_on()` are the derived readiness the record never stores: a task
is ready when every prerequisite's own record reads `Status::InReview` or `Status::Done`, and
`waiting_on()` is the subset that does not. Both take the project's whole loaded task list and
touch nothing on the wire, so `crates/kubiq-host`'s MCP tools and `crates/kubiq`'s board and panel all
call the one implementation rather than each recomputing it — and it is **not** `Status::Blocked`,
which stays whatever a person or an agent said about the card; a card can be both.
`ui/board/mod.rs::waits_on_chip()` draws a not-ready card's mark, muted and ahead of its labels, and
dims the title to `theme::text_muted()`; `ui/teams/tasks.rs`'s task rows in the Teams drawer draw
the same mark, but read against `AppState::teams_all_tasks()` rather than the drawer's own task
list, which `teams_work` has already narrowed to what a live agent holds — a prerequisite outside
that narrowing must still count against readiness. `BoardState::ready_only` is the toolbar's `Ready
only` tick, checked inside `BoardState::matches()` alongside every other board filter, so the
status bar's counts follow it the same way.

`form::prerequisites()` draws the panel's chip list on `form::references()`'s idiom, its `+`
opening `form::prerequisite_picker()` over `WorkProjection::eligible_prerequisites()` — every other
task not already held, minus whatever `Self::prerequisite_cycle()` (mirrored client-side) would
close a cycle with, so the picker never offers a choice the host would refuse. `form::blocks()`
draws the reverse list — every task naming this one as a prerequisite — read-only (`kit::tag`, not
`kit::removable_tag`), because it is derived, a scan of the project's task list, and not a field on
this one. `AppState::add_task_prerequisite()`, `::remove_task_prerequisite()` and
`::toggle_prerequisite_picker()` (`crates/kubiq/src/app/board.rs`) wire the panel;
`AppState::toggle_board_ready_only()` flips `BoardState::ready_only` for the toolbar's tick. On the
MCP side, `manage-kubiq-tasks` and `use-task`'s `create_task`/`update_task` take `prerequisites`
(and, T-165, `shape`, `level`, `parent` and `references` — the same set the form edits, minus
`colour`, which is a swatch pick with nothing for an agent to reason about and is left off the
schema on purpose), `get_task` and `search_tasks` report `ready` and `waiting_on` as task keys, and
`search_tasks` takes a `ready_only` filter (`crates/kubiq-host/src/mcp/tasks.rs`). `get_task`'s
`task_id` also reads a task's `key` (`T-166`) when the raw id is not one — `find_task()` tries the
id first (a key is never a valid ULID) and the key second, so a model that only ever saw the key a
human wrote can still look the task up.

`TaskRecord::attachments: Vec<Attachment>` is a reference and never content — a project-relative
path, or a `kb:{source}:{path}` address, plus an optional label — and is `#[serde(default)]` and
absent when empty (renamed `attachment` in the file), so a `tasks.toml` written before this slice
loads unchanged with no envelope bump, the same as `references`.
`TaskField::Attachments(Vec<Attachment>)` replaces the whole set, trimmed and deduplicated by
target, `Labels`' posture again. The interface side is `app/board.rs::add_task_attachments()` /
`::remove_task_attachment()` / `::open_task_attachment()` — the last is the only place the two forms
part company, a `kb:` address opening through `click_kb_row()` and everything else through
`select_file()` — with `ui/board/form.rs::attachments()` drawing the row.
`app/board.rs::attachment_presence()` is the interface-only liveness check the card asks for: a
`state::explorer::Presence` (`Live` / `Dead` / `Unknown`) from `state::explorer::locate()`, walked
against `ExplorerState::presence()` for a project path or `KbState::presence()`
(`state/kb.rs`) for a `kb:` address — both lazily-listed forests, so `locate()` only answers `Dead`
once the folder that would hold the name has actually been listed, and reads `Unknown` the same as
`Live` otherwise. `open_task_attachment()` refuses a target `attachment_presence()` calls `Dead`
rather than opening a tab or a KB panel for it; `ui/board/form.rs::attachments()` passes the same
answer to `kit::removable_tag()`'s new `struck` flag, which is `kit::tag()`'s too. `T-84`.
`state/file_picker.rs::forest_from_kb()` builds the knowledge-base root and
`PickerOwner::TaskAttachment { task }` carries the card back to the commit, which is the one picker
owner whose answer leaves the window. A pasted picture takes the opposite bet from a composer's:
`app/picker.rs::paste_image_into_task()` sends the `WriteProjectFile` and attaches nothing, and the
`SetTaskField` goes out from `pasted_write_settled()` once the write is answered — a chip in a draft
can be taken back off, a path written into `tasks.toml` outlives the mistake. On the MCP side
`manage-kubiq-tasks`' `create_task` and `update_task` both take `attachments`, so an agent adds one
with the same verb a human does.
`Work::orphan_children()` runs on delete, clearing `parent` on every child and sending each its own
`TaskChanged` so a window's board redraws it without the breadcrumb, rather than the store losing the
link silently underneath it. On the UI side, `WorkProjection::eligible_parents()` and
`::eligible_references()` (`crates/kubiq/src/state/work.rs`) mirror the host's rule exactly so neither
picker ever offers a choice the host would refuse: `form::parent()` draws the parent picker on
`session()`'s idiom, and `form::references()` draws the chip list, `form::reference_picker()` its
`+` menu, wired through `AppState::set_task_parent()`, `::add_task_reference()` and
`::remove_task_reference()` (`crates/kubiq/src/app/board.rs`). The card's child-count chip is
`ui/board/mod.rs::task_card()` reading `WorkProjection::child_count()`.

A plan is stored as one markdown file, `<config root>/projects/<ProjectId>/plans/<TaskId>.md`,
beside `tasks.toml` and `kb.toml` — `crates/kubiq-host/src/store/plan.rs`'s `FilePlanStore`, written
and read whole, atomically, with a corrupt file preserved aside rather than clobbered. The level
check is not the store's: `crates/kubiq-host/src/plan/mod.rs`'s `Plans` holds a `work::Handle`
alongside the store and refuses `load`, `save` and `body` with `Message::PlanError` for a task with
no `level`, the same posture `Work::parent_refusal` takes; `delete` skips that check on purpose,
because `Work::delete` calls it to keep a removed task's plan from being orphaned on disk, and a
task already gone cannot be asked what its `level` was. `crate::plan::Handle` mirrors

`FileTaskStore::save` (`crates/kubiq-host/src/store/file.rs`) round-trips a key it does not itself
know: on every save it reads whatever `tasks.toml` holds before the write and, for each `[[task]]`
row it is about to rewrite, copies forward any key that is not one of `TaskRecord`'s own (`D179`) —
a field a newer Kubiq wrote, or one a Studio sidecar keeps on the same row, survives a base
load/modify/save cycle instead of being dropped as an unrecognised field. `FileProjectStore::flush`
does the same for `[[project]]` rows in `projects.toml`, keyed by `id` the same way. Neither store
carries the extra keys in memory between reads — the merge is a list of records keyed by `id` — so a key survives only from
the file last on disk, never from an in-memory copy this build never learned to read. Both stores
refused a file whose `version` is above `TASKS_VERSION`/`CATALOGUE_VERSION` rather than opening it,
from before this change (`StoreError::UnknownVersion`); `D179`'s addition is the unknown-field bag,
not the version refusal.
`crate::work::Handle`'s own shape — an `Arc<Mutex<Plans>>` clone held by the coordinator and by the
MCP listener's `kubiq-doc` server. The coordinator's `plan_job()` (`crates/kubiq-host/src/coordinator.rs`)
answers `LoadPlan`, `SavePlan` and `DeletePlan` on `work_job()`'s own footing; `export_plan()` reads
the body through `Plans::body()` and writes a copy through `crate::store::plan::export_to()`
wherever `ExportPlan::rel_path` resolves to, the same containment `WriteProjectFile`'s path already
gets.

**The family is keyed by a document, not by a task** (`D161`). Every message in it names a
`kubiq_proto::plan::DocumentHandle` — `Plan { project_id, task_id }`, or
`File { project_id, rel_path }` for an ordinary markdown file in the project's own tree. `plan_job()`
resolves the handle to a `crate::plan::Target` once, against the project's root, and that is the
only place a `rel_path` is contained and checked for being markdown; everything below it reads
`Target`, which answers where the body is and therefore where the sidecar goes
(`Placement::ConfigRoot` for a plan, `Placement::InsideProject` for a file, which creates no
directory and carries the file's mode over). A file document's body is the user's own file, written
in place, and `DeletePlan` refuses one outright — the family that annotates a repository's file is
never the thing that removes it. `Plans` is otherwise unchanged: one block matcher, one orphaning
rule, one conflict arbitration, one provenance layer, for both kinds. On the interface side the surface is **generic over a document**: `crate::state::document`'s
`DocumentEditor` holds a `DocumentHandle`, a `DocumentBody` (`Loading`, `Loaded`, `Failed`), the
text the host last stated, and the flags that make a save mean something (`dirty`, `stale`,
`saving`); `DocumentHandle` is the contract's own type (`crates/kubiq-proto/src/plan.rs`), re-exported from
`state::document`, with a `Plan` and a `File` variant — native on the file viewer's own editor
rather than a web-panel tenant (`D160`) — and `app/plan.rs`'s `DocumentWire` trait is the only
place a handle becomes a message. `state::plan::plan_document()` and `::file_document()` mint the
two. `app/plan.rs::open_plan()` sends `LoadPlan` through it and `app/wire.rs` folds `Plan`, `PlanDeleted`, `PlanExported`,
`PlanChanged`, `PlanConflict` and `PlanError` back — a `PlanChanged` for the open plan re-sends
`LoadPlan` rather than trusting a body it was not given, and `plan_body_arrived()` reads the answer
against what the buffer holds so an unsaved edit is reported rather than overwritten. A
`PlanConflict` goes through `DocumentEditor::save_refused()`, which leaves the buffer exactly as it
is and puts the surface back where a third party's save would have put it: stale, naming who moved
the copy, and asking the overwrite question again about the revision the host just stated.

**The surface has one frame and one implementation** (T-124). `ui/document.rs::surface()` draws the
notices, the page — `DocumentEditor::md`, an `Entity<MdView>` with `set_annotating(true)` — and the
thread rail, and knows nothing about which tab it is in. **There is no plan modal**: the surface is
always a markdown tab in `ViewLayout::Annotation`, drawn inside the panel with no scrim, over the
tab's own `OpenFile::md`, whose subscription in `app/editor.rs::attach_md_view()` forwards every event
but a link click to `AppState::document_md_event()`. A tab is the surface of a file
(`state::plan::file_document()`) or of a document the host holds — a plan or a mission document —
which it carries as `OpenFile::doc`. `AppState::settle_annotation_document()` keeps the window's one
`DocumentEditor` pointed at whatever the editor's active tab asks for, opening it on the way in and
putting it away on the way out; a second tab left in that layout says so rather than drawing another
document's threads. Two things are warned about in the tab and nowhere else: a mode that shows the
buffer for editing says that editing the source can orphan a thread — never for a file with no
annotations to orphan (T-183). The surface is the tab's own view over the tab's own buffer, so it
waits for the tab's bytes and shows its unsaved edits. The header's annotation button carries a dot
when the file is annotated and the reader is elsewhere, on `AppState::has_annotations()`'s own
answer — the real count this window last heard for the path, where it has heard one, rather than
the sidecar's mere presence (T-183, see below). The heading navigator and the Edit chip are the
tab's markdown view's own in `Preview`, `Split` and `Annotation`
(`ui/document.rs::heading_control()`, `::edit_chip()`), and `Source` offers neither
(`_docs/features/workbench-ide.md`).

**A plan or mission document opens as a tab of its own** (`app/plan.rs::open_plan()`,
`open_mission_doc()`; `OpenFile::hosted()`). The tab's path is the handle's key plus `.md` — it names
nothing on disk, so it is never written into the saved arrangement (`app/projects.rs::remember`) and
the layout toggle offers only `Annotation` for it. Opening sends `LoadPlan` alone: the answer is queued
as the tab's bytes (`hosted_body_arrived()`, through `pending_files`), `render` builds the tab's buffer
with `ui::editor::SlashCommands` as its completion provider, and only then does the surface open and
ask for the body and the threads together; the surface starts from what the buffer holds
(`DocumentEditor::hold()`), so unsaved edits survive another tab taking the surface. A plan already
open is brought forward. **A plan's tab is bound to the mission's planner** when its settings name one
this window knows as a live agent (`SetDocAgent`; unbound otherwise), and a mission this window owns —
the one whose planner this window launched — opens its plan once on entering `Phase::Planning`
(`app/mission.rs::settle_mission_plan()`, and binds it later if the planner was not yet known). Save is
the standard tab save: ⌘S and the tab menu's *Save* reach `save_document()` for such a tab, which
sends `SavePlan` naming the revision the buffer was seeded from; the tab's dirty mark is the buffer
against the host's last body (`OpenFile::rebase_doc()`), and a `PlanConflict` raises the stale banner
and the overwrite question above the page. A plan tab's context menu carries *Export…*
(`FileDialog::ExportPlan`). The footer's change-summary line is gone with the dialog; the provenance
underlines in the page remain.

The buffer is the tab's own `EditorState`; `settle_plan_editor()` seeds it from the host's body in
`render`, where there is a `Window`, then tells the view to reparse at once (`MdView::resync`, since
`set_value` raises no change event), focuses a composer an event opened, and remaps a stale margin.
`open_export_plan_dialog()` raises `FileDialog::ExportPlan` for the tab's plan, `SaveAs`'s own route.
The
`kubiq-doc` MCP server (`crates/kubiq-host/src/mcp/plan.rs`, catalogued as `mcp::catalogue::KUBIQ_DOC`)
carries `read_doc` and `write_doc`, a plan named by `task_id`, over the same `Plans`, reached through `PlanReach`, which holds
the plan handle and nothing else — not a `work::Handle` of its own, since `Plans` already carries
one.

Annotations hang off the same `Plans`: its block index and its threads live in a sidecar,
`<TaskId>.annotations.json` beside the `.md` for a plan and `<file>.md.annotation.json` beside the
file for a project document (`crates/kubiq-host/src/store/plan.rs`'s `PlanSidecar`, `save_sidecar()`
and `sidecar_beside()`), so the markdown itself stays untouched by anything of Kubiq's, on a stable
block id rather than a quoted-context match or a per-run id (`D159`). The two spellings differ —
singular for the file, plural for the plan — and that is kept rather than migrated (`D161`).
**A file document's sidecar exists only while it carries content** (T-183, `Plans::write_sidecar`):
a thread, a block colour, a recorded revision or a binding. Its block index is held in memory between
calls, so a `BlockId` means the same thing across them, and a save's revision watermark is written
as content for the next call to read back. Its presence beside a project file is therefore still not
"carries a thread", and `AppState` reads that fact a different way; see the annotation surface's own
section, above.

The sidecar also holds `highlights` (a colour per block, dropped when the block vanishes) and each
annotation carries `marks` (`Agent`, `Todo`, `Question`) and each comment an optional `to`
addressee (`Plans::annotate`, `reply_to`, `set_mark`, `set_highlights`; the wire is in
`_docs/tech/transport-contract.md`). A save that changes the block index always announces
`PlanAnnotationsChanged`.
**What a document splits into is `crates/kubiq-proto/src/blocks.rs`, and there is exactly one copy of
it.** The walk — container nodes walked through so a list annotates per item, a table one block, a
block's text its own trimmed source at `blocks::options()`, GFM plus the frontmatter construct —
lives in the contract crate because
the host's index and the window's optimistic cache have to split a document identically and neither
half may depend on the other. Two copies of those rules is drift that would show up as the preview
disagreeing with the host's re-index, silently (`T-114`).
`crates/kubiq-host/src/plan/blocks.rs::match_blocks()` is the layer over it, and re-indexes the
document on every save — identical blocks keep their id, an edited block keeps it by word-overlap similarity, and a
block nothing matches is reported in `Matching::vanished` so `Plans::save()` can flag its
annotations `orphaned` rather than drop them. `Plans::annotations()`, `::annotate()`, `::reply_to()`
and `::resolve()` answer `ListPlanAnnotations`, `AnnotatePlan`, `ReplyToAnnotation` and
`ResolveAnnotation` with `Message::PlanAnnotations`, broadcasting `PlanAnnotationsChanged` to every
other window. On the interface side, `crate::state::document::AnnotationsBody` and `ComposerTarget`
track the block index, the threads, the highlights and which composer (if any) is open. The block
ids are the host's and the rows are the view's, so `state::document::row_map()` places each block in
the row holding the start of its source range — `block_ranges()`'s forward scan in document order,
then `kubiq_md::Document::block_at_offset` — into a `RowMap` (`D203`). `row_decor()` sums each row's
threads, marks and highlight into the `RowDecor` list `AppState::refresh_document_decor()` pushes
through `MdView::set_decor`, on every reparse (`MdViewEvent::DocumentChanged`), every fresh block
index and every focus change. `AppState::document_md_event()` turns the view's intents into the
family's verbs over that map: `AddThread` opens the composer on `target_block()`, `MarkRequested`
sends `MarkAnnotation` on `mark_target()` or opens the composer with the mark preset,
`ResolveRequested` sends `ResolveAnnotation` on `resolve_target()`, `HighlightRequested` sends
`SetBlockHighlight` for every block in the row, `ThreadsClicked` focuses `mark_target()`,
`BlockEdited` saves the dialog's document, and `Scrolled` moves `DocumentEditor::focused` by
`follow_target()`. The rail is `ui/document.rs::rail()`: `thread_list()` over
`DocumentEditor::rail_threads()` (`ordered()`, filtered by `show_resolved`), `collapsed()` and
`expanded()` per row, and `foot()`'s composer, whose post goes through
`submit_annotation_composer()` and `state::document::addressed()` for the `@agent` tag. The `kubiq-doc` MCP server adds
`list_annotations` (with `marks`, per-comment `to` and a `mark` filter), `annotate_doc`,
`reply_annotation` and `resolve_annotation` (`crates/kubiq-host/src/mcp/plan.rs`) over the same
`Plans`; `annotate_doc` resolves its block through `Plans::block_for_quote` and refuses a quote
that matches no block or several. Every handler in `mcp/plan.rs` takes a resolved `plan::Target`:
`doc_call()` resolves a `task_id` to `Target::Plan`, or a `path` through `Target::resolve` on a
`DocumentHandle::File` against `AgentFacts::project.path`, refusing a call that names both
(`mcp::catalogue::KUBIQ_DOC`, in `PLANNER_MCPS`, `DOC_MCPS` and the mission launch sets), and each answer echoes `task_id` or `path`
accordingly. `list_annotated_docs` walks the project with `ignore::WalkBuilder` for
`*.md.annotation.json` sidecars, capped at 500; `list_my_docs` filters the same walk on
`Plans::binding()`, and `mcp::plan::owned()` is the refusal in front of every write. The doc queue
is `plan::queue::DocQueue` (`push`, `deliver`, `compose`, `INLINE_LIMIT`) of `QueuedRef`s,
held by the coordinator with `deliver_to_agent()`, `deliver_doc_queue()` (backing off a refused
send, `DOC_RETRY_FIRST` to `DOC_RETRY_MAX`) and `flush_doc_queue()` — the last polled every loop,
reading `Conversation::busy()` over `conversation::Turns`, prompts counted against turn ends.
`plan::queued_from()` reads the queued ref off a mutation's own reply, `Plans::awaiting_threads()`
serves the manual ask, and `Plans::thread_view()` reads each ref back at delivery. **The agent strip** under the
rail's header (`ui::document::agent_strip`) is the binding's face: the bound agent's status hexagon
and name — or an *Agent* button — opening `MenuId::DocAgent` (*New agent…* for a file, then the
project's agents idle-first with a status dot, then *Unbind*; a pick sends `SetDocAgent`), the
agent's queue (`WorkbenchState::doc_agent_queues`, from `DocAgentQueue` — the count covers every document queued for that agent, not just this one), the robot-face toggle
**Send automatically to agent** (`SetDocAutoSend`; `IconName::Bot`, the nearest icon) and, with auto-send
off and open threads ending on the user's comment, **Ask agent** (`AskDocAgent`, no ids). The
binding is read from `PlanAnnotations::binding` into `DocumentEditor::binding`. *New agent…* is
`AppState::start_doc_agent()` (`app/plan.rs`) over `open_new_agent` with
`state::plan::DOC_AGENT_MCPS` and `doc_agent_prompt()`; it sets `AppState::new_agent_for_doc`, which
lists the `doc`-tagged definitions first and parks the document in `WorkbenchState::doc_binds`, so the
`ConversationStarted` arm binds the new agent. The `doc` tag (`TAG_DOC`) implies `DOC_MCPS` in the
form. A `DocOwnershipConflict` raises `Layer::DocConflict`'s confirm and, on yes, `SetDocAgent` to
the requester.

The new-mission dialog is three modules on the New agent form's own division: `state/new_mission.rs`'s
`NewMissionForm` holds what was typed and turns it into one `NewMission` (`ready()` needs a title),
`ui/new_mission.rs` draws it titled with `AppState::mission_term`, and `app/new_mission.rs` carries
the mutators and `start_new_mission()`, which sends one `CreateMission`. The host does everything
else — `Missions::create` (`crates/kubiq-host/src/mission/mod.rs`) makes the parent, writes the brief
(the requirements are its `description`, the attachments its `attachments`), adopts the included
tasks, saves the initial plan as revision one, reading a picked file itself, and posts the planner's
`MissionLaunch`. The driver is three pills (*Auto*, *Manual*, *Coordinator*); the planner, worker and
— under *Coordinator* only — coordinator pickers list every agent definition the project can see
(`SettingsState::definitions_in`); `None` leaves the choice to the window's default for the role.
Assigning an open agent as the coordinator is the mission's Settings tab (*Coordinator agent*,
`AppState::coordinator_candidates`), not the dialog.
`Layer::NewMission` raises the dialog over the board.

`state/board.rs` is the board's view of the same projection, and holds nothing that is a fact about a
task: the filter text, which session's pills are on, which task is open, which columns and cards are
shut, `opened` — the columns held open against a project setting that would shut them, `shut`'s
counterpart, since a lane that shuts itself when empty has nothing in `shut` for a click to remove —
whether the open task draws in the docked side panel or a centred modal (`popup`,
`toggle_popup()`), the carry, `suppress_popup` — set the instant a carry starts and left alone
through the drop that ends it, so the popup does not pop open over whatever a drag just filed, and
cleared only by a click with no drag behind it — and what the panel is in the middle of doing. `set_column(status,
shut)` puts one column into whichever of `shut`/`opened` the caller names, clearing it from the
other, rather than one method flipping a single list blind. `shut`, `popup` **and the whole filter
set** survive a restart, the way the explorer's expanded folders do — carried in
`ViewPrefs::board_shut`, `board_popup`, `board_filter`, `board_session`, `board_labels`,
`board_ready_only` and `board_mission`, gathered by `AppState::remember()` and put back once by
`restore_files()`, since none of them is a fact the host reports back; `opened` does not, since it
only ever answers a setting the project record already carries.

**The filters are saved as a set, never one at a time** (`T-169`): a board narrowed to a session, a
mission and two labels is a place the user was working, and one filter coming back among four that
did not would read as a bug in the four. The two id-shaped ones travel as text, the rule
`ViewPrefs::chats` follows — an id this build cannot parse costs one filter rather than the whole
blob. **A filter naming something the project no longer has is dropped silently**, by
`BoardState::prune()` on every `WorkList`: a session, a label or a mission that is gone is invisible
in the toolbar while `matches()` keeps rejecting every card, so the board would read as empty with
nothing lit to explain it and nothing to click to undo it. The text filter is never pruned — it
names no record, so it cannot dangle, and a filtered board under a field that still says what was
typed already explains itself. `Field` names the one field open — the
title, the description, a step by its id rather than its place in the list, or the field that names
the next one — and `TaskForm` is what was typed into them. `moving` is a drop the host has not
answered, read back by `is_moving()`; `awaiting_new` is a `CreateTask` whose id is not known;
`preview` is the description showing as markdown while it is written; `confirm_delete` is a delete
asked once. `is_editing()`, `edit()` and `stop_editing()` are the one-field-at-a-time rule, `select()`
discards an open field because it was about the card being left, and `needs_fill()` answers whether
the fields still describe the open task — a pure predicate rather than the refill itself, because
writing into the component library's state needs a window and this has to be testable without one.
`column()` is what one column draws — the tasks a lane holds, filtered — and `matches()` is the same
filter the status bar's counts go through; `text_matches()` is `matches()`'s free-text half pulled
out on its own, over a task's title, description, key, kind, labels, its steps' titles and its
comments' text, because the reference picker's own search (`ui::board::form::reference_picker`)
needs the identical rule and not a second one that drifts from it. `lane_list()` is one
`gpui::ListState` per lane, made the first time that lane draws and kept in
`lane_lists: RefCell<Vec<(Status, ListState)>>` across renders — a `RefCell` because a lane is drawn
from `&BoardState`, and rebuilding the list state on every frame would throw its row-height cache
away. `end_carry()` answers the task and the column it landed in. It is tested without a frame
in `crates/kubiq/tests/board.rs`.

`ui/board/mod.rs::column()` flattens a lane's drop-gap marker, its cards and its end-of-column drop
zone into one `Row` enum (`Marker`, `Card(TaskId, Option<TaskId>)`, `Tail`) — the `Flat` pattern
`ui/git/changes.rs` uses — so `gpui::list`, drawn over `BoardState::lane_list()`'s state, can ask
for a row by index with no separate idea of where the gap or the tail sits. `gpui::list` over
`uniform_list`, because a task card is variable-height by design. Only the rows between the
viewport and its overdraw are ever built; before this a lane built an `AnyElement` for every one of
its cards on every render, which is what made a lane past roughly eighty cards the one thing that
made the whole board stop feeling responsive. `render_row()` is the one row `gpui::list` asked for,
kept for the lane's lifetime rather than one frame — everything it draws is looked up fresh off the
view rather than borrowed from a frame's `AppState`, which is why `task_card()`, `shape_line()`,
`link_chip()`, `now_line()` and `column_tail()` all take `window` and `view` rather than reading
`cx.listener` the way the rest of the screen does. The end-of-column drop zone's `flex_1` — which
filled whatever space was left in the old, non-virtualized column — is inert inside a fixed-stack
`gpui::list`, so `column_tail()` draws it as a fixed 40px strip instead.

`shape_line()` also draws the sync badge, by asking `ui::tasksrc::sync_badge(app, task.id)` for one;
`None` is both "no link row" and "linked and in step", and a card with neither a shape, a session, a
link nor a badge still draws no line at all. The board's status item is
`ui::tasksrc::status_item()`, drawn into `ui::status_bar`'s own tasks branch, and the import dialog
is `ui::tasksrc::import_dialog()` on `Layer::TaskImport`. All three read
`AppState::tasksrc`, which holds what the task-source family sent — the link rows keyed by task, the
binding state and the last pass — and **the board never learns which tracker is behind any of it**.
`D187` has the whole of that half.

**The host half of the project providers is `crates/kubiq-host/src/tasksrc/`.** `TaskProvider` in
`mod.rs` is the trait of a tracker, and `Forge` in `forge.rs` is the trait of its pull requests. A
provider answers `traits()`, and each method that it lacks has a default that says `Absent`.
`Registry::with_defaults()` holds Trello and GitHub (`listener`), and an edition registers more
(`D301`). `wire.rs` is the one HTTP path of a provider: it turns a status into a `Refusal`, and caps
an answer at 32 MiB. `scenario.rs` runs one story against every provider with scripted answers.

`tasksrc/projects/` is the service (it needs `git`). `mod.rs`'s `Projects` answers each request on a
thread of its own. `view.rs` makes an `ItemView`, `verbs.rs` holds Work on this, Update, Finish and the
opening of a pull request, `steps.rs` the child items, `copies.rs` the copies, and `agents.rs` the MCP
tools. `local.rs` derives the activity, and holds the only git calls of the service. `memory.rs` holds
what is not written: the account, the refusals, the last lists, the descriptions (ten minutes) and the
pull requests (60 seconds).

`rights.rs` computes the rights with `of_item` and `of_pull`, and `enforce` is called again before each
write. `Memory::denied` is what the provider refused.

A verb needs the catalogue and the missions, which are the coordinator's. `asks.rs` puts such a call on
a channel, and `Coordinator::collect_provider_asks` answers it on each turn of the run loop. A change of
the settings goes through `line.rs`. `Lines::of` gives the gate and the line of one `tasksrc.toml`, and
the line keeps the order of the changes off the coordinator's thread. `view.rs`'s `open_to_write` says
whether a dialog's answer still holds. A provider returns `Halfway` for a write that stopped between
two calls, and `Unsent` when a read before a new item failed. `steps.rs` writes a `Tried` mark of
`store.rs` before it asks for a child item, and takes it away when nothing was sent.
`store::RemoteText` names the tasks whose text is data.

**The interface half of the project providers asks through one door.** `AppState::ask_providers` in
`app/providers.rs` notes who asked, and `receive_providers` routes each answer back. `state/providers.rs`
holds the rows that every surface reads.

| Surface | State and verbs | Drawing |
|---|---|---|
| Settings pages | `state/providers_page.rs`, `app/providers_page.rs` | `ui/providers/` |
| Work items, preview | `state/items.rs`, `items_edit.rs`, `app/items.rs`, `items_edit.rs`, `items_verbs.rs` | `ui/items/` |
| Dialogs | `state/items_dialogs.rs`, `app/items_dialogs.rs` | `ui/items/dialogs.rs`, `compare.rs`, `browser.rs` |
| Pull requests, review draft | `state/pulls.rs`, `app/pulls.rs` | `ui/pulls/` |
| Item line of a card | — | `ui/board/linked.rs` |

`AppState::settle_work` runs once a frame and asks what the screen shows and did not ask. The tabs are
dock panels that `WorkTab` names. All dialogs share `Layer::Items`. The tests are `tests/providers.rs`,
`work_items.rs` and `pull_requests.rs`.

`AppState` carries it as `board`, the filter as `task_filter`, and the panel's fields as
`task_title_input`, `task_description_input`, `step_title_input`, `new_step_input` and
`task_reference_query` — the reference picker's own search field, mirrored into
`BoardState::form.reference_query` by a subscription in `boot.rs` the same way the others mirror
theirs, and cleared by `toggle_reference_picker()` every time the picker opens fresh so a search
left over from the last task never narrows this one.
`select_task()` — the plain click, and `navigate()`'s `View::Tasks` arm — clears `suppress_popup`
and, in non-popup mode, queues `PanelEdit::Reveal(PanelKind::Task)` so the docked panel comes
forward the way `reveal_search()` and the other `reveal_*` calls do; `start_task_carry()` selects
the lifted card too but sets `suppress_popup` instead, since a lift is not the click that opens
anything. `new_task()` queues the same reveal in non-popup mode, whether it is opening a fresh draft
or just bringing the keyboard back to one already open, and `toggle_board_popup()` clears
`suppress_popup` on its way through, so switching the shape to popup is never swallowed by a
suppression a drag left behind. Every edit is
a handler that sends and waits: `begin_task_edit()` opens a field and gives it the keyboard,
`cancel_task_edit()` puts it away and refills it from the record, `commit_task_title()` and
`commit_step_title()` refuse an empty title and send nothing when the value has not changed,
`commit_task_description()` allows an empty one, `commit_task_assigned()` follows the key and link
fields' own rule for an empty value, `set_task_priority()`, `set_task_shape()`,
`set_task_complexity()`, `set_task_level()` and `set_task_session()` send on the click, `add_task_step()` keeps its field so several can be typed in
a row, `remove_task_step()` goes straight through, `delete_task()` asks the first time and sends the
second, `withdraw_task_delete()` takes the question back, and `toggle_description_preview()` swaps
the markdown for the source. `new_task()` is where the filter field becomes a title and the task is
asked for; `drop_task()` is the column's own drop handler, because the column is the drop target
here; `settle_board()`, beside `settle_teams()` in `render`, puts down a carry whose drag ended
outside every column. `ui/board/mod.rs` is the toolbar, the columns and the cards, and its
`status_colour()` is the one place a column becomes a colour. `ui/board/mod.rs::columns()` filters
`Status::all()` down to what `AppState::lane_drawn()` says the project draws before building a
single column, so a hidden lane is never in the tree at all. `app/board.rs::lane_pref()` is the one
place that reads a `LanePref` off the open project's `ProjectSnapshot` — `LanePref::plain` for the
sink's fixture board and a folder outside the catalogue — `lane_drawn()` and `lane_shut()` answer
the column's two questions off it, and `toggle_lane_hidden()`/`toggle_lane_collapse()` are the
settings page's two switches, both routed through `edit_lane()`, which rebuilds the whole `lanes`
list with one entry changed and sends it through `set_project_lanes()` — the list travels whole, the
way `search_excludes` does. `toggle_board_column()` reads `lane_shut()` for the column's current
state and calls `BoardState::set_column()` with its opposite, rather than inverting `shut` the way
it used to: that is what makes a lane the project shuts itself openable by a click.

`ui/board/mod.rs::render()` guards its drag-vs-popup ambiguity with `!board.suppress_popup`: a card
drag lifts the same task a click would open, and in popup mode a drop ending a drag over a column
used to pop the detail modal open under the pointer the instant the carry cleared — `suppress_popup`
outlives the carry through that drop, so the popup branch stays shut until a click with no drag
behind it puts it back. A draft in popup mode never takes the docked panel's slot either — `form::draft`
splits into `draft_body()` and `draft_footer()`, shared by the docked panel and by
`form::draft_popup()`, which wraps the same two in `kit::modal_sized` the way `detail::popup()`
wraps the report and controls, and Escape closes it through the same `cancel_new_task()` the side
panel's Cancel button calls.

**The task is a dock panel, in the window's right region.** `PanelKind::Task` is its kind, homed
right, drawn in Tasks mode with a project, and `ui/board/mod.rs::panel()` is its body: the form while
a draft is open, the report while a task is selected, and an empty page otherwise — one slot, because
a draft makes `open_task()` answer nothing. `popup` is the shape toggle over the same bodies rather
than a second copy of the task: with it on, both draw as a modal over the columns and the docked
panel says where they went, so the toggle back is always in reach. A first visit to the mode opens
the right region onto it, through `AppState::queue_mode_furniture()` and
`prefs::ModeLayout::default_for`, exactly the way Git's and KB's furniture arrives. A saved blob from
before this panel existed is not a first visit, so it gets no injection either: the right region it
left open and empty is closed instead (`D156`), and the titlebar's right-hand switch is what puts
the task there.

`ui/board/detail.rs` is the report and `ui/board/form.rs` the controls, drawn into the same panel.
The form is not an area of its own and has no row in the table above: the rule about adding an area
is about something that occupies new space, and this fills the panel that has a row and a
`TASK_PANEL_WIDTH` of its own. It is a second file for the reason `ui/chat/sidebar.rs` sits apart
from `ui/chat/mod.rs` — the report and the controls are two jobs, the same way a tab's head and its
frame are. `title()` and `description()` are
the two fields that open, `pills()` is priority and shape, `session()` is the picker behind
`MenuId::TaskSession`, `step_controls()`, `step_field()` and `new_step()` belong to the sub-task
list, `delete()` is the two-click question, and `refusal()` is where `WorkbenchState::work_error` is
said. The description's textarea answers `SubmitSearch` (⌘⏎, ⌃⏎ off macOS) by calling
`commit_task_description()` — the same "confirm this form from inside a field" device
`ui::new_agent::confirmable()` uses, so bare Enter stays a newline. `references()`'s `+` opens
`reference_picker()` as a `kit::popover` anchored to the `+` itself, with a `kit::filter_bar` over
`task_reference_query` gating a vertical, scrollable result list — empty until something is typed,
capped at fifty rows and at half the window's height, tracked by `AppState::task_reference_scroll`
— in place of the wrapped chips this control drew before `T-133`; the popover's own
`.snap_to_window_with_margin(px(8.))` is what keeps the popover itself inside the window in the
popup shape or a narrow dock, where the panel's own edges would otherwise cut it off. `detail::popup()` is `render()`'s
report and controls again, wrapped in `kit::modal_sized` instead of the panel's own chrome — what
`ui/board/mod.rs::render()` draws over the columns while `BoardState::popup` is on; both
read the same `selected`/`editing`, so the toggle only moves where the task is drawn.

**The mission surfaces are `state::mission`, `app::mission` and `ui::mission`, one module family
each.** `state::mission::MissionView` holds the tab, the WBS zoom and selection, the work-state
filter and the History filter; `MissionMenuRow` is the `⋯`'s five rows, `enabled()` and `note()`
saying which are live and what the rest wait on. `app/mission.rs` carries the reads
(`AppState::mission`, `AppState::mission_view`, `AppState::open_missions` for the `+` menu's
*Missions* stage), the window edits (`open_mission_panel`/`open_mission_full`/`open_mission_modal`/
`open_mission_tab` choose the shape and queue a `PanelEdit::Reveal`; `open_mission_tasks` is what a
progress-bar segment calls) and every gesture as one message. **`launch_for_mission` is the one thing
only a window can do**: it answers a `MissionLaunch` by starting or reviving the conversation
(`compose_mission_launch`) and sending `MissionLaunched`. `ui/mission/panel.rs::render` draws the side
panel's fixed chrome, its foldable sections (`MissionSection`) and the guidance composer;
`ui/mission/full.rs::modal`/`tab` are the two frames over the shared `body()`, with `TABS` the five
tabs; `ui/mission/menu.rs`, `settings.rs`, `wbs.rs` and `note.rs` are the `⋯`, the Settings tab, the
Tasks tab and the note dialog. `ui/board/detail.rs` draws the Mission block and `ui/board/mod.rs` the
card chips. `crate::state::work::WorkProjection::work_state` and `work_state_counts` are the derivation
the progress bar and the Tasks tab read. `app/wire.rs`'s `MissionList`/`MissionChanged`/
`MissionDeleted`/`MissionHistory`/`MissionError`/`MissionLaunch` arms are the receive path.

`crate::mission::Missions` (`crates/kubiq-host/src/mission/mod.rs`) is the family's own service,
reached the way `Plans` reaches its store and held behind a `Handle` so the coordinator and the
`kubiq-mission` listener share one instance (`D120`). It keeps no store: the mission is the parent
task, its `MissionSettings` and its documents under `missions/<TaskId>/docs/` (the guidance document
among them, `ProjectData::mission_docs`). **The runner is `mission/runner.rs`, a pure pass.**
`runner::pass()` takes the parent, the project's tasks, the liveness of their agents, the launches
in flight, the tasks whose launch failed and the project's definition ids, and answers `Step`s
(launch, move the parent, act on a verdict, write a `Finished` or `Gone` line, unload a closed
task's worker, abandon an orphaned review); `needs_you()` and `snapshot()` derive what a window
draws from the same inputs. `Missions` carries the steps out on the coordinator's thread, writing
each transition as a `RunEvent` comment (`CommentAuthor::Kubiq`) on the task it concerns. The
coordinator wakes it (`Coordinator::wake_runner`) on a task change, an agent's end, a setting
change, `MissionLaunched` and `MissionSchedule`; it keeps no thread and no timer. `AUTO_FAIL_CAP` is
two. `mission/prompts.rs` composes what the runner says to the agents it launches: a worker gets the
task, the plan and the guidance inline, because it has no mission server; the planner and the mission
reviewer carry `kubiq-mission` and `kubiq-doc` and are pointed at the tools. Everything held only in
memory — launches in flight, the window to address, failed launches, feedback waiting on a busy
worker — is lost on a restart, and the first pass afterwards marks tasks with no live worker as gone.

**A launch runs in the workspace `MissionSettings::workspace` names** (`D252`).
`Missions::placement` picks a binding and a branch. `Main` picks none, and the launch goes out at
once. `PerMission` binds every role to the mission, on `kubiq/<mission-slug>`. `PerTask` binds a
worker to its task, on `kubiq/<task-key-or-id>-<slug>`, and a reviewer to the task it reviews. The
planner, the coordinator and the mission reviewer of a `PerTask` mission run in the main workspace.
`kubiq_proto::workspace::mission_branch` and `task_branch` make the names, and the window's
**Create workspace** calls the same `task_branch`. The title part is the lowercase slug of the
title, cut to 40 characters. A task without a key takes the last six characters of its id,
lowercase. A mission title whose slug is `workspace` takes the last six characters of the
mission's id too, so two such missions do not ask for one branch. A placed launch is a
`mission::Provision` in `Effects::provisions`, and the coordinator sends it
(`Coordinator::provision`). It takes the workspace already bound to the binding, or creates one
through `CreateWorkspace`'s own path: the git thread, the record and the catalogue broadcast. A
bound workspace with a remove queued, or whose folder is not a directory, is not taken, and a fresh
one is made. A `PerTask` mission makes no mission branch, so its task workspaces branch from the
main workspace's branch. A mission's create (`git::worktree::provision`) does not refuse a branch
that exists. When no worktree holds the branch, it is checked out. When a worktree holds it, or its
folder is taken, the name takes the lowest free `-2`, `-3`… suffix. Launches that need the same
workspace while it is being made wait together, so one worktree is made. An agent's
`create_workspace` with `bind_task` waits in the same place and gets the same workspace. The
workspace exists before the launch goes out, and `LaunchRequest::root` names it. A launch the
mission no longer waits for, because it was abandoned or its window went, is not sent. The
workspace stays. A refused create is answered through `Missions::provision_failed` as a failed
launch: a `LaunchFailed` comment, and under the coordinator driver a line in its inbox.
A task-bound workspace serves its own task only, so a workspace with uncommitted changes never
passes to another task.

**The `kubiq-mission` server is the planner's, the coordinator's and the final reviewer's, and it
is small.**
`crates/kubiq-host/src/mcp/mission.rs`, catalogued as `mcp::catalogue::KUBIQ_MISSION`, offers
`mission_overview`, `read_brief`, `list_documents`, `read_document`, `write_document`,
`attach_document`, `detach_document`, `create_mission_task`, `create_mission_tasks` (the batch form,
resolving a prerequisite named by a key or an id created earlier in the same call), `request_phase`
and `start_task` (the coordinator's alone, while the mission runs: a ready task, or with `retry`
one whose worker stopped, checked by `Missions::start_refusal` and said into the host's inbox as
`MissionTask`, where `Missions::coordinator_task_action` turns a refusal into an update). `mission_overview` lists every task with its
status beside the counts. Workers have no mission server: they report through `use-task`, whose
`change_state` and `add_comment` move and comment on the task and whose `submit_review` gives a
reviewer's verdict (pass, or fail with findings, sent to the task under review). Neither takes a
mission argument: `AgentFacts::mission` resolves "which mission am I in" off the URL identity
(`D102`), and a call from an agent in no mission answers with a sentence rather than an error. Every
write that changes what the runner sees says `MissionSchedule` to wake it. `request_phase` records a
`PhaseRequested` comment and moves nothing. An attached document is an attachment on the parent
task, stored and never resolved by the host, as in the tasks server; `write_document` creates one of
the mission's own.

## Failure

| What happens | Result |
|---|---|
| A move is never answered | The card stays in the column it came from, drawn muted and saying it is waiting. Nothing times it out, and the mark comes off on the next answer naming that task |
| An edit is never answered | The field closes and the panel goes on reporting the task the host last confirmed, so the change reads as not having happened. What was typed stays in the form until the selection changes or the project is entered again |
| The host refuses a change to the work | The panel says what it would not do, puts the open field away, takes the waiting mark off, gives up on a `New task` that never arrived and withdraws a pending delete. The next thing the host confirms clears the sentence |
| The selected task is absent from a fresh listing | The panel closes rather than reporting a task nobody holds. The selection is left as it was, so the panel returns if a later listing carries the task again |
| A project's tasks cannot be written | The change holds for the session and one refusal says once that it is not durable. The card moves, so the board and the store disagree until a write succeeds |
| A plan is asked for or saved against a task with no `level` | The host refuses with `PlanError`; the plan tab is never offered for such a task in the first place |
| A mission has never had a plan written | The plan tab reports no plan rather than an error, the same posture an untasked mission's sub-task list takes |
| Exporting a plan fails, or the destination cannot be written | The tab's banner names the reason, in the same place a successful export reports its path |
| A block a save's matching could not carry forward | Its annotations are flagged `orphaned` rather than deleted, and the thread panel shows the banner instead of silently losing the comment |
| An annotation names a block the index no longer has | The host refuses with `PlanError` rather than creating one already orphaned |
| A mission panel or full view is open in a window that does not hold the project it was opened for | Both surfaces draw an empty page saying so, rather than nothing or a stale record |
| A mission panel or full view is open for a task whose `TaskRecord` has not arrived yet | Both draw a "Loading" empty page — a frame, not a state, since the task and its `MissionSnapshot` answer separately |
| A `MissionDeleted` names the task a `MissionView` is selected on | The selection clears. The snapshot leaves `OpenProject::missions`, so a panel or a full view still open for that task falls back to the "not held" empty page above rather than reporting a stale mission |
| A mission action is asked outside the phase it belongs to, or **Approve plan** with an empty plan | `MissionError` with a sentence; nothing is written |
| A launch fails — no definition tagged for the role, or the definition is gone | `MissionLaunched` carries `Failed`, the runner writes a `LaunchFailed` comment, and the task waits for **Start** or **Retry** rather than relaunching |
| The workspace a launch needs cannot be made — its branch exists or is checked out elsewhere | Nothing launches. The runner writes a `LaunchFailed` comment naming the refusal, and the task waits for **Start** or **Retry** |
| A worker exits, or is stopped, with its task still `in progress` | The task shows **⚠ worker gone** and **Retry**; nothing restarts on its own, and the same holds after a restart of the app |
| A reviewer fails the same task twice in a row | The loop stops and the task shows in Needs you with **Confirm anyway** |
| A project provider does not answer a list | The last rows stay, with their time and the reason. With no earlier answer, that provider shows the reason alone |
| A provider refuses an action | The reason is shown, and the action stays denied until the credential changes |
| An item changed after the user read it | The write is refused as a conflict, and the item is read again |
| A pull request got a push after the user read it | The page says so and offers **Reload**. A verdict and a merge are refused |
| A publish of a review stops halfway | Each entry reads as published or not sent |
| A write arrived, and the provider does not give the item back | The answer says that the change is made and was not read again |
| A part of Work on this or Finish fails | Its sentence says why. The other parts are done, and the verb can run again |
| A second verb is asked for an item while one runs | It waits for the first one, so each sees what the other made |
| The answer to a call for a child item is lost | Kubiq does not ask again. It links the child when it finds it |
| A write stops after its first call | The item is read again, and the refusal is shown |
| A provider does not answer during a synchronisation | The pass stops, and the project shows the failure |
| A project provider is removed | Its links and its branches go. The tasks stay |
| A mission parent is dragged to another column | The host refuses with `MissionError`: the phase moves through the mission's own controls |

## Related docs

- [`workbench.md`](./workbench.md) — the rail, the dock and the panels this mode is drawn inside
- [`workbench-teams.md`](./workbench-teams.md) — the graph's tasks drawer over the same set
- [`workbench-agents.md`](./workbench-agents.md) — the New agent form a task assignment raises
- [`../tech/transport-contract.md`](../tech/transport-contract.md) — the work and plan families on the wire
- [`../tech/decisions.md`](../tech/decisions.md) — `D157` through `D161`, and `D203`, the planning flow's own
  choices; `D164`, readiness derived rather than stored; `D165` and `D166`, the mission as its
  parent task and one full-view state; `D217`, a deterministic runner and no coordinator (it
  supersedes `D167` through `D172` and `D176`); `D179`, the catalogue and task stores'
  unknown-field bag; `D301` through `D306`, the project providers
- [`../backlog.md`](../backlog.md) — what this mode still lacks

## Next steps

- Reorder a task's sub-tasks, which `MoveStep` names on the wire for exactly that.
- Hand a sub-task to an agent, so `Step.owner` is set by something.
- Remember which of the board's columns were shut.
- Reach a status change from the keyboard, so a card can move without a drag.
