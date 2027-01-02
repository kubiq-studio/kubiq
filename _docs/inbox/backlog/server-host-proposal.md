---
id: inbox-server-host
title: Proposal — Kubiq Server, a host for several users that keeps work alive
kind: proposal
status: proposal
summary: A server version of the host in two shapes. A solo server extends `kubiq --serve` with a passphrase, mandatory TLS, sessions that survive a disconnect and a browser page. A team server puts a gateway with OIDC login, tenants and a management console in front of one isolated host process per seat. A desktop uses local and server hosts side by side, and teleport moves work in progress between them as git objects plus a conversation handoff. The browser workbench is the existing WebAssembly build.
read_when: you are deciding how Kubiq runs on a server, how users log in to a host, how tenants are isolated, how work moves between a local and a remote host, or what the browser interface of a server is
updated: 2027-01-02
depends_on: [tech-architecture, tech-transport, tech-decisions, feat-drone, inbox-web-interface, inbox-multi-attach, inbox-conversation-record, inbox-isolation, inbox-execution-model, inbox-editions]
---

# Proposal — Kubiq Server, a host for several users that keeps work alive

## 1. The proposal in short

1. **Extend the remote host, and do not write a second one.** `kubiq --serve` already runs the full
   host with no window. A desktop already attaches to it beside its local host.
2. **Ship two shapes.** A *solo server* is one host for one person, with a passphrase. A *team
   server* is a gateway with OIDC, in front of many hosts.
3. **Give each user a host process, and do not make the host multi-user.** The gateway knows users.
   A host serves one trust domain, as it does on a desktop.
4. **Make work survive a disconnect first.** Today a closed laptop stops every agent on the server.
   No other part of this proposal is useful before this changes.
5. **Teleport git objects and a handoff, not a machine.** Credentials, processes and ignored files
   stay where they are.
6. **Use the WebAssembly build as the browser workbench.** It compiles today (`D343`). A small
   TypeScript console covers management and a terminal.

`product/overview.md` lists "multi-user or hosted operation" as a non-goal. The solo server stays
inside that limit. The team server does not. Section 13 puts that decision first.

## 2. How each requirement is met

| Requirement | Answer | Section |
|---|---|---|
| Connect and control from a desktop | The existing attach, with a login and a session that resumes | 5, 6 |
| Several clients, authentication | Passphrase on a solo server, OIDC on a team server | 6 |
| Tenants | Users and seats belong to a tenant. One isolated host process per seat | 4, 7 |
| Simple host, or half local and half remote | A window holds both hosts. Projects, or workspaces of one project, are on either | 8 |
| Teleport of work in progress | Git objects, then a summary, a native transcript or a replay | 9 |
| Web interface for users, workspaces and terminal | The console of the gateway, with an xterm.js page | 10 |
| Optional WebAssembly interface | The `D343` build, served by the server at the version of the host | 10 |

**Terms.** In Kubiq, a *workspace* is a folder plus a branch of one project. The request uses the word
for a larger thing: the place on the server where a user works. This document calls that a **seat**.
A seat is one host process with its own config root, home folder, projects and boundary. The
**gateway** is the process that logs users in and connects them to seats. A **tenant** is an
organisation that owns users and seats.

## 3. What the tree has, and what blocks a server

| Fact | Where | Consequence |
|---|---|---|
| The host builds with no interface | `just headless` | A server binary exists: `kubiq` without `ui` |
| A window holds several hosts at once and merges their catalogues | `app/hosts.rs`, `D81`, `D85` | Local plus remote works today, one project at a time |
| The listener has optional TLS, and the client can pin a key | `remote.rs`, `serve_tls`, `D228` | TLS needs a policy, not an implementation |
| One token grants everything. `--serve` makes a new one at each start | `remote.rs`, `generate_token` | No identity, role, expiry or revocation |
| The attach has no version check. The drone has one | `remote.rs`, `MESSAGE_SCHEMA` in `wire.rs` | A server and a desktop at different versions can disagree with no message |
| A disconnect stops the client's panes and ends its conversations | `coordinator.rs`, `client_gone` | **The main blocker** |
| Ownership of panes and conversations can move to another client | `coordinator.rs`, `adopt_project` | The mechanism for a resume exists |
| The drone holds panes after a disconnect and replays 256 KiB for each | `kubiq-drone`: `held.rs`, `scrollback.rs` | The pattern for the host to copy |
| One process has one config root, one catalogue and one set of settings | `config.rs`, `store/` | No store method takes a user |
| Settings, accounts, boards, plans and query results go to every client | `To::Everyone` and the `everyone` mailboxes | Two users on one host see each other's data |
| Every pane and agent runs as the OS user of the host | `pty/mod.rs`, `spawn` | Any user can read the files and logins of another |
| On Linux, secrets need a desktop Secret Service, and that code is an untested draft | `connectors/store.rs`, `credentials/os.rs` | Connectors probably fail on a server with no desktop |
| Connector OAuth returns to `127.0.0.1:47821` on the host | `connectors/flow.rs` | It fails from a remote browser. Device flow works |

Two of these rows decide the design. Broadcast and the shared OS user make one multi-user host unsafe.
To fix them, the change must touch every store, most message families and every process start. A
missed place would leak data with no error. A process for each seat fixes both with no change to
them.

### The drone stays a separate thing

| | Drone | Server |
|---|---|---|
| Purpose | Reach a machine from a desktop | Keep work on a machine |
| Runs there | Terminals, files, search | The full host: agents, tasks, git, index, MCP |
| Agents run | On the desktop | On the server, with no desktop attached |
| Durable state | None | A config root |
| Installed by | Kubiq, over SSH | An administrator |
| Access control | SSH and a socket of mode `0600` | Passphrase or OIDC |

They share the contract, the framing, the heartbeat and the hold-and-replay rule.

## 4. Shape

```
 SOLO (base)
   desktop ──TLS /attach──┐
   browser ──TLS /ws──────┴─► kubiq --serve   one person, one config root

 TEAM (gateway)
   desktop ─┐            ┌────────────────────┐  unix socket  ┌─ seat: anna  (container) ─┐
   desktop ─┼─TLS────────► gateway            ├───────────────► kubiq --serve-unix         │
   browser ─┘            │ login, tenants,    │               └───────────────────────────┘
      ▲                  │ seats, audit,      ├───────────────► seat: bruno (container)
      │ OIDC             │ console, bundle    ├───────────────► seat: ci    (container)
   identity provider     └─────────▲──────────┘
                                   └── outbound link ── node on premises ─► seats there
```

**The gateway is a relay after login.** It authenticates a connection, selects the seat, writes one
preamble and then copies frames. It does not decode a `Message`. Thus a new message needs no change in
the gateway, and a base release does not wait for a gateway release.

**A seat runs the solo server.** It listens on a unix socket that only the gateway can open. It does
not use a loopback port, because every user of a machine can reach loopback. `carrier::pump` already
accepts any duplex stream.

**The preamble** is one line before the handshake, as the drone's socket has. It carries a client
label, a role and a resume key. The seat trusts it because only the gateway can connect. The host
never learns about OIDC, tenants or other seats. This keeps the rule in the editions proposal that
the base has no notion of an identity.

**The processes stay one host each.** `D28` is unchanged. A crash in one seat does not stop another.

### Where the code goes

| Part | Location | Reason |
|---|---|---|
| Resume, roles, version check, unix listener, `/ws`, secret store, teleport | Base: `kubiq-host`, `kubiq-proto`, `kubiq` | They serve the person at the keyboard |
| Passphrase login | Base: `kubiq-host` | A solo server needs no second process |
| Gateway: OIDC, tenants, seats, console, audit | Closed edition, new crate | They serve an organisation. The editions proposal assigns single sign-on and team features there |

The gateway names no interface crate and does not link `kubiq-host`. It starts the `kubiq` binary. It
is a public web server, so it uses an established HTTP stack (`hyper` and `tokio` are in the lock
file). The handwritten request reader in `remote.rs` does not grow into one.

## 5. A session that survives

This is phase 0, and it also helps the plain remote host of today.

- **A client sends a resume key.** It is a random value that the interface keeps for each window and
  host. The host maps it to the client.
- **A lost client parks its work.** `client_gone` gets a grace mode. The host keeps the panes and the
  conversations, marked as parked, and the reader threads write to a bounded ring.
- **A return adopts it.** The same resume key takes the work back through the path of `adopt_project`.
  The host sends each pane's ring and then a resize, so a full-screen harness repaints.
- **The setting is a duration.** A desktop host keeps `0`, which is the behaviour of today. A solo
  server defaults to *never stop*. A seat takes the value from its tenant.
- **A closed tab still does what `TabClose` says.** Work parks only when the
  client itself leaves: a lost link, a closed window or a closed application.
- **A permission prompt waits.** It stays open while no client is attached, and the next client shows
  it. The agent does not continue without an answer.

Three limits follow:

- The ring holds bytes, not a screen. A shell that was halfway through a scroll can look incomplete.
- A conversation needs a replay too. The in-memory `ConvUpdate` history of the web interface proposal
  (its section 6) supplies it. A host restart still loses that history, until the conversation record
  exists on disk.
- Queries, publishes, shares and spaces of the lost client still stop in the first version.

**Version check.** The attach sends `MESSAGE_SCHEMA`, as the drone handshake does. A mismatch is refused
with a sentence that says which side to update. The desktop and the server update at different times,
so this is necessary before the first release.

## 6. Login

### Solo server: one passphrase

- `kubiq serve-passphrase` sets it. The host stores only an Argon2id hash.
- The client sends the passphrase once and receives a session token. The desktop keeps the token in the
  OS keychain. Each token has a name, an expiry and a revoke action.
- Failed logins have a delay that grows, for each address and in total.
- **TLS is mandatory on any address that is not loopback.** The host refuses to start without it. A
  self-signed certificate is permitted, because the client pins the key. The startup banner prints the
  fingerprint, so the user can compare it.
- The startup token of `--serve` stays for scripts and tests, on loopback only.

### Team server: OIDC

- **The gateway is the OIDC client**, with the authorisation code flow and PKCE. No desktop and no seat
  receives a token of the identity provider.
- **The desktop logs in through the system browser.** It opens the gateway page with a PKCE challenge.
  The gateway returns a one-time code to a loopback port of the desktop. The desktop exchanges the code
  for its own tokens. A short pairing code is the alternative when no loopback port can be used.
- **Tokens of the gateway:** an access token for 15 minutes, and a refresh token for 30 days that
  changes at each use and belongs to one device.
- **A user is the pair of issuer and subject.** An email address is a label. It can change and can be
  assigned again, so it is never a key.
- **No automatic access.** A tenant administrator invites a user, or maps a claim (a group or a
  directory id) to the tenant. An unknown user who logs in gets a page that says "No access to this
  server."
- **A disabled user loses access quickly.** The gateway keeps a table of open connections. A disable
  action closes them. At each refresh, the gateway also checks the identity provider, when the provider
  issues a refresh token.

A team server has no passphrase mode, except one local administrator for the setup. That account can
configure the server and cannot open a seat.

### Roles

| Role | Scope | May |
|---|---|---|
| Server administrator | Server | Create tenants, set limits, add nodes |
| Tenant administrator | Tenant | Invite users, create and delete seats, read the audit log |
| Owner | Seat | Everything in the seat, and add members |
| Operator | Seat | Everything in the seat, except its members |
| Observer | Seat | Read only, through the allowlist of the web interface proposal |

**An operator has a shell.** An operator can therefore read each file and each credential of that seat.
The console says this on the page that adds a member. Only the observer role is a real limit, and the
coordinator of the seat enforces it. Two operators need the write lease of the multi-attach proposal.

## 7. Isolation of seats

| Runner | Boundary | Use |
|---|---|---|
| `process` | None. Same OS user | One person with several seats, and development |
| `user` | One OS user for each seat | A team whose members trust each other, on one machine |
| `container` | Container with its own network, user namespace and limits | **The default for a team server.** Necessary for more than one tenant |

- **The reason for a container is mostly loopback.** Jupyter kernels, database forwards and published
  folders listen on `127.0.0.1`. With the `user` runner, each seat can reach the ports of the others. A
  container has a loopback of its own.
- A container is not a virtual machine. For tenants that do not trust each other, the operator uses a
  separate machine or a sandboxed container runtime. The documentation must say this.
- isol8 still confines each agent inside its seat. It protects the user from the agent. The runner
  protects the users from each other.
- Each seat has limits for CPU, memory, processes and disk, and an egress policy. The default policy
  blocks the cloud metadata address, because an agent could read the machine's credentials there.
- A seat with no client and no running agent stops after an idle time. It starts again at the next
  attach. The config root and the home folder are volumes, and they remain.

**Secrets in a seat.** A server needs a secret store that needs no desktop. The proposal is a sealed
file in the config root, with one key for each seat. The gateway gives the key at start through a
file descriptor, never through the environment or `argv`. This protects a backup or a stolen disk. It
does not protect the secrets from a process of the same seat, which is also true of a desktop today.

**Logins in a seat.** Each user signs in to a harness inside the seat. `BeginHarnessLogin` and
`BeginDeviceLogin` already work on a remote host. Connectors use device flow first. Later the gateway
offers one callback address and passes the code to the seat that started the flow.

**Honest limit.** The administrator of the machine can read everything on it. Kubiq cannot prevent this,
and the console must not suggest that it does.

## 8. Half local, half remote

| Split | Status | Work |
|---|---|---|
| **By project.** Project A is local, project B is on the server | Works today | Menus for each host (`G188`), resume, login |
| **By workspace.** One project, with `main` local and a worktree on the server | New | A link between the two catalogue entries |
| **By place of the server.** Some seats on premises and some in a cloud, one login | New, team only | Nodes, below |
| **By agent.** An agent runs on one machine and edits files on another | Exists for a drone (`D226`) | None proposed |

**Linked projects.** A project is a path on one host, and its record has no remote URL. The proposal
adds an `origin` to `ProjectSnapshot`, which the host computes: the normalised remote URL and the id of
the root commit. The interface groups two projects with the same origin under one name. The workspace
menu then shows the workspaces of both, each with the label of its host.

The link exists only in the interface. A host still does not know that another exists (`D81`).
Consequently each task, mission and board has one home host. The other side can show it, but there is
no synchronisation between hosts. Two writable copies of a task board need conflict rules, and nobody
has asked for them.

**Nodes.** A node is a small agent of the gateway on another machine. It opens an outbound connection to
the gateway and starts seats there. A machine behind a company firewall needs no open port. The code,
the credentials and the agents stay on premises. Only frames cross the gateway. The gateway can read
those frames, because TLS ends there. A tenant that cannot accept this runs its own gateway.

## 9. Teleport

Teleport moves one **conversation and its workspace** to another host. It works in both directions, and
the return is the same operation.

### What moves

| Item | Moves | How |
|---|---|---|
| Commits that the destination does not have | Yes | A git pack |
| Staged, unstaged and untracked changes | Yes | Two temporary commits in the same pack |
| Branch name and base | Yes | The manifest |
| Conversation | Yes | One of three levels, below |
| Model, mode, agent definition | Yes | The manifest. The destination checks that it has them |
| Ignored files (`.env`, `target/`, `node_modules/`) | No | The preflight lists them. The user can select single files |
| Terminals and running processes | No | The preflight lists them |
| Accounts, tokens, connections | **Never** | The user signs in on the destination |
| Permissions that the user granted | No | The destination starts with its own policy |
| Submodules with changes, and changed LFS files | Not in the first version | The preflight refuses them and names the files |

### The sequence

1. **Preflight.** The window gets a manifest from the source and compares it with the destination. It
   shows missing items: the harness, a login, an MCP server, a tool, free disk space.
2. **Pause.** The source waits for the end of the turn, or the user stops the turn.
3. **Capture.** The source writes the index and the working tree as two commits under
   `refs/kubiq/teleport/<id>`. It uses a temporary index, so the user's index, branch and stash do not
   change.
4. **Negotiate.** The destination names the commits it has. The source packs the rest. If the
   destination has no copy of the repository, it clones from the origin with its own credential. If it
   cannot, the source sends the full history.
5. **Transfer.** The pack uses a parallel channel, for the reason in `D227`: on the bus, a large pack
   would delay every keystroke. The pack can resume after a lost connection.
6. **Apply.** The destination creates a worktree and restores the staged and unstaged states. It then
   computes the tree ids again. **If they differ from the manifest, it removes the worktree and
   reports the failure.**
7. **Start.** The destination starts the conversation. It opens with the handoff, and the user sends the
   first prompt.
8. **Release.** The source marks the conversation as moved, with a link, and unloads it. It deletes
   nothing. The worktree stays until the user removes it.

A failure before step 8 leaves the source as it was. The user can continue there.

**The window carries the data between the two hosts**, because the hosts do not know each other. The
window does the same for remote tool calls today. The window must stay open during the transfer. The
agent needs no window after step 7.

**Nothing goes through the team's git remote.** A push would publish unfinished work, and could start CI.

**The return never merges.** If the source workspace changed in the meantime, the returned work goes to
a new workspace. The user merges with the normal git tools.

### The conversation, in three levels

| Level | What the destination gets | Works for | Depends on |
|---|---|---|---|
| **1. Summary** | A handoff text in the first turn | Every harness, and a change of harness | Nothing new. `agent_preambles` carries such a text today |
| **2. Native** | The harness's own transcript, then its resume | Claude Code first | A test of path changes. Only Claude Code lists its transcripts in `agent-manager` |
| **3. Replay** | Kubiq's own record, compacted | Every harness | The conversation record, which is not built |

Level 1 ships first. The source asks the agent for a handoff: the goal, the decisions, the state and
the next step. The user can edit the text before the transfer. If the agent cannot answer, the host
builds the text from `digest.rs`, which keeps a bounded summary of each conversation.

Level 2 has a known risk. Claude Code stores a transcript under a folder name that comes from the
working directory, and the transcript contains absolute paths. The new folder name must match the
destination path. Whether the harness then resumes correctly needs a spike. If it does not, the
preflight offers level 1.

The dialog names the level. It never promises an identical continuation.

## 10. Browser

There are two surfaces, and they are not in competition.

### The console

Small TypeScript pages that the gateway serves. They load fast and work on a phone.

- **Users:** invite, assign a role, disable, end a session.
- **Seats:** create, start, stop, delete, add members, set limits. Show state, disk use, running agents
  and the last activity.
- **Devices:** the logins of the user, with a revoke action.
- **Audit:** login, attach, role change, seat change and teleport. It records who and when. It does not
  record keystrokes or prompts.
- **Terminal:** an xterm.js page that attaches to the seat as a client and opens a shell. It needs the
  resume of section 5. Without it, a reload kills the shell.

A solo server has one login page and the same terminal page, and no management.

### The workbench

The web interface proposal leaves open a choice between a TypeScript workbench and the WebAssembly
build. **This proposal recommends WebAssembly for the workbench**, and does not recommend a second
workbench in TypeScript:

- The interface compiles for a browser today. A test on 2026-12-28 showed files, a terminal and a chat
  against an unmodified host.
- A second workbench would have to follow every new mode, for as long as the product exists.

The costs are known. The module is 28 MB with gzip (125 MB without). The browser build has no syntax
colours, no help panel and no embedded browser panel. `just verify` does not check the target. That
makes the workbench optional and the console the first page. The observer pages of the other proposal
become the observer role in the same build.

- **The bundle has the version of the seat.** The gateway serves `/app/<version>/`, so the page and the
  host never disagree.
- **The websocket is `/ws`** with one MessagePack message in each frame, as the other proposal defines.
- **Cookies are `SameSite=Strict`**, and `/ws` checks `Origin`.
- **User content has its own origin.** Forwarded ports and published folders use a separate host name.
  Otherwise a page that an agent wrote could use the login of the person who opens it.

## 11. Main risks

| Risk | Answer |
|---|---|
| A server with a shell on the internet is a valuable target | TLS mandatory, no default password, containers by default, an external security review before the first team release |
| An agent continues alone and spends money | Limits for each seat: running agents and idle time. A prompt still waits for a person |
| Harness terms can restrict a personal subscription on a shared server | Each user signs in with an own account. **Check the terms of each vendor before a hosted offer** |
| Teleport sends a secret in an untracked file | The preflight lists untracked files, and marks names such as `.env*`, `*.pem` and `*.key` |
| Memory: each seat is a full host with an index | Idle stop. Measure one idle seat in phase 0, before any promise about density |
| The Linux host is used less than the macOS host | Phase 0 runs on Linux in CI, with the secret store |

## 12. Phases

Each phase is useful alone. The work can stop after any of them.

| Phase | Delivers | Main work | Edition |
|---|---|---|---|
| **0. Survive** | Close the laptop, and the agents continue | Parking and resume, pane ring, conversation history in memory, version check, Linux secret store | Base |
| **1. Solo server** | A personal server that is safe on a network | Passphrase, session tokens, TLS policy, menus for each host (`G188`), a container image | Base |
| **2. Teleport** | Move work in progress, with a summary | Project origin, capture and apply, transfer channel, preflight dialog | Base |
| **3. Browser** | A terminal page, then the WebAssembly workbench | `/ws`, bundle build in CI, observer role | Base |
| **4. Team server** | Users, tenants, seats, console | Gateway, OIDC, `user` and `container` runners, audit | Closed |
| **5. Nodes** | Seats on premises, one login | Outbound link, placement of a seat | Closed |
| **6. Later** | Native and replayed conversations, shared seats with a write lease, a Kubernetes runner | | Both |

Phases 2, 3 and 4 need phases 0 and 1. They do not need each other, so their order can change.

**Three spikes come first**, because their results can change the plan:

1. Park and adopt one Claude Code chat and one full-screen terminal over a cut connection.
2. Copy a Claude Code transcript to another machine with a different path, and resume it.
3. Start a seat in a container with no extra privilege. Check that isol8 (Landlock on Linux) still
   confines an agent there.

## 13. Decisions to make

| # | Decision | Recommendation |
|---|---|---|
| 1 | Does Kubiq serve a team? `product/overview.md` says no | Approve phases 0 to 3 now, because they serve one person. Decide phase 4 on its own, and change the overview then |
| 2 | One multi-user host, or one host for each seat | One host for each seat. Section 3 gives the reason |
| 3 | OIDC in the base or in the closed edition | Closed edition, as the editions proposal says. The base has the passphrase |
| 4 | TypeScript or WebAssembly workbench | WebAssembly, with a small TypeScript console |
| 5 | Is a hosted service by Kubiq a goal, or only self-hosting | Self-hosting only. A service adds billing, support and liability for the code of other people |
| 6 | The word for a seat in the interface | Not "workspace", which has a meaning already |

## 14. Not in this proposal

- Two people who edit the same file at the same time.
- Synchronisation of tasks, boards or settings between hosts.
- A move of a running process or a terminal.
- A store of harness credentials that several users share.
- Windows or macOS as the operating system of a team server.

## Related docs

- [`web-interface-proposal.md`](./web-interface-proposal.md) — `/ws`, the observer allowlist, the
  conversation history and the WebAssembly test. Sections 5 and 10 build on it
- [`tui/multi-attach-proposal.md`](./tui/multi-attach-proposal.md) — the write lease and the first frame
  of a client that joins
- [`conversation-record.md`](../partial/conversation-record.md) — the record that level 3 of teleport needs
- [`isolation-proposal.md`](../partial/isolation-proposal.md) — isol8, which confines an agent in a seat
- [`execution-model-proposal.md`](../partial/execution-model-proposal.md) — where a process runs, and the
  seam for containers inside one host
- [`editions-proposal.md`](../partial/editions-proposal.md) — which features belong to the closed edition
- [`drone.md`](../../features/drone.md) — the hold and replay that phase 0 copies
- [`architecture.md`](../../tech/architecture.md) — the two halves, and the remote listener
- [`overview.md`](../../product/overview.md) — the non-goal that decision 1 is about
