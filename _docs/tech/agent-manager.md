---
id: tech-agent-manager
title: The agent-manager boundary
kind: tech
status: draft
summary: What the embedded harness-management library owns, what Kubiq owns, how the application consumes it, and the rule that keeps the two from growing into each other.
read_when: you are about to write code that launches a harness, drives one as a conversation, names a harness config path, or touches accounts, skills or MCP servers
updated: 2026-12-28
verified: 2026-12-22
code_anchors: [crates/agent-manager/src/harness_agents.rs, crates/kubiq-host/src/harness_agents.rs, crates/kubiq-host/src/catalog.rs, crates/agent-manager/src/harness/claude.rs, crates/agent-manager/src/harness/registry.rs, crates/kubiq-host/Cargo.toml, crates/kubiq-host/src/agent.rs, crates/kubiq-host/src/conversation.rs, crates/kubiq-host/src/coordinator.rs, crates/kubiq-host/src/environment.rs, crates/agent-manager/src/lib.rs, crates/agent-manager/src/main.rs, crates/agent-manager/src/session.rs, crates/agent-manager/src/harness/mod.rs, crates/agent-manager/src/quota.rs, crates/agent-manager/src/credentials/mod.rs, crates/agent-manager/src/provision.rs, crates/agent-manager/src/spec.rs, crates/agent-manager/src/resolve.rs, crates/agent-manager/src/profile.rs, crates/agent-manager/src/isolate.rs, crates/agent-manager/examples/confined_shell_probe.rs, crates/agent-manager/src/io/structured.rs, crates/kubiq-app/src/lib.rs, crates/agent-manager/src/io/mod.rs, crates/agent-manager/src/io/acp.rs, crates/agent-manager/src/io/acp_caps.rs, crates/agent-manager/src/io/acp_client.rs, crates/kubiq-host/src/mcp/mod.rs, crates/kubiq-host/src/ask.rs, crates/kubiq-host/src/mcp/ask.rs, crates/kubiq-proto/src/ask.rs, crates/agent-manager/src/policy.rs, crates/kubiq-host/src/policy.rs, crates/agent-manager/src/mcp/oauth/mod.rs, crates/agent-manager/src/mcp/oauth/bridge.rs, crates/agent-manager/src/mcp/oauth/relay.rs, crates/kubiq-host/src/mcp/server.rs]
depends_on: [tech-structure]
review_cycle: monthly
---

# The agent-manager boundary

## What the library is

`agent-manager` wraps a running harness. Rather than executing `claude` directly, it composes a run
— skills, MCP servers, an account, initial instructions, hooks, all pulled from a catalog — into a
throwaway configuration directory, optionally inside an isolated environment, and launches the real
binary against it. The user's own `~/.claude` and its siblings are read-only for the duration.

It ships two front ends: an `am` CLI for the terminal, and a front-end-agnostic library for
embedding. Kubiq is the embedder.

Its full documentation lives with the crate, starting at `crates/agent-manager/_docs/README.md`.
**That library owns every fact about harness configuration.** This document owns only the boundary.

## The division

| Fact | Owner |
|---|---|
| Where a harness stores its config, and in what format | the library |
| How to launch a harness, and with which arguments | the library |
| What a run is composed of — skills, MCPs, account, instructions, hooks | the library |
| What a saved definition can pin, how it inherits, and where it is stored | the library |
| The permission modes a harness has (`Harness::modes`), and how `Profile.mode` reaches a policy | the library |
| Which executable this machine runs for a harness, when it is not the harness's own name | Kubiq |
| Which definition a conversation starts from, and the form that writes one | Kubiq |
| Which project folders hold harness agent files, their formats, a parse that keeps every key, and how copies are matched and reconciled (`harness_agents`) | the library |
| Whether a project lists or syncs its harness agents, and how a file's fields map onto an agent definition (`kubiq-*` keys) | Kubiq |
| Which accounts exist and how credentials are referenced | the library |
| Session history and resume, as the *harness* understands it | the library |
| Which files are a harness's own record of a conversation, and the on-disk shape a record is written in | the library |
| Where a run's record is kept, under whose id, and when it is written | Kubiq |
| How a harness's I/O is bridged into structured events, and what those events are called | the library |
| The one translation from those events onto the bus | Kubiq |
| Whether a provider states how much of a plan is left, by what route, and at which URL | the library |
| When to ask, what to cache, and how long a reading may be called current | Kubiq |
| What a policy grants, and how the operating system enforces it | the library |
| Which policy layers a confined run stacks, and which of them are unusable | the library |
| Whether an agent is confined at all, and where its run directory lives | Kubiq |
| Which `$HOME` a confined agent runs with, and which folders it may reach beyond the policy | Kubiq |
| This machine's own toolchain locations and machine-only variables (`environment.toml`) | Kubiq |
| That a harness runs under a pseudo-terminal in a pane | Kubiq |
| Which panes exist, which is focused, how they are laid out | Kubiq |
| A session as a *user's* piece of work, with a home folder | Kubiq |
| The window, the theme, the chrome | Kubiq |

The overlapping word is **session**, and the two meanings are genuinely different. The library's
session is a harness conversation that can be resumed. Kubiq's session is a named grouping of panes
with a folder. A document that means one must say which.

## How Kubiq consumes it

The library exposes a run as a value — a `RunSpec` in `crates/agent-manager/src/spec.rs` — built
from flags, settings and catalog contents, then handed to a provisioner that materialises the
configuration directory and produces a launch. Kubiq's coordinator constructs that value
programmatically instead of parsing command-line flags, and spawns the resulting launch under a
pseudo-terminal it owns.

`crates/kubiq-host/src/agent.rs` is the whole of that consumption, and it is deliberately thin. The
agent-type list is `harness::all()` projected into `AgentTypeInfo`, each row marked with whether the
harness's own binary is on this machine or a command override is configured for it. A spawn naming
one of those ids composes a run, provisions it, and answers with what to exec. A spawn naming
anything else is a program name, which is what a shell is.

**What this machine runs for a harness is Kubiq's answer, applied where the launch is resolved
rather than by changing the library.** The library says what a harness is called and how to launch
it; `Agents::resolve_program` in `crates/kubiq-host/src/agent.rs` is the seam, already there to turn
a bare `claude` into an absolute path, that now also checks `HostSettings.agent_commands` first. An
override for the harness splits into words — quote-aware, backslashes preserved so a Windows path
survives — the first word becomes the program (looked up on the login shell's `PATH` only when it
has no path separator), and the rest is prepended to the arguments the library already composed. No
entry for a harness resolves exactly as before, and `crates/agent-manager` is unchanged either way:
which binary a harness is called is still the library's fact, an override is a fact about this
machine.

The library's own probes (version, model list, plan, sign-in by code) take the same overrides.
`with_commands` in `agent.rs` hands them to `harness::with_programs` for the length of one probe, on
that thread, keyed by the program that a harness names. So an ACP sibling whose probe runs `claude`
uses the command set for Claude Code. `shared::probe_command` is what starts every probe.

**A probe never runs in the caller's own folder.** Every version and discovery shell-out —
`Harness::version`, `claude --help`, the `stream-json` model probe, `codex debug models`,
`opencode models` — runs with its working directory set to `shared::probe_cwd()`, a scratch folder
beside `runs/` under the library's config dir (`AM_PROBE_DIR` overrides it, as `AM_RUNS` does for
runs), created on first use. Inheriting the embedding app's cwd meant probing from the user's home
directory, which is a TCC prompt on macOS and a harness reading someone else's `.git`, project
config or `CLAUDE.md`. A real session is unaffected: its cwd is `RunSpec::cwd`, the project folder
the caller chose.

**Kubiq does not build the `RunSpec` itself — `resolve` does.** `agent.rs` calls
`agent_manager::resolve::resolve` with a `RunFlags` naming only the harness and the folder, and
overrides exactly four fields of what comes back: the configuration strategy (Kubiq owns where a
run's state lives — `agent.rs`'s `run_config`: for a harness that `Harness::shares_home`,
`ConfigStrategy::Home` on the home of the account the run resolved to, named by
`home::HomeStore::home`, or with no account — or a name no home can be keyed by —
`ConfigStrategy::Native` on the user's own config, confined or not; `ConfigStrategy::Fixed` on the
run directory only for a harness that cannot share a home, which no built-in one is — `D194`),
the I/O mode (Kubiq owns which face the workspace wears), the isolation
(Kubiq's own settings own the toggle, and it applies to a conversation exactly as to a pane), and —
when that isolation is on — the permission mode, because a confined run is contained by the sandbox
rather than by the prompts and would otherwise stop on every ask the sandbox has already answered.
Kubiq names no mode to do it: `Harness::unattended_mode` is the library's own word for which of its
`modes()` means "ask nothing" (`None` for a harness that has no such mode or already asks nothing),
and an explicit mode picked for this run outranks it — an agent definition's `mode` does not, being a default
under the same toggle. Everything else — which account, which model, which skills and MCP servers, which config overlays — is the library's
answer, read from the agent definition that names them. So an account reaches a pane without `agent.rs`
learning what an account is, and a harness that grows a new composition knob needs no change here.

The stores `resolve` reads are the filesystem defaults, each rooted under Kubiq's own config root so
a development run never touches what the `am` CLI manages: `<root>/accounts`, `<root>/agent-definitions`,
`<root>/catalog` (overlaid by a project's own layer, below). A missing directory is an empty store, not an error, so this resolves on a machine
that has configured nothing. The library's own settings file is deliberately **not** read — Kubiq's
settings are the settings surface, and a second file answering the same question is a second
answer — which leaves `resolve`'s precedence as flags, then the agent definition.

**A run of a space always asks** (`D321`). `Harness::asking_mode` names the mode that brings each question to
the user, and `Harness::skips_permissions` says whether a mode runs a tool with no question. A harness with
an unattended mode has an asking mode. `Agents::run_for_space` in `agent.rs` always names a mode: the one of
the definition, or else the asking one. It refuses a mode that skips permissions, and a harness with no
asking mode. The asking mode of Codex is `read-only`, because `workspace-write` changes files with no
question. A definition of the user can still name such a mode.

**A definition pinned to another harness lends no account, mode or model.** Run on a different
harness than its `harness` pin (a claude-code definition customised to codex), the definition still
contributes its MCPs, skills and prompt, but `resolve` ignores its `account`, `mode` and
`defaults.model`: the account is signed in under the other harness's home, so keeping it launched the
run unauthenticated, and the model and mode ids are that harness's words. `start_conversation` in
`coordinator.rs` drops the same three, and the thinking level, when seeding the picks.

**A configured harness entry is a library `Profile`.** The pair a user thinks of as "Claude Code, work
account" is `agent_manager::profile::Profile` with its `harness` and `account` set, and the agent
layer that comes later is the same type with `defaults.instructions` filled. That record is what an
agent definition is stored as — the library keeps the word `Profile`, Kubiq's own vocabulary is
`AgentDefinition` (`D174`). A `Profile` also
carries a `mode` beside its `isolate` — the harness-native permission mode, which `resolve` reads
into `spec.policy.permission_mode` under a flag and above nothing, so it sits on the `Profile` rather
than in `ProfileDefaults`: it is a policy axis, not a composition input. Beside it sits
`max_subagents`, and `ProfileDefaults` carries `thinking` and `prompt`. **Those three the library
records and never reads.** No harness has a subagent-ceiling flag and an opening prompt is a turn
rather than a launch, so there is nothing for `resolve` to compose them into; they are on the
agent definition because a saved setup has to remember what it asked for, and it is Kubiq's start that acts
on them. `thinking` is an ordinary default, on the same terms as `model`. The agent definition named
`default` is what a run with no explicit selection resolves to.

A `Profile` also carries `tags`, a list of free strings the library records and never reads, on the
same terms as `max_subagents`; a child's non-empty list replaces its parent's. The legacy
`mission_coordinator` and `mission_worker` booleans are still read from a stored profile and folded
into the `coordinator` and `worker` tags, and never written. Kubiq owns what the tags mean
([Transport contract](./transport-contract.md)).

**A reference in an agent definition that resolves to nothing degrades the run rather than refusing
it** — an mcp, skill, account or hook id nothing answers to, or a `mode` the harness's own
`Harness::modes()` does not list, is dropped, and named, on
`RunSpec::problems`; a `model`, alone among them, is passed through unchecked, because the harness
only answers what models it serves by being spawned; see `crates/agent-manager/_docs/registry.md` for the rule and its two
deliberate exceptions. `agent.rs` carries that list forward as `Composed::problems`, and
`Coordinator::report_run_problems` raises it as one `NotificationRequest::warning(Family::Agents,
…).with_category("agent definition")` per run, once the harness has already started — so the person who set
the agent definition up hears about the dropped entry without the launch failing over it. The CLI front end
takes the same list and prints each line to stderr instead.

**Kubiq writes the form over agent definitions and none of the mechanism behind them.**
`crates/kubiq-host/src/agent.rs` reads and writes them through an `FsProfileStore` rooted at
`<root>/agent-definitions` — `definitions()` projects each into an `AgentDefinition` for the wire,
skipping any that
pins no harness. One bad entry never empties the list: an unparseable record, a second one claiming
an id already taken (the one in the directory named after the id stays, else the first by name) and
a harness agent file that cannot be read or repeats a name are skipped and logged, and a scope that
cannot be read contributes none. `save_definition()` therefore never fails on an ignored duplicate, and `save_definition()` folds one back into a `Profile` and calls
`FsProfileStore::save`. The store owns the on-disk shape, the id and the resolution; the host owns
only where the root is. A delete goes through the library's `FsProfileStore::delete`, never a
`remove_dir_all` here — that is exactly the shape rule 1 forbids — and `delete_definition()` offers
it for a project's own definitions only; a global one still has none ([`../backlog.md`](../backlog.md)).
The fields the interface can set are the harness, the account, the model, the reasoning
level, the mode, the subagent ceiling, the opening prompt, and the skills and MCP servers — the same
questions the start form asks, since an agent definition is a saved answer to them. `skills` is
`ProfileDefaults.skills` and `mcps` is `ProfileDefaults.mcps` (empty is written as absent, not as an
override), and `Agents::infos` / `save_definition` are the one translation. The hooks, instructions,
isolation and `extends` chain a `Profile` can carry are still written by hand.

**The catalog those ids name is the library's `FsRegistry`, one layer per scope** (`D196`).
`crates/kubiq-host/src/catalog.rs` (`Catalog`) picks the directory a wire `scope` names — `<root>/catalog`
for the application, `<root>/projects/<id>/catalog` (`ProjectData::catalog`) for a project, which
`Projects::forget` removes with the rest of the project — and converts between the library's
`SkillEntry`/`McpEntry`/`SkillSource` and the wire's `SkillInfo`/`CatalogMcp`/`SkillSourceInfo`. Writing
goes through the library's `CatalogStore` (link a skill folder, scan a folder, install from a source,
save an MCP), so the host holds no catalog file format. Two rules are the host's own: a catalog MCP id
may not be one of Kubiq's built-in slugs (`crate::mcp::knows`), because both share one `mcps` list and
the built-in answers first in `compose_run`; and a remote skill source is cloned into
`<root>/cache/skill-sources`, which is derived data.

**A run resolves against the two layers overlaid.** `compose_run` hands `resolve` an
`OverlayRegistry` of the application's layer with the run's project layer over it, so a project skill or
MCP shadows the application's of the same id inside that project. `ConverseOptions::skills` (from
`StartConversation::skills` and `AgentPicks::skills`) is unioned with the definition's own row and
handed down as `RunFlags.skills`, which outranks the definition; with no picks the definition's list is
left to `resolve`. `ConverseOptions::mcps` splits the same way: a built-in slug is injected, any other
name is a catalog id unioned with the definition's and handed down as `RunFlags.mcps`. A name the catalog
lacks lands in `Composed::problems`, like any stale reference.

**The catalog family is answered by the coordinator without blocking it.** A listing and a file edit
(`ListCatalog`, `RemoveSkill`, `SaveCatalogMcp`, …) are answered inline and a mutation broadcasts the
layer to every window; `AddSkill::Remote`, `SearchSkills` and `SearchMcpRegistry` clone, fetch or call
out, so each runs on a thread of its own holding mailboxes (`catalog_change`, `catalog_answer`). A layer
for a project the catalogue does not hold is a `CatalogError`. The library's `remote` feature (the MCP
registry client) is switched on by `kubiq-host`'s `harness` feature, so the lean relay build carries
none of it.

**An agent definition can belong to a project, and belonging is a location** (`D158`). Beside the global
root there is one store per project, rooted at `<root>/projects/<id>/agent-definitions`, and nothing about
the record says which — `Agents::project_definitions` stamps `AgentDefinition::project` from the root it
read, and `save_definition` writes into the root that field names. Forgetting a project already
removes `<root>/projects/<id>` whole, so its agent definitions go with it without `Projects::forget`
knowing they were there.

`compose_run` is handed **both**, as one `agent_manager::profile::ScopedProfileStore` over the
global store and — when the run belongs to a project — that project's: a name resolves in the
project first and in the global root second, so a project agent definition shadows a global one of the same
name inside that project and nowhere else. `ConverseOptions::project` is what says which project,
and `None` (a login pane, anything outside a project) is the global root alone, exactly as before
this existed. The library resolves the `extends` chain through the same pair, which is where a
global agent definition naming a project-scoped parent is refused — beside the cycle and depth refusals, in
`profile::resolve_chain`, and never here.

**A workspace has two faces, and `agent.rs` composes both.** `Agents::compose` is the terminal one:
`IoModes::Passthrough`, and a launch to exec under a pseudo-terminal. `Agents::converse` is the
other: `IoModes::Structured`, and a `structured_bridge` over the harness's own JSON instead of a
launch, because a conversation's harness writes frames on a pipe rather than drawing a screen. What
differs between them beyond the mode is the run directory's name and the isolation, both below.

**A harness login lives in the harness's own config home, keyed by the account, and nothing reads,
copies or roams it (`D194`).** Every built-in harness answers `Harness::shares_home`, so
`run_config` gives each run `ConfigStrategy::Home` — the account's own home, from
`home::HomeStore::home` under `<root>/harness-homes/<account>/<harness>` — or, with no account,
`ConfigStrategy::Native`, the harness's own default config in place; the run directory is a scratch
dir of per-run flag files beside it. The harness keeps its login in that home and refreshes it
there, exactly as it does for a user running several copies against one default home, and every run
as that account — from any definition, in any project, at once — reads the one home. A run with no
account therefore uses the login already on the machine, unseeded. The legacy `provision` into a
per-run directory remains for a third-party harness that cannot share a home; it seeds no login.
An account record is credential references only — environment-variable names, a base URL, a key
helper — written by `Agents::record_account` the first time a sign-in as that name ends cleanly,
and `AccountInfo` carries its id and which harnesses it is an entry of, never the home itself.

**The unit the interface manages is the entry, a harness and an account (`D300`).** `Agents::sign_out`
empties one entry's home and keeps the entry (`HomeStore::sign_out`, listed by `HomeStore::listed`).
`Agents::rename_harness` moves one home and points the global definitions that run on it at the new
name (`retarget_account`; the coordinator does the same for each project's own).
`Agents::delete_harness` removes one home. The account record goes when it names no credential and no
harness has a home under it, because an account can run on a key with no sign-in. The empty
account is the default entry: its login runs with no config lever (`Harness::login_home(None)`), and
its sign-out is the harness's own command (`Harness::native_logout`, Claude Code and Codex).

`archive` copies only a run's own session out of the shared home — `Harness::session_transcripts`
for the harness session id `remember_session` wrote, recorded with the strategy on
`SessionMeta::config`, nothing when there is none — and a teardown removes the run directory, which
under `Home` is the scratch beside the home, never the home. A confined run is granted the home it
runs from read-write through `IsolateOptions::grant_config_home` — the account's under `Home`, the
library's `Harness::default_homes` (`~/.claude` and `~/.claude.json`, `~/.codex`, …) under `Native`
— and on macOS the Keychain layer, where Claude Code keeps a home's login in an item named by a
hash of the home's path (`G381`). **An entry is signed in** with `BeginHarnessLogin`:
`Agents::begin_home_login` runs `provision::prepare_home`, then the library's `Harness::login_home`
in a login pane, confined exactly when a run would be and under a `Home` run's policy, so the login
lands where a run of that definition reads it; nothing is captured, and the outcome is the process's
exit code, which the pane's reaper notes (`pty::reap_noting`) before the window closes the pane —
`HarnessHomeSignedIn` on a clean exit, `HarnessLoginFailed` otherwise.

**The bridge is owned by a pump thread, and `crates/kubiq-host/src/conversation.rs` is that thread.**
`IoBridge::next_event` blocks and both its methods take `&mut self`, so whoever reads a bridge
cannot also be handed a prompt; the reader owns it and a turn reaches the harness through the
detached `AgentInputSink` the bridge hands out. Events reach the window on the same unbounded
mailbox a pseudo-terminal's reader uses, so a window behind on drawing never stalls the harness.

**A detached `AgentKill` is the second handle out of a bridge, for the same reason the first one
exists.** Asking a harness to shut down is the graceful way out and a harness that does not act on
the ask keeps the pump thread waiting; nothing else can reach the child, because the pump owns the
bridge. So
`IoBridge::killer` hands out a kill-by-pid over the process the library spawned — the library keeps
naming how a harness is started and stopped — and Kubiq's `Conversation::abort` is what uses it,
behind `AbortConversation`. The pid cannot go stale: a bridge holds its child unreaped until it is
dropped, and reaping is still the bridge's own teardown.

**`IoBridge::steers` is whether a prompt mid-turn joins the live turn on this run** — the runtime half
of `IoSupport::steer`, which cannot know what an ACP agent advertises only in `initialize`. Native
Claude Code writes it as another stdin line, native Codex as `turn/steer`, an ACP agent advertising
`_meta.steering.supported` as `_session/steering`; every other ACP bridge still refuses a second
prompt. A steering bridge owes each merged prompt one extra `TurnEnded` when the turn ends, so a
consumer counting a turn per prompt stays paired. Kubiq's host carries it to the window on
`ConvUpdate::Started::steers` (`D234`).

**A run can lose every tool of its harness.** `RunSpec::mcp_only` leaves the agent the tools of its MCP
servers and no other, so it has no shell and writes no file. `Harness::mcp_only` says whether a harness
can do it, and `provision` refuses the run for one that cannot. Only the native `claude-code` can today
(`--tools ""`). Kubiq runs the illustrator this way: the background agent that draws a figure from a brief
([Transport contract](./transport-contract.md)). The canvas agent, which writes the page of a canvas, runs the same way.
Both use the account of the conversation that asked. Their harness, model and thinking level are the conversation's, unless an agent definition named
`illustrator` states others. `Profile::fast_model` is the model of a brief with `detail: simple`. The
library records it and never reads it, and no form in the interface sets it yet.

**A system prompt is a typed field, and the library says where it reaches before a run.**
`RunSpec::system_prompt` is a `SystemPrompt { text, mode }`, with `SystemPromptMode` `Replace` or
`Append`. `Harness::system_prompt_support(&IoModes)` answers a `SystemPromptSupport { replace,
append }` per harness and I/O mode. `provision` drops a mode the harness does not take and logs a
warning, so the run still launches. Claude Code and Codex, both variants each, take both modes in
both I/O modes. Copilot, opencode, Grok and every registry agent take neither, because none of them
documents a route. The routes per harness are in the library's
[Claude Code](../../crates/agent-manager/_docs/harness/claude-code.md) and
[Codex](../../crates/agent-manager/_docs/harness/codex.md) documents.
`claude-code-acp` gets the prompt as `_meta` on `session/new` or `session/load`, through
`AcpBridge::with_session_meta` and `Provisioned::system_prompt`.

**Every harness the library returns a structured bridge for can hold a conversation; not every one
of those keeps its process alive across turns.** `IoSupport::structured` is the first question —
`Agents::converses` answers it, and a harness that fails it is refused as a conversation
outright, with a message naming the reason, and left out of the chat-start menus by
`AgentTypeInfo::chat` on the wire. `IoSupport::multi_turn` is the second, narrower question, and
`Agents::multi_turn` answers it: whether one process takes a second prompt over the bridge's own
`AgentInputSink`, true for every structured harness today — Claude Code, codex, Grok, opencode and
Copilot all answer `multi_turn: true`, the last two because they now speak ACP instead of taking
their prompt as one-shot argv. The **one-shot** path — a harness whose prompt is argv rather than a
pipe write, answering exactly once and exiting, with that exit a turn ending rather than the
conversation's — has no harness exercising it today, but the mechanism stays live in
`crates/kubiq-host/src/coordinator.rs`'s `finish_one_shot_turn` for a future harness that needs it: the
coordinator starts such a harness's pump `quiet` so it never announces `ConversationEnded` on its own;
when the process exits, `finish_one_shot_turn` carries the transcript's sequence counter forward,
keeps the harness's own session id off `Conversation::session_id()` (populated from
`AgentEvent::SessionStarted` as the pump sees it), and puts the conversation back into
`pending_conversations` rather than ending it. The next prompt would relaunch the harness with that
id as `RunSpec::resume` and the new text as `RunSpec::initial.prompt` — `ConverseOptions` in
`crates/kubiq-host/src/agent.rs` carries both through `Agents::converse`. A harness that names no
session id is relaunched anyway and answers with no memory of the turn before it, which is `G95`.

**One bridge covers every harness that speaks ACP.** `agent_manager::io::AcpBridge`
(`crates/agent-manager/src/io/acp_client.rs`) is an Agent Client Protocol v1 client: it drives the
child over newline-delimited JSON-RPC on its stdio, handshakes with `initialize` and `session/new`,
sends each turn as `session/prompt`, and serves the `fs/read_text_file` and `fs/write_text_file`
requests the agent makes back, confined to the session root. A harness running from a shared home
(`D194`) passes the run's MCP servers to `AcpBridge::with_mcp_servers` — carried on
`Provisioned::mcp_servers` — and they go in `session/new`'s and `session/load`'s `mcpServers`, an
http or sse server only when `initialize` advertised that transport; every other run sends `[]`
and keeps its MCP in the harness's own files or flags. It names no harness, so adding an
ACP-speaking one is a `harness_identity!` entry and a launch argv rather than a second bridge.
`IoSupport::acp` is that declaration — the structured bridge speaks ACP rather than a
harness-specific wire — and it says nothing when `structured` is false. Two consequences reach this
side. `Provisioned::resume` carries the harness's own conversation id through provisioning, because
an ACP harness resumes with `session/load` over the wire rather than a flag in argv, and argv is the
only thing most harnesses need. And Grok (`grok agent stdio`), opencode (`opencode acp`) and Copilot
(`copilot --acp`) are conversable harnesses with no interface code of their own: `AgentTypeInfo::chat`
is `harness.io_support().structured`, all three answer it `true`, and
`WorkbenchState::harness_choices` keeps them, so the start form draws them. Claude Code and Codex
each speak ACP a second way instead: one provisioner, a second id — `claude-code-acp` and
`codex-acp` — sharing every non-wire concern (config dir, skills, MCP, account/login) with its
native sibling and only swapping `structured_bridge` for `AcpBridge` over `claude-agent-acp` /
`codex-acp`. **Any other ACP agent comes from the public registry, added by the user**
(`D213`, `D214`): `crates/agent-manager/src/acp_registry.rs` fetches
`https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json`, keeps a copy at
`<config root>/cache/acp-registry.json` (`load` is empty without one, `D315`, and the embedder
refreshes only when it is missing or past a 24-hour `TTL`, `D220`), and `detect` classifies each agent as installed
(including a binary Kubiq downloaded under `<config root>/acp-agents/`, `D218`), downloadable, runnable
through a pinned `npx`/`uvx` (`D219`), needing its adapter package, needing `node`/`uv` first, or absent,
against the `PATH` the embedder passes (`kubiq-host`'s login-shell probe). A `PATH` hit counts only
for an id in `KNOWN`, matched by its CLI or ACP binary name; the user's override and the install dir
work for any id. A newer registry version of an
installed binary is reported, never installed (`D221`). The registry is untrusted: a `cmd` is reduced to a
basename and looked up, never executed from the document; `claude-acp`, `codex-acp` and any CLI
named `claude` or `codex` are dropped. `install_command` only names the command — `npm install -g --`
or `uv tool install --`, the package validated — and `crates/kubiq-host/src/acp.rs` runs it on a
thread of its own with a five-minute timeout; for a downloadable agent it calls `install_binary`
instead. The same module refreshes a stale cache on a thread of its own, at boot and on each check. An added agent becomes a harness through
`harness/registry.rs` (`RegistryHarness`, installed by `set_registry_harnesses`): one generic
`Harness` driving the executable over `AcpBridge`, with no config home, account, skill or hook of
the library's — it inherits the user's own environment, and registry-supplied command and
environment values pass safety filters. Its isolation grants (`run_grants()` in
`isolate.rs`) are the per-id config homes read-write and the install prefix read-only. **Its models
and thinking levels are read before any run** (`T-401`): an ACP agent states them on `session/new`
and nowhere else, so `discover_models`/`discover_thinking` open one unprompted session in the probe
directory (`acp_client::probe_config`, memoised per id and version so the pair spawns once) and read
the model option's choices, with the thinking option's levels (`category` `thought_level`, or Mistral
Vibe's `thinking`) under the current model only. A picked level reaches the run as
`Provisioned::thinking` and `AcpBridge::apply_thinking` sets it over the wire after the handshake, as
the requested model already is. Modes are not probed — `Harness::modes` is a fixed list — so a
registry agent's mode picker still arrives with its session. **`initialize` is the only discovery an ACP agent offers, so the bridge takes all of it**: `io/acp_caps.rs` reads that answer once into an `AcpCapabilities` and `IoBridge::acp_capabilities` hands it to a type-erased caller, `None` for every bridge on a wire of its own — `_docs/tech/transport-contract.md` owns what Kubiq does with it. **Two things ACP does not say, the bridge says for it.** `from_acp` is a pure per-notification
mapping, so the pieces of the `AgentEvent::UsageUpdate` and `Origin` contracts that need memory live
in `AcpBridge`'s reader instead. ACP states `cost.amount` as a session-cumulative figure while
`UsageUpdate.cost` is contractually a per-report delta, so the reader subtracts the running total —
the shape `io/jsonl.rs` already uses for Claude's cumulative figure — and fills `model` from the
`category: "model"` config option, since ACP puts no model on a usage report. `spend` comes off the
`session/prompt` *response*, which is the only place any ACP agent states a token count at all —
`usage_update` carries occupancy and cost and nothing else. `turn_spend` reads it from `result.usage`
(`claude-code-acp`, `copilot`) or `result._meta.usage` (`grok`) and reports it beside the
`TurnEnded`, restating the last occupancy seen so the ring does not read as a window that just
emptied. **An agent that sends no `usage_update` can still fill the ring, from two figures stated
elsewhere.** Grok is that agent: its occupancy is `result._meta.totalTokens` on the same prompt
response — not `result._meta.usage.totalTokens`, which is cumulative over the turn's model calls and
so passes the window — and the window itself is the current model's `_meta.totalContextTokens`, read
off `availableModels[]` on `session/new` and on `initialize`'s `_meta.modelState` and kept per model
id in the reader. That derivation runs only while no `usage_update` has stated an occupancy, so an
agent that reports one stays authoritative; either figure missing reports `(0, 0)` rather than a
ratio against an invented denominator, which is `io/jsonl.rs`'s rule too and `G96`'s. `totalTokens` is the authority and `input` is derived by subtracting the separately-reported
parts from it: the adapters disagree on whether `inputTokens` already includes cached reads (`copilot`
and `grok` count them inside it, `claude-code-acp` does not), so summing the reported fields would
make `Spend::total()`, the figure the interface prints, wrong for two of the three. Deriving equals
the agent's own `totalTokens` by construction, with no per-harness branch. And ACP v1 has no subagent vocabulary whatever, so `_meta` is the only carrier: an agent that
stamps `parentToolCallId`/`parentToolUseId`, `subagentType` or `model` there — flat, or namespaced
under one vendor object, which is what `claude-code-acp` does with everything it adds — gets exact
attribution, and `_meta` on the notification counts the same as `_meta` on the update. An agent that
stamps nothing leaves only the shape of the traffic, which is enough for a heuristic: while a
`Task`/`Agent` tool call is open the main agent is blocked on it, so every unattributed chunk,
thought, tool call and usage report is that delegate's. `ToolKind::Delegate` travels as
`kind: "other"` with `_meta.toolKind: "delegate"` beside it, which is what the chat panel's subagent
tabs read. That heuristic is now the fallback, not the primary path. The adapters Kubiq launches —
`@agentclientprotocol/claude-agent-acp` and `@agentclientprotocol/codex-acp` — implement the ACP
subagent draft (PR #1992) behind a client capability, so `initialize_params` advertises it at
`clientCapabilities._meta.jetbrains.air` (`version: 1`, `capabilities: ["nativeSubagentSessions"]`),
the vendor namespace the draft is carried under until it lands in ACP proper. With it, a
`subagent_spawned` update names a `subagentSessionId` and a `name`, and the child's own output then
arrives as ordinary `session/update` notifications whose envelope `sessionId` *is* that id — exact
attribution rather than a guess. `track_subagent` keeps that registry and, beside it, synthesises the
anchor the transcript hangs the subagent's tab off: a `ToolKind::Delegate` call in progress, id the
`subagentSessionId`, title the `name`, the spawn's `task` under `raw_input.description` — the same
shape `io/jsonl.rs` gives a Claude `Task` block, so the extension path and the heuristic fallback
converge on one transcript shape and the chat panel needs no second rendering path. The anchor
bypasses `attribute`, because a spawn belongs to whoever opened it. Every state the draft defines is
terminal, so `subagent_state_update` forgets the session and closes the call — `completed` completed,
`failed`/`cancelled`/`disconnected` failed, `ToolStatus` having no cancelled variant. `attribute`'s precedence is an explicit `_meta` origin, then the
child session id, then the heuristic — and the cumulative-cost memo is keyed by envelope `sessionId`,
so a child's context window and spend cannot move the parent's ring. `G212` names the heuristic's
ceiling, which now only applies to an adapter that ignores the capability: two delegates open at once
collapse onto the most recent one.

**Mistral Vibe's subagents bypass both paths** (`T-401`, `vibe_subagent`). Vibe takes no capability
and its children never stream: they run in the background while the parent keeps talking, so the
open-delegate heuristic would hand the parent's own chunks to them. Everything on the wire is a
parent tool call whose `_meta.tool_name` is `subagent.<verb>`, and the bridge keys on that prefix
alone. `subagent.spawn` (`kind: "think"`, titled `Starting <name>`, the type in `_meta.agent`)
becomes the `ToolKind::Delegate` block and stays the parent's; its completion only means *started*,
so it is held in progress. `subagent.wait`, `send_message` and `stop` name the child in
`rawInput.agentName` and are filed under the spawn's id — the child's transcript. A message reopens
the spawn; a wait that returns the child's report (`rawOutput.structured_content.value`) closes it
and replays the report as the child's prose; a stop closes it for good. The child's own tool calls
and chunks never reach the parent session, so its transcript is what the parent said to it and what
it reported back.

**An option's picker and its setter are two questions.** The bridge publishes what a `session/new`
result names — a compliant agent's `configOptions` and `modes`, or the vendor blocks Grok sends in
their place — and each published option carries both a `ConfigCategory`, which says which picker
draws it, and a source, which says which method applies a pick (`session/set_model`,
`session/set_mode`, `session/set_config_option`). The two can disagree, and with Grok they do: what
Grok calls a `mode` is its reasoning effort, so the option is published as the *thinking* one,
`ConfigCategory::ThoughtLevel` under the id the interface matches that chip by, while `set_mode`
stays its setter. Grok therefore names no permission mode at all and `SessionStarted.mode` is `None`
for it, which is the accurate answer rather than a missing one.

Permissions are the one thing this bridge
answers back on rather than resolving itself: `session/request_permission` blocks the agent, so it is
parked by request id and released by an `AgentInput::AnswerPermission` from the caller. One of the
five ACP endpoints is pinned against the live binary: `grok agent stdio` is captured frame by frame
in [`../inbox/completed/grok-acp-capture.md`](../inbox/completed/grok-acp-capture.md), down to the mandatory `authenticate`,
the vendor picker shapes and the child sessions a spawn streams on. The other four are read from the
protocol reference rather than from a capture, which `../backlog.md`'s `G101` carries.

**One file knows both vocabularies.** `map_event()` in the same module is the only place that names
`agent_manager::io::AgentEvent` and `kubiq_proto::conversation::ConvUpdate` together. Both are the
Agent Client Protocol's `session/update` vocabulary — `D53` — so the translation is a rename, and
confining it to the host is what keeps the interface free of any dependency on this library. A
second mapping anywhere else is the boundary being crossed.

Four things in these files are Kubiq's rather than the library's, and all four concern ownership
rather than configuration. **A run's configuration directory belongs to whatever owns the run**: it
is the `Fixed` directory — or the `Home`/`Native` scratch — under Kubiq's own config root, named by
the pane id or by the agent id —
both ULIDs, so neither can be read as the other's — deleted when that pane closes or that
conversation is retired, and swept at startup for whatever a killed process left. **An agent in a
pane is confined unless the host settings say otherwise** — the policy grants the project's folder
and that directory, and denies the rest of the machine. Which harnesses opt out, which layers a
confined run stacks, and which of them are unusable stays the library's: it has the layered shape
for that, and a second one here would be two places to look. See `D52`. A conversation follows the
same setting as a pane, and what most bridges still own alone is tool approval: each answers the
request itself, because it holds its child's descriptors. That is `G92` in
[`../backlog.md`](../backlog.md).

**Which `$HOME` a confined agent runs with is Kubiq's answer, and so is every folder granted beyond
the policy.** `HostSettings.agent_home` and `HostSettings.extra_grants` reach `Agents::set_policy`
on every `SetSettings`, and become the home mode and the `extra_ro`/`extra_rw` lists of the
`IsolateOptions` handed to `agent_manager::isolate::plan`. The default is the user's real home, and
that is not a soft default: a layer's `~`-relative grant expands against the run's *effective*
home, so a replaced home aims every toolchain grant the policy carries — `~/.cargo`, `~/.npm`,
`~/.dotnet` — at a directory nothing populated, and the agent holds `cargo` on its `PATH` and
cannot build. Inheriting grants nothing extra by itself: only the paths a resolved layer names are
reachable inside the home. **A toolchain installed somewhere other than its default location is
named in a file, not discovered.** `IsolateOptions::grant_toolchains_from_env()` read a relocated
`CARGO_HOME` or `GOPATH` off the process Kubiq itself was started with, which a GUI launch never
carries — no login shell ran, so the variable is simply absent and the grant it would have produced
never happens; the agent then holds `cargo` on its `PATH` and is denied the moment it runs it.
`crates/kubiq-host/src/environment.rs` is the fix: `Environment::load` reads
`<config root>/environment.toml` at startup — an `[env]` table of variables and a `[[grants]]` list of
`path`/`write` pairs, absent by default, and a missing or malformed file is the empty environment,
logged rather than fatal. `Agents::set_environment` holds it, and two helpers are the only readers — `Agents::add_machine_env`
and `Agents::isolate_options` — used by `compose_run` **and by `begin_home_login`**, because a login is a
run with a different argv and every grant one needs the other needs. They do three things: the
file's `[env]` vars are appended to the launch environment before the harness's own
(never over a name the harness already set), the now-public `IsolateOptions::grant_toolchains` is
called with `environment.lookup` — the file's answer first, the process's second, which is what
makes this resolve identically from a terminal or from the Dock — and every absolute directory the
run's `PATH` names is granted read-only, closing the same "operation not permitted: cargo" gap for a
tool that is merely installed somewhere unexpected rather than needing a toolchain root at all. The
file's own `[[grants]]` apply alongside `extra_grants`, both split into `extra_ro`/`extra_rw` the
same way and both expanded against `isolate::real_home` — a `~`-prefixed grant means the effective
home inside a layer, not the user's, which is exactly the confusion the default avoids.
**A definition and a launch add read-write folders of their own.** The library records them as
`Profile.extra_rw` in `profile.toml` — recorded only, never enforced there — and a child's non-empty
list replaces its parent's in `resolve_flattened`. The host reads the definition's list through the
run's scope (a project's definition shadows the global one, as `definition_mcps` does), unions it with
the launch's `StartConversation.grants`, and `add_rw` expands each `~` and adds it to the same
`extra_rw` set, **only while host isolation is on**; with it off both are ignored. They sit on top of
`extra_grants`, never in place of them, and are persisted on the conversation row (`extra_rw`, `policies`) so a revive after a restart keeps them.
A run with `ConverseOptions::exact`, which *Update agent settings* sets, takes its own lists only: the
definition adds no folder, policy, server or skill to it. It sets `RunFlags::own_picks` as well, so
`resolve` does not read the definition's model or mode: a mode of `None` is the harness's own.
`environment.toml` is deliberately outside `settings.json`: it is machine state a planned policy UI
edits as one file, not a preference that syncs — see `G204`. What stays per-run is the
configuration, which `CLAUDE_CONFIG_DIR` and its siblings pin to the run directory.

**The sandbox policies are the library's `policy` module, and the interface edits them through it.**
`agent_manager::policy::PolicyStore`, rooted at `<config root>/isol8` (its `state_dir`), owns the
policies a confined run stacks. It lists, reads, saves, clones, deletes, sets the default of, imports
and resolves them, and names the folder they live in (`profiles_dir`). Its row types are `Info` and
`Origin`, `valid_name` checks a layer name, and `Layer` is a re-export of `isol8::Profile`. The local repository is `<config root>/isol8/profiles/`, already one of
isol8's `profile_paths`, so `isolate::plan` reads it without new wiring. Each policy is one isol8
profile layer, named by its path under that folder without the extension (`toolchains/rust`). Kubiq's
own metadata — a description, the Default flag and each import's source — sits beside the layers in
`<config root>/isol8/policies.toml`, not inside them, because isol8 layers deny unknown fields.
Built-in layers come from isol8's `LayerRegistry` and are read-only, and so is isol8's ambient
`~/.config/isol8/profiles`, listed as `User`. An import is `git clone --depth 1` into a temporary
directory, copied under `profiles/imported/<slug>/`, and a re-import replaces that folder. isol8 has
no layer editor or importer, so `PolicyStore` serializes and validates through
`isol8::profile::format_layer` and `resolve_requires`, and the wire carries only the `PolicyDoc`
mirror (`D236`). `IsolateOptions::layers` names the layers a run is composed under, after the shipped
defaults, and `isolate::plan` puts them on the profile stack. The host fills it with the union of the
defaults, the definition's `policies` and the launch's picks, and `PolicyStore::resolving` drops a name
the registry does not resolve, so the run goes on without it. The definition record (`Profile` in
`profile.rs`) gains `policies: Vec<String>`, beside `extra_rw`.

**A run's record is written through the library and kept by Kubiq.** Two library entry points carry
it. `Harness::transcripts(config_dir)` in `crates/agent-manager/src/harness/mod.rs` answers the
files a harness wrote as its own record inside a relocated configuration directory — defaulted to
empty, which means that harness's record is not portable yet, and overridden today only by
`Claude`. That defaulted method is the reason rule 1 survives this feature: Kubiq copies a file whose
path it was told, and a `projects/<hash>/*.jsonl` literal in `crates/kubiq-host/src/` would be the
boundary crossed. `agent_manager::session::save` in `crates/agent-manager/src/session.rs` writes the
`SessionMeta` — and only `meta.json`, deliberately not the library's `session::start`, which would
leave an empty `transcript.jsonl` that `read_transcript` would report back as an empty
`AgentEvent` transcript, when Kubiq's record is the harness's own file rather than `AgentEvent` lines.

The three answers around them are Kubiq's. **Where the store lives**: `Agents::sessions_dir()` is
`<root>/sessions`, passed to every call explicitly rather than resolved through
`session::sessions_root`, so `AM_SESSIONS` cannot redirect a user's Kubiq transcripts into the store
the `am` CLI manages — with the consequence, deliberate, that `am session ls` does not list Kubiq's
runs. **Which id names a record**: the pane's or the agent's ULID, because that is what a teardown
holds and the harness's own session id never reaches this process. **When it is written**: the
metadata when a run is composed, so a run that crashes still has a record; the harness's files at
teardown, in `agent::archive`, which every path that deletes a run directory calls first — the
startup sweep included, where the finish time is the sweep's own and the exit code stays unknown.
All of it is best effort: a record that cannot be written is never a reason to fail a spawn or a
close, and a run with no metadata is a plain shell pane rather than an error.

Confining a run in a terminal Kubiq owns works on macOS, Linux and Windows. isol8 spawns with
inherited stdio and keeps its child handle private, so no host hands it a pseudo-terminal: on macOS
`isolate::confined_launch` renders the policy and execs `sandbox-exec` around the harness. Linux and
Windows have no rendered form — Landlock applies between `fork` and `exec`, and isol8 calls
`CreateProcessW` with no console-creation flag, so its child attaches to the caller's console — so
`confined_launch` writes the policy, environment, command and cwd to a `ConfinePayload` under
`<state_dir>/confine/` and re-invokes the running binary under `isolate::CONFINE_ARG`, Chrome's
`--type=renderer` pattern rather than a second shipped executable. On Linux the confine run calls
isol8's backend `spawn`, which forks once and applies Landlock in the child, and the harness inherits
the pane's pty, session and foreground group: resizes reach it as `SIGWINCH` from the kernel, and the
confine run catches `SIGINT`/`SIGQUIT` so a Ctrl+C meant for the harness does not hang it up.
Before writing the payload on Linux, `drop_unopenable_grants` removes grants where neither the folder
nor its parent exists, since Landlock fails the whole spawn on such a rule. `LINUX_DEVICE_RW` grants
`/dev` read-write, since isol8's runtime layer grants it read-only and `2>/dev/null` would fail
(`D237`).
For a conversation the caller is the shim `crates/agent-manager/src/io/structured.rs`'s
`spawn_piped` starts, and that spawn now asks Windows for `CREATE_NO_WINDOW`, so the console the
confined harness inherits carries no window rather than popping up a freestanding one beside the
interface for every conversation — see [`operations.md`](./operations.md) for the same flag applied
everywhere else Kubiq spawns a console-subsystem child headlessly.
`isolate::confine_entrypoint()` runs before any other startup work — `kubiq-app`'s `run()` right
after `askpass()`, `agent-manager`'s own `main()` before `init_tracing()` — and answers the confine
run's exit code, or `None` for an ordinary one. The re-entered process joins a `KILL_ON_JOB_CLOSE`
job through the `win32job` wrapper, since `lib.rs` forbids raw `unsafe`, so killing it takes the
harness with it, and the payload's `cwd` is load-bearing: isol8 grants the *resolving* process's
directory read-write and a confined child inherits its parent's (`G289`).
`isolate::kill_descendants_on_exit()` puts an *ordinary*, unconfined process in that same kind of
job — Windows keeps no process tree, so without it a closed or crashed interface left every pane's
harness and every conversation's confine shim running with no window left to reach them through.
`kubiq-app`'s `run()` calls it right after `confine_entrypoint()` and before anything else starts, a
failure worth only a line on stderr; it is the boot-time counterpart to the job a confine run joins
for itself. Windows confinement also
denies the network outright unless granted: isol8 checks a socket open (`\Device\Afd`) the same way
it checks a file path, so `WINDOWS_DEVICE_RW` grants that device and `\Device\Nsi` read-write to
every confined run and login — a capability grant, not one scoped to a host or port (`G281`).
**A confined `pwsh` is denied before it runs a line, and the deny has no message.** PowerShell 7
reads `Documents\PowerShell\powershell.config.json` at startup, before it parses its own command
line; denied a file it can see but cannot open, it throws `PSInvalidOperationException` and exits
with no line run and no denial logged anywhere isol8 writes — the two ConPTY probes that predate
this never caught it because both run `powershell` (5.1), which uses the `WindowsPowerShell`
sibling and does not read that file. `read_only_grants` now appends, Windows only,
read-only grants on `Documents\PowerShell` and `Documents\WindowsPowerShell` under both the real
home and `%OneDrive%` — folder redirection moves the known folder PowerShell resolves through the
registry, which isol8 does not filter — narrow on purpose, since the grant is for a config file and
never for `Documents` itself. `crates/agent-manager/examples/confined_shell_probe.rs` is what found
it and what a future isol8 upgrade should be re-run against: it drives a confine payload the
interface actually wrote through a battery of shells, swapping only `ConfinePayload::cmd`, with
`PROBE_UNCONFINED=1` as the control. The same probe found a fault this crate cannot fix: a confined
git-bash **hangs** the moment it forks — `bash -lc` and any pipeline, never `bash -c` alone, which
`exec`s without forking — and no path grant reaches it, because the cause is isol8's Windows hook
suspending, injecting and resuming every child it creates, which breaks msys2's own `fork`
emulation. A confined Windows pane therefore has no working POSIX shell, so Claude Code's `Bash`
tool run inside one never returns; the only escape today is `HostSettings.isolate_agents` off for
the whole machine, with no per-pane override (`G301`). A third, cosmetic fault the same probe's
policy surfaced: a rendered Windows spec carries a hundred macOS-shaped grants that isol8's own
agent definition files ship with their `filter.os` commented out rather than set to `macos`, so nothing on
this side zeroes them — inert, never functional (`G302`). All three are written up with their
evidence in [`../inbox/isol8-upstream.md`](../inbox/isol8-upstream.md); only the first is fixed
here.

Everything an embedder can substitute is a trait: the catalog registry, the account store, the
secret store, agent definitions, templates, session history, and an in-process MCP service behind the
`inproc-mcp` feature. Kubiq supplies its own implementations where it wants application-specific
behaviour and takes the filesystem defaults elsewhere.

One feature decision follows from embedding rather than shelling out:

- **`default-features = false`.** The library's default build pulls in `clap` and `ratatui` for its
  own front ends. An application that has a window needs neither.

**Kubiq exposes its own tools without turning `inproc-mcp` on.** The trait exists for an embedder
that wants the library to host and rewrite its service for it; Kubiq instead binds one loopback
`tiny_http` listener of its own (`crates/kubiq-host/src/mcp/`) and hands each run an ordinary
`McpRef::Inline` HTTP reference pointed at it, the same shape a remote server would arrive in. That
keeps the listener's lifetime, its identity model and its stateless-by-URL routing entirely inside
`kubiq-host` rather than behind a library feature flag, which is the choice `D102` states and costs.
The request guard is the library's, not Kubiq's. `agent_manager::mcp::security` is core, so the host
calls `McpSecurity::authorize` with the library's default policy and no feature. The token is
Kubiq's: `crate::mcp::Registry::token` mints one per agent, and `agent.rs` writes it as
`Authorization: Bearer <token>` into each injected server's `headers` (`D246`).

**One dispatch answers the listener and the spaces.** `mcp::server::Desk` holds each handler and says which
one answers a call, and on which thread. A space reaches it in process through its power `tools`, with no
token and no HTTP (`D320`). Its caller key is `space:<id>/<hash>`, which is never an agent id.

**A remote MCP server that needs OAuth is signed in to once, by the library** (`D247`).
`agent_manager::mcp::oauth` (feature `mcp-auth`, which `cli` turns on) discovers the authorization
server, registers a client, takes the redirect and keeps the `Grant` in a `GrantStore`.
`fresh_token` refreshes a grant before it expires, under the store's lock. A catalog server carries
its OAuth settings as `McpServer.oauth` (`McpOAuth`: a client id, scopes, a callback port, a
redirect URI registered in advance) and never a secret. A grant names the server URL it was issued
for, and `find_grant` matches that URL exactly. The standalone tool signs in with
`am mcp login <id>`. `am <harness>` then hosts the bridge for the run in its own process
(`mcp::oauth::relay::RelayHost`, on a loopback port with a random token), and rewrites each remote
server with an `oauth` block or a stored grant into the stdio server `am mcp relay <id>`. The relay
copies stdio to the host and holds no grant, so a confined run gets no refresh token
(`mcp::oauth::relay`, `mcp::oauth::bridge`). `provision` puts the loopback addresses in `NO_PROXY`
and `no_proxy` of every launch, so a harness behind a proxy still reaches a loopback MCP server.
An embedder turns `mcp-auth` on over `default-features = false` and implements `GrantStore` over
its own secret store. Claude's `.credentials.json` keeps MCP tokens under `mcpOAuth` beside the
login. `credential_validity` and `login_is_usable` read only `claudeAiOauth` when it is there, so
an MCP token never makes an expired login read as valid.

The catalogue includes `project-info`, `manage-kubiq-tasks`, `use-task`, `kubiq-kb` and `kubiq-ask`.
The middle three share the host's `Work` and `Kb` through handles, so an agent reaches what a window
does (`D120`). `kubiq-ask` shares neither: its one tool, `ask_user_question`, answers no fact the host
already holds, so it mints an `AskId`, arms the dialog for the end of the turn (`D210`) and pushes
`Message::AskUser` to the window that owns the conversation instead — the pending-call pattern
`D138` states for a drone tool call, generalised to a call that waits on a person rather than a
remote host (`D155`). It is the first built-in tool that round-trips through the interface at all,
and the one request the listener answers as an event stream rather than as JSON — a park carrying an
MCP `progressToken` gets `notifications/progress` while it waits (`D191`).

`crates/kubiq-host/Cargo.toml` declares the dependency and `crates/kubiq/Cargo.toml` does not, which
is where the edge belongs: the host owns configuration and processes, and the interface may not name
either. `just host` and `just ui` are the mechanical checks that this stayed true, and `just core`
is the check that the host only ever reaches for the library's ungated core — `cli` and `pty` are
absent from this build, so the CLI's own helpers are not available to it and the host builds its
stores itself. Letting the *user* choose a composition is on the wire: `StartConversation` carries a
agent definition id beside the account, and an agent definition's own fields are read by `resolve` under any flag the
launch passes. `StartConversation.mcps` / `.skills` and `AgentDefinition.mcps` / `.skills` do the same for Kubiq's
own built-in MCP servers and the catalog's skills and MCP servers. What a composition can still not name
from the interface — hooks, instructions, isolation and the `extends` chain — is tracked in
[`../backlog.md`](../backlog.md).

**A project's harness agents are the library's files and Kubiq's definitions** (`D233`).
`agent_manager::harness_agents` keeps the only list of the project folders harnesses read subagent
files from (`FOLDERS`: the cross-harness one first, then each harness's own, each with its format,
suffix and the harness ids that read it), parses a file into its own keys and body so a write
changes only the name, the description, the instructions and the `kubiq-*` keys (a frontmatter
strict YAML refuses, such as an unquoted `description: a: b` the harnesses accept, is read line by
line and quoted on a rewrite), groups copies by
`kubiq-id` or name, and implements `list`, `save`, `delete` and `sync`.
`crates/kubiq-host/src/harness_agents.rs` is the whole of the consumption: an `AgentDefinition`'s id
is the agent's name, its agent prompt the body, and every other field a harness format has no key
for rides a `kubiq-*` key (`kubiq-harness`, `kubiq-model`, `kubiq-mode`, `kubiq-thinking`,
`kubiq-account`, `kubiq-max-subagents`, `kubiq-mcps`, `kubiq-skills`, `kubiq-tags`,
`kubiq-mission-assistant`, `kubiq-disabled`); grants are not written, being paths on this machine.
The coordinator decides when — listing, saving, deleting, the project's flags — and names no folder.
A run starts from one like a stored project definition: while the project lists them,
`ConverseOptions::local_agents` carries its folder and `compose_run` reads every harness agent into
the launch snapshot as a definition record (`harness_agents::records`; a stored definition of the
same id wins), so the trust check (`D230`) and `resolve` see the same record.

## The rules

**1. Kubiq never names a harness configuration path.** Not `~/.claude`, not `CLAUDE_CONFIG_DIR`, not
a settings filename. If Kubiq needs one, the library grows an accessor. A path literal in
`crates/kubiq/src/` is the clearest possible sign the boundary has been crossed.

**2. Kubiq never hard-codes how to launch a harness.** Which binary, which arguments, which
environment — the library answers all three. Kubiq's `agent.rs` holds the *user-facing* agent-type
list and gets its launch facts from the library.

**3. Nothing about windows, panes or terminals goes into the library.** The library builds with no
UI dependency and must keep doing so; that property is what lets it stay embeddable by anything.

**4. New harness support is a library change.** Adding a harness means a new implementation there,
against the runtime contract already written up in `crates/agent-manager/_docs/harness/`. Kubiq gains
the harness with no change of its own — which is the whole point of the split.

**5. A fact stated in the library's documentation is linked, never copied.** Two copies of a harness
launch flag is one copy that goes stale silently.

**6. Kubiq names no provider endpoint.** How a limit is asked for is the library's, like every other
harness fact, and a quota probe lives behind `Harness::quota`. Kubiq decides *when* to ask and what
to do with the answer; it never learns where the answer comes from.

**7. No credential material is read at all, and the library makes no network call of its own.** The
harness is the source: `quota::claude` runs Claude Code headless and sends it `/usage` —
`harness::claude::usage_via_jsonl`, the same zero-token synthetic slash path the `/model` probe
uses, under the account's home and killed after 60 seconds — and Claude Code asks the provider with
the login it already holds (`D195`). `quota::codex` is the same shape for Codex:
`harness::codex::account_via_app_server` starts a short-lived `codex app-server` on the account's
`CODEX_HOME`, asks `account/read` and `account/rateLimits/read` — no thread, no model call — and
reads only the `codex` limit, its windows placed by `windowDurationMins` (300 → `5 hours`, 10080 →
`Week`); a running native conversation pushes the same windows as `RateLimitUpdate` from
`account/rateLimits/updated`. Nothing here opens `.credentials.json`, `auth.json` or the Keychain, and
`ureq` is a dev-dependency. The snapshot that crosses the boundary is percentages, a reset
timestamp and a window name. This is stronger than the account invariant, and it means a change to
how a harness stores or renews a login is not a change here.

## Rationale

**Why embed rather than shell out to `am`?** A subprocess boundary would cost a serialisation round
trip on every run, make in-process MCP impossible, and turn every error into parsed text. The
library was built to be embedded, and its core is deliberately free of terminal and CLI types.

**Why keep harness knowledge out of the application at all?** Because it is the fastest-moving,
most-copied knowledge in this domain: config locations move, flags change, and every tool that
wraps agents ends up with a stale table of them. Concentrating it in one crate with its own
documentation means the table is wrong in one place, and fixable in one place.

## Related docs

- [`project-structure.md`](./project-structure.md) — the two crates and their division of labour
- [`architecture.md`](./architecture.md) — where the coordinator sits, and what it is allowed to hold
- `crates/agent-manager/_docs/README.md` — the library's own documentation, starting point
