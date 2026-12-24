---
id: inbox-project-setup
title: Proposal — project discovery, an agent configures the project at the user's request
kind: proposal
status: proposal
summary: At the user's request a button starts a project discovery, where the user picks an agent and adds a prompt, the agent explores the project and proposes configuration through a discovery MCP server into a draft, a split view shows the draft's summary on the left and the agent's chat on the right, the user tries items, answers questions and saves, and Save is the approval; sections are an open seam, with test suites first and runnable tools second, plus the entry points, the draft, trust, phasing, the decisions it would add and the open questions.
read_when: you are deciding how a project's tests, tools or other Kubiq configuration are discovered and configured, how an agent proposes configuration that a human approves, or what the project discovery view draws
updated: 2026-12-24
depends_on: [inbox-test-runner, inbox-execution-model, feat-chat, feat-workbench-cells, feat-workbench, tech-architecture, tech-transport, tech-decisions]
---

**Phase 0 is built.** The host half is `crates/kubiq-host/src/discovery/`. The wire is `crates/kubiq-proto/src/discovery.rs`, the agent server is `kubiq-discovery` and the interface is `state/discovery.rs`, `app/discovery.rs` and `ui/discovery.rs`. The base has the test suites section only. `D274` records the draft. `G572`, `G577` and `G578` list the gaps. No feature document owns discovery yet. The librarian files one.

# Proposal — project discovery

> **Implementation status, 2026-12-24: partially implemented.** Discovery for tests is built (D274). Runnable tools, resume and item editing are absent.
> This block was checked against the code. Where the text below states another status, this block is correct.
>
> **Done**
>
> - `crates/kubiq-host/src/discovery/` holds the draft, and the `discovery_*` MCP tools fill it.
> - `ui/discovery.rs` reviews the draft, and the tests section has a Try action.
> - Saving records trust.
> - The tests screen and the navigator start discovery, and a stale suite offers Reconfigure with an agent.
>
> **Missing**
>
> - No runnable-tools section exists (G578).
> - The host does not send news to the agent or resume it after a restart (G577).
> - Draft items have no edit form (G572).
> - No entry in the project menu or settings was found.

**One button configures a project: an agent explores it and proposes what Kubiq should know, and
the user watches, answers and saves.** Project discovery runs only when the user starts it, and it
writes only the project's Kubiq configuration. A project's test suites, its runnable tools and other per-project
configuration are tedious to write by hand and project-specific. An agent can read a monorepo's
build files faster than a person can. A person still has to approve what runs on their machine. The
wizard puts both in one view: the draft on the left, the conversation on the right, and one Save.

## 1. What exists, what is missing

| Want | Today |
|---|---|
| Configure test suites | Nothing. The [test-runner proposal](./test-runner-proposal.md) needs a configuration |
| Configure runnable tools | By hand, one `ToolDef` at a time (`D101`). Runner sources discover just, make, mise and npm targets (`D197`) |
| An agent proposes configuration, a human approves | `ask_user_question` arms a dialog for the end of a turn (`D210`). Nothing shows a draft of several items |
| An agent bound to a view, told what happens there | The cell documents' bound agent (`feat-workbench-cells`) |
| A project's own configuration trusted per machine | Agent definitions and catalog MCPs (`D230`, `crates/kubiq-host/src/trust.rs`) |

## 2. The flow

1. **Start.** "Discover with an agent" from:
   - the project's settings,
   - the test explorer's empty state,
   - a "recipe stale" signal ("Reconfigure with an agent", with the failure attached),
   - the project's context menu,
   - the command palette.
2. **Choose.** A dialog with:
   - **Agent:** required. Discovery always runs with an agent, and nothing fills the draft without
     one. Only an agent with a structured conversation is offered, because the discovery view
     draws its chat panel. A terminal-only harness is not offered. The agent runs under its own
     execution model, "isolated" by default ([execution model](./execution-model-proposal.md)).
   - **Sections:** which ones to discover. All are ticked by default. Started from a stale signal,
     only that section is ticked.
   - **Custom prompt:** text the user adds to Kubiq's built-in discovery prompt. For example: "the
     integration tests need docker compose up", "ignore `legacy/`".
3. **Discover.** The discovery view opens with two halves:
   - **Left, the summary.** The draft, section by section. It updates as the agent proposes.
   - **Right, the agent's chat panel.** The ordinary chat panel ([chat](../../features/chat.md)). The
     user can type at any time: answer a question, correct a guess, ask for more.
4. **Try.** An item can carry a **Try** button. For a test suite, Try runs that suite's discovery
   under the tests execution model and shows the count or the error. Try is a person's act, so it
   is allowed before Save.
5. **Save.** One button applies every accepted item of every section in one write. **Discard**
   drops the draft. Closing the view keeps the draft for later.

## 3. The summary panel

One card per section. Each card lists its items.

| Element | What it shows |
|---|---|
| Item | Its name and its key fields. A test suite: the adapter, the root folder, the discovered count |
| State | Proposed, tried (with the result), failed (with the error), accepted, rejected |
| Change | New, changed or unchanged against the saved configuration. A changed item shows a diff |
| Accept or reject | Per item. Every proposed item starts accepted, and the user unticks the ones they don't want |
| Notes | The agent's findings for the section: "two Gradle builds, one is a sample" |
| Questions | The agent's open questions, each with a button that focuses the chat |

A progress line at the top shows the agent's state: exploring, proposing, waiting for the user, done.
The agent marks itself done through a tool. The user can save at any time.

## 4. The agent's side

The agent gets a **discovery MCP server** for the life of the discovery view, added to its run in the same
way as the cell documents' servers. The draft is the host's, so an agent cannot save.

| Tool | What it does |
|---|---|
| `discovery_context` | What Kubiq knows: the project's folders, the runner sources' targets, the test adapters and their detection hits, the saved configuration, the user's custom prompt |
| `discovery_propose` | Add or replace one item in a section of the draft. The host validates its schema and answers the errors |
| `discovery_remove` | Withdraw an item it proposed |
| `discovery_note` | Add a finding or a question to a section |
| `discovery_done` | Say discovery is complete, with a one-line summary |

The agent explores with its own tools: it reads files and runs commands in its own shell under its
own execution model. Kubiq runs nothing for the agent before Save, except the user's Try.

**Kubiq tells the agent what the user does.** A rejected item, a Try result and an edit in the summary
reach the agent as news, as the bound agent of a cell document is told ("the user rejected suite
`e2e`", "Try on `api` found 0 tests: <error>"). The agent's next turn can fix the item.

**The prompt is Kubiq's.** A built-in discovery prompt names the sections, the schema of each, and
the loop: inspect, propose, read the news, fix. Each section contributes its own part. The user's
custom prompt is appended.

## 5. Sections

A section is an open seam (`discovery_sections` on `kubiq_app::Contributions`, precedent
`runner_sources`), so an edition or a spike adds one. A section declares:
- its item schema,
- its part of the prompt,
- its summary card,
- an optional Try,
- how Save writes its items.

| Section | Items | Saved to |
|---|---|---|
| Test suites (first) | A suite: name, adapter, root folder, adapter parameters, variables ([test runner](./test-runner-proposal.md)) | The project's tests configuration |
| Runnable tools (second) | A `ToolDef`: name, command, arguments, working folder. Only for what the runner sources do not already find | The project's tools |
| Later candidates | Execution model hints (a suite needs `JAVA_HOME`), the project's instructions file, connections a runbook names | Each section's own store |

A section never writes outside Kubiq's configuration. The wizard does not edit the project's own
files.

## 6. The draft, Save and trust

- **The draft** is per project and per machine, in the project's local data (`ProjectData`, the
  `local/` half). Closing the view or the window keeps it, and reopening the discovery resumes with the
  same agent conversation where the harness can resume.
- **Save is the approval.** The configuration runs code, so the user's Save is the human act that
  `D230` asks for. Kubiq's own write records the per-machine trust fingerprint in the same
  operation. No second dialog appears.
- **An edit outside the wizard** is untrusted until approved. That covers an agent editing the
  file, a hand edit, or a configuration that arrived with a clone. The project then shows "review
  configuration", which opens the wizard with no agent: the summary panel, the diff, Save.
- **One discovery per project at a time.** A second start focuses the open view.

## 7. Wire and UI

| Direction | Messages |
|---|---|
| UI to host | Start a discovery (agent, sections, prompt), accept or reject an item, edit an item, try an item, save, discard |
| Host to UI | The draft, after each change. A Try result. The save result |

The discovery view is a centre panel whose layout is the summary on the left and the agent's chat panel
on the right. The chat panel is the existing one, bound to the agent the discovery started. A new row
goes in the [transport contract](../../tech/transport-contract.md).

## 8. Phasing

| Phase | Scope | Rough cost |
|---|---|---|
| 0 | The draft, the discovery MCP server, the split view, Save with the trust record, the test suites section with Try | 2 weeks, beside the test runner's phase 0 |
| 1 | The runnable tools section. "Reconfigure with an agent" from a stale signal. Review without an agent | 1 week |
| 2 | The news to the agent. The resume of a closed discovery | 1 week |
| 3 | More sections | Per section |

## 9. Decisions this would add

- Project discovery runs only at the user's request: an agent proposes configuration into a
  host-owned draft, and a person saves. **Cost:** a second approval shape beside the armed dialog (`D210`), and the agent cannot
  finish the discovery alone.
- Save is the approval, and Kubiq's write records the trust fingerprint. **Cost:** an edit outside
  the wizard needs its own review path.
- Discovery always runs with an agent that has a chat view, shown inside the discovery view.
  **Cost:** no discovery without an agent, and a terminal-only harness cannot drive it.
- Kubiq runs nothing for the agent before Save. The user's Try is the only exception. **Cost:** the
  agent's own shell must be able to run the project's tools to check its guesses.
- Sections are an open seam, and the wizard writes only Kubiq's configuration, never the project's
  files. **Cost:** a section that needs a project file changed (a missing test reporter) can only
  say so in a note.

## 10. Open questions

1. Whether the discovery MCP server is a new server or new tools on `PROJECT_INFO`
   (`crates/kubiq-host/src/mcp/catalogue.rs`).
2. Re-running on a configured project: the agent proposes changes only, or the whole configuration
   again with the diff.

## Related docs

- [Test-runner proposal](./test-runner-proposal.md) — the suites and adapters the first section configures
- [Execution model proposal](./execution-model-proposal.md) — the model the agent and Try run under
- [Chat](../../features/chat.md) — the panel on the right
- [Cells](../../features/workbench-cells.md) — the bound agent and its news, the pattern the discovery view follows
- [Decisions](../../tech/decisions.md) — `D101`, `D197`, `D210`, `D230`
