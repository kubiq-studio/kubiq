---
id: inbox-execution-model
title: Proposal — pluggable execution models for every channel that runs a process
kind: proposal
status: proposal
summary: Only agent runs go through isol8 today, and every other process Kubiq starts for the user or an agent runs as the user; this proposes an execution model (a command wrapper plus a path mapping behind a host trait), a closed list of execution channels (agents, shells, tools, runbook, notebook, tests, drone), an open registry so an edition or a spike can plug a model in (sudo or administrator, a container, WSL, an environment wrapper, and SSH through Kubiq's own SSH profiles and drone, relayed by the window), an environment configuration on every instance (the source, App or the login shell's, shown where a desktop launch differs from a terminal as on macOS; variables to add; redaction patterns for isolated runs), default instances that reproduce today and named instances the user creates, an other-user kind reserved and disabled, defaults that reproduce today's behaviour exactly, a fail-closed rule, an origin rule for runs an agent starts, the wire and settings surface, a phased build order, the decisions it would add and the open questions.
read_when: you are deciding how a shell, a tool, a runbook cell, a notebook kernel or a test run is confined, elevated or wrapped, or you are adding a way to run processes (a container, sudo, WSL, nix or direnv)
updated: 2026-12-15
depends_on: [inbox-isolation, inbox-policy-registry, inbox-test-runner, tech-agent-manager, tech-architecture, tech-transport, feat-panes, feat-workbench, feat-drone]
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
| Run a local project's tool, runbook cell or tests on another machine | A drone serves panes and remote tools for the window. A runbook shells out to the system `ssh` |
| A tool started from a desktop launch sees the variables a terminal sees | Only `PATH` is repaired from the login shell |
| Run a process as another account | Nothing |

## 2. The model

| Noun | Meaning |
|---|---|
| Execution channel | A feature that starts processes from commands that a user, an agent or a project file wrote. A closed list in the base, with an open seam for an edition's channels |
| Execution model kind | Code: how to wrap a launch. `user`, `isol8`, `sudo`, `container`, `wsl`, `env` |
| Execution model | An instance of a kind: the kind's parameters plus its environment configuration. "isolated, default policies", "container `api-dev`", "nix develop" |
| Default instance | The instance Kubiq ships for a kind: "user", "isolated". Editable, never deleted. The defaults reproduce today's behaviour |
| Named instance | An instance the user creates, from any enabled kind |
| Environment configuration | Part of every instance: the environment source, the variables to add, and for `isol8` the redaction patterns. Section 3 |
| Environment source | **App** is Kubiq's own environment. **Login shell** is the environment a new terminal window gets |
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
| `other-user` | `sudo -u <user> -i -- <command>` on Linux and macOS, `CreateProcessWithLogonW` on Windows (verify). **Reserved and disabled** | Identity, but the other user may not reach the project folder |

One kind is not a wrapper:

| Kind | How it runs | Paths |
|---|---|---|
| `ssh` | Handed to a drone that Kubiq reaches through a saved SSH profile. The drone spawns the process on its machine. No `ssh` command is built. Section "Run over SSH" | Mapped to a remote folder, not shared. Files cross through the drone's file family |

So the host trait stays small:

| Method | What it does |
|---|---|
| `capabilities()` | Pty, pipes, mapped paths, shared or unshared files, needs interactive authentication, platforms |
| `available()` | Whether the kind can run on this host, with a reason when it cannot (no Docker, no Landlock, not Windows) |
| `plan(spec, channel)` | One of three answers: **local**, the wrapped launch spec and the path mapping, for the host to spawn. **Delegated**, the mapped launch spec and the target (a drone, by SSH profile), for the window to relay. Or a refusal |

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
| Default and named instances, with their environment configuration | A per-machine store under the config root | `policies.toml` beside the isol8 layers (`D236`) |
| The isol8 parameters | The policy layers and extra grants, from the policy store | `PolicyStore` in agent-manager |

**The host owns the registry and lists it over the wire.** A remote Windows host can offer `wsl`,
and the local Mac cannot. The UI never resolves a model and never assumes the process is local.

### Built-in grants per channel

A confined run needs some grants that only its channel knows. A notebook kernel needs loopback for
its ZMQ ports and the Jupyter runtime folder. A runbook cell needs its evidence folder. A test run
needs its report file. Each channel adds these to the plan, as `LINUX_DEVICE_RW` and
`Agents::rw_folder_ready()` do for agents (`D237`).

### The environment source

**A desktop launch does not get the terminal's environment.** On macOS an application started from
the Dock or the Finder inherits launchd's environment, and no login shell ever runs. A Linux desktop
entry has the same gap. The variables that the user's `.zprofile`, `.zshrc` or `.bash_profile`
export are missing: `JAVA_HOME`, `NVM_DIR`, `GOPATH`, a relocated `CARGO_HOME`, `PYENV_ROOT`, and
any project variable.

Kubiq closes part of this gap. At startup `repair_path()` in `crates/kubiq-host/src/shells.rs`
merges the login shell's `PATH` into its own (`ask_user_path()`, a `-l -i` probe with a 2 second
budget). Only `PATH` crosses. A shell pane is a login shell (`D49`), so it sources the profile
itself. A tool, a runbook cell, a notebook kernel, a test run and an agent start from Kubiq's own
environment with the repaired `PATH` and nothing else. `<config root>/environment.toml`
(`crates/kubiq-host/src/environment.rs`) lets the user add the missing variables by hand, for
confined agents.

So each execution model carries one more property:

| Value | The process starts from |
|---|---|
| App | Kubiq's own environment, with the repaired `PATH`. Today's behaviour, and the default |
| Login shell | The environment a login, interactive shell of the user has, as a new terminal window gets it |

How it works:

- **The capture.** The startup probe captures the whole environment (`env -0` between the existing
  markers), not only `PATH`. One subprocess, the same budget, cached per process. A "refresh" action
  in Settings runs the probe again.
- **What is dropped.** Variables that belong to the probe's shell and not to the user: `SHLVL`,
  `PWD`, `OLDPWD`, `_`, the prompt variables, `TERM_SESSION_ID`, and anything else on a fixed deny
  list.
- **Where it is shown.** Only where it changes something. The host reports whether the captured
  environment differs from its own: it differs on macOS and on Linux when Kubiq starts from the
  desktop, and it does not differ when Kubiq starts from a terminal. Windows takes its environment
  from the registry for a desktop launch and a console alike, so the property is never shown there.
  Where the property is hidden, the value is App.
- **Which kinds take it.** `user` and `isol8` take it. A confined run's grants for a relocated
  toolchain can then come from the captured variables, not only from `environment.toml`. `sudo` and
  `other-user` reset the environment by default, so they take App only. `container` and `wsl` start
  from the container's or the distribution's environment, and the property does not apply. `env`
  composes: `direnv` and `nix` load on top of either source.
- **Which channels take it.** Every channel except shells. A shell pane is already a login shell.

### The environment configuration of an instance

**The environment is configuration of the execution model instance.** Every instance carries three
settings, beside the parameters of its kind:

| Setting | Kinds | What it does |
|---|---|---|
| Environment source | `user`, `isol8`, where the host shows it | App or Login shell, as above |
| Variables | Every kind | Variables the user adds or overrides for every process of this instance: `JAVA_HOME`, `RUST_LOG`, a project token |
| Redaction patterns | `isol8` only | Name patterns that the inherited environment is stripped of before the run starts |

**Redaction keeps secrets out of a confined run.** A profile often exports tokens, and a confined
agent that reads them can use them outside its sandbox. The patterns match variable names
(`*_TOKEN`, `*_SECRET`, `*_PASSWORD`, `*_API_KEY`, `*_ACCESS_KEY`, `AWS_SESSION_TOKEN`,
`GITHUB_TOKEN`, `GH_TOKEN`, `NPM_TOKEN`, `ANTHROPIC_API_KEY` in the shipped list). They apply to the
inherited layers, Kubiq's own environment and the captured one, because a Kubiq started from a
terminal inherits the same tokens. A harness loses nothing: its own credential comes from its
account through agent-manager, not from the environment. A `user` instance has no redaction and
passes the inherited environment through, as a terminal does.

**What the user writes wins over what is inherited.** The instance's variables and the
`environment.toml` override win over the redaction, so a confined run that needs one token gets
it by name. The merge order, each layer overriding the one before it:

1. Kubiq's own environment
2. The captured login-shell environment, when the source is Login shell, less the probe's shell variables
3. The redaction, for an `isol8` instance
4. `<config root>/environment.toml`, `[env]`: the machine-wide override (`crates/kubiq-host/src/environment.rs`)
5. The instance's variables
6. The variables the kind sets (the confine payload)
7. The variables the channel sets (a pane's `TERM`, a kernel's connection file)

**Default instances and named instances.** Kubiq ships one default instance per enabled kind:
"user" and "isolated" in the base. A default instance can be edited and cannot be deleted. The
"isolated" default carries the shipped redaction list and the default isol8 policies, and the
"user" default has the source App, no variables and no redaction. The defaults reproduce today's
behaviour. The user creates named instances for the rest: "user, login shell", "isolated, Java 21"
with `JAVA_HOME` set, "isolated, strict" with more patterns and a narrower policy. A channel, a
project or an item picks an instance by name.

### Run as another user

The `other-user` kind runs a process as a different account on the same machine: a service account, a
database user, a restricted user for a demo. It needs that account's password or a sudoers rule,
so it needs interactive authentication, like `sudo`, and fits pty channels only.

**It is reserved and disabled.** The registry lists the kind so that the trait's shape, the
instance editor and the wire account for it. `available()` answers "disabled" in every build, the
Settings page shows it greyed out with that reason, and no channel offers it. Enabling it is a later
decision, with its own answers to three questions: who owns the files it writes in the project,
how it reaches the project folder, and how Windows starts it on a pty.

### Run over SSH

**The `ssh` kind runs a local project's process on another machine, through Kubiq's own SSH
feature.** A saved SSH profile (`SshProfile` in `crates/kubiq-proto/src/settings.rs`, its secrets
in the secret store by `SshProfileId`) reaches the machine. The drone (`crates/kubiq-drone`, the
[drones feature](../features/drone.md)) serves it: a pseudo-terminal, files, search and remote
tools over one SSH exec channel, a hash-pinned binary that the interface uploads when the remote
`PATH` has none. Kubiq builds no `ssh <host> <command>` line, and the instance needs no system
`ssh` configuration beyond what the profile already carries.

**The window relays, as for remote tools.** A drone is attached to the window, not to the host
(`D116`), and the host holds no link to it. So the host does not spawn an `ssh` run. Its plan is a
delegation, and the window carries it to the drone that the profile names, dialling and deploying
the drone through `dial_ssh()` (`crates/kubiq/src/app/ssh_connect.rs`) when no link is up. This is
the shape of `D226`, where an agent's remote tool call goes from the host to one window and the
window forwards it unchanged.

| Channel | Over `ssh` |
|---|---|
| Shells, tools | The pane opens on the drone, as a drone pane does today. The pane's output routes to the window like any pane |
| Runbook cells | The cell's command runs on the drone, and its output streams back through the window to the runbook worker. This replaces the runbook's own `ssh` spawn in `crates/kubiq-host/src/runbook.rs` |
| Tests | The run executes on the drone in the mapped folder. The report file is read back through the drone's file family, so no copy command is needed. The remote checkout is the user's to keep in step |
| Notebook kernels | Not offered. A kernel needs its ZMQ ports reachable, and a tunnel per kernel (`D227`) is a later question |
| Agents | Not offered. A project whose agents run on another machine has its origin on the drone (`DroneOrigin`), and the whole project is remote |

The instance's parameters:

| Parameter | Meaning |
|---|---|
| SSH profile | Which saved profile reaches the machine |
| Remote folder | Where the project's root maps to on that machine. Paths under the root map under it. A path outside the root does not map, and a channel that needs it refuses |
| Drone lifetime | One of the drone's lifetimes, so a long test run or an ops shell can outlive a dropped link |

The environment configuration on an `ssh` instance:

- **Source.** App means the drone's own environment. Login shell means the drone starts the process
  under the remote user's login shell.
- **Variables.** Sent with the launch spec and set by the drone on the child.
- **Redaction.** Not offered. Kubiq's local environment never crosses to the drone, so there is
  nothing inherited to redact.

**Fail closed.** No window open to relay, a profile that fails to dial, a drone that cannot be
deployed, or a folder outside the mapping: each refuses the run with its reason. The run never
falls back to the local machine.

**The origin rule keeps agents local.** An agent-started run uses the agent's model, and no agent
runs under `ssh`. An agent that needs another machine uses the remote tools (`D226`), which are a
channel of their own.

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

These are the default instances, "user" and "isolated", with the source App and no added
variables.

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
| Host to UI | The kinds with their capabilities and availability. The instances. Whether the environment source applies on this host |
| On every channel's start message | `exec: Option<model name>`. Empty means the resolution in §4 |

`StartConversation.policies` stays and keeps feeding the `isol8` kind for agents. A new row goes in
the [transport contract](../tech/transport-contract.md). A refusal travels back on the channel's
own failure path, with the model's reason.

| Surface | What it shows |
|---|---|
| Settings, an Execution section (`SettingsSectionSpec`, `crates/kubiq/src/ext/settings.rs`) | The instances (a list page with a drill-in editor, `D238`) and a table of channels with one model picker each. The editor holds the kind's parameters, the environment source, the variables, the redaction patterns for `isol8`, and the effective environment with the layer each variable came from (values of redacted and secret-looking variables masked) |
| Each launch surface: new shell, run tool, runbook toolbar, notebook kernel picker, agent launch form | The effective model as a chip, with an override |
| A pane tab | A badge when the model is not `user`, loud for an elevated one |

## 6. Phasing

| Phase | Scope | Rough cost |
|---|---|---|
| 0 | The trait, the registry, the `user` and `isol8` kinds, the channel settings, the wire. Agents mirror `isolate_agents`. Every other channel defaults to `user`. No behaviour change | 1.5 to 2 weeks |
| 1 | `isol8` offered on shells and tools (pty, the re-invocation exists), the `env` kind (identity paths) as the first plugin that proves the seam, and the environment source with the whole-environment capture | 1.5 to 2.5 weeks |
| 2 | Pipe channels: runbook cells, notebook kernels, tests. The origin rule. The built-in grants per channel | 2 weeks |
| 3 | The `container` kind with path mapping | 2 to 3 weeks |
| 3b | The `ssh` kind: the delegated plan, the window relay, shells and tools on the drone, tests through the drone's batch `run` and file family, then runbook cells once the drone streams a pipe run | 2 to 3 weeks |
| 4 | The `sudo` kind, pty only, one platform at a time | 2 weeks |

The `other-user` kind is registered and disabled from phase 0, and no phase enables it.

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
- An execution model carries an environment source, App or Login shell, and the property is shown
  only on a host where the login shell's environment differs from Kubiq's own. **Cost:** a second
  startup probe result to keep, and a user can see a process behave differently from the same
  command in a pane until they pick Login shell.
- The environment is configuration of the instance: the source, the variables to add for every
  kind, and redaction patterns for `isol8`. Kubiq ships default instances ("user", "isolated") that
  reproduce today, and the user creates named ones. **Cost:** one more editor, and two instances
  that differ only in one variable are two entries in every picker.
- An `isol8` instance redacts the inherited environment by name patterns, seeded from a shipped
  list, and a `user` instance redacts nothing. **Cost:** patterns match names, so a secret with an
  unusual name passes, and a confined tool that needs a redacted variable fails until the user
  adds it by name.
- `environment.toml` stays, as the machine-wide override below the instance's own variables, and
  both win over the redaction. **Cost:** three places a variable can come from, so the instance
  editor has to show the effective environment and where each variable came from.
- The `ssh` kind runs through Kubiq's own SSH feature, a saved SSH profile and a drone, relayed by
  the window as remote tools are (`D226`), never through an `ssh` command line. A plan can be
  local or delegated. **Cost:** an `ssh` run needs a window open to relay it, the trait has a second
  answer shape, and the remote checkout is the user's to keep in step.
- The `other-user` kind is reserved and disabled. **Cost:** a kind that ships and does nothing, so
  the Settings page has to explain it.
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
8. A streamed pipe run on the drone. `RemoteOp::Run` in `crates/kubiq-drone/src/tools.rs` answers
   once, with the output and the exit code. That serves an agent-first test run. A runbook cell
   streams its output, so the drone needs a streamed run op, or a pty-less pane.
9. Who relays an `ssh` run when several windows are open: the window that started it, any window
   holding the profile's link, or the host's choice as for a browser command (`D224`). And what an
   `ssh` run does when its relaying window closes: it ends, or it lives on the drone under a
   detached lifetime and reattaches.

## Related docs

- [Isolation proposal](./isolation-proposal.md) — whose home a confined agent run gets
- [Policy registry proposal](./policy-registry-proposal.md) — the isol8 layers the `isol8` kind is parameterised with
- [Test-runner proposal](./test-runner-proposal.md) — the tests channel and the first use of the origin rule
- [isol8 upstream](./isol8-upstream.md) — the platform gaps a confined channel can hit
- [Agent manager](../tech/agent-manager.md) — `isolate`, the policy store and the harness launch
- [Architecture](../tech/architecture.md) — the rules the wire family follows
- [Drones](../features/drone.md) — the SSH profiles, the drone and its lifetimes the `ssh` kind runs through
- [Decisions](../tech/decisions.md) — `D49`, `D116`, `D224`, `D226`, `D227`, `D230`, `D236`, `D237`, `D238`
