---
id: feat-workbench-spaces
title: Spaces — small applications inside Kubiq
kind: feature
status: current
summary: Spaces, the small TypeScript applications that run inside Kubiq — the Spaces mode that runs them, the project in which each one is written, the registry of signed versions, the consent card and the scopes that the settings turn off, the manifest editor, the tests of a space, and the `kubiq-spaces` tools of an agent.
read_when: you are changing how a space runs, what it may do, the Spaces mode, how a space is edited or published, the settings of spaces, the manifest editor, the space API, a space test or the `kubiq-spaces` tools
updated: 2026-12-26
verified: 2026-12-26
code_anchors: [crates/kubiq-spaces/src/lib.rs, crates/kubiq-spaces/src/host.rs, crates/kubiq-spaces/src/scopes.rs, crates/kubiq-spaces/src/testing.rs, crates/kubiq-spaces/src/work.rs, crates/kubiq-spaces/src/workshop.rs, crates/kubiq-spaces/src/manifest_edit.rs, crates/kubiq-spaces/src/assets.rs, crates/kubiq-proto/src/spaces.rs, crates/kubiq-host/src/spaces/mod.rs, crates/kubiq-host/src/spaces/bench.rs, crates/kubiq-host/src/mcp/spaces.rs, crates/kubiq/src/app/spaces.rs, crates/kubiq/src/ui/spaces/hub.rs, crates/kubiq/src/ui/spaces/code.rs, crates/kubiq/src/ui/spaces/settings.rs, crates/kubiq/src/ui/spaces/manifest.rs]
depends_on: [tech-transport, tech-architecture, feat-workbench]
review_cycle: monthly
---

# Spaces — small applications inside Kubiq

## Purpose

A **space** is a small application in TypeScript that runs inside a Kubiq window: a board, a form, a
dashboard, a canvas. It is a folder with a `space.toml`, or one package file (`.kubiqspace`). A person
runs a space in the **Spaces** mode. A person and an agent write one in the project of its own folder, and
test it while it runs. No mode is only for writing spaces (`D314`).

## Behaviour

### Where spaces come from

The list has five kinds: the spaces of the project in front, the library of the user, added folders,
packages and the examples of the build. The interface makes no new space in the library. One that is there
opens as a project. The library and the settings show the examples only while
*Enable dev settings* is on (`Tier::Dev`). An open example keeps running when it goes off. A project keeps its spaces in `spaces/<name>`, so they are in
version control with it. A project whose own folder has a `space.toml` is a space too.

A space has two places. The **folder** is where it is written, and it runs from there. A space from a folder
has the badge `dev`. The **registry** is the local list of packages, with each published version of a space.
Both can be open at the same time. They have separate data and separate answers.

### Running one

- A space opens in the project in front and stays in that project. `$project` in its manifest is that
  folder.
- Before the script runs, the **consent card** shows each power that the manifest asks for. A row with no
  answer is a no. Kubiq asks again when the ask, the code source or the project changes.
- A folder reloads on each save. The old runtime runs until the new one has loaded, and the state stays.
- A space that stops keeps its last picture and shows the reason.
- Spaces run on the machine of the window. They do not run on a drone.

### Switches and scopes

The settings have a **Spaces** section for the application and one for each project. Each shows every space
with its manifest, what it asks for and its signature, before it runs.

- A switch turns off all spaces, or one space by its id.
- A **scope** is one part of the space API, for example `proc` (run programs) or `tasks-write` (change
  tasks). The list is `scopes::ALL`. A scope can be off for all spaces or for one space.
- **Two rules must both say yes:** the general switch and the one of the space. In each of them the value of
  the project wins over the value of the application. With no value the answer is on.
- A scope that is off takes its rows off the consent card, and each call under it fails with the code
  `denied`. The answers that the user gave stay for later.
- **A change applies at once.** A running space whose rules changed loses its runtime and its programs, and
  starts again under the new rules. A space that is off stops.
- A space can ask with `scopes.has("proc")` and adapt.

A scope never gives a power. It only takes one away, so the consent card stays necessary.

### Making one

The source of a space opens in the Spaces mode: the files, the editor and the running space beside them,
with problems and tests. Each space also has developer tools: Console, Inspector, Messages and Stats. The
space under test is the one that the user uses, so each save shows at once.

- **New space** makes a folder of its own, at a place that the user chooses, or a folder in `spaces/` of the
  project. A space in its own folder opens as a project. The dialog proposes the folder beside the project.
- **Edit as a project** opens the folder of a space as a project. Kubiq adds it to the catalogue the first
  time. A space that is in the project in front opens there, and its button is *Edit code*. An example and a
  package open read-only in the project in front.
- **The manifest** opens as a form or as text. Both are the same buffer. The form keeps comments and the
  order of the file. Problems show at their field and at their line, by the check that the engine uses.
- **Tests** are `tests/*.json` in the space. Each one runs without a window, in a data folder of its own.
  So a test never meets the state of the running space. A space with no test gets one check: that it starts.
- **Publish** puts a version into the registry. Kubiq refuses a version that the registry has signed, a space
  with an error and a space with a failed test. Then it writes the version into the manifest and signs the
  package. The package has the files that the tests saw: a file that changed since then stops the publish.
  When a publish fails, the registry has nothing new and the manifest gets its old version back.
- **A card does not publish past an open editor** that has changes. It says to save them first.
- **A publish does not stop.** Its dialog stays until the answer comes.
- **The dialog proposes the next version** from the files of the registry. A package that is off the list
  counts, and one with no signature does not. After a prerelease it proposes the release. A publish replaces
  a package with no signature. It never replaces one that does not open, because that can be a published one.
- **All signed versions of a space share data and answers**, because the key and the id are the same. Kubiq
  asks before it runs an older version than the last one. A new space and a copy get an id with a random end,
  so two spaces with one name do not share.
- **Another folder with the same id needs the consent of the user.** An agent can write any id into a manifest.
  So the registry notes the folder that published each id, and the dialog says when this folder is another one.
- **A space can run under two projects at once.** All that run from one source write one state. A save of one
  keeps the keys that another wrote. Each reads the values of the others when it starts again. The limit of
  1 MiB is for all together. The console says which key was not saved.
- **Ask an agent** opens the new-agent dialog with the tools of `kubiq-spaces` and a first message that names
  the space. The user starts it. The sandbox of an agent gives it only the folder of its project. So Kubiq
  goes first to the project that has the space as its own folder or in its `spaces/`. The tools refuse a
  space that is elsewhere in a project, so each other space opens as its own project.

### The agent

The MCP server `kubiq-spaces` gives an agent the guide, the types and the examples (`space_docs`), and the
loop: `space_new`, `space_validate`, `space_check`, `space_test`, `space_run`, `space_state`, `space_act`,
`space_pin_libs`, `space_pack`, `space_list`. The agent and the user look at the same running space.

- **An agent never signs and never publishes.** `space_pack` writes a package with no signature.
- **`space_new` makes a space in `spaces/` of the project of the agent.** Its sandbox lets it write there.
- **An agent never answers the consent card.** `space_run` answers that the space waits for the user.
- **A step is only what the user does inside the space.** `testing::act` holds the list of steps, for a test
  and for `space_act`. The answer to a card, the files of spaces and the rules of the settings are not on it.
- **A test is no way around the card.** A test in Kubiq gets a power only when its file allows it and the
  user has allowed the same ask for that space before. Projects, tasks and agents are made up by the test.
- An agent tests, runs, reads and drives only spaces of its project and of the library, and only one that
  runs under its project. What it types shows in the window.
- A link in `spaces/` or in the library that leads out of it makes no space there. A space from elsewhere
  can have powers that the user gave to it.
- A built-in example is read-only, because its folder goes with the build. The user clones it.
- An agent never answers a dialog of a running space. A test answers its own.

## Contract

- **Messages.** `Spaces` and `SpacesEvent` (`kubiq-proto/src/spaces.rs`). They carry the message set of the
  engine whole. An instance number belongs to one window. The rows are in
  [the transport contract](../tech/transport-contract.md).
- **Settings.** `HostSettings::spaces`: the rules of the application and of each project, by the id of the
  owner project.
- **Files.** `spaces/` under the config root: `library/`, `examples/<hash>/`, `data/<id>/<source>/` and
  `author.key`. The registry is `library/packages/<id>-<version>.kubiqspace`. The first publish makes the key.
  `library/publishers.json` has the folder that published each id last.
  On macOS and Linux only the user can read the file.
- **The space API** has a version of its own. Its rules, the package
  format, the pages and the safe mode have notes in the folder `docs` of `crates/kubiq-spaces`.

## Implementation

- **Engine.** `crates/kubiq-spaces`. Its default half is pure: the messages, the manifest, the scopes and the
  manifest editing. The feature `engine` adds the runtime and is for the host only (`D312`).
- **Worker.** Each runtime is a process that locks itself before it reads a script. The process is the same
  executable, so `kubiq_app::run` calls `main_if_worker()` first.
- **Host.** `kubiq-host/src/spaces/mod.rs`: `Spaces` holds one engine for each window, from its first request
  until `client_gone()`. `Shared` is the engine's `House`: it answers rules and project folders. It asks the
  run loop through `SpacesAsk`. `bench.rs` gives projects, tasks and agents.
- **A copy of what runs.** The thread that forwards events also keeps a `Mirror` of each space. The tools read
  and drive the space through it.
- **Editing.** `AppState::edit_space()` sends `AddProject` to the local host and opens the project that comes
  back. `workshop.rs` does the publish.
- **Interface.** `AppState::spaces_hub()` makes the `Hub` of the window. It takes events in batches, so a fast
  script costs one draw a frame. `ui/spaces/` draws the surfaces.

## Failure

| What fails | What happens |
|---|---|
| A script does not stop | The host ends its worker. The space shows the reason and a Reload button |
| A worker dies | The same. Its programs end. The other spaces go on |
| A manifest does not read | The list shows the space with the reason. The editor shows the problem at its line |
| A publish is refused | The dialog says why. The registry and the manifest do not change |
| No browser on the machine | A page of an HTML surface is a picture that says so |
| The window closes | Each of its spaces ends, with each program that it started |

## Related docs

- [Transport contract](../tech/transport-contract.md) — the message rows
- [Decisions](../tech/decisions.md) — `D312`, `D313` and `D314`
- [Workbench](./workbench.md) — the modes and the panels

## Next steps

- Lock the worker on macOS and Windows as on Linux.
- Run live pages on macOS and Windows.
- Let a user install a package from a web address.
