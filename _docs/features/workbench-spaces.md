---
id: feat-workbench-spaces
title: Spaces — small applications inside Kubiq
kind: feature
status: current
summary: Spaces, the small TypeScript applications that run inside Kubiq — the Spaces mode that runs them, the project in which each one is written, the registry of signed versions, the consent card and the scopes that the settings turn off, the manifest editor, the tests of a space, and the `kubiq-spaces` tools of an agent.
read_when: you are changing how a space runs, what it may do, the Spaces mode, how a space is edited or published, the settings of spaces, the manifest editor, the space API, a space test or the `kubiq-spaces` tools
updated: 2026-12-27
verified: 2026-12-27
code_anchors: [crates/kubiq-spaces/src/lib.rs, crates/kubiq-spaces/src/host.rs, crates/kubiq-spaces/src/scopes.rs, crates/kubiq-spaces/src/testing.rs, crates/kubiq-spaces/src/work.rs, crates/kubiq-spaces/src/workshop.rs, crates/kubiq-spaces/src/manifest_edit.rs, crates/kubiq-spaces/src/assets.rs, crates/kubiq-proto/src/spaces.rs, crates/kubiq-host/src/spaces/mod.rs, crates/kubiq-host/src/spaces/bench.rs, crates/kubiq-host/src/mcp/spaces.rs, crates/kubiq/src/app/spaces.rs, crates/kubiq/src/app/space_picture.rs, crates/kubiq/src/ui/spaces/places.rs, crates/kubiq/src/ui/spaces/hub.rs, crates/kubiq/src/ui/spaces/code.rs, crates/kubiq/src/ui/spaces/docks.rs, crates/kubiq/src/ui/spaces/settings.rs, crates/kubiq/src/ui/spaces/manifest.rs, crates/kubiq-spaces/src/picks.rs, crates/kubiq-spaces/src/connections.rs, crates/kubiq-spaces/src/secrets.rs, crates/kubiq-spaces/src/shell.rs, crates/kubiq-spaces/src/tools.rs, crates/kubiq-spaces/src/agent_runs.rs, crates/kubiq-spaces/src/grants.rs, crates/kubiq-host/src/spaces/connections.rs, crates/kubiq-host/src/spaces/secrets.rs, crates/kubiq-host/src/spaces/tools.rs, crates/kubiq-host/src/spaces/agent_runs.rs, crates/kubiq/src/ui/spaces/pick.rs]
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

The page of the mode has three groups. **Current projects** has the spaces of the projects that are open in
the window. It is not there when no open project has a space. **Registry** has the packages, and **Examples**
the examples of the build. A group with nothing in it is not drawn. *Open folder* and *Open package* run a
space that is in no group. The page and the settings show the examples only while
*Enable dev settings* is on (`Tier::Dev`). An open example keeps running when it goes off. A project keeps its spaces in `spaces/<name>`, so they are in
version control with it. A project whose own folder has a `space.toml` is a space too.

A space has two places. The **folder** is where it is written, and it runs from there. A space from a folder
has the badge `dev`. The **registry** is the local list of packages, with each published version of a space.
Both can be open at the same time. They have separate data and separate answers.

### Running one

- A space opens in the project that holds it, or else in the project in front, and stays in that project.
  `$project` in its manifest is that folder.
- The permission dialog also lists what the user selected for the space and the secrets that Kubiq keeps for
  it. Each row has a button that removes it.
- Before the script runs, the **consent card** shows each power that the manifest asks for. A row with no
  answer is a no. Kubiq asks again when the ask, the code source or the project changes.
- A folder reloads on each save. The old runtime runs until the new one has loaded, and the state stays.
- A space that stops keeps its last picture and shows the reason.
- Spaces run on the machine of the window. They do not run on a drone.

### Where a space stands

A space that runs is a tab of the window, with its icon and a mark for its state. Under the tab there is one
row, with the name of the space, its commands and its buttons.

- **The manifest names the side.** `pane` is `centre`, `left`, `right` or `bottom`. A space in a side dock is a
  companion of what is in the main view. A space whose manifest is not read yet has no tab.
- **The tab is in the Spaces, IDE and Explorer modes.** The Spaces mode shows each space that runs. The other
  two show the spaces of the project in front. A project with one space of its own that runs has it in the
  main view there, beside the files.
- **The side panels of a space are panels of the docks**, 8 at most, while the space is in the main view of the
  Spaces mode. In the other modes, and for a companion, they stand inside the tab of the space. `dock: false`
  keeps a panel there always.
- **The developer tools are tabs of the bottom dock**: Console, Inspector and Checks. The
  Inspector has three tabs of its own: Inspector, Messages and Stats. One
  button of the space shows and hides them. The × of a tool hides that tool.
- **The × of a space closes it.** The files that are written stay.
- **The list of running spaces** shows what each one uses. When the last one closes, the page of spaces comes
  back.
- `tags` in the manifest are words that the card of the space shows, 12 at most.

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

### What the user selects

A space never names a connection, a project, an agent or a file. It asks, and a dialog of Kubiq lists the
choices. The choice of the user is the permission for that one instance (`D318`).

- A dialog for a file is one of Kubiq first. Its button opens the dialog of the system.
- One dialog is open at a time. A cancel gives the space nothing. An agent cannot answer the dialog.
- A connection or a project stays, in `picks.json` beside the answers. It holds for one source of code, one
  project and one ask.
- An agent or a file lasts until the space closes, also after a reload.
- A space sees a picked file under `$picked/<n>/<name>`, never its path on the disk. A pick holds 64 files at
  most, a space 512, and a file 16 MiB.

### More of Kubiq

Each power needs a row in the manifest, a yes on the consent card and a scope that is on. API 0.5 adds them.

| Power | What it gives | What bounds it |
|---|---|---|
| `connections` | Requests with a connection that the user selected | The origin and base path of its API. `read` is `GET` and `HEAD`. 8 MiB an answer |
| `secrets` | A key that Kubiq keeps in the keychain | No read back (`D319`). A header of `http.fetch` for its hosts, the body with `body = true`. 32 values |
| `shell` | A line of the manifest, run by `/bin/sh -c` | A parameter is a variable that matches its expression. Not on Windows |
| `tools` | Tools of the MCP servers of Kubiq and of an edition | Each tool by name. The rules of agents (`D320`). Paths and links are checked |
| `agents` | Texts to a selected agent, and own agents | A harness with a mode that asks (`D321`). 4 at once, 20 starts an hour |

- **An agent of a space** runs on the same conversation code as a chat of the user. Its title is the name of
  the space. A chat is a tab that stays. A headless agent has no tab, answers no to each permission request,
  and ends when the space closes, crashes or loses the permission.
- **A definition of the user can allow edits** with no question, such as `acceptEdits` or `workspace-write`.
- **A tool that writes any file or changes an editor of the user is refused.** `repo_root` is refused too.
- **A tool that needs a conversation is refused.** So is a task of a mission, and a change of the parent or the
  assignee of a task.
- **A test has fakes** for connections, secrets, agents, tools and the dialog. Shell and HTTP are real.

### Making one

A space is a project as any other one. Its files are in the explorer and in the editor of the IDE, and the
running space is a tab beside them. The Checks tool has the problems and the tests, and a click on one opens
the file at its line. The space under test is the one that the user uses, so each save shows at once.

- **New space** makes a folder of its own, at a place that the user chooses, or a folder in `spaces/` of the
  project. A space in its own folder opens as a project. The dialog proposes the folder beside the project.
- **Edit code** goes to the project that holds the space, in the IDE, and opens the module that runs first.
  Kubiq adds the folder to the catalogue when no project holds it. An example and a package have no such
  button. *Clone* makes a copy that the user can change.
- **The manifest** opens as a form or as text, in the editor of the IDE. Both are the same buffer. The form keeps comments and the
  order of the file. Problems show at their field and at their line, by the check that the engine uses.
- **Tests** are `tests/*.json` in the space. Each one runs without a window, in a data folder of its own.
  So a test never meets the state of the running space. A space with no test gets one check: that it starts.
- **Publish** puts a version into the registry. Kubiq refuses a version that the registry has signed, a space
  with an error and a space with a failed test. Then it writes the version into the manifest and signs the
  package. The package has the files that the tests saw: a file that changed since then stops the publish.
  When a publish fails, the registry has nothing new and the manifest gets its old version back.
- **A publish waits for the open editors.** It does not start while a file of the space has changes that are
  not saved. It says to save them first.
- **A publish shows its progress and can be cancelled.** Its dialog has a progress bar over the check, each
  test, the package and the signature, and a *Cancel* button. A cancel ends the test that runs. The registry
  gets nothing and the manifest keeps its old version. Once the package is on its way into the registry, it is
  too late, and the publish completes.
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
loop: `space_new`, `space_validate`, `space_check`, `space_test`, `space_run`, `space_screenshot`,
`space_state`, `space_logs`, `space_act`, `space_eval`, `space_stop`, `space_pin_libs`, `space_pack`,
`space_list`. The agent and the user look at the same running space.

- **`space_screenshot` gives a picture of the space, or of one panel or surface.** The space and the view come
  to the front first. The picture holds the space alone, because the rest of the window can show another
  project. There is no picture while a card, a dialog or a menu covers the window, while the user looks at
  another project, or while the window capture is off in the settings. The text of the answer names each part
  that is blank, as a live page is.
- **`space_run` starts a space that runs again**, and `space_stop` closes it with its tab.
- **`space_logs` reads the console** from a cursor, so an agent gets each line one time. It says how many lines
  are gone and why the space stopped. The console of a closed space stays until its window closes.
- **`space_eval` runs code and answers its value.** It works only in a space of the project of the agent, whose
  files the agent can write. A space of the library can have powers that the user gave to other code. The same
  rule holds for the `eval` step of `space_act`. The code is no action of the user, so a power that needs a
  click throws. No code runs while the card waits.
- **An agent never signs and never publishes.** `space_pack` writes a package with no signature.
- **`space_new` makes a space in `spaces/` of the project of the agent.** Its sandbox lets it write there.
- **An agent never answers the consent card.** `space_run` answers that the space waits for the user.
- **A step is only what the user does inside the space.** `testing::act` holds the list of steps, for a test
  and for `space_act`. The answer to a card or to a dialog of selection, the files of spaces and the rules of
  the settings are not on it.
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
  [the transport contract](../tech/transport-contract.md). `SpacesEvent::Agent` comes before the start of an
  agent of a space.
- **Settings.** `HostSettings::spaces`: the rules of the application and of each project, by the id of the
  owner project.
- **Files.** `spaces/` under the config root: `library/`, `examples/<hash>/`, `data/<id>/<source>/` and
  `author.key`. The registry is `library/packages/<id>-<version>.kubiqspace`. The first publish makes the key.
  `library/publishers.json` has the folder that published each id last. `picks.json`, beside `grants.json`, has the
  selected connections and projects. A secret is in the keychain, under the key kind `space`.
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
- **The powers of API 0.5.** `kubiq-spaces/src/` checks each call in `picks.rs`, `connections.rs`,
  `secrets.rs`, `shell.rs`, `tools.rs` and `agent_runs.rs`. The host does the work in `spaces/connections.rs`,
  `spaces/secrets.rs`, `spaces/tools.rs` and `spaces/agent_runs.rs`.
- **Tools.** A call goes through `mcp::server::Desk`, the dispatch of the MCP listener. The tables `READS`,
  `WRITES` and `REFUSED` in `tools.rs` classify each tool, and a test of the host compares them with the
  catalogue.
- **Agents.** `Agents::run_for_space()` chooses harness, account and mode. The coordinator starts the
  conversation as for a window. An `Ear` on the conversation keeps 200 events or 512 KiB for the script.
- **The dialog of a selection** is `ui/spaces/pick.rs`.
- **A copy of what runs.** The thread that forwards events also keeps a `Mirror` of each space. The tools read
  and drive the space through it. It keeps the last 500 lines of the console, and the consoles of the last 8
  spaces of a window that closed.
- **A picture.** The host sends `SpacesEvent::Picture` to the window of the space and waits on the thread of the
  tool, for 15 s at most. `app/space_picture.rs` draws the window and cuts the space out of the same frame.
  `ui/spaces/places.rs` has the box of each surface from that draw. `kit::overlay::raise()` counts what covers
  the window. The capture of the operating system is no fallback, because it sees other windows.
- **An answer of an eval.** `Request::Eval` carries `ask`, and `Event::Evaluated` gives it back with the value
  or the error. It goes to the tool that asked and not to the window.
- **Editing.** `AppState::edit_space()` sends `AddProject` to the local host and opens the project that comes
  back. `workshop.rs` does the publish.
- **Docks.** `ui/spaces/docks.rs` says which tabs and panels the spaces have in the mode that is in front, and
  `sync()` makes the docks of the window agree. The editor of a manifest is a viewer of `space.toml`.
- **Interface.** `AppState::spaces_hub()` makes the `Hub` of the window. It takes events in batches, so a fast
  script costs one draw a frame. `ui/spaces/` draws the surfaces.

## Failure

| What fails | What happens |
|---|---|
| A script does not stop | The host ends its worker. The space shows the reason and a Reload button |
| A worker dies | The same. Its programs end. The other spaces go on |
| A manifest does not read | The list shows the space with the reason. The editor shows the problem at its line |
| A publish is refused | The dialog says why. The registry and the manifest do not change |
| A selected connection is removed | The next call of it is refused |
| The harness of an own agent does not start | `agents.start` fails with a sentence. The harness error stays in the transcript |
| No keychain, or it is locked | `secrets` fails and says so. Kubiq keeps a secret nowhere else |
| No browser on the machine | A page of an HTML surface is a picture that says so |
| The window gives no picture for an agent | The tool answers the reason, and what the user can do |
| The code of an eval gives no answer in 10 s | The tool says so. What the code started can still run |
| The window closes | Each of its spaces ends, with each program that it started |

## Related docs

- [Transport contract](../tech/transport-contract.md) — the message rows
- [Decisions](../tech/decisions.md) — `D312`, `D313`, `D314`, `D317` to `D321`
- [Workbench](./workbench.md) — the modes and the panels

## Next steps

- Lock the worker on macOS and Windows as on Linux.
- Run live pages on macOS and Windows.
- Let a user install a package from a web address.
