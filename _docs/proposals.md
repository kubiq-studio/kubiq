---
id: meta-proposals
title: Proposals
kind: meta
status: current
summary: The index of every proposal under `inbox/`, grouped by what the tree holds — implemented, partially implemented, or proposed only — with one line on where each one stands.
read_when: you want to know whether an idea has a proposal, how much of it is built, or which proposal to pick up next
updated: 2027-01-02
verified: 2026-12-24
depends_on: [meta-librarian]
---

# Proposals

This index lists each proposal under [`inbox/`](./inbox/) and says how much of it the tree holds.
The folder states the status:

| Folder | Status | Documents |
|---|---|---|
| `inbox/completed/` | Implemented. The shape can differ from the text | 18, and 21 finished working notes |
| `inbox/partial/` | Partially implemented. A block at the top lists what is done and what is missing | 46 |
| `inbox/backlog/` | Proposed only. No part is in the tree | 17 |

A proposal is a record of a design. It does not own facts about the product. The features and tech
documents own them. Open work on a proposal also has rows in [`backlog.md`](./backlog.md).

When a change builds part of a proposal, update the status block of that proposal in the same
commit. Then update its row here. When the status changes, move the file and its row.

## Partially implemented

| Document | What it proposes | Where it stands |
|---|---|---|
| [A multi-stack test runner with test adapters, a test explorer, debug-a-test and agent tools](./inbox/partial/test-runner-proposal.md) | A test explorer and runner with one adapter per tool, structured results, project discovery and an agent MCP server. | Phase 0 is built. More adapters, debug, watch, coverage, dashboard, history and shims are not. |
| [A turn in flight can only be queued behind or cancelled, never steered](./inbox/partial/message-queue-and-steering.md) | Queue prompts and steer a running turn across harnesses. | Steer and queue work in all bridges that support it. Stop does not cancel a steered message in Claude. |
| [A2UI, and the tool call that draws one](./inbox/partial/a2ui-proposal.md) | Agents draw A2UI component trees in a conversation and receive the user's action. | The renderer exists. Transcripts show display-only surfaces through figures. No action returns to the agent. |
| [An API client for a project's REST APIs, with environments, captures, OpenAPI and agent access](./inbox/partial/api-client-proposal.md) | An API lens for a project's REST APIs: OpenCollection requests, environments, sealed secrets, captures, OpenAPI, importers and agent access. | Phase 1a is built. Captures, agent access, imports, OpenAPI, runbook cells and checks are not built. |
| [Capture, and the image editor it opens into](./inbox/partial/capture-proposal.md) | Capture the window or screen, edit the image with annotation tools, and save or paste it. | Window capture and the image editor are built. Desktop region and other-window capture are not. |
| [Code navigation (go to definition, find references, file structure)](./inbox/partial/code-navigation-proposal.md) | Go to definition, find references, project symbols and an outline from a local code engine. | The engine, host lookup, gestures, References panel, Outline and MCP server are built. Query history and tier label are not. |
| [Configuration and persistence](./inbox/partial/config-persistence-proposal.md) | Which durable state Kubiq stores and where: the movable config root, the store traits, and project bindings to library definitions. | The config root, catalogue and preference stores are built. Per-project bindings are not built. |
| [Control dashboard implementation spec](./inbox/partial/new-dashboard.md) | A new dashboard with agent overview, actions, activity and token usage. | Overview and token usage are built. Cost, number shortcuts, focus keeping and animation are absent. |
| [Data connectors, the engine and auth layers behind storage and database explorers](./inbox/partial/data-connectors-proposal.md) | One engine, credential, host and wire architecture for object stores and databases, with a driver registry and an Entra sign-in. | Storage drivers, document databases and Entra are built. The generic driver model for database engines is not. |
| [Data explorers, the interface and agent usage of data connectors](./inbox/partial/data-explorers-proposal.md) | The interface and agent side of data connectors: the Storage rail mode, document views in DB mode, connection forms and MCP servers. | Storage mode, the document tab and the store MCP servers are built. Some actions and the generic database form are not. |
| [Every long list in the interface is built whole, every frame](./inbox/partial/render-velocity-proposal.md) | Stop building long lists whole on every frame, and make streamed tokens redraw less. | Phases 0, 1 and 2 step 1 are in the tree. Only phase 2 step 2 is absent. |
| [Find and replace in a file](./inbox/partial/find-in-file-proposal.md) | Own the editor's find and replace: whole word, regex, visible entry points and safe replace. | Only the key rebinding and the shared search record are built. The editor find bar is unchanged. |
| [How Kubiq organises code, features, components and tests, and the gradual way there](./inbox/partial/code-organization-proposal.md) | Restructure the code and harden it: CI gates, security fixes, registries, smaller files, fewer duplicated patterns. | Some security and protocol items are built. Most structural splits, registries, CI gates and tooling are absent. |
| [Human-in-the-loop with no parked call: armed dialogs that fire at turn end](./inbox/partial/hitl-registered-dialogs.md) | Agents register a question, end the turn, and receive the answer as the next prompt. | Arm-and-fire is built. ACP elicitation forms are not served. |
| [In-app help, a bundled documentation panel that is contextual and agent-readable](./inbox/partial/help-proposal.md) | A packaged help library with a Help panel, context help and MCP access for agents. | The bundle, panel, context help and MCP tools are built. Search and the related strip are not. |
| [Isolated runs, custom homes, and per-agent MCP](./inbox/partial/isolation-proposal.md) | Confined runs on the user's own home by default, named homes, and per-agent MCP and skills through profiles. | The default home, the settings and per-agent MCP are built. Home management, the chip and session provenance are not. |
| [KB mode and local web export](./inbox/partial/kb-web-export-proposal.md) | A native knowledge base mode and a read-only web export of a project. | Both exist. Knowledge-base-only export, LAN sharing, live reload and server stop are absent. |
| [Kubiq never says how much of the plan is left](./inbox/partial/harness-quota-proposal.md) | Show each account's harness usage quota. | Readout works for Claude, Codex and Copilot. Polling, alerts and one menu entry are absent. |
| [Naming the interface, an identity scheme for areas, menus and elements](./inbox/partial/ui-id-proposal.md) | Give interface places stable ids for help, inspection, personalisation and extensions. | A Rust catalogue, marking and an inspector are built. The TOML catalogue, selectors, aliases and extensions are not. |
| [Navigation, links, history and bookmarks](./inbox/partial/ui-routing-proposal.md) | One destination value for every place, with links, history, bookmarks and a command-field navigator. | Phases 1 to 5 are in the tree. Phase 6 is partly done. The gap is small. |
| [On-device models for the small namings](./inbox/partial/on-device-assist-proposal.md) | Small text suggestions from an on-device model, with a host-owned prompt and an off-by-default setting. | Phases 1, 2 and 4 are in the tree. Phase 3 is absent and phase 5 is half done. The gap is small. |
| [Onboarding, a first-run tour that points at the running interface and hands over to the manual](./inbox/partial/onboarding-proposal.md) | A first-run welcome and guided tours that highlight real interface targets. | Welcome, highlight tours, completion memory and replay are built. Action steps, announcements and help links are not. |
| [One agent identity, every harness, Kubiq-spawned or harness-spawned](./inbox/partial/agent-definition-portability.md) | Portable agent definitions: identity file, briefs, `kubiq agent` CLI, grants and delegation. | Standing prompt and native harness agent files exist. The CLI, tokens, grants and delegation do not. |
| [One conversation record, four features](./inbox/partial/conversation-record.md) | A host-owned conversation log for replay, cross-harness fork and teleport. | Native resume, fork and a prompt log exist. The host-owned update log does not. |
| [One exploring paradigm for files, knowledge base, databases and storage](./inbox/partial/unified-explorer-proposal.md) | One explorer and one item tab for files, knowledge base, databases and storage, with lenses and workspaces. | Most of both phases is built. Addresses, facets, duplicate and several workspace details remain (G564, G565). |
| [Online tasks, how a person works with remote items and pull requests](./inbox/partial/online-tasks-proposal.md) | How a person works with remote items and pull requests: four ways of work, activities, the three Tasks tabs and local review drafts. | Built for GitHub and the Trello tracker half. Some providers, the review poll and the chat `@` menu are not. |
| [Operating-system shell integration](./inbox/partial/shell-integration-proposal.md) | Drop files and folders on Kubiq, and copy, paste and drag between the explorer and the operating system. | P1, P2 and most of P3 are in the tree. Drag out and some polish are absent. The gap is small. |
| [Pluggable execution models for every channel that runs a process](./inbox/partial/execution-model-proposal.md) | A pluggable execution model (command wrapper plus path mapping) for every channel that runs a process. | Only the `user` kind is built, and only the tests channel uses it. |
| [Project discovery, an agent configures the project at the user's request](./inbox/partial/project-setup-proposal.md) | An agent discovers a project's tools and tests and proposes its configuration. | Discovery for tests is built (D274). Runnable tools, resume and item editing are absent. |
| [Project search](./inbox/partial/omni-search-proposal.md) | Content search across a project in a host worker, streamed, cancellable and shown in a dock panel. | Phases 1 to 3 are in the tree. Phase 4 (two-way handoff with the find bar) is absent. The gap is small. |
| [Remote task sources, and Trello as the first one](./inbox/partial/task-sources-proposal.md) | A provider-neutral layer that binds the tasks board to a remote board, with a sync worker, drift handling and Trello as first provider. | Slices 1 to 6 and a second provider are built. Checklist and comment sync and the card detail section are not. |
| [Resume and fork a chat through the harness's own session](./inbox/partial/chat-resume-and-fork.md) | Keep, resume, compact and fork chat conversations. | Restore, resume, history and Codex fork work. Claude and ACP fork do not. |
| [Sandbox policy registry, selector and editor](./inbox/partial/policy-registry-proposal.md) | Named sandbox policies: registry, editor, preview and per-launch selection. | Local policies, editor, git import and launch selection are built (D236). Preview and online registries are not. |
| [The agent graph](./inbox/partial/agent-graph-final.md) | Several agents as a graph: workspaces, tasks, roles, messaging, activity and a project manager. | The graph, task board and worktree creation exist in other shapes. Agent messaging, spawning, roles and budgets do not. |
| [The dimensions of an agent, and a standard/advanced interface over them](./inbox/partial/agents-definitions.md) | Agent definitions versus running instances: capability flags, persistence, spawn origin and retasking. | Workspace capability, persistence and parent links exist. Spawn and messaging flags and retasking do not. |
| [The drone, a portable runtime Kubiq places on another machine](./inbox/partial/drone-proposal-v2.md) | One portable drone binary in two builds: a relay for remote terminals and files, and a runtime that runs harnesses in WSL or a container. | The relay build is built. The runtime build is not. The document is unfinished and stops in section 1. |
| [The drone, shell and file access to a remote host](./inbox/partial/remote-drone-proposal.md) | The first drone design: shell and file access to a remote host over SSH, with git diff and hardening phases. | Shell, files and search are built in a later shape. Git on a drone and an embedded identity are not. Superseded by `inbox-drone-runtime`. |
| [The graph's automatic arrangement](./inbox/partial/agent-graph-layout-proposal.md) | Arrange the agent graph bottom-up, with frames that own their boxes and coordinators on top. | Bottom-up packing and several arrangements exist. Owned boxes, measured width and scoped relayout do not. |
| [The id inventory, and menus built from it](./inbox/partial/ui-id-inventory.md) | Inventory of interface places and a proposal to build menus from ids. | Some listed places have ids. Menus are still matched by position. |
| [Reuse of the component library](./inbox/partial/component-reuse-proposal.md) | Replace Kubiq's own controls with the component library's controls where they fit. | The palette bridge, table and slider are adopted. Menus, navigator, stats grid and lists are not. |
| [The markdown preview, its structure and its readability](./inbox/partial/markdown-improvement-proposal.md) | A better Markdown view: virtual rows, split sync, minimap, reading widths, block editing and typography. | Most of the view is built. Several typography, minimap, link and diff items are absent. |
| [The mission as a first-class entity](./inbox/partial/mission-proposal.md) | Missions: goals broken into dependent tasks and run by agents. | The simplified mission model is built. Two entry points are absent. |
| [Two editions, one architecture](./inbox/partial/editions-proposal.md) | A source-available base and a closed edition in a second repository, with one composition root, registration points and one opaque message family. | The split, the composition root and the seams are built. The plugin registry and some minor seams are not. |
| [Upstream projects, the common ground of the providers and how a project is configured](./inbox/partial/upstream-projects-proposal.md) | What providers have in common and how a project connects to them: upstreams, type roles, state categories, neutral items, rights and the connect page. | The common model is built with GitHub and Trello. GitLab, Jira, Bitbucket and Gitea providers are not. |
| [Vim mode for the editor and textareas](./inbox/partial/vim-mode-proposal.md) | Modal vim editing for the code editor and multi-line boxes, built in Kubiq over the component library. | Phases 1 to 3 are in the tree. Phase 4 is absent and phase 5 is partly done. The gap is moderate. |

## Proposed only

| Document | What it proposes | Where it stands |
|---|---|---|
| [A block caret for vim's Normal mode, from upstream](./inbox/backlog/block-caret-proposal.md) | A block caret for vim Normal mode, added upstream in the component library. | Nothing is built. Searched the crates for `CursorShape` and `cursor_shape`. G100 is open. |
| [A plugin system for Kubiq](./inbox/backlog/plugin-system-proposal.md) | Plugins as bus clients with grants, an embedded QuickJS interpreter, brokered credentials and declarative UI. | Nothing is built. Searched for `kubiq-plugin`, `Message::capability`, a plugin manifest and `PanelKind::Plugin`. |
| [A terminal interface, on ratatui](./inbox/backlog/tui/ratatui-tui-proposal.md) | A second interface on ratatui that attaches to a host as a client, with a host record so either interface can find a running host. | Nothing is built. Searched for a ratatui interface crate, a `tui` feature outside `agent-manager` and a host record. |
| [A web interface served by the host, read-only observers first](./inbox/backlog/web-interface-proposal.md) | A browser interface served by the host, with read-only observers first. It also records a WebAssembly build of the interface and the path to a web host with users. | Nothing is built. Searched for `ClientRole`, `observer_may_send`, `Watch`, `ConversationHistory`, a `/ws` route and a `web/` bundle. |
| [Agentic multi-language debugging through DAP](./inbox/backlog/debugger-proposal.md) | A Debug Adapter Protocol client with one adapter per language, shared by a person in IDE mode and an agent through MCP. | Nothing is built. Searched for `kubiq-dap`, DAP, debug adapters, breakpoints, a `Debug` family and `kubiq-debug`. |
| [block future incompatibility — alternatives](./inbox/backlog/block-future-incompatibility.md) | Options to remove the `block 0.1.6` Rust future-incompatibility warning, with a small vendored patch recommended. | Nothing is built. `vendor/` has no `block` patch, and `Cargo.lock` still has `block 0.1.6`. |
| [Custom tests as QA checks (HTTP, SQL, script) that agents author and Kubiq executes](./inbox/backlog/qa-checks-proposal.md) | Declarative `http`, `sql` and `script` checks that agents write and Kubiq runs without a test framework. | Nothing is built. Searched for check kinds, `check_propose`, `check_run` and check files. The test worker it builds on exists. |
| [Dynamic workspaces, a scriptable workbench](./inbox/backlog/dynamic-workspace-proposal.md) | Spaces: user or agent built dynamic workspaces with their own panels, scripts and data. | Nothing is built. Searched for a `kubiq-space` crate, `space.toml`, `.kubiqspace`, `SpaceHost` and `PanelKind::Space`. |
| [Kubiq Server, a host for several users that keeps work alive](./inbox/backlog/server-host-proposal.md) | A solo server with a passphrase, a team server with OIDC and one isolated host per seat, local and remote work side by side, teleport of work in progress, and a browser interface. | Nothing is built. Searched for OIDC in the host, a passphrase login, a resume key in `client_gone`, and teleport. The remote listener, its TLS and the WebAssembly build of the interface exist. |
| [Many interfaces on one host](./inbox/backlog/tui/multi-attach-proposal.md) | What a host owes several attached interfaces: a write lease per pane, one geometry, a first frame for a joiner and safe disconnect. | Nothing is built. Panes have one owner, and `client_gone` still stops them. |
| [Resolve and save credentials through a password manager](./inbox/backlog/password-manager-proposal.md) | Typed secret references resolved at launch from the environment, the keychain, 1Password or a command, with screens to pick and save them. | Nothing is built. Searched for `SecretRef`, `SecretResolver`, 1Password, Bitwarden, `op://` and `secret_providers`. `G413` is open. |
| [The terminal interface — first release, key map, phases](./inbox/backlog/tui/tui-release-scope.md) | Scope of a first terminal interface release: command palette, screens, key model, exclusions and phases. | Nothing is built. Searched for a terminal interface crate and its binary target. |
| [The terminal interface's crate map — what each screen buys](./inbox/backlog/tui/tui-ecosystem.md) | Which ratatui crates each terminal screen adopts, adapts, writes or delegates. | A crate survey for the unbuilt terminal interface. |
| [The TUI proposal set — how to read it](./inbox/backlog/tui/tui-overview.md) | Map of the terminal interface proposal set and what the tree settled since the first drafts. | A reading guide. No terminal interface crate exists. |
| [Uiids, a lint and search tool for UI element ids](./inbox/backlog/ui-id-tooling-proposal.md) | A `uiids.py` tool that lints and reports interface ids. | Nothing is built. Searched `_tools/` for `uiids.py` and `frontmatter.py` and the `Justfile` for `ui-ids`. |
| [What detaching a pane does not cover](./inbox/backlog/detached-panes-proposal.md) | Notes on what in-session pane detach does not cover: another window, and outliving the application. | D103 is built. Both listed items are scoped out, and the document proposes no work. |
| [Which modes a terminal can draw — the scorecard](./inbox/backlog/tui/mode-fit-analysis.md) | Score of each rail mode against a terminal grid, with what a terminal interface draws and drops. | An analysis for the unbuilt terminal interface. |

## Implemented

| Document | What it proposes | Where it stands |
|---|---|---|
| [Agent figures and the companion canvas](./inbox/completed/agent-figures-proposal.md) | Agents draw figures (diagrams, charts, HTML, canvas) inside conversations. | Built: figure engine, `draw_figure`, cards, Mermaid fences and canvas. Canvas is off by default. |
| [Agent-manager speaks ACP outbound only, so no ACP harness can converse](./inbox/completed/acp-client-bridge.md) | Kubiq as an ACP client that drives ACP adapters. | Built: `AcpBridge` with event mapping and parked permission requests. |
| [An agent graph, workspaces and a PM orchestrator](./inbox/completed/graph-harness-ideas.md) | Raw notes on a graph of cooperating agents. | A capture with no deliverables of its own. The agent graph proposal expands it. Superseded by `inbox-agent-graph-final`. |
| [Codex converses, but tells Kubiq nothing about tokens, context, delegates or limits](./inbox/completed/codex-app-server-proposal.md) | Drive Codex through its app-server protocol. | Built (D209). Fixtures come from the schema and unauthenticated captures. |
| [Connectors](./inbox/completed/connectors-proposal.md) | Named authenticated connections to external services, with tokens in the OS keychain and certificate pinning. | Phases 1 to 4 are in the tree. Phase 5 (`kubiq://` as an OS scheme) is conditional and deferred. |
| [Cross-agent operations, and one Kubiq agent over every project](./inbox/completed/cross-agent-operations-proposal.md) | Hosted agents start, message, inspect and stop each other, as interactive or background children, and one Kubiq-scoped agent reaches the tasks, wiki and agents of each open project, and proposes to open or create others. | All six phases are built (`D325` to `D336`). Its status block lists what differs from the text. |
| [File viewers and the editor](./inbox/completed/file-viewers-proposal.md) | One panel for each open file, with viewers for Markdown, Mermaid, Excalidraw, images and diffs. | All five phases are in the tree. |
| [Movable panels and file viewers](./inbox/completed/movable-panels-proposal.md) | A dock tree where every workbench area is a movable, split and persisted panel. | All four phases are in the tree. |
| [Non-login shell PATH and Shift+Enter in a pane](./inbox/completed/embedded-shell-env-note.md) | Two pane defects: a non-login shell loses the `PATH` setup, and Shift+Enter is sent as Enter. | Both defects are fixed. The note still says that Shift+Enter is open. That is stale. |
| [OS-aware shell selector on the new-pane control](./inbox/completed/shell-selector-proposal.md) | A menu beside the new-pane button that lists installed shells and a Logs entry. | All four items are in the tree. |
| [Personalisation, two size axes and author-made themes](./inbox/completed/personalisation-proposal.md) | Interface size presets, separate UI and text scale, and a custom colour theme editor. | Built, with D151 to D153. |
| [Project handling](./inbox/completed/project-handling-proposal.md) | A headless host owns the project catalogue, files and version control, with a crate boundary to the interface. | All eight phases are in the tree. |
| [Shared agent and subagent status dictionaries](./inbox/completed/subagent-status-dictionaries-and-hexagon.md) | One status vocabulary and one hexagon mark for agents and subagents. | Built and used by the graph, sidebar, dock tabs, board and activity bar. |
| [Terminal clipboard integration](./inbox/completed/terminal-clipboard-proposal.md) | Copy, paste, OSC 52 and mouse selection in terminal panes, with Ctrl+C kept as SIGINT. | All three phases are in the tree. |
| [Terminal interaction enhancements](./inbox/completed/terminal-interaction-proposal.md) | Terminal pane input: key pass-through, selection, copy and paste, file drops, links and a defocus chord. | All five phases are in the tree. |
| [The palette is an enum with two variants, the accent is a literal, and 363 call sites pick their own type size](./inbox/completed/theming-proposal.md) | Theme axes for palette, accent, text size and density, instead of two fixed palettes and literal sizes. | All steps are in the tree. The size axes were later reshaped by `D151`. |
| [The transport contract's file family](./inbox/completed/transport-contract-audit.md) | Audit of the drift between the transport contract and the file family messages, and the anchor mistake behind it. | The six edits landed, and the open item of section 5 is filed as `G41`. |
| [Tunneling application traffic over RDP (full Rust)](./inbox/completed/connection-over-rdp.md) | Carrying Kubiq's protocol over a Dynamic Virtual Channel in an RDP session, with a headless IronRDP client and a Windows session worker. | An edition implements it with a sealed channel. The owner uses it and confirms that it works. |
| [Web panels, and Excalidraw editing as the first one](./inbox/completed/web-panel-proposal.md) | Web panels over a loopback origin, with Excalidraw editing as the first one. | All phases are built (D104 to D109). |

## Finished working notes

These are not proposals. Each one is the working note of a task that is closed. They are in
`inbox/completed/`, because other documents and the code cite them.

| Document | Where it stands |
|---|---|
| [Agent figures, working notes](./inbox/completed/agent-figures.md) | Built. Open work is `G606` to `G625`. |
| [Agent login note](./inbox/completed/agent-login-note.md) | Closed by `D193` and `D194`. |
| [Wiring a real agent into the agent pane](./inbox/completed/agent-setup.md) | Built. `G89`, `G92`, `G99` and `G164` are open. |
| [The conversation vocabulary, the chat surface and the login sandbox](./inbox/completed/agent-vocabulary.md) | Built. `G121` and `G122` are open. |
| [Claude credentials vanish from a run directory](./inbox/completed/claude-auth-problem.md) | Closed by `D193` and `D194`. |
| [Cloning a project](./inbox/completed/clone-a-project.md) | Built. No run against a live provider is recorded. |
| [Code organisation of the headless side](./inbox/completed/codeorg-host.md) | A dated snapshot behind the code organisation proposal. |
| [Code organisation of the interface crate](./inbox/completed/codeorg-ui.md) | A dated snapshot behind the same proposal. |
| [Code organisation of the workspace](./inbox/completed/codeorg-workspace.md) | A dated snapshot behind the same proposal. |
| [The database explorer, from the proof to the base](./inbox/completed/db-explorer.md) | Built. `features/workbench-db.md` owns the facts. |
| [The drone as a tool an agent can reach](./inbox/completed/drone.md) | Built in the shape of `D226`. A read-only root is open (`G267`). |
| [Grok ACP, captured from the live binary](./inbox/completed/grok-acp-capture.md) | Evidence for the bridge. `G227` and `G228` are open. |
| [opencode ACP, captured from a live session](./inbox/completed/opencode-acp-capture.md) | Evidence for the bridge. Its five gaps are closed. |
| [Pre-editions refactoring plan](./inbox/completed/refactor-plan.md) | Phases 0 to 3 are done, and phase 4 in part. |
| [Settings dialogs, the UX restructure plan](./inbox/completed/settings-ux.md) | Built. `G520`, `G528` and `G530` are open. |
| [Teams across projects](./inbox/completed/teams-cross-project.md) | Built. `G325` and `G326` are open. |
| [Teams block positioning](./inbox/completed/teams-layout-spike.md) | Built. `G306` to `G308` and `G335` are open. |
| [Web panels, the origin and the bridge](./inbox/completed/web-panel-phase2.md) | Built. |
| [Web panels, the shared workarea and the bundle fetch](./inbox/completed/web-panel-phase3.md) | Built. `G66` is open. |
| [Web panels, the Excalidraw chrome and editing](./inbox/completed/web-panel-phase45.md) | Built. |
| [Web panels, the embedded browser](./inbox/completed/web-panel-phase6.md) | Built on macOS and Windows. |

## Notes that propose nothing

These captures and analyses stay at the root of `inbox/`.

| Document | What it holds | Where it stands |
|---|---|---|
| [Claude Code session environment on Windows](./inbox/windows-pwh-variables.md) | Raw capture in Italian of the environment of a confined PowerShell on Windows and why `dotnet` does not finish there. | A capture. The confined run passes the standard Windows variables (`crates/agent-manager/src/isolate.rs`). |
| [How the Kubiq code is organised today](./inbox/code-organization-snapshot.md) | Snapshot of code size and structure counts that supports the code organisation proposal. | A dated measurement from 2026-10-05. It proposes nothing and its numbers are stale. |
| [isol8 — a confined agent cannot start cmd or PowerShell on Windows](./inbox/isol8-child-spawn-eperm.md) | Analysis of a confined agent on Windows that cannot start `cmd` or PowerShell, with three proposed isol8 changes. | Not reproduced. Its changes belong to isol8, and the pin is unchanged. |
| [isol8 — what this tree owes upstream](./inbox/isol8-upstream.md) | Six isol8 findings to report upstream, with evidence and what each fix would change in Kubiq. | A list for another repository. The isol8 pin is unchanged, and the backlog tracks the gaps. |
| [The AskUserQuestion tool schema](./inbox/feedback-tools.md) | Captured schema of the `AskUserQuestion` tool. | A reference capture. It proposes nothing to build. |

## Related docs

- [`backlog.md`](./backlog.md) — the open gaps and questions
- [`_meta/librarian.md`](./_meta/librarian.md) — where a document goes, and who can move it
