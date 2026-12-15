---
id: inbox-execution-model
title: Proposal — pluggable execution models for every channel that runs a process
kind: proposal
status: proposal
summary: Only agent runs go through isol8 today, and every other process Kubiq starts for the user or an agent runs as the user; this proposes an execution model (a command wrapper plus a path mapping behind a host trait), a closed list of execution channels (agents, shells, tools, runbook, notebook, tests, drone), an open registry so an edition or a spike can plug a model in (sudo or administrator, a container, WSL, an environment wrapper), defaults that reproduce today's behaviour exactly, a fail-closed rule, an origin rule for runs an agent starts, the wire and settings surface, a phased build order, the decisions it would add and the open questions.
read_when: you are deciding how a shell, a tool, a runbook cell, a notebook kernel or a test run is confined, elevated or wrapped, or you are adding a way to run processes (a container, sudo, WSL, nix or direnv)
updated: 2026-12-15
depends_on: [inbox-isolation, inbox-policy-registry, inbox-test-runner, tech-agent-manager, tech-architecture, tech-transport, feat-panes, feat-workbench]
---

# Proposal — pluggable execution models

**Kubiq would name how a process runs, per channel, and let more ways plug in.** An execution model
wraps a launch: it can confine it, elevate it, put it in a container or set up its environment. An
execution channel is a feature that starts processes from commands that a user, an agent or a
project file wrote. The base ships two models, `user` and `isol8`, and the defaults reproduce
today's behaviour exactly. Everything else is a plugin.

## 1. What exists, what is missing

**Only agent runs are confined.** `compose_run()` in `crates/kubiq-host/src/agent.rs` calls
agent-manager's `isolate::plan()`, and `Composed::exec()` calls `isolate::confined_launch()`, which
renders the `CONFINE_ARG` re-invocation (`D237`). One host setting, `HostSettings.isolate_agents`
(`crates/kubiq-proto/src/settings.rs`, on by default), turns this on for harness panes, the
structured conversation bridge and the home sign-in pane. The policy layers resolve as a union:
the host defaults, then the agent definition's `policies`, then the launch pick (`D236`).

**Every other process runs as the user.**

| Channel | Spawn site | Today |
|---|---|---|
| Agents | `crates/kubiq-host/src/agent.rs`, `compose_run()`, then `pty::spawn()` | isol8 when `isolate_agents` is on, else the user |
| Shells | `crates/kubiq-host/src/coordinator.rs`, the plain arm, `pty::Program::plain()` | The user |
| Tools (`RunTool`, `ToolDef`) | `crates/kubiq-host/src/coordinator.rs`, `pty::spawn()` | The user |
| Runbook cells | `crates/kubiq-runbook/src/service.rs`, through `kubiq_cells::process::spawn()` | The user |
| Notebook kernels | `crates/kubiq-host/src/notebook/kernel.rs` | The user |
| Drone tools | `crates/kubiq-drone/src/tools.rs` | The user on the drone. `crates/kubiq-proto/src/remote_tools.rs` says confinement is the drone's to enforce, and the drone does not enforce it |
| Tests | The [test-runner proposal](./test-runner-proposal.md) | Not built |

**Nothing elevates.** No code path runs `sudo`, `pkexec` or a UAC `runas`.

**The isolation proposal's summary says Kubiq "confines every terminal pane".** That is true for
agent panes only. A shell pane and a tool pane are not confined.

| Want | Today |
|---|---|
| Run a shell or a tool confined | Nothing |
| Run a runbook cell or a test in the project's dev container | Nothing |
| Open an administrator shell | Nothing. The user types `sudo` in a pane |
| A test run that an agent starts is no wider than the agent | The host worker would run it as the user |
| An edition adds a way to run (WSL, a remote container) | No seam |

## 2. The model

| Noun | Meaning |
|---|---|
| Execution channel | A feature that starts processes from commands that a user, an agent or a project file wrote. A closed list in the base, with an open seam for an edition's channels |
| Execution model kind | Code: how to wrap a launch. `user`, `isol8`, `sudo`, `container`, `wsl`, `env` |
| Execution model | A named instance of a kind, with its parameters: "isol8, default policies", "container `api-dev`", "nix develop". A kind with no parameters has one implicit instance |
| Launch spec | What a channel wants to run: program, arguments, environment, working folder, and pty or pipes |
| Plan | What the model returns: the wrapped launch spec plus a path mapping. Or a refusal with a reason |

**Kubiq's own processes are not a channel.** git, `pg_dump` and `pg_restore`, the environment
resolver's probes, the updater, open-in-OS, the credential CLIs and the search fallback run fixed
command lines that Kubiq's code wrote. They stay as they are. Confining them only breaks them.

## 3. The seam

### A wrapper plus a path mapping

Almost every candidate is a command wrapper:

| Kind | The wrapped command | Paths |
|---|---|---|
| `user` | The command, unchanged | Identity |
| `isol8` | `kubiq --am-confine <payload>`, the existing re-invocation | Identity |
| `sudo` | `sudo -- <command>` on Linux and macOS. A UAC broker or Windows `sudo` on Windows (verify) | Identity |
| `container` | `docker exec -it <container> <command>`, or podman | Mapped through the container's mounts |
| `wsl` | `wsl.exe -d <distro> --cd <dir> -- <command>` | Mapped, `C:\` to `/mnt/c` |
| `env` | `nix develop -c <command>`, `direnv exec <dir> <command>`, `mise exec -- <command>` | Identity |

So the host trait stays small:

| Method | What it does |
|---|---|
| `capabilities()` | Pty, pipes, mapped paths, needs interactive authentication, platforms |
| `available()` | Whether the kind can run on this host, with a reason when it cannot (no Docker, no Landlock, not Windows) |
| `plan(spec, channel)` | The wrapped launch spec and the path mapping, or a refusal |

The path mapping answers two questions: a host path as the process sees it, and a path the process
prints as the host sees it. A test report file, a notebook connection file, a runbook's evidence
folder and a file link in a terminal all cross it.

A channel offers only the models whose capabilities fit it. A model that needs interactive
authentication fits a pty channel only, because a person has to type the password.

### Where the pieces live

| Piece | Where | Precedent |
|---|---|---|
| The trait, the `user` and `isol8` kinds, the resolution | A new `crates/kubiq-host/src/exec/` module | `crates/kubiq-host/src/runners/mod.rs`, `RunnerSource` and `Registry` |
| The open registry of kinds | `execution_models` on `kubiq_app::Contributions` (`crates/kubiq-app/src/lib.rs`) | `runner_sources`, `runbook_providers` |
| Labels, icons and the instance editor of a kind | A UI registry on `Contributions`, beside the host one | `runner_kinds` (`crates/kubiq/src/ext/runner.rs`) |
| Named instances | A per-machine store under the config root | `policies.toml` beside the isol8 layers (`D236`) |
| The isol8 parameters | The policy layers and extra grants, from the policy store | `PolicyStore` in agent-manager |

**The host owns the registry and lists it over the wire.** A remote Windows host can offer `wsl`,
and the local Mac cannot. The UI never resolves a model and never assumes the process is local.

### Built-in grants per channel

A confined run needs some grants that only its channel knows. A notebook kernel needs loopback for
its ZMQ ports and the Jupyter runtime folder. A runbook cell needs its evidence folder. A test run
needs its report file. Each channel adds these to the plan, as `LINUX_DEVICE_RW` and
`Agents::rw_folder_ready()` do for agents (`D237`).

### Agents

agent-manager keeps composing the harness launch, and isol8 stays its model, through
`compose_run()` as today. The agents channel shows the `isolate_agents` setting as its model:
`isol8` when on, `user` when off. Whether another kind can wrap an agent is open question 2: a
container or WSL agent needs the harness's config inside the mapped paths, and agent-manager owns
those paths.

## 4. Resolution and the defaults

The order is the one agents use for their policy layers:

1. The channel default on the host
2. A project override
3. The item: an agent definition, a `ToolDef`, a runbook, a notebook, a test recipe
4. The pick at launch

When nobody picks, the defaults reproduce today:

| Channel | Default |
|---|---|
| Agents | `isol8` when `isolate_agents` is on, else `user` |
| Shells, tools, runbook, notebook, tests, drone | `user` |

### Fail closed

A model that cannot be applied refuses the run. The reason reaches the UI and the agent. A run
never falls back to `user` because Docker is down, a policy is missing or the platform has no
Landlock.

### The origin rule

A process that an agent starts through an MCP tool runs under **the starting agent's model**,
whatever the channel default says. The test-runner proposal takes this rule for `tests_run`, and it
applies the same way to a runbook run or a notebook execute that an agent starts. The reason: a
confined agent that asks the host to run its tests would otherwise run them as the user, wider
than itself. The rule inherits the agent's model exactly. It does not intersect two policies,
because isol8 layers can widen as well as narrow.

### Elevation

The `sudo` kind needs interactive authentication, so it fits only pty channels (shells, tools). The
password goes to the operating system's own prompt in the terminal, and Kubiq never sees it. This
keeps the rule that Kubiq holds credential references, never credential material. An agent never
runs elevated, and an agent-started run never resolves to an elevated model. An elevated pane
carries a badge on its tab, a theme token in both palettes.

On Windows an elevated child cannot inherit the ConPTY or the pipes of a process that is not
elevated. It needs a broker that connects back, or Windows `sudo` in its inline mode, which is off
by default (verify).

## 5. Wire and UI

| Direction | Messages |
|---|---|
| UI to host | List the kinds and the instances. Save an instance |
| Host to UI | The kinds with their capabilities and availability. The instances |
| On every channel's start message | `exec: Option<model name>`. Empty means the resolution in §4 |

`StartConversation.policies` stays and keeps feeding the `isol8` kind for agents. A new row goes in
the [transport contract](../tech/transport-contract.md). A refusal travels back on the channel's
own failure path, with the model's reason.

| Surface | What it shows |
|---|---|
| Settings, an Execution section (`SettingsSectionSpec`, `crates/kubiq/src/ext/settings.rs`) | The instances (a list page with a drill-in editor, `D238`) and a table of channels with one model picker each |
| Each launch surface: new shell, run tool, runbook toolbar, notebook kernel picker, agent launch form | The effective model as a chip, with an override |
| A pane tab | A badge when the model is not `user`, loud for an elevated one |

## 6. Phasing

| Phase | Scope | Rough cost |
|---|---|---|
| 0 | The trait, the registry, the `user` and `isol8` kinds, the channel settings, the wire. Agents mirror `isolate_agents`. Every other channel defaults to `user`. No behaviour change | 1.5 to 2 weeks |
| 1 | `isol8` offered on shells and tools (pty, the re-invocation exists), and the `env` kind (identity paths) as the first plugin that proves the seam | 1 to 2 weeks |
| 2 | Pipe channels: runbook cells, notebook kernels, tests. The origin rule. The built-in grants per channel | 2 weeks |
| 3 | The `container` kind with path mapping | 2 to 3 weeks |
| 4 | The `sudo` kind, pty only, one platform at a time | 2 weeks |

## 7. Decisions this would add

- An execution model is a command wrapper plus a path mapping behind a host trait, and its kinds
  are an open registry on `Contributions`. **Cost:** a kind that drives a daemon API (a Docker SDK)
  still has to render an argv.
- The defaults reproduce today: agents follow `isolate_agents`, every other channel runs as the
  user. **Cost:** shells, tools, cells and tests stay unconfined until a user picks a model.
- Kubiq's own fixed-argv processes are not channels. **Cost:** a vulnerable helper Kubiq runs (a
  `pg_dump`) is never confined.
- Kinds are code, instances are data in a per-machine store. **Cost:** a team cannot share a
  container instance through the repository (open question 4).
- A model that cannot be applied refuses the run, and never falls back to `user`. **Cost:** a
  stopped container blocks a run that the user could have run locally.
- A run that an agent starts through an MCP tool uses that agent's model. **Cost:** a confined
  agent's test run can fail where the human's passes, for lack of a grant.
- A model that needs interactive authentication fits pty channels only, and agents never run
  elevated. **Cost:** no elevated runbook step and no elevated notebook kernel.
- Each channel adds the grants a confined run of it needs. **Cost:** every channel carries a small
  platform-specific grant list to maintain.

## 8. Open questions

1. Stacking. `isol8` around `env`, or `sudo` inside a container, are real combinations, and
   wrappers compose. One model per run first, a chain later, or a chain from the start?
2. Whether a plugged kind can wrap an agent. A container or WSL agent needs the harness config and
   its home inside the mapped paths, and agent-manager owns those paths.
3. `store.resolving` in agent-manager drops a policy name that no longer resolves and logs a
   warning. If the dropped layer narrowed the run, the run is wider than asked. Fail closed for
   agents too? That changes today's behaviour.
4. Where instances live: per machine only, or also in the project data directory (`.kubiq/`), shared
   through the repository and fingerprinted per machine as agent definitions are (`D230`).
5. Pipe channels under `isol8`. The re-invocation exists for a pty. Whether it serves a pipe spawn
   through `kubiq_cells::process::spawn()` unchanged (verify). And the confined-shell hang in
   [isol8 upstream](./isol8-upstream.md) can hit a confined shell pane.
6. The drone. It runs tools on another machine with no registry. Does it carry its own models, or
   does the drone channel offer `user` only?
7. Whether environment kinds (`env`) and security kinds (`isol8`, `sudo`) share one picker, or an
   environment is a second axis.

## Related docs

- [Isolation proposal](./isolation-proposal.md) — whose home a confined agent run gets
- [Policy registry proposal](./policy-registry-proposal.md) — the isol8 layers the `isol8` kind is parameterised with
- [Test-runner proposal](./test-runner-proposal.md) — the tests channel and the first use of the origin rule
- [isol8 upstream](./isol8-upstream.md) — the platform gaps a confined channel can hit
- [Agent manager](../tech/agent-manager.md) — `isolate`, the policy store and the harness launch
- [Architecture](../tech/architecture.md) — the rules the wire family follows
- [Decisions](../tech/decisions.md) — `D230`, `D236`, `D237`, `D238`
