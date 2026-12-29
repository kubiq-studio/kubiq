---
id: feat-workbench-spaces
title: Spaces — small applications inside Kubiq
kind: feature
status: current
summary: Spaces, the small TypeScript applications that run inside Kubiq — the Spaces mode that runs them, the project in which each one is written, the registry of signed versions, the consent card and the scopes that the settings turn off, the manifest editor, the tests of a space, and the `kubiq-spaces` tools of an agent.
read_when: you are changing how a space runs, what it may do, the Spaces mode, how a space is edited or published, the settings of spaces, the manifest editor, the space API, a space test or the `kubiq-spaces` tools
updated: 2026-12-29
verified: 2026-12-29
code_anchors: [crates/kubiq-spaces/src/lib.rs, crates/kubiq-spaces/src/host.rs, crates/kubiq-spaces/src/nsh.rs, crates/kubiq/src/ui/spaces/nsh.rs, crates/kubiq-spaces/src/scopes.rs, crates/kubiq-spaces/src/testing.rs, crates/kubiq-spaces/src/work.rs, crates/kubiq-spaces/src/workshop.rs, crates/kubiq-spaces/src/check.rs, crates/kubiq-spaces/src/runtime/lint.rs, crates/kubiq-spaces/src/runtime/compile.rs, crates/kubiq-host/src/spaces/trace.rs, crates/kubiq-spaces/src/manifest_edit.rs, crates/kubiq-spaces/src/assets.rs, crates/kubiq-proto/src/spaces.rs, crates/kubiq-host/src/spaces/mod.rs, crates/kubiq-host/src/spaces/bench.rs, crates/kubiq-host/src/mcp/spaces.rs, crates/kubiq-host/src/mcp/space_channel.rs, crates/kubiq-host/src/mcp/format.rs, crates/kubiq-host/src/spaces/talk.rs, crates/kubiq-host/src/spaces/listen.rs, crates/kubiq-spaces/src/channel.rs, crates/kubiq/src/app/spaces.rs, crates/kubiq/src/app/space_picture.rs, crates/kubiq/src/ui/spaces/places.rs, crates/kubiq/src/ui/spaces/hub.rs, crates/kubiq/src/ui/spaces/code.rs, crates/kubiq/src/ui/spaces/docks.rs, crates/kubiq/src/ui/spaces/settings.rs, crates/kubiq/src/ui/spaces/manifest.rs, crates/kubiq-spaces/src/picks.rs, crates/kubiq-spaces/src/connections.rs, crates/kubiq-spaces/src/secrets.rs, crates/kubiq-spaces/src/shell.rs, crates/kubiq-spaces/src/tools.rs, crates/kubiq-spaces/src/agent_runs.rs, crates/kubiq-spaces/src/grants.rs, crates/kubiq-host/src/spaces/connections.rs, crates/kubiq-host/src/spaces/secrets.rs, crates/kubiq-host/src/spaces/tools.rs, crates/kubiq-host/src/spaces/agent_runs.rs, crates/kubiq/src/ui/spaces/pick.rs, crates/kubiq/src/ui/spaces/setup.rs, crates/kubiq/src/ui/spaces/step.rs, crates/kubiq-spaces/src/dialogs.rs, crates/kubiq-spaces/src/instances.rs, crates/kubiq-host/src/spaces/instances.rs, crates/kubiq-host/src/mcp/space_user.rs, crates/kubiq-host/src/mcp/sql/space.rs, crates/kubiq-host/src/mcp/store/space.rs, crates/kubiq-host/src/mcp/browser/space.rs, crates/kubiq/src/app/browser/space.rs, crates/kubiq-spaces/src/oidc.rs, crates/kubiq-spaces/src/editor.rs, crates/kubiq-spaces/src/links.rs, crates/kubiq/src/ui/spaces/view.rs, crates/kubiq/src/ui/spaces/surface.rs]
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

The page of the mode has three groups. **Current project** has the spaces of the project in front, and the
spaces of the application that the other open projects hold. **Registry** has the packages, and **Examples**
the examples of the build. A group with nothing in it is not drawn. *Open folder* and *Open package* run a
space that is in no group. The page and the settings show the examples only while
*Enable dev settings* is on (`Tier::Dev`). An open example keeps running when it goes off. A project keeps its spaces in `spaces/<name>`, so they are in
version control with it. A project whose own folder has a `space.toml` is a space too. A card shows the state of the
space when it runs in the project in front.

A space has two places. The **folder** is where it is written, and it runs from there. A space from a folder
has the badge `dev`. The **registry** is the local list of packages, with each published version of a space.
Both can be open at the same time. They have separate data and separate answers.

### Running one

- **The manifest says what a space runs in** (`D338`). `scope` is `project`, which is the default, or `app`.
- A space of a project opens in the project that holds it, or else in the project in front, and stays in that
  project. `$project` in its manifest is that folder. It closes when the project leaves the window.
- **A space of a project runs once in each open project** (`D344`), so one path can have several instances. To
  open it again in the same project shows the one that runs. A linked workspace counts for the project that owns it.
  The space of an agent is the exception: an agent reaches only an instance of its workspace or of the owner project.
- **Each instance has a process of its own.** The instances of one path share the saved state (`data/<id>/`) and the
  browser of the pages (`G695`).
- A space of the application runs once in a window, whichever project is in front. It has no `$project`, and
  a permission for a folder there is an error of the manifest. It does not close with a project. The answers
  of the user count for all projects. `projects = "current"` is the project that the window shows, as for each
  other space. The card on the page of the mode has the tag `App`.
- A change of `scope` ends the runtime in use, and the user answers again which agents reach the space. It
  counts at the next load, and the space keeps the project that it opened in for a change back.
- Before the script runs, the **consent card** shows each power that the manifest asks for. A row with no
  answer is denied. Kubiq asks again when the ask, the code source or the project changes.
- A folder reloads on each save. The old runtime runs until the new one has loaded, and the state stays.
- A space that stops keeps its last picture and shows the reason.
- Spaces run on the machine of the window. They do not run on a drone.

### Where a space stands

A space that runs is a tab of the window, with its name, its icon and a mark for its state. Under the tab there is
one thin row with one button, the menu. The row also shows a reload that is not finished. The menu has the version
and the source, then *Permissions*, *Reload* and *Developer tools*, then the commands of the script with the pinned
ones first. A space that the user can write also has *Edit code*, *Publish* and *Ask an agent*. The keys of the
commands work with the menu closed.

- **The manifest names the side.** `pane` is `centre`, `left`, `right` or `bottom`. A space in a side dock stands beside the main view. A space whose manifest is not read yet has no tab.
- **The tab is in the Spaces, IDE and Explorer modes.** They show the spaces of the project in front and those of
  the application, which stand there with no project too. A switch of the project switches the tabs, the side
  panels and the developer tools, and the other spaces go on. The window remembers the space in front for each
  project. A space that runs under no project shows in the Spaces mode of each one. A project with one space of its own that runs has it in the main view there, beside the files. A space
  of the application does not count for that.
- **An agent that opens a space of another project** does not change what is in front. A space of the
  application comes to the front when its manifest is read.
- **The side panels of a space are panels of the docks**, 8 at most, while the space is in the main view of the
  Spaces mode. In the other modes, and for a companion, they stand inside the tab of the space. `dock: false`
  keeps a panel there always.
- **`layout.dock(side, panel)` opens a panel in the docks at any time** and brings it to the front. The side is
  `left`, `right`, `bottom` or `centre`. The panel stands in the Spaces, IDE and Explorer modes, where the
  space has its tab. A space holds 8 of them. `layout.set` does not close one, unless it names the same id.
  `closable` is `true` when the panel does not say it, and `close`, `focus`, `update` and `on("close")` work
  for it.
- **The developer tools are one panel of the bottom dock**, with the tabs Console, Inspector, Messages, Stats and
  Checks. A package has no Checks. The panel shows the tools of the space in front, and has its name. The tab that
  the user looked at last comes back, for each space. An error puts a dot on the panel and on Console. The menu of
  the space shows and hides the panel, and its × hides it.
- **The × of a space closes it.** The files that are written stay.
- **The list of running spaces** has each instance of the window, from every project, and shows what each one uses.
  Each has its scope: `App`, or the name of its project. A click goes to that project and shows the space. When the
  last one closes, the page of spaces comes back.
- `tags` in the manifest are words that the card of the space shows, 12 at most.

### Switches and scopes

The settings have a **Spaces** section for the application and one for each project. Each shows every space
with its manifest, what it asks for and its signature, before it runs.

- A switch turns off all spaces, or one space by its id.
- A **scope** is one part of the space API, for example `proc` (run programs) or `tasks-write` (change
  tasks). The list is `scopes::ALL`. A scope can be off for all spaces or for one space.
- **Two rules must both say yes:** the general switch and the one of the space. In each of them the value of
  the project wins over the value of the application. With no value the answer is on. For a space of the
  application only the values of the application count, and the page of a project does not list it.
- A scope that is off takes its rows off the consent card, and each call under it fails with the code
  `denied`. The answers that the user gave stay for later.
- **A change applies at once.** A running space whose rules changed loses its runtime and its programs, and
  starts again under the new rules. A space that is off stops.
- A space can ask with `scopes.has("proc")` and adapt.

A scope never gives a power. It only takes one away, so the consent card stays necessary.

### What the user selects

A space never names a connection, a project, a database, a store, a site, an agent or a file. It asks, and a
dialog of Kubiq lists the choices. The choice of the user is the permission for that one instance (`D318`).
The host takes only an entry of its own list. An agent cannot answer the dialog.

| Selection | Opened by | Without **Remember** | With **Remember** |
|---|---|---|---|
| Connection | `connections.pick`, and `use` or a provider name in `fetch` when none is selected | Until the space closes | Kept |
| Project | `projects.pick` | Until the space closes | Kept |
| Database, store | `tools.pick`, and a tool call that needs one | Until the space closes | Kept |
| Site of the browser | A browser command for a site that is not allowed | Until the space closes | Kept |
| Agent setup | `agents.start` | This start only | Kept for the same request |
| Agent, file, browser tab | `agents.pick`, `fs.pick`, `tools.pick` | Until the space closes | No tick |
| Secret | `secrets.ask` | Kept in the keychain | No tick |

- A choice that counts until the space closes also counts after a reload.
- A kept choice is in `picks.json` beside the answers. It holds for one source of code, one project and one ask.
- The permission dialog lists the choices and the secrets under **Access given**, each with a
  **Remove** button. Agents, files and the tabs that the space opened are not on it.
- A dialog for a file is one of Kubiq first. Its button opens the dialog of the system.
- A space sees a picked file under `$picked/<n>/<name>`, never its path on the disk. A pick holds 64 files at
  most, a space 512, and a file 16 MiB.
- The user selects only databases and stores that are open to agents, in projects that the space sees. The
  script gets the id, the name and the driver, and no address. A changed definition is another entry, so the
  user selects again.
- A connection with a database binds the space to that database. A connection without one opens all databases
  of the server that the account can read.

### The dialogs of a permission

- Each title is `<Name> requires permission:`, with the permission below it. A text of the author or of the
  script is a labelled field, such as `Reason`, `Description` or `Instructions`.
- One dialog is open at a time. A second `pick` of the script fails. A dialog that a call needs waits in a
  line of 8, for 10 minutes, and then 10 minutes for the answer.
- The yes button takes no click for half a second from the first frame that shows the dialog. The same holds for
  the button and each **Allow** of the consent card.
- All that a script shows is under these dialogs and the card, and waits until the answer. A window has one of
  them in front. The one of another space waits.
- On the consent card, a row with a high risk starts at **Deny**. When the user answered a card of this code
  before, each new or changed row starts there too. A row names the places where its data can go: 5 at most, and
  the number of the others.
- A dialog of the script itself (`ui.confirm`, `ui.prompt`) has the header `Message from <Name>`, and only its
  buttons close it. After 3 cancels in a row in one minute, the next ones fail for one minute with `denied` and
  the permission `dialog`. This count is separate from the calm rule.
- No space can have the name `Kubiq`, so no title shows a space as the application.
- A cancel gives `null`, `[]` or `false` to a `pick`, and the error `denied` with the permission `dialog` to a
  call that needs the answer.
- **The calm rule.** After a cancel, the same dialog does not open by itself for 30 seconds. After 3 cancels
  in a row in one minute, no dialog opens for one minute. A reload or a second window does not reset the count.

### The dialog that starts an agent

`agents.start` opens one dialog for each start. It shows the whole prompt as `Instructions`, the name, the
project and the type. The user sets the saved agent or the harness, the account, the model, the thinking
effort, the mode and the MCP servers. It offers no mode that skips permissions. It offers only the MCP servers
that the script asked for, and a saved agent keeps its own. One line above **Start** sums up the setup. The host checks the answer against
its own offer. With **Remember**, a later start with the same definition, harness, model, MCP servers, type and
project opens no dialog, also with other instructions. A changed definition or a missing account asks again.

- A start with a harness and no saved agent takes nothing from the definition `default`. The host keeps this as
  `ConversationRecord::bare`, so it also holds after a restart of Kubiq and for a fork.
- The dialog names the MCP servers that each agent has, and what a saved agent allows without a confirmation.
- A failed or cancelled start counts in the 20 starts of an hour.
- When the requested agent cannot start, the script gets one fixed error. The log of Kubiq has the reason.

### The confirm of a step

A tool that runs code or changes a database or a store opens a confirm (`D322`). The dialog shows the whole
text of what runs or changes, and the button is **Run** or **Apply**. Kubiq never remembers a yes. A hidden
character shows as `⟨U+202E⟩`. A text over 256 KiB is refused.

| Tools | What the dialog shows, and what holds |
|---|---|
| `run_cells`, `kernel` (`interrupt`, `restart`) | The notebook, the kernel, its program and the code of each cell. A changed cell or kernel does not run. A space starts no kernel except by a confirmed `restart`. The notebook policy `deny` refuses, and `allow` does not remove the confirm |
| `request_run` | Each step with its preludes, target, shell, variables, names of secrets and tries. All tries use the saved variables that the dialog showed. Steps with `confirm=`, waiting steps, manual checks and preludes are refused |
| `request_check` | The check. The user still gives the verdict in the runbook |
| `execute`, `apply_changes`, `edit_rows`, `edit_documents`, `cancel_backend`, `terminate_backend`, `explain` with `analyze` | The statements and the database. Each write runs on a session of its own, and the call gives the result |
| `upload`, `delete`, `copy`, `mkdir` | The store and the paths. An upload sends a private copy made before the dialog, 256 MiB at most |

SQLite refuses `ATTACH`, `VACUUM INTO` and `database_list` for a space, because SQLite runs inside Kubiq.

### The browser

`kubiq-browser` works on the tabs that the space opened and the tabs that the user selected. Each site needs a
yes of the user (`D323`).

- Only `https` and `http` pages of public addresses. A user name in the address and an address of this machine
  are refused.
- The page checks its own origin in the same script that acts. So a redirect cannot move the act to a site
  that is not allowed.
- `browser_open` always opens a new tab, 8 at most. `browser_list_tabs` gives the id and the loading state only.
- `browser_screenshot` is refused, because a picture also shows frames and images of other sites.
- The bar of a tab does not name the space (`D346`). The tabs stay open when the space closes.

### Views in TSX

`ui.nsh` draws a `.tsx` file of the space with NSH (`D341`), in a build on GPUI Fast.

- The view exchanges events and calls with the program, and it reaches nothing else. It has no file, no
  network, no process, no clipboard, no window and no file dialog.
- It draws only inside its surface. It gets the keys after a press in it or the Tab key, and not by its own code.
- The manifest needs `[ui] nsh = true`. The consent card has a row for it, and the scope is `ui-nsh`.
- The view has the look of the theme and follows a change of it: the colours, square corners, the type sizes and
  the interface size. `kubiq/nsh/kit` (API 0.8) has the controls of Kubiq, with the coloured left edge. The
  template and the guide use it. `look: "standard"` of `ui.nsh` keeps the
  corners and the type sizes of Tailwind for one view.
- Its console lines and its errors are in the Console of the space.
- A call into the view that is too long ends. A view that cannot continue shows a note, and the program goes on.
- `requires = ["gpui-fast"]` under `[space]` names a need of the space. `[ui] nsh = true` includes it. A build
  that does not meet it does not load the space: the card has the reason and no Play, and no code of it runs.

### More of Kubiq

Each power needs a row in the manifest, a yes on the consent card and a scope that is on. API 0.5 adds them,
and API 0.6 adds `oidc`.

| Power | What it gives | What bounds it |
|---|---|---|
| `connections` | Requests with a connection that the user selected | The origin and base path of its API. `read` is `GET` and `HEAD`. 8 MiB an answer |
| `secrets` | A key that Kubiq keeps in the keychain | No read back (`D319`). A header of `http.fetch` for its hosts, the body with `body = true`. 32 values |
| `shell` | A line of the manifest, run by `/bin/sh -c` | A parameter is a variable that matches its expression. Not on Windows |
| `tools` | Tools of the MCP servers of Kubiq and of an edition | Each tool by name. The rules of agents (`D320`). Paths and links are checked. Runs and writes need a confirm |
| `agents` | Texts to a selected agent, and own agents | A dialog for each start. A harness with a mode that asks (`D321`). 4 at once, 20 starts an hour |
| `oidc` | A sign-in at a service that the manifest names (`D337`) | A row with a high risk. A dialog each time. The hosts of the sign-in page. The script gets the code and the tokens |

- **A sign-in** uses the authorization code flow with PKCE (S256), in the browser of the system. The answer comes
  to `http://127.0.0.1/callback` with a free port, or to the `redirect` of the row. The endpoint opens before
  the dialog and takes one `GET` with the state of this sign-in. The user has 5 minutes, and 10 at most. A newer
  sign-in of the space ends the one before. `form_post` and the implicit flow are not supported.
- **A space opens a file of its project in the editor** with no permission. `editor.link` makes a
  `kubiq://./files/` link for the Markdown of a `Text` or for `<a>` in an HTML page. A page opens one file a
  second at most. `editor.open` works only in an action of the user. A space of the application opens
  the file in the project in front. With no project no file opens, and the console says so.
- **A space opens a web page in a browser** with no permission (`D346`). A press on an `http` or `https` link in the
  Markdown of a `Text` or on an `<a>` of an HTML page does it, and `links.open` (API 0.9) in an action of the user.
  The dialog **Open link** shows the address, and the user selects **Default browser** or **Kubiq browser**, for this
  time or for one hour. The page is a page of the user: the space cannot read it. A page of a space opens one link a
  second at most. While another dialog of the window is open, no link opens, and the console says so.

- **An agent of a space** runs on the same conversation code as a chat of the user. Its title is the name of
  the space. A chat is a tab that stays. A headless agent has no tab, answers no to each permission request,
  and ends when the space closes, crashes or loses the permission.
- **A definition of the user can allow edits** with no question, such as `acceptEdits` or `workspace-write`.
- **Some tools are refused,** for example `export_table`, `download`, `presign`, `restore_database` and the
  editor tools. `tools::REFUSED` gives the reason of each one.
- **A tool that needs a conversation is refused.** So is a task of a mission, and a change of the parent or the
  assignee of a task.
- **A space never writes into `.kubiq` of a project,** also not in a folder that the user selected. Those files
  say what runs with no question. A space cannot rename or delete a folder that holds `.kubiq`.
- **A space keeps 8 plans (8 MiB)** in a project, and a new one removes only its own oldest one.
- **A test has fakes** for connections, secrets, agents, tools, instances and the dialogs. Shell and HTTP are
  real.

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
loop: `space_new`, `space_validate`, `space_check`, `space_test`, `space_run`, `space_restart`,
`space_screenshot`, `space_state`, `space_logs`, `space_devtools`, `space_act`, `space_eval`, `space_stop`,
`space_pin_libs`, `space_pack`, `space_list`. The agent and the user look at the same running space. Four more tools are for the functions and
events of a space that runs ([below](#an-agent-and-a-space-that-runs)).

- **`space_check` finds the errors without a run** (`D343`): every syntax error, an import that leads nowhere, a
  module that the script engine does not compile, an assignment to a constant or an import, and a test file with
  an unknown step. It warns about a name that is not declared, about what nothing uses and about code that never
  runs. An error stops a publish, and a warning does not. A script that no module imports gives warnings alone,
  unless the space has `[ui] nsh = true`. With `file` and `text` it checks a text before the agent writes it.
  Types are not checked. The Checks tool, `spaces-cli check` and a publish use the same check.
- **`space_test` checks first**, and runs no test when the check has an error outside `tests/`. A failed case has
  the number of the step, the reason, the error lines of the console and the texts on the surfaces.
- **`space_restart` starts a running space again** and gives the console lines since then. When the new version
  does not load, the one of before still runs. The saved state stays.
- **`space_devtools` gives the messages, the numbers, the runtime and the errors.** No tab of the window
  changes. What the user selected, answered, copied or typed into a page has its kind and its size alone.
- **`space_screenshot` gives a picture of the space, or of one panel or surface.** The space and the view come
  to the front first. The picture holds the space alone, because the rest of the window can show another
  project. There is no picture while a card, a dialog or a menu covers the window, while the user looks at
  another project, or while the window capture is off in the settings. A build on GPUI Fast gives no
  picture (`G684`). The text of the answer names each part
  that is blank, as a live page is.
- **`space_run` starts a space, also one that runs**, and `space_stop` closes it with its tab.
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
  and for `space_act`. The answer to a card or to a dialog of Kubiq, the files of spaces and the rules of
  the settings are not on it.
- **A test is no way around the card.** A test in Kubiq gets a power only when its file allows it and the
  user has allowed the same ask for that space before. Projects, tasks and agents are made up by the test.
- An agent tests, runs, reads and drives only spaces of its project and of the library, and only one that
  runs under its project or in the application. What it types shows in the window.
- A link in `spaces/` or in the library that leads out of it makes no space there. A space from elsewhere
  can have powers that the user gave to it.
- A built-in example is read-only, because its folder goes with the build. The user clones it.
- An agent never answers a dialog of Kubiq for a running space. A test answers its own.

### An agent and a space that runs

A script exposes functions and declares events for agents (`channel`, API 0.6). The user allows both on the
card, in the rows of `[permissions.channel]`. Without that yes, no agent sees them. An agent uses them with
four tools of `kubiq-spaces` (`D339`):

| Tool | What it does |
|---|---|
| `space_functions` | Lists the functions and events of the running spaces. With a path it gives all of one space: what each function takes and returns, the data of each event, and the subscription of the agent |
| `space_call` | Calls a function and gives its result. The time is 30 s, or up to 120 s |
| `space_subscribe` | Subscribes to all events or to some, or ends that with `on: false` |
| `space_events` | Reads the last events from a cursor. It can wait up to 25 s for the next one |

- **They reach each running space of the project and of the application,** also a package and an example. The
  author chose the functions and the user allowed them, so the rule for the other tools does not count here.
  The path, the id or the name of a space names it. Two spaces with one name give an error with the paths.
  An agent reaches a space of the application in its own window first.
- **The text is short.** Arguments are a JSON value, or a text in YAML, JSON, TOML or TOON. With the format
  `text` the function gets the text itself. A result is TOON unless the agent selects another format. A result
  that is a string goes as it is, so a function can return Markdown or CSV. TOML has no null and no list at the
  top. So nulls are left out, and such a value is under the key `value`.
- **The limits** are 256 KiB for arguments and 60 000 bytes for an answer. A longer answer is cut, and says so.
- **`delivery` says how events come.** With `push`, Kubiq gives each event to the conversation of the agent
  between two turns. With `poll`, the agent reads them with `space_events`. An agent in a terminal and a harness
  that ends with its turn have `poll`.
- **A pushed event is not a text of the user.** It stands under a header that says so, with its data in a block
  that the data cannot close. Data of more than 8 KiB is cut.
- **No loop starts by itself.** An event that comes while an agent calls a function of the space does not go to
  that agent. The answer of the call names the event.
- **A space cannot flood an agent.** At most 20 events of a space wait for a busy agent. The older ones are
  dropped, and the text has their number. After 60 events in 10 minutes the subscription ends with a last text.
  The agent can subscribe again when the 10 minutes are over.
- **A subscription belongs to the running space.** A reload keeps it. It ends with the space or a new `scope`,
  with a last text, and with the agent. `on: false` also drops the events that wait. An event never starts a
  harness. It waits while the user has the agent stopped, or while a token budget over the agent is used up
  (`D330`, `D334`). A conversation with a push subscription is not unloaded when it is idle.
- A space keeps its last 200 events, and 1 MiB of them at most.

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
  choices that the user told Kubiq to remember. A secret is in the keychain, under the key kind `space`.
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
  `secrets.rs`, `shell.rs`, `tools.rs`, `instances.rs` and `agent_runs.rs`. The host does the work in
  `spaces/connections.rs`, `spaces/secrets.rs`, `spaces/tools.rs`, `spaces/instances.rs` and
  `spaces/agent_runs.rs`.
- **Links to web pages.** `links.rs` checks the address. `SpaceView::open_link()` gives it to
  `AppState::open_web_link()`, which each other link of Kubiq uses too.
- **The sign-in and the files of API 0.6.** `oidc.rs` makes the address, holds the endpoint and reads the
  answer. `editor.rs` reads the links. `ui/spaces/pick.rs` opens the browser. `SpaceView::open_file()` and
  `follow()` in `ui/spaces/view.rs` open the file.
- **Tools.** A call goes through `mcp::server::Desk`, the dispatch of the MCP listener. The tables `READS`,
  `WRITES` and `REFUSED` in `tools.rs` classify each tool, and a test of the host compares them with the
  catalogue.
- **Dialogs.** `kubiq-spaces/src/dialogs.rs` holds the line of dialogs and the calm rule.
- **The user of a tool call.** `kubiq-host/src/mcp/space_user.rs` is how a handler asks: `confirm`, `site` and
  `selected`. It is `None` for an agent. The handlers of a space are in `mcp/sql/space.rs`, `mcp/store/space.rs`,
  `mcp/browser/space.rs`, `mcp/notebook.rs` and `mcp/runbook.rs`. The window runs a browser command in
  `app/browser/space.rs`.
- **Agents.** `Agents::run_for_space()` chooses harness, account and mode. The coordinator starts the
  conversation as for a window. An `Ear` on the conversation keeps 200 events or 512 KiB for the script.
- **The dialogs** are `ui/spaces/pick.rs`, `ui/spaces/setup.rs` (the start of an agent) and `ui/spaces/step.rs`
  (the text of a confirm).
- **A copy of what runs.** The thread that forwards events also keeps a `Mirror` of each space. The tools read
  and drive the space through it. It keeps the last 500 lines of the console, and the consoles of the last 8
  spaces of a window that closed.
- **A picture.** The host sends `SpacesEvent::Picture` to the window of the space and waits on the thread of the
  tool, for 15 s at most. `app/space_picture.rs` draws the window and cuts the space out of the same frame.
  `ui/spaces/places.rs` has the box of each surface from that draw. `kit::overlay::raise()` counts what covers
  the window. The capture of the operating system is no fallback, because it sees other windows.
- **The check.** `check.rs` puts the parts together, for a space or for one text. `runtime/lint.rs` has the rules
  over the semantic model of oxc, and `GLOBALS`, the names of the runtime. `runtime/compile.rs` compiles each
  module in QuickJS and runs none. That is a locked worker with `Boot::compile`. `loader::deep()` gives the
  parser a deep stack.
- **The developer tools of an agent.** `spaces/trace.rs` keeps the last 200 messages of each space, and 256 KiB
  of them at most. `Request::Look` asks for the runtime and the numbers, and `Event::Inspect` with an `ask` goes to
  the tool alone. A look counts the pages for the next 60 s.
- **An answer of an eval.** `Request::Eval` carries `ask`, and `Event::Evaluated` gives it back with the value
  or the error. It goes to the tool that asked and not to the window.
- **The functions and events for agents.** `mcp/space_channel.rs` has the tools and `mcp/format.rs` the formats.
  `Mirror::channel` is the list. `spaces/talk.rs` keeps the calls that wait and the last events. `spaces/listen.rs`
  holds the subscriptions and their limits. A push is a `QueueDocEvent` with the server `kubiq-spaces`. The
  coordinator checks the conversation in `hears_spaces()`. `DocQueue` drops the older events, and
  `kubiq_cells::compose_events()` writes the header.
- **Editing.** `AppState::edit_space()` sends `AddProject` to the local host and opens the project that comes
  back. `workshop.rs` does the publish.
- **NSH views.** `kubiq-spaces/src/nsh.rs` has the messages, and `build()` compiles a view and each file that it
  imports (feature `nsh`), in the worker. `Ask::NshOpen` brings the call of the worker to the host, which checks the manifest
  and the grant again. `sdk/v0/view.js` is the module `kubiq/nsh` of a view, and
  `sdk/v0/view-kit.tsx` is `kubiq/nsh/kit`, which `build()` compiles with a view that imports it. `ui/spaces/nsh.rs` mounts it, with the
  policy, the limits and the theme. `crates/kubiq/tests/spaces_nsh.rs` tests it in a window. The reduced NSH
  reference for authors and agents is `crates/kubiq-spaces/guide/reference/nsh.md`. The index of the full
  documentation is <https://nsh.dev/llms.txt>.
- **Docks.** `ui/spaces/docks.rs` says which tabs and panels the spaces have in the mode that is in front, and
  `sync()` makes the docks of the window agree. `Hub::here()` is the one rule for what the project in front shows,
  and `Hub::active` is always such a space. `AppState::go_to_space()` brings another project to the front.
  `ui/spaces/dev.rs` draws the developer tools under one key for all spaces. `SpaceView::project` is `None` for a space of the application,
  and `opened_in` is the project of its start. `Instance::project()` in `host.rs` is the same rule in the engine.
  The editor of a manifest is a viewer of `space.toml`.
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
| The user cancels a dialog that a call needs | The call fails with `denied` and the permission `dialog`. Nothing changes |
| No answer of a sign-in in time | The call fails with `timeout`. A no at the service (`access_denied`) is `denied` with the permission `oidc` |
| The port of a sign-in is not available | The call fails before the dialog |
| What a confirm showed changes before the yes | It does not run |
| The harness of an own agent does not start | `agents.start` fails with a sentence. The harness error stays in the transcript |
| No keychain, or it is locked | `secrets` fails and says so. A secret is kept nowhere else |
| No browser on the machine | A page of an HTML surface is a picture that says so |
| A build does not meet `requires`, or has no NSH for `[ui] nsh = true` | The space does not load, and its card has the reason |
| The process of a space does not start, or ends by a signal | The crash card has the error of the system, or the signal and the first error output |
| A view does not compile, or the user refused `ui:nsh` | `ui.nsh` throws. The program can open a form |
| An NSH view fails when it starts, or its program stops | The view ends and its surface shows a note. The Console has the reason |
| An NSH view sends too much | A call rejects. Other messages are lost, and the Console says so once |
| The process of the compiler does not start | The check says so in a warning, and gives the rest |
| The window gives no picture for an agent | The tool answers the reason, and what the user can do |
| The code of an eval gives no answer in 10 s | The tool says so. What the code started can still run |
| A function for agents fails, or gives no answer in time | The tool gives the error, or says so. What the function started can still run |
| An agent calls a function that is not there | The error names the functions of the space |
| The window closes | Each of its spaces ends, with each program that it started |

## Related docs

- [Transport contract](../tech/transport-contract.md) — the message rows
- [Decisions](../tech/decisions.md) — `D312`, `D313`, `D314`, `D317` to `D323`, `D337` to `D339`, `D341`, `D343`, `D344`, `D346`
- [Workbench](./workbench.md) — the modes and the panels

## Next steps

- Lock the worker on macOS and Windows as on Linux.
- Run the browser of a space in a real web view.
- Run live pages on macOS and Windows.
- Let a user install a package from a web address.
