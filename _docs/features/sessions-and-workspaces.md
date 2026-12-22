---
id: feat-sessions
title: Sessions and workspaces
kind: feature
status: draft
summary: A session is a named piece of work that owns a folder and outlives the agents inside it; a workspace is one running agent within it, and the two have separate lifecycles.
read_when: you are changing how sessions are created, attached to, persisted, or how an agent is spawned into one
updated: 2026-12-22
verified: 2026-11-07
code_anchors: [crates/kubiq-host/src/coordinator.rs, crates/kubiq-host/src/agent.rs, crates/kubiq-host/src/conversation.rs, crates/kubiq-host/src/conversation_record.rs, crates/kubiq-host/src/history.rs, crates/agent-manager/src/session.rs]
depends_on: [tech-transport]
review_cycle: monthly
---

# Sessions and workspaces

## Purpose

A developer running several agents needs somewhere to put them. A **session** is that place: a named
piece of work with a home folder, holding the agents serving it. A **workspace** is one of those
agents — a single running harness with its own directory and its own terminal. The user attaches to
a session to see and drive its workspaces, and detaches without ending anything.

## Behaviour

**A session is a grouping, not a process.** It owns a name, a home folder and a creation time, and
holds zero or more workspaces. Creating one starts nothing; it makes a place for workspaces to be
started in. Several sessions exist at once and are independent of each other.

**A session's home folder is created if it is absent.** The default is the workspace folder under
the application's own directory.

**A workspace's working directory is its project's, not its session's.** `SpawnWorkspace` names a
project, and the host resolves the folder from that project's record; an optional path relative to it
starts the harness in a subdirectory. The session's home folder is what a session with no project
would fall back to, and no caller does that — a window with no project spawns nothing.

**Attaching is how the user sees a session.** Attaching returns the session and the full list of its
workspaces, so the UI can rebuild the panes from one message rather than reconstructing state
incrementally. Detaching removes the view and touches nothing else — the agents keep running, and
reattaching finds them where they were.

**A workspace is one agent, one project, one terminal.** It carries its agent type, the project it
runs in and where inside it, its terminal dimensions, and whether the process is alive. It carries no
absolute path: the interface is told which project, and holds the name and colour for that already. Spawning one creates a pseudo-terminal,
launches the harness inside it, and starts streaming output.

**A workspace never outlives its session in the user's model.** Closing a session closes its
workspaces. The reverse does not hold: a workspace can exit while its session continues, and the
session is still there to spawn another into.

**A linked workspace of a project can be for a work item.** Here "workspace" is the folder and its
branch (`D249`). Its record names the item of a project provider, and an agent that runs in it can
reach that item. The verbs that make and remove such a workspace are in
[`workbench-tasks.md`](./workbench-tasks.md).

**The agent type must be registered.** Spawning names an agent type; an unregistered name is
rejected with an error the user sees, rather than a failed process spawn they have to interpret.
The register is the harness library's own list, so a harness it learns about is offered without a
change here, and each row says whether that harness can be started here — its own binary found on
this machine, or a command override configured for it — a row that cannot start says so before it
is picked. A name the library does not know is a program, which is how a shell reaches a pane.

**A pane's run takes the same picks a conversation's does.** `SpawnWorkspace` carries an
`AgentPicks` record — the identity, the saved setup, the model, the level, the permission mode and
the MCP servers to inject — and `Agents::compose` hands it to the same composition
`Agents::converse` uses, differing only in the face: `IoModes::Passthrough` and a pseudo-terminal
rather than a structured bridge. So a harness started from the new-agent form's `Start in terminal`
is the same run the form's `Start` would have made, drawing its own screen instead of a transcript.
The new-pane menu and every shell row name nothing and send the empty record, which is the
zero-config start the library resolves whole.

**An agent is composed, not executed.** Starting one provisions a throwaway configuration directory
for that run, and the harness is launched against it with the environment the library computed —
what that composition reads and writes is the harness library's, in
[`../tech/agent-manager.md`](../tech/agent-manager.md). The directory belongs to
the pane: it is named by it, and it is deleted when the pane closes. No login is in it — a
harness keeps its login in the account's own home (`D194`). One left behind by a process that was killed is deleted at the next start.

**The record outlives the run directory.** A run is recorded under Kubiq's own root the moment it is
composed — one directory per run, named by the pane's or the agent's id, holding the metadata of
what was launched, where, as whom and in which face. Before that run directory is deleted — on a
pane close, on a conversation being retired, and on the startup sweep of what a killed process left
— the harness's own transcript is copied in beside that metadata and the record is stamped as
finished. So a conversation's full record survives the pane it was held in, and a run that crashed
leaves one too: its finish time is the sweep's, and its exit code is unknown rather than invented.
Which files are a harness's record is the harness library's answer, not Kubiq's, and a harness that
does not answer leaves metadata alone.
**A conversation the user marks persistent survives a restart, and the run directory is how.** That
directory is not scaffolding around the conversation — it holds the harness's own session store,
because every harness's config lever is pinned to it — so keeping it is what lets `--resume`, or
ACP's `session/load`, work after Kubiq has been quit and reopened. A marked conversation is therefore
*parked* rather than retired when its window closes or its harness exits: the harness stops, the
directory stays. Kubiq's own row beside the metadata carries what a relaunch needs and the library's
record does not — the agent definition, the picks, where the message sequence had reached, the title, and the
flag itself. Copying that directory instead of keeping it is what forks a conversation onto a second
agent. `D97` is the decision and its costs.

Nothing is kept for a conversation nobody marked: it is retired exactly as before, which is what
stops the run root growing without bound. The archived transcript beside the metadata is still data
rather than a resume — the resume is the store in the run directory, not the copy of it. Old records for unmarked conversations are collected after
`HostSettings.retain_conversations_days`; a marked one is never collected on a timer, only by an
explicit delete. The sweep runs once per start on a thread of its own, and an age is the later of
`finished_at` and `created_at`, both milliseconds.

**A conversation whose harness can load a session is kept without being marked** (`D216`). When the
ACP handshake advertises `loadSession`, the host sets `ConversationRecord::restorable` and
`WorkAgent::restorable`; the startup sweep and the quit path spare the run directory of such a row
exactly as they spare a persistent one, but the retention window still collects it. The interface
remembers the tab (`ViewPrefs.chats_restorable`) and, while `HostSettings.restore_conversations` is
on (the default), reopens it at the next start and loads the session; off, the tab comes back
waiting on the Restore page. **The user's prompts are written down** to `sessions/<agent id>/prompts.jsonl`
as they are sent. When an ACP agent could not load its session, or refused the handshake, the host
replays them into the transcript so the user's side is not lost; an agent that loaded its session
replays its own history, and a non-ACP harness is never given the file's replay (`D215`).

**A resumed conversation redraws its transcript from the harness's own record.** An ACP agent
replays it through `session/load`; Claude Code's native bridge reads the session's transcript file
(located by the library's `Harness::session_transcripts`, never by a path Kubiq names) and Codex's
takes `thread.turns` from its resume — each ahead of the bridge's `SessionStarted`, which is what
`IoBridge::replays_history` says. Claude Code's replay draws the conversation's own messages,
thoughts and tool calls with their results, a compaction as its divider, bills nothing and leaves
no call running. **Only a revived window draws it** (`PendingConversation::redraw`, set by
`revive_conversation`): an unload and a resume in the same run relaunch into a window that still
holds every block, so the launch wraps the bridge in `conversation::without_history`, which drops
the replayed transcript and lets the rest of the handshake through.

**A conversation the harness kept can be resumed from the new agent dialog.** Here "session" is the
library's sense. `ListHarnessHistory` asks every available harness's own store, through
`Harness::list_sessions`, in the user's own home and in each account's home. The host joins Kubiq's
own track, keyed by harness and harness session id (`crates/kubiq-host/src/history.rs`). The track
is one file for each project, `<config root>/harness-history/<project id>.json`. It sits in the
config root, so nothing lands in the user's repository. The host reads a project's file when it
first needs it, and keeps at most 500 rows for each project. The track holds what the harness store
lacks: the agent, the title and summary, and the launch options. The launch options are the
definition, the model, the thinking level, the mode, the MCP servers, the skills, the policies and
the grants. The grants stay in the host and do not cross the wire. The host writes a row when a
conversation's harness names its session, on a rename, on a harness title, on the naming pass, and
when the harness process goes. It takes the launch options from the pending recipe. No collector
removes a row when its conversation ends. `ForgetProject` deletes the project's file. An earlier
Kubiq wrote one file, `<config root>/harness-history.json`. The host splits it by project once, on
open, and removes it when every project's file is written. A row with no project is dropped.
`ResumeHarnessSession` starts the conversation through `start_conversation` with the row's launch
options and the message's account. The account is the home the session was found in. The host then
sets `PendingConversation::resume` and `redraw`, and launches it as a revive does, so the harness
replays the history. The launch also writes the token into the library's record, so a revive after a
restart continues the same session.

**The row carries every flag that is Kubiq's rather than the harness's**, and persistence is one of
three. `ConversationRecord` in `crates/kubiq-host/src/conversation_record.rs` holds `persistent`
beside `accept_all` — every permission the harness asks for answered with allow, in the host,
unasked — and `debug_dump`, that one conversation's traffic written to a file. All three default to
false where the row does not name them, all three are flipped from the conversation's own
three-dots menu, and none of them reaches the child process: the harness is launched the way it
would be launched regardless and learns nothing. Because a flag is on the row rather than on the
running conversation, a launch reads it back — a conversation unloaded and resumed keeps accepting,
and keeps writing to the capture it was writing. `D98` is the decision and its costs.

**Unload is not delete.** A conversation's harness can be killed without ending the conversation —
`UnloadConversation`, answered by `ConversationUnloaded` — and unlike a pane close or
`EndConversation`, that keeps everything: the transcript, the `WorkAgent`, and the run directory with
whatever was seeded into it. Only the harness process and its pump go. What is kept is exactly what a
resume (`ResumeConversation`, or the next `PromptAgent`) needs to start the harness again under the
same `agent_id`, continuing the same message sequence rather than starting a new one. Delete
(`EndConversation`) is still what removes the run directory and its credentials, and takes the
conversation with it.

**A harness that exits on its own is parked, not ended.** The coordinator's `reap_conversations()`
puts a conversation whose process died unasked — a crash, an auth or API error, or a one-shot
turn finishing — back as unloaded, so Unload, Resume and Close keep working from the errored state.

**An abort is an unload that does not ask.** `UnloadConversation` asks the harness to shut down
and waits for it to; `AbortConversation` kills its process and reaps it afterwards, for the harness
that does not act on the ask. The two are the same unload otherwise, down to the
`ConversationUnloaded` that answers both, and the interface reads them identically.

**An idle agent is unloaded by the host.** `HostSettings.unload_idle_minutes` is the time, sixty by
default, and `0` never unloads one. The coordinator looks every fifteen seconds (`unload_idle`) and
takes one conversation per pass, because an unload waits on its thread. It is an ordinary unload, so
the next `PromptAgent` starts the harness again on the same session. The time counts from the last
prompt, or the last event of the harness that is not a rate-limit gauge (`Conversation::idle_for`).
A conversation stays up while one of these is true:

- A turn, a subagent or a permission request is open. A subagent can outlive the turn that started it.
- A dialog, a held answer or a queued document waits, or a figure or a canvas is being made for it.
- Its harness cannot load the session again: there is no session id, or the ACP agent does not
  advertise `loadSession`.
- A mission that is open holds it. The mission runner stops its own agents.

The host does not see a shell command that a harness runs in the background after its turn. An idle
unload stops such a command with the harness.

**An agent runs confined unless the settings say otherwise.** The policy grants the project's folder
and that run's own directory and denies the rest of the machine. `$HOME` is the user's own, and the
policy's toolchain grants are what makes the home usable: they name `~/.cargo`, `~/.npm` and their
siblings, so a compiler on the user's `PATH` reaches its own caches and nothing else in the home is
reachable. A replaced `$HOME` — a scratch one per run, or one kept by name — is offered and is not
the default, because a `~`-relative grant expands against the run's home, so replacing it aims
every one of those grants at a directory nothing populated and the agent cannot build. Which
`$HOME` a run gets, and which folders it may reach beyond the policy, are settings; what a policy
grants and which layers it stacks belong to the harness library — see
[`../tech/agent-manager.md`](../tech/agent-manager.md). A process that is itself confined cannot
confine anything — a sandbox does not nest — and says so once at startup rather than as an error on
every pane.

**A failed spawn is an error about a pane, not about the application.** The user asked for an agent
in a place, and the error belongs where they were looking.

**Terminal dimensions default to 80×24** and are corrected by the first resize once the pane knows
how big it actually is. A harness that starts at the wrong size and is immediately resized behaves
correctly; one that never learns its size does not.

## Contract

The session family of the transport contract carries all of this: `CreateSession`, `AttachToSession`,
`DetachFromSession`, `ListSessions`, `SpawnWorkspace`, `ListAgentTypes`, and the responses to each.
`SpawnWorkspace` names the project the pane belongs to — which is where its working directory comes
from, and what lets the catalogue count what is running in it — and answers `ProjectError` instead
when that project's folder cannot be worked in.
Variant names, payload fields and the `SessionInfo`, `WorkspaceInfo` and `AgentTypeInfo` records are
owned by [`../tech/transport-contract.md`](../tech/transport-contract.md).

Nothing in a `WorkspaceInfo` is a handle. The process, the writer and the pseudo-terminal stay in the
coordinator; what crosses the bus is a description.

## Implementation

`crates/kubiq-host/src/coordinator.rs` is the single source of truth. It runs on a thread of its own and
holds one set of I/O resources per workspace, keyed by the ID the pane and the workspace share: the
pseudo-terminal master for resizing, the writer for input, and a killer for closing. What crosses
the bus is a description built at spawn — splitting that description from the resources is what
lets it serialise. The session table itself, and the attach path over it, are a gap rather than a
design change; both are listed in [`../backlog.md`](../backlog.md).

`crates/kubiq-host/src/agent.rs` holds the agent-type registry the spawn path validates against, and
the composer behind it. Its launch facts come from the embedded harness library rather than a
hard-coded table — see [`../tech/agent-manager.md`](../tech/agent-manager.md). `Composed::exec` is
what the coordinator asks for: it answers the harness under its policy when the run is confined, and
the harness itself when it is not, so there is no field to reach for that would start a confined run
unconfined.

The spawn path, in order: look the project's record up and probe its folder, refusing before
anything is opened if it cannot be worked in; resolve the working directory from that record and the
optional path below it; resolve the agent type, falling back to what the session starts by default;
compose the run when the library knows that type, which resolves what it is composed of — the picks
the spawn carried, and the account, model and MCP servers an agent definition names, included — provisions its
configuration directory, and resolves the policy it runs under; register the pane with the MCP
listener, before the process exists to call it; open a pseudo-terminal pair at 80×24; build the command with its
arguments, its working directory, the environment the composition produced, and the `TERM` and
`COLORTERM` a harness reads before it decides what it may draw; spawn the child; take a writer and a
reader from the master; start the reader thread and the one that waits for the child; and answer
with the workspace, which is what makes the pane appear.

A composition that fails, and a policy that cannot be applied, both fail before a pseudo-terminal
exists — so both are a `PaneError` naming a pane the interface was never told about, and the run
directory the attempt created is removed.

## Failure

| What happens | Result |
|---|---|
| The agent binary is missing or fails to execute | `PaneError` naming the pane; the session is unaffected |
| The run cannot be composed, or its policy cannot be applied | `PaneError` naming the pane; the run directory is removed |
| The home folder cannot be created | `Error`; the session is not created |
| A spawn names an unknown session or agent type | `Error`; nothing is created |
| The harness exits | `PaneExited` with its code. The pane's tab is closed |
| The pseudo-terminal stream ends | Treated as an exit |

Sessions and workspaces live in memory for the lifetime of the process. A **conversation** marked
persistent is the exception and the only one: its recipe and its harness's store are on disk, so it
comes back. What "reattach" means once the coordinator is a separate process — and how a window
learns of a conversation it did not start — are still open; see [`../backlog.md`](../backlog.md).

## Related docs

- [`panes-and-terminals.md`](./panes-and-terminals.md) — the visible half of a workspace
- [`../tech/transport-contract.md`](../tech/transport-contract.md) — the message set, in full
- [`../tech/architecture.md`](../tech/architecture.md) — why the coordinator holds all of this
- [`../product/glossary.md`](../product/glossary.md) — session, workspace, pane, agent type

## Next steps

- Persist *sessions* across restarts. A marked conversation already does; the named grouping of
  panes around it does not.
- Rename and delete a session from the UI.
- Let the user choose which folder inside a project a workspace starts in.
