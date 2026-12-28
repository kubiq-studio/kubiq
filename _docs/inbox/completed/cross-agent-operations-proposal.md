---
id: inbox-cross-agent-operations
title: Proposal — cross-agent operations, and one Kubiq agent over every project
kind: proposal
status: proposal
summary: How a hosted agent starts, messages, inspects and stops other hosted agents on any harness, whether a child is interactive or runs in the background, and how one Kubiq-scoped agent reaches the tasks, wiki, runtime state and agents of each open project, lists the projects in history, and proposes to open one or to create a new one.
read_when: you are deciding how one hosted agent starts, messages or inspects another, what a background agent is, or how an agent reaches a project it was not started in
updated: 2026-12-28
depends_on: [inbox-agent-graph-final, inbox-agents-definitions, inbox-agent-portability, inbox-hitl-dialogs, inbox-message-queue-steering, inbox-conversation-record, inbox-mission, feat-workbench-teams, tech-transport, tech-decisions]
---

# Proposal — cross-agent operations, and one Kubiq agent over every project

> **Implementation status, 2026-12-28: implemented.** Phases 1 to 6 are built. What differs is below. Where the
> text states another status, this block is correct.
>
> **Done** (`D318` to `D329`)
> - `agent_list`, `agent_inspect`, the digest, the process tree and `AgentDefinition::reach`.
> - `agent_start`, `agent_send`, `agent_report` and `agent_stop`. The inbox on disk, the automatic report, the
>   limits and the lineage (`crew.rs`).
> - The approval card, the leases and **Revoke approvals**.
> - `AgentDefinition::delegates`, and **Take over**.
> - A mission starts its agents and speaks to them with the same start and the same inbox (`D320`).
> - The marks of §5.1 in the chat, the sidebar and Teams. The agent over all projects on top of All Teams.
> - The `project` argument, and `kubiq-projects` with its four tools. The system project and the Kubiq agent.
> - Phase 6: the token budget, SQL and stores, projects on a drone, and `kubiq mcp-tool`.
> - **Stop family**, the record of an action under a lease, the inspector, and the board and the wiki of the
>   Kubiq agent.
>
> **Different from the text**
> - The tool is `agent_start` and not `agent_spawn`. An interactive child opens no tab by itself.
> - `run_dir` is not answered, because the harness's login is in it. The title of an open tool call follows the
>   rule of the transcript. The states `not_started` and `terminal` exist beside the six of §4.
> - The exit code, the isolation and the servers of the definition itself are not in `launch`.
> - The card uses the dialog that exists, with five options. One action is one dialog of the batch.
> - A lease for a message covers one reader and not a server and a project.
> - Lineage is in `crew.json` and not on `ConversationRecord`. An assignment keeps the parent.
> - The hop limit is 20 and not 8, so a parent can work with three children for some rounds. Over it, the
>   message waits for the user's next prompt, with a count on the agent.
> - `max_children` is a constant (3) and not a field. `interaction` is only an argument of the start.
> - A background child keeps `ask_user_question`, and the question goes to the user. It unloads by the normal
>   idle rule and not after its report.
> - The card of `project_create` lets the user change the name and the folder, and nothing else.
> - The inspector is the **Now** section of the Info panel, and not a screen of its own.

**The proposal in five lines**

1. A new built-in MCP server, `kubiq-agents`, holds six tools: list, inspect, start, send, report
   and stop.
2. Nothing blocks. A tool returns at once, and a result arrives as the next turn of the parent.
3. A child is a real conversation with a harness of its own. It is `interactive` or `background`,
   and the user can change that at any time.
4. The host keeps a live digest of each conversation. Inspection reads the digest.
5. The Kubiq agent is an ordinary agent with the reach `kubiq`. It uses the task, wiki and other
   servers that exist today, with one more argument: `project`.

## 1. What the tree holds

| Need | In the tree | Missing |
|---|---|---|
| Know which agent calls | One loopback listener, identity in the path (`D102`), a bearer token per agent (`D246`) | — |
| Call the run loop from a tool | `WorkspaceAsk` in `mcp/workspaces.rs`: a channel, a wake and a bounded wait | An ask for agents |
| Start an agent on request | The mission runner asked one window (`D170`, `D217`) | A launch that belongs to no mission |
| Record who asked | `StartConversation.spawned_by` fills `WorkAgent::parent` | A caller that sets it. The record on disk does not hold it |
| Give an agent a turn from the host | `answer_as_turn`, `DocQueue`, the coordinator inbox (`D235`) | One general inbox |
| Know what an agent does | The window derives it from the stream (`refresh_agent_record`) | A copy in the host |
| Ask the user, then act | The armed dialog (`D210`), and *Apply* for database writes (`D262`) | The same for "open project" |
| Reach a project's tasks and wiki | Each server resolves `AgentFacts::project` | A choice of another project |

Four facts from the code shape the design:

- **The host does not know the activity of an agent.** `start_conversation` writes
  `Activity::Thinking` once. Only the window computes the real value. An inspection tool that reads
  `WorkAgent` today reports each agent as thinking.
- **`WorkAgent::parent` is not a lineage.** `Work::assign_agent` clears it. A child that takes a task
  loses its parent.
- **A conversation needs a window.** The pump ends when its window is gone. An agent can start only
  in a project that a window holds.
- **Tasks and the wiki do not need a window.** `Work::tasks` and `Kb::sources` load by project id, so
  they can answer for a closed project. The Kubiq agent does not use this: a closed project is only
  listed (§7.2).

### The precedent to respect

`D170` let a mission agent request a spawn, and `D217` removed that. The reason was that a model
spent tokens on a decision that a table of prerequisites makes. That reason stays correct:

- **Structured work is a mission.** Its runner is the only thing that starts its agents.
  `agent_spawn` refuses an agent that is in a mission, and it names `start_task` in the refusal.
- **`agent_spawn` is for work with no plan**: a second opinion from another harness, a parallel
  investigation, a delegation to another project.

## 2. The tools

The server is `kubiq-agents`, a `ServiceReach`. A definition must name it. It is not in
`ALWAYS_MCPS`.

| Tool | Does |
|---|---|
| `agent_list` | Lists the agents in reach: handle, title, project, harness, state, parent, task. Lists the definitions that the caller may start |
| `agent_inspect` | Answers one agent in full, by section: `runtime`, `context`, `tasks`, `transcript` (§4) |
| `agent_spawn` | Starts a child from a definition: `definition`, `prompt`, and optionally `project`, `workspace`, `task`, `interaction`, `title` |
| `agent_send` | Puts a message in the inbox of an agent |
| `agent_report` | A child tells its parent `progress`, `question`, `done` or `blocked`, with a summary |
| `agent_stop` | Cancels the turn of a descendant, or unloads it. Never deletes a conversation |

An agent names another by its handle (`codex 2`), which is unique in a project. Across projects the
form is `<project>/<handle>`. The id is also accepted.

**Why MCP and not the `kubiq` CLI.** [`agent-definition-portability.md`](../partial/agent-definition-portability.md)
§3 recommends a CLI. Since then `D246` gave each run a token, and each harness already takes the
injected servers. MCP needs no new binary path, socket or process check. The handlers do not depend
on the transport, so the command of `D326` calls them too. Neither choice separates a harness's own subagent from its
parent, because both share one identity.

## 3. Messages and results

**Delivery is automatic. An agent never reads an inbox, and there is no tool to read one.** The host
pushes the messages in as a turn, the way a prompt from the user arrives. The harness needs no
support for this, and a model cannot forget to look. The sender and the recipient do nothing more.

**One inbox for each agent, in the host.** It is a waiting queue. `agent_send` appends a message and returns. The run loop
delivers when the recipient is between turns. All the waiting messages go as one turn.

```text
agent_send ──► inbox (on disk, beside conversation.json)
                 │ recipient between turns?   yes ─► one turn with every message
                 │ mid-turn                        ─► wait for the turn to end
                 │ unloaded because it was idle    ─► resume it, then deliver
                 │ stopped by the user             ─► hold, and show the count
```

- **No tool waits for an answer.** `ASK_PARK_SECS` is 45 seconds because harnesses end a slow tool
  call. A child works for minutes. This is the decision of `D175` again.
- **A message never steers a running turn.** `D234` permits it on some harnesses. Another agent must
  not interrupt what the user asked for.
- **The inbox is on disk.** The queue of `DocQueue` is in memory and a restart loses it. That is not
  acceptable for a result that cost money.

**A result comes back without a request.** When a child calls `agent_report`, or when its turn ends
with no report, the host puts one line in the parent's inbox. The line holds the state, the last
message of the child, cut at a limit, and the call that reads the rest. The host says "turn ended",
not "done". Only the child can say `done`. The pump keeps `first_reply` today and needs a
`last_reply` beside it.

**Each delivered message names its sender.** The host writes the header, so an agent cannot forge
it:

```text
[Kubiq] Message from agent "codex 2" (project api, your child). This is not from the user.
```

**Loops end by rule.** Each message carries a hop count. A turn from the user sets it to zero, and a
delivery adds one. Over the limit (8) the host holds the message and asks the user. Only a
parent-child pair reports automatically, so two peers cannot wake each other for ever.

## 4. Inspection

The pump sees each event. It writes an `AgentDigest` that the coordinator and the MCP threads read
under a lock. The window keeps its own reading. `agent_inspect` answers these sections:

| Section | Holds | Source today |
|---|---|---|
| **`runtime`: state** | `starting`, `working`, `needs_you`, `idle`, `unloaded`, `failed`. The current tool and its duration, the length of the turn, the time since the last event, open subagents, inbox count, last error | `Turns` and `Work` hold a part. The digest adds the rest |
| **`runtime`: process** | PID, uptime, CPU, memory, child processes with their command names, exit code | Not reachable for a conversation. A pane has its PID. `sysinfo` is in `kubiq-host` |
| **`runtime`: launch** | Harness, account id, model, thinking level, mode, isolation and policies, MCP servers, skills, the tools that the harness reports, harness session id, `run_dir` | `AgentFacts`, `PendingConversation`, `SessionStarted` |
| **`runtime`: spend** | Tokens in and out, cost, cache share, state of the rate limit | `UsageRecord`, the usage meter, the quota cache |
| **`context`** | Context window used and total, folder, workspace, branch, uncommitted files, definition, parent and children | The digest, `project_facts`, git |
| **`tasks`** | The assigned task or mission, and the agent's own to-do list | `Work`, and `ConvUpdate::Plan` |
| **`transcript`** | The last entries: messages, tool titles with their status. No tool output and no reasoning | A bounded ring in the digest |

- **Process facts need one addition in `agent-manager`**: the bridge must state the PID of its
  child. The host samples the process tree when a call asks, and not on a timer. A run under
  isolation starts below a wrapper, so the answer reports the tree and not only the root.
- **Command names only.** An argument list or an environment can hold a secret. Neither is returned.
- **A value that nobody reported is absent.** It is not zero. A harness with no usage report says so.
- **The ring is not the conversation record.** It has a fixed size and a restart empties it.
  [`conversation-record.md`](../partial/conversation-record.md) is the durable form, and the
  transcript section can read it when it exists.
- **A pane** appears in the list with process and launch facts. It has no transcript, because its
  bytes are opaque. It cannot receive a message, because text written to its terminal corrupts the
  harness. It can call the tools.

The same digest can feed an **inspector** in the interface, so a person and an agent read the same
values.

## 5. Interactive or background

A child is always visible: it has a card in Teams and a row in the sidebar. `interaction` states who
it works with.

| | `interactive` | `background` |
|---|---|---|
| Works with | The user | Its parent |
| Opens | A chat tab, without focus | Nothing. A click opens it |
| Composer | On | **Take over** makes it interactive |
| `ask_user_question` | Goes to the user | Not injected, even if the definition names it. The child calls `agent_report` with `question` |
| Harness permission prompt | Goes to the user | **Also goes to the user**, through the bell and `needs_you` |
| When its work is done | Stays loaded, by the normal idle rule | Unloads after the report. A new message resumes it |

- **The parent never answers a permission prompt.** If it did, an agent could approve what the user
  refused to approve for it. A background child needs a definition whose mode does not prompt. The
  form says this when a definition does not have one.
- **Either value can change.** `SetConversationInteraction` does it in both directions. The available
  MCP servers are fixed at launch, so the tool that asks the user changes at the next resume. Until
  then the host sends the question to the right reader.
- **The definition can limit it**: `either` (the default), `interactive` or `background`. The parent
  chooses inside the limit. With no choice, a child is `background`.

This is not the illustrator of `D293`. That is a hidden helper with one tool and no record.

### 5.1 What the screens show

Two facts have a mark, and the marks are independent. An `interactive` child has the second only.

| Mark | Says | Where |
|---|---|---|
| **Background** | The agent works for its parent, and its composer is closed | The sidebar row, the head of the chat, the card in Teams |
| **Controlled by *name*** | Another agent started it and gets its results | The same three. A click goes to that agent |

- **In a chat**, a line under the head says "Background agent, controlled by `boss`", with **Take
  over**. A message from an agent has the name of its sender, and does not look like one of the user.
- **In Teams**, the card has the marks, and the line from the parent's card is the one that a parent
  has today. A background card also has a dashed edge, because a mark is too small to read at a low zoom.
- **After Take over**, the background mark goes. The second mark stays while the parent lives.
- The marks use an icon and a word. They do not use colour alone, because colour says the activity.

**All Teams puts the Kubiq agent alone on top.** It is in no project fence. Its card stands above
all of them, in the middle, and a line goes from it to each agent that it controls, across the
fences.

- **Controlled** is an agent that it started, or one that it holds a lease to message (§6.1). The
  second line is dashed. An agent that it only sees has no line, because then every card has one.
- The arrangement packs the fences first and then places this card, so no arrangement changes. A
  dragged fence takes its end of the line with it.
- It shows while its conversation exists, whatever the filters of project and state hide. A line to a
  hidden card is not drawn.
- **Teams** of one project does not show it. The mark on the card names it.

## 6. What an agent may do

Four new fields on `AgentDefinition`. Each has a default that changes nothing.

| Field | Values | Meaning |
|---|---|---|
| `reach` | `family` (default), `project`, `kubiq` | Which agents it sees and may message, and which projects |
| `delegates` | Definition ids, empty by default | What it may start. Empty means that it cannot spawn |
| `max_children` | A number, default 3 | Live children at one time |
| `interaction` | `either` (default), `interactive`, `background` | How a child from this definition may run (§5) |

1. **A project definition can never have the reach `kubiq`.** Such a definition can come from a
   cloned repository. The host reads the value from global definitions only. The other fields
   are in the fingerprint of `D230`, so a change by an agent needs approval.
2. **`delegates` limits what an agent may ask for. The user approves the start (§6.1).** A child can
   have a wider mode or more servers than its parent, and the approval card shows both. The parent
   cannot choose a mode, an account or a server.
3. **`accept_all` never passes to a child.**
4. **A child's reach is never wider than its parent's.**
5. **Transcripts are for ancestors.** Any agent in reach sees the state. Only an ancestor, or an agent
   with the reach `kubiq`, reads the transcript.
6. **Depth is 2**, and the host has a total limit (8) for agents that an agent started. Over a limit
   the tool refuses, and it says which limit.

A token budget is optional, on the definition. It covers the agent and the agents under it (`D323`).

### 6.1 Approvals with a time limit

An agent asks before it starts a child, and before it writes in another project. The card offers:

> **Accept once** · **Accept for 15 minutes** · **Accept for 2 hours** · **Accept for 1 day** · **Don't accept**

A choice with a time makes a **lease**. While the lease is valid, the same kind of action runs with no
card.

| Action | A lease covers |
|---|---|
| Start a child | This agent, this definition, this project |
| Write tasks in another project | This agent, that project's board |
| Write the wiki in another project | This agent, that project's wiki |
| Another write there: a document reply, a test run, a message to an agent that is not its child | This agent, that server, that project |

- **No approval is necessary** to read, to message its own parent or children, or to write in its own
  project.
- **A lease never covers** `project_open`, `project_create` or a harness's own permission prompt.
  Each one asks every time. A delete in another project stays refused.
- **A lease does not raise a limit.** Depth, `max_children`, the host total and `delegates` still
  apply.
- **The agent does not wait.** The tool files the action, answers "waiting for the user", and the card
  opens when the turn ends. The host then runs the action and tells the agent the result as its next
  turn. This is the flow of a database write (`D262`).
- **One card holds every action of a turn.** Five new tasks for one board are one row that shows the
  five titles. Each row has its own choice.
- **The lease starts when the user accepts, and it uses the clock of the host.** When it ends, a
  child that runs continues. Only the next action asks.
- **Leases are in memory.** They end when Kubiq stops, when the agent is closed, and when the project
  closes. A child does not inherit one.
- **The user can see and end them.** The agent's menu lists each lease with the time that is left and
  **Revoke**. Each action that ran under a lease goes in the notification history, without a sound.

The card is new. An `AskQuestion` takes four options (`MAX_OPTIONS`) and this needs five. The armed
table and the delivery at the end of the turn are the ones that exist.

## 7. The Kubiq agent

One agent coordinates the agents of each open project. It is a **global definition with the reach
`kubiq`**, and not a new kind of agent. Kubiq writes one at the first start of the agent (`D322`), with a
prompt that says: delegate, do not edit code.

### 7.1 Where it lives

A conversation belongs to a project (`ProjectId` is required in the start, the owner table, the
record and the stores).

| Option | Result |
|---|---|
| Make the project optional | Correct in theory. It changes the contract, each store and each screen |
| Run it in a project the user picks | No new code. Its context and tasks mix with that project's |
| **A system project, hidden from the picker** (decided) | A folder under the config root, and a `system` flag on `ProjectRecord`. It gets its own board, wiki and history with no more code |

It is not a git repository. With isolation on, the agent cannot read the folder of another project.
That is intended: it learns about code from the agent that works there. With isolation off, only its
prompt keeps it out, and the settings page must say so. Its chat opens from **Control**, beside the
overview of agents, and in **All Teams**.

### 7.2 Tasks, wiki and the rest: one argument, not new servers

Each built-in server takes its project from the `AgentFacts` that the listener clones for each call.
For a caller with the reach `kubiq`, the listener does two things:

1. `tools/list` adds an optional `project` argument to each tool of a permitted server.
2. `tools/call` removes the argument, resolves it by name or id, and replaces `facts.project`. The
   handler does not change.

**Only an open project answers.** A project is open when a window holds it. For a project in history
the call is refused, and the refusal names `project_open`. The user closed that project, so its tasks,
its wiki and its agents are out of reach until the user opens it again. The host checks this on each
call, so the access ends when the user closes the project.

The coordinator publishes a snapshot of the catalogue for this, so a call does not wait for the run
loop.

| Server | From another open project |
|---|---|
| `manage-kubiq-tasks` | Read. Write with an approval (§6.1). No delete |
| `kubiq-kb` (the wiki) | Read. Write with an approval, where the source permits it. No delete |
| `kubiq-doc` | Read plans and documents. Reply to annotations with an approval |
| `project-info` | Read |
| `kubiq-tests` | Read results. Start a run with an approval |
| `kubiq-agents` | List and inspect. Start, and message an agent that is not its child, with an approval |
| `kubiq-items` | A later phase. It resolves from a workspace |
| SQL, stores | Read with an approval. Each change shows its **Apply** dialog (`D324`) |
| API, browser, remote | **No**. The Kubiq agent asks an agent in that project |

A mission stays the way to run structured work in a project. The Kubiq agent can write its tasks. The
user presses **Start mission**.

### 7.3 Projects

A second server, `kubiq-projects`, for the reach `kubiq` only:

| Tool | Does |
|---|---|
| `project_list` | The open projects, with task counts by status, live agents and agents that need the user. The projects in history, with name, folder, last opening and whether the folder is there. Nothing else |
| `project_overview` | One open project: the board, the mission phases, the wiki sources, the branch and its changes, the agents with their digest |
| `project_open` | Proposes to open a project from history |
| `project_create` | Proposes a new project |

The last two are proposals. Nothing happens until the user confirms.

**`project_open`**

1. A project that is open answers at once.
2. For a closed one, the tool arms a dialog with the name, the folder and the reason, and it returns.
   This is the flow of a database write (`D262`).
3. The turn ends and the user chooses **Open** or **Don't open**.
4. The window of the Kubiq agent opens the project **behind the project on screen**. `take_project`
   opens and also activates, so this needs a variant that does not activate.
5. The answer arrives as the next turn, and the agent can spawn there.

`project_open` never takes a project from another window. It never answers the trust prompt of `D230`. A missing
folder is refused. The window connects a project on a drone (`D325`). There is no tool that closes a
project.

**`project_create`** has the same dialog and one of three sources:

| Source | On **Create** |
|---|---|
| A folder that exists | `AddProject`, as the picker does |
| A repository URL | `CloneRepo`, with a connection that the user has |
| A new folder | The host makes the folder, and `git init` if the proposal says so. This is new: `AddProject` refuses a path that does not exist, and never creates one |

1. The proposal holds the name, the location, the source and the reason. It can also hold the first
   tasks. The dialog shows all of it.
2. The user can edit the name and the location before **Create**, or choose **Don't create**.
3. A new folder must not exist or must be empty. Nothing is overwritten.
4. The project opens behind the project on screen, and the first tasks go on its board.
5. The answer arrives as the next turn. A clone answers when it ends. No agent starts by itself.

### 7.4 One example

> *User:* "Find out why the release is late, and get the API fix going."

1. `project_list` shows `web`, open, with an agent in `needs_you`, and `api` in history.
2. `agent_inspect(web/claude)` shows a permission prompt open for 40 minutes. The Kubiq agent tells
   the user. It cannot answer it.
3. `project_open(api)` raises the dialog. The user chooses **Open**.
4. `project_overview(api)` and a wiki read name the blocked task and its cause.
5. `agent_spawn(definition: fixer, project: api, task: T-41)` raises a card. The user chooses **Accept
   for 2 hours**, and a background child starts.
6. The child reports `question`. The Kubiq agent answers from the wiki with `agent_send`.
7. The child reports `done`. The Kubiq agent moves the task to *in review*, after an approval for that
   board, and tells the user.

## 8. How a spawn runs

```text
agent ─ agent_spawn ─► listener ─ AgentAsk ─► run loop: reach, delegates, limits, project open?
                                                 │ no lease: "waiting for the user", then the card (§6.1)
                                                 │ a lease, or accepted
                                                 │ AgentLaunch, To::Client(the window with the project)
                                              window: mints the id, sends StartConversation{spawned_by}
                                                 │ AgentLaunched
agent ◄── handle, id ────────────────────────────┘        under a lease: the tool's result
                                                          after a card: the next turn
```

- **The window mints the agent**, as `D170` decided. It shares its body with
  `compose_mission_launch`.
- **One window gets the request**, chosen as `browser_target` chooses it. This avoids `G348`, where a
  broadcast could start two agents.
- **The definition's own prompt must be applied.** `compose_mission_launch` sends
  `system_prompt: None`. The New agent form resolves the prompt, so a spawn uses that path.
- **Lineage goes on `ConversationRecord`** (`spawned_by`, `interaction`), and `WorkAgent` gets an
  `origin` that an assignment does not clear. `parent` keeps its present meaning.

| Event | Result |
|---|---|
| The parent is closed | Its children continue, and their reports wait. The close dialog offers **Stop its agents** |
| The parent is stopped by the user | Its inbox holds. Nothing resumes it |
| The child's harness fails | The parent hears `failed`, with the error |
| The child's window closes | The child stops, as today. The parent hears it |
| Kubiq restarts | Inboxes and lineage survive. Nothing starts by itself |
| Two children edit one folder | Nothing prevents it. The parent creates a workspace first (`D252`) |

## 9. Phases

Each phase is useful alone.

| # | Phase | Contents |
|---|---|---|
| 1 | **See** | `AgentDigest`, the PID in the bridge, `agent_list`, `agent_inspect`, the field `reach`. Read only |
| 2 | **Talk and approve** | The approval card and the leases, the inbox, `agent_send`, hop limit, message headers, the inbox count on a card |
| 3 | **Start** | `agent_spawn`, `agent_report`, `agent_stop`, `interaction`, `delegates`, limits, lineage, the marks in the chat, the sidebar and Teams (§5.1) |
| 4 | **Every open project** | The `project` argument with the open check, `kubiq-projects`, `project_open`, `project_create` |
| 5 | **The Kubiq agent** | The system project, the shipped definition, its chat in Control, its card on top of All Teams (§5.1) |
| 6 | **The rest** | SQL and stores across projects, token budgets, drone projects, the CLI |

Phase 4 needs phase 1 and the approvals of phase 2. If the Kubiq agent matters most, build 1, the
approvals, 4 and 5 first: it then sees each open project and writes its tasks, and it cannot start
agents.

## 10. Decisions

**Taken by the owner, 2026-12-27**

| Question | Decision |
|---|---|
| Home of the Kubiq agent | A hidden system project |
| Start of a child | Ask, with a lease of 15 minutes, 2 hours or 1 day |
| Task and wiki writes in another project | The same |
| Reach of the Kubiq agent | Open projects. A project in history is only listed |
| New projects | The agent proposes, the user confirms |
| Background and controlled agents | Marked in the chat and in Teams (§5.1) |
| The Kubiq agent in All Teams | Alone on top, with lines to the agents that it controls (§5.1) |

**Open.** The text above uses the recommendation.

| Question | Recommendation | Other choice |
|---|---|---|
| Default for a child | `background` | `interactive`, which opens a tab for each child |
| Who answers a background child's permission prompt | The user only | The parent, for read-only tools |
| Peers in one project may message each other | Only with the reach `project` | Never. Only parent and child |
| Leases after a restart | They end | Keep them until their time ends |

## Related docs

- [`agent-graph-final.md`](../partial/agent-graph-final.md) — §6 and §8, the project manager role and
  the first form of these tools. This proposal replaces its pull inbox with delivery between turns
- [`agents-definitions.md`](../partial/agents-definitions.md) — the dimensions that `reach` and `delegates` use
- [`agent-definition-portability.md`](../partial/agent-definition-portability.md) — grants for each
  function, which can refine `delegates` later
- [`conversation-record.md`](../partial/conversation-record.md) — the durable transcript
- [`../../tech/decisions.md`](../../tech/decisions.md) — `D102`, `D170`, `D175`, `D207`, `D210`,
  `D217`, `D230`, `D234`, `D235`, `D246`, `D252`, `D262`, `D293`, `D320`
