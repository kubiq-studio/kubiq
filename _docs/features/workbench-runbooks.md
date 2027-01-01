---
id: feat-workbench-runbooks
title: Runbooks — cells run as processes
kind: feature
status: draft
summary: The runbook kind of cell document — a `*.runbook.md` whose fenced cells run as fresh processes with an evidence log — its format and graph, the gate that holds an agent's run, the evidence, the raw output excerpt, the in-place editing in Preview, the viewer's navigator, find and minimap, the agent's tools and the news the bound agent receives.
read_when: you are changing a runbook — its format, graph, lints, a run, the gate, the evidence, an excerpt, the `kubiq-runbook` tools, the bound agent's news, the provider seam, or the runbook viewer and its in-place editor
updated: 2027-01-01
verified: 2026-12-08
code_anchors: [crates/kubiq-runbook/src/lib.rs, crates/kubiq-runbook/src/edit.rs, crates/kubiq-runbook/src/graph.rs, crates/kubiq-runbook/src/service.rs, crates/kubiq-runbook/src/shell.rs, crates/kubiq-runbook/src/structure.rs, crates/kubiq-runbook/src/guide.md, crates/kubiq-runbook/src/excerpt.rs, crates/kubiq-runbook/src/view.rs, crates/kubiq-runbook/src/evidence.rs, crates/kubiq-runbook/src/project.rs, crates/kubiq/src/app/runbook.rs, crates/kubiq-proto/src/runbook.rs, crates/kubiq-host/src/runbook.rs, crates/kubiq-host/src/mcp/runbook.rs, crates/kubiq/src/ui/runbook/mod.rs, crates/kubiq/src/ui/runbook/body.rs, crates/kubiq/src/ui/runbook/cell.rs, crates/kubiq/src/ui/runbook/runs.rs, crates/kubiq/src/ui/runbook/editing.rs, crates/kubiq/src/ui/runbook/menu.rs, crates/kubiq/src/ui/runbook/prose.rs, crates/kubiq/src/ui/runbook/header.rs, crates/kubiq/src/ui/runbook/actions.rs, crates/kubiq/src/ui/runbook/find.rs, crates/kubiq/src/ui/runbook/navigator.rs, crates/kubiq/src/ui/runbook/minimap.rs, crates/kubiq/src/state/runbook.rs]
depends_on: [feat-workbench-cells, feat-workbench-ide, tech-transport, tech-architecture]
---

# Runbooks — cells run as processes

## Purpose

A **runbook** is a markdown `*.runbook.md` whose fenced cells run as fresh processes, with an
evidence log of every run. It keeps a reproducible log, not hidden state. The vocabulary, the
document ownership, the run gate, the bound agent and the cell viewers' shared keys and zoom
dialog are the same as the notebook's and live in [Cell documents](./workbench-cells.md). This
document says only what a runbook does. The agent-facing format reference is the guide file
`crates/kubiq-runbook/src/guide.md`, which an agent reads through `runbook_guide`.

## Behaviour

- **Opening.** A `*.runbook.md` opens in the Runbook viewer, not in Markdown. Source is the buffer.
- **Cells.** A fence with an attribute group is a cell. Cells form a graph by `needs=`. A cell
  shows its state, its checks, its command and its runs inside its own box.
- **Running.** A person runs a cell, or *Run ready (n)*. A fresh process runs each cell. The live
  tail shows while it runs. Stop ends the process group.
- **Evidence.** Each run leaves its exit, its excerpt and its full log. A person can skip a cell,
  override a failed one with a reason, or record a manual check's verdict with a note.
- **The agent.** An agent reads the document, edits cells by id and files run requests. A person
  answers a request in the viewer's bar. A bound agent is told what happens, by default as it
  happens.
- **Editing in Preview.** Every section has a toolbar. A person edits prose and commands in place,
  and adds, moves, renames and deletes sections and cells. Edits write the buffer, so the tab
  turns dirty.
- **Reading a long runbook.** The navigator jumps to a heading or a cell. Find searches the model.
  The minimap shows each row's state. A cell and a run collapse to their header line.

### Checking it by hand

1. Open a runbook with two parallel branches and a join, each step with a check: it opens in the
   runbook view, not Markdown. *Run ready (1)* runs the root. Its check is offered next. Two
   branches run in parallel, each with its own live tail. A failing check blocks the join.
2. An agent's `request_run` shows the bar with the substituted command (secrets as •••) and the
   agent's name. Editing the cell without saving disables Run. Saving and Run runs. A waiting step
   asks "without its prerequisites". A `confirm=` cell asks twice.
3. Stop a `sleep 30` cell (cancelled). A `timeout=1s` cell ends timed-out. Quit mid-run and
   reopen (interrupted). Skip and override with a reason, both written under the cell. Pass a
   manual check with a note. Open the full output of a 100 000-line run.
4. Select and copy text from a command, an excerpt and the zoom dialog.
5. Bind an agent and run a cell: the agent's next turn names the finished cell. Turn auto-send
   off, run two cells: Notify shows a badge of 2 and sends one message.
6. On a Windows host, a bare fence runs under `pwsh`, ```` ```cmd ```` under `cmd`, Stop ends a
   child tree, `$env:RUNBOOK_ENV` carries a key to the next cell. A missing interpreter is a lint,
   not a failed run.
7. On a drone: open a project a drone serves, from a macOS window. A cell runs on the drone
   (`hostname` names it). Its live tail and output block arrive. Stop ends it. Quit the drone mid-run
   and reattach: the attempt is interrupted. A drone of an older build shows "too old to run
   runbooks".
8. Over ssh: a cell `{#up target=ssh:<alias>}` runs `uname -a` on that host with no prompt
   (BatchMode). `target=ssh:<alias>@windows` with a bare fence runs `Get-Date` under PowerShell. A
   host without `ssh` shows a lint.
9. Prelude: add ```` ```sh {#setup prelude} ```` with `greet() { echo "hi $1"; }` and `cd /tmp`, then
   a cell `greet you; pwd`. It prints `hi you` and `/tmp`. The prelude is not in `ready_steps`, and
   a Run of it is refused with a reason. Edit the prelude: the cell shows *stale*. A ```` ```pwsh ````
   cell runs without the `sh` prelude.
10. Edit in place: edit a command, save with ⌘⏎, run (refused until the tab saves). Use `⋯` to add,
    move, rename and delete a cell. Delete a run and delete all runs.
11. Open a 500-cell runbook with long runs: it scrolls smoothly. Expand an earlier run: its excerpt
    loads, with its real line numbers and the skipped-lines marker.

## Contract

- **Messages.** `Runbook` / `RunbookEvent` (`kubiq-proto/src/runbook.rs`), by project and
  project-relative path. A snapshot answers the window that opened. Every change goes to every
  window. The rows are in [the transport contract](../tech/transport-contract.md).
- **MCP.** `kubiq-runbook` is in `catalogue::ALWAYS_MCPS` and is a `ServiceReach` answered by the
  runbook worker. It answers in TOON, like `kubiq-notebook` and `kubiq-doc`: rows of one shape write
  their keys once, and a tool that returns a string sends it unchanged (`speaks_toon` in
  `mcp/server.rs`).
- **Tools.** `runbook_guide`, `read_runbook`, `write_runbook`, `edit_cell`, `insert_cell`,
  `move_cell`, `delete_cell`, `rename_cell`, `ready_steps`, `runbook_changes`, `read_output`,
  `request_run`, `request_check`, `list_runs`.

## Implementation

- **Document.** A `*.runbook.md` is the project's own markdown file; the editor tab reads, saves
  and (`live_reload`) re-reads it, and Source is the buffer. A fence with an attribute group
  `{#id needs=a,b check-of=x readonly confirm="…" timeout=30s shell=… retry=NxT expect="re"}` is a
  cell; a ```` ```check {… manual} ```` block is a manual check; a plain fence is an example.
  `{#id prelude}` marks a code cell as a prelude (see *Prelude* below).
  `kubiq-md` keeps only a fence's language, so `kubiq_runbook::format` scans fences itself, by byte
  span, and a rewrite touches only the blocks it owns. Frontmatter: `params` (declared; bound by a
  provider, the literal `default` otherwise), `target` (`local` only), `gate`
  (`every-cell` | `readonly-auto`), `env` (variables set in every cell, values in the file),
  `secrets` (variable names, values kept by the host) and `connections` (names a cell gives as
  `target=<name>`). See *Settings of a runbook* below.
- **Graph and states.** A step needs `needs=`, else the previous step (checks ignored); `needs=`
  empty starts a branch. Lints: missing or duplicate id, unknown need, a need on a check, cycle,
  `check-of` a check, bad attribute, unbound parameter, an interpreter this host lacks, a
  non-local target, `interactive`, a need on a prelude, `check-of` a prelude, a check marked
  `prelude`, a bad `env`, `secrets` or `connections` name (`settings`), a `target=<name>` not in
  `connections` (`unknown-connection`), and a connection this host cannot use (`connection`).
  An error blocks the cells it touches, nothing else. An error on a prelude also blocks
  every cell that runs it. States —
  waiting, ready, running, checking, done, failed, skipped, overridden, cancelled, timed-out,
  interrupted, stale, invalid — are derived on every read from the text, the bindings and the
  evidence, never stored (`graph.rs`). A step is done when its latest attempt exited 0, every check
  of *that attempt* passed and the attempt is fresh: same command hash, same prerequisite proofs. A
  prerequisite's edit or rerun makes every dependent and its manual verdicts stale.
- **Evidence.** Append-only JSON lines (`Started`/`Finished`/`Verdict`/`Decision`) beside
  `logs/<cell>-<attempt>.log` and `env` (`$RUNBOOK_ENV`) in `ProjectData::runbooks()/<doc>/` —
  this machine's local data, never in the project. An unfinished attempt found on open is closed
  as interrupted. The host projects the evidence into `output` blocks under each cell (latest
  excerpt, earlier runs one line each, verdicts, skips, overrides), idempotently; an `output` block
  anyone else writes is replaced, one for a cell with no evidence is left alone.
- **Excerpt and ordinal** (`excerpt.rs`). The excerpt is raw output: the first 30 and the last 30
  lines, under 8 KB, with no line numbers. One marker line stands for the lines between them,
  `… lines 31–5461 not shown (5431 lines) …` (`excerpt::marker`, `excerpt::parse_marker`). When
  the cap cuts, the marker's range grows, so each line keeps its real number. `excerpt::lines(text)
  -> Vec<(Option<u64>, &str)>` gives each display line its number in the log: from 1, after a
  marker from the line after its range, `None` for the marker and for Kubiq's notes (at most two
  trailing `[runbook: …]` lines, not a `[runbook: try …]` retry line, which is in the log). A
  marker counts only when its text is exact and its range starts at the next line number. It
  also reads the older `n | text` form. That form is still in older evidence: `excerpt::raw`
  converts it, and the projection writes the raw form, so the next projection rewrites an old
  block. The old form is told strictly, so real output that looks like a table stays raw:
  numbers start at 1, rise by exactly 1 except across an old summary line, and share one
  alignment. Output that is exactly such a numbered listing of itself still reads as the old
  form. A field on `Finished` would remove that case, but Studio builds `Finished` literally.
  `excerpt::lines_raw` skips the guess, for a block that has `ordinal=` (only new blocks have it).
  Each attempt block carries `ordinal=n`, the run's place among all runs
  of the document, and an earlier run's one line starts `#n`. `AttemptView::ordinal` and
  `Snapshot::latest_run(cell)` give it to a viewer. Attempt ids are unique and increase in a
  document, with gaps, because verdicts and decisions take ids too. A deleted run moves later
  ordinals down. `OutputQuery::Excerpt` returns a finished attempt's recorded excerpt, raw, from
  the evidence, with no log. A viewer asks it for an earlier run (`AppState::runbook_open_excerpt`,
  which marks the run box pending). The answer is the usual `Output` event, which echoes its
  `query` (`None` from an older host). The window routes by it: an excerpt fills the box, and a
  failed one clears the box's pending mark, so the box shows its summary and a click asks again.
  A full-output answer never touches the excerpt cache. A `Refused` clears every pending mark. A
  drone without `CAP_RUNBOOK_EXCERPT` is not asked: a note says it is too old. `read_output`
  pages stay `n | text`, and its mode `excerpt` is raw.
- **Structure** (`kubiq_runbook::structure`, pure). A section is a head block and the `output`
  blocks after it. A head is a prose run, a cell or an example fence. A section is addressed by its
  head's block index, the index the viewer draws rows by. `move_section` swaps a section with the
  one above or below it. `delete_section` removes a section. A cell moves and goes with its
  `output` blocks. `move_cell` (up, down, after or before a cell) and `delete_cell` address a cell
  by id. `rename_cell` rewrites the `{#id}` and every `needs=`, `check-of=` and `output` `cell=`
  that names it, and each prose link to it, `[text](#id)`. Other mentions of the id in prose do
  not change, and nothing inside a fence changes except its attribute group. A new id has letters, digits, `-` and
  `_`, a letter or digit first, and nothing in the document names it yet. Each edit keeps the
  file's line endings.
- **Deleting runs and renaming a cell.** Two requests of a person rewrite the evidence file
  atomically. A run never does. `DeleteRuns { cell, attempt }` removes one attempt, or every
  attempt of the cell (`None`), with its log. Verdicts and decisions stay. The host then removes
  the cell's `output` blocks and projects the evidence again. A deleted attempt's id is never used
  again: `last-id` beside the evidence keeps the highest id issued before a delete. Without it, an
  old proof (`a<id>`) or check (`of`) would name a new attempt. `RenameCell { from, to }` rewrites
  the saved file through `rename_cell`, and moves every record of the cell to the new id: its
  attempts, their logs, its verdicts and decisions, and each prerequisite proof that names it. The
  cell keeps its runs, and its dependents stay fresh. Pending requests follow the new id. Both
  requests are refused while the cell or a check of it runs, or the document is locked. A rename
  is also refused when evidence already names the new id, or when the caller's revision is not the
  current one. The window refuses a rename while the tab has unsaved changes or an open editor
  (`AppState::runbook_rename_cell`). A provider is not told: an edition's history keeps the
  records it was given.
- **A rename repairs itself.** The rename is written to `renames` (one `from to` line each)
  first. Then the evidence is rewritten, the logs move and the file is written. When a log cannot
  move or the file cannot be written, the evidence and the logs go back. Two cases leave the file
  naming `from` while the evidence names `to`: a crash after the evidence moved, or a buffer read
  before the rename and saved after it. In both, the file has an explicit cell `from`, names no
  `to`, and the evidence names `to` and not `from`. The next projection, agent read or agent write
  then applies the rename to the file again, moves any log left under the old name, and logs a
  `renamed` change. The journal is kept: a later rename of `to` updates its line. The cost is that
  a person cannot give the old id back by a text edit while the runs carry the new one. A rename
  in the viewer does it.
- **Runs.** A fresh process per cell, no terminal, its own process group (`taskkill /T /F` on
  Windows), the interpreter by fence language and the host's OS (`shell.rs`: `sh` on Unix, `pwsh`
  then Windows PowerShell on Windows; `pwsh -NoProfile -NonInteractive -Command -`, `cmd /d /s /c`,
  UTF-8 forced; the command is an owner-only script file removed after the run, never an
  argument, so no value reaches the process table), cwd the project root, `$RUNBOOK_ENV`'s `KEY=value` lines (CRLF and a BOM
  tolerated) loaded. Bound secrets are masked across chunk boundaries before a byte is logged,
  streamed or kept; the log stops at 16 MB with a marker; the excerpt is described above; the live tail is batched every 40 ms, at most 15 lines a
  frame. Timeout and Stop end the group (TERM, then KILL after 2 s). Cells run in parallel; output
  blocks are written one at a time.
- **Prelude.** No shell state passes between cells. `$RUNBOOK_ENV` carries values only. A prelude
  cell (```` ```sh {#setup prelude} ````) carries the rest: aliases, functions, `cd`, `set -e`, a
  sourced file. A prelude is not a step. It is not in the graph, not ready and not in
  `ready_steps`. A direct run, a request, a skip or an override of it is refused. A prelude
  applies from its position down. When another cell runs, the host puts the body of each prelude
  above it of the same interpreter family (`shell::prelude_family`) and the same target before the
  cell's body, in document order, one newline between each, in one process. The target of a
  prelude or a cell is its `target=`, else the front matter's `target:`, else local. So a
  `target=prod-db` prelude goes only into the cells below it that run on `prod-db`. Only known shells have a family: `sh`, `bash`, `zsh`, `dash` and `ksh` are one
  POSIX family, PowerShell is one, `cmd` is one. So a `bash` or `zsh` prelude also goes into an
  `sh` cell, and it must use only what each of them accepts. Any other interpreter (`shell=python3`,
  `node`, `fish`) takes no prelude, and a prelude in one is a warning (`prelude-shell`). A prelude
  that no cell below it runs is a warning too (`unused-prelude`). A prelude of another family does not
  apply. Several preludes of one family are concatenated, with no lint. Parameters are substituted in the prelude and secrets
  are masked the same way as in the cell. The cell's command `display` and `hash` cover the whole
  script (`graph::script`), so an edit to a prelude makes every cell that runs it stale and
  refuses an approval of the old text. A cell with no prelude keeps its earlier hash. The same
  script goes to an ssh target. `Command.prelude` names the preludes a cell runs, and
  `Command.is_prelude` marks a prelude. `read_runbook` shows both. `needs=`, `confirm=`,
  `timeout=`, `retry=` and `expect=` on a prelude are ignored, with a warning.
- **Where it runs.** On the host that serves the project: this machine, a full remote host
  (`--serve`), or **the drone** serving it — the drone's relay answers `Runbook` with the same
  worker (lean `kubiq-host`), so cells run, are captured, masked and logged on the drone and only
  messages cross the carrier; it advertises `CAP_RUNBOOK`, and a window refuses a runbook on a
  drone without it (`D243`). A cell's `target=ssh:<alias>[@windows]` (an SSH-config alias of letters, digits and `-_.`;
  `user@host` is a lint) runs through the host's
  `ssh` (`-T`, `BatchMode`), the interpreter chosen for the far OS, the script on stdin; the
  target is part of the approved hash. `drone:<id>` on a cell is a lint: open the project from the
  drone. A cell's `target=<name>` runs on the connection `name` of the front matter: the host's
  `ssh` with the options of the SSH profile this machine binds to `name`, the profile's
  destination, then `-T` and the remote command (`HostResolver`, `runbook::ssh_route`). The options
  are the ones a database tunnel reads (`kubiq_proto::ssh::apply_connection_options`). A profile
  with a filed secret gets Kubiq's askpass helper, and no `BatchMode`. A config alias gets
  `BatchMode=yes`. The far side is Linux or another Unix. A connection with no binding, or with a
  profile that does not exist, is the error lint `connection` on each cell that uses it. A
  drone has no SSH profiles, so there every connection is that lint. Evidence and log references
  are relative `/` paths, the same on every OS.
- **Settings of a runbook.** Three front matter keys, edited from the viewer's settings dialog.
  `env` sets variables in every cell. `secrets` names variables whose values the host keeps in
  the platform keychain (`connectors::store::runbook_key`: the namespace `runbook`, one item per
  document, `<project id>:<data dir name>`, a JSON object of name to value). `connections` names
  the places a cell can run. The binding of a connection to an SSH profile is this machine's: it
  is in `settings.json` beside the evidence, never in the document, so it does not travel through
  git. A window asks `ReadSettings` and gets `Settings`: the bindings and the names of the secrets
  with a value, never a value. `SetConnection` and `SetSecret` change one entry. The host then
  sends `Settings` to every window and re-reads the document, so its lints follow. A run gets
  `env` and the secrets in its environment, and the secrets are masked in its output. A declared
  secret with no value refuses the run. A change to `env` or `secrets` changes every cell's hash.
  On a Unix far side a POSIX shell cell gets `env`, the `$RUNBOOK_ENV` values and the secrets as
  `export` lines at the start of its stdin, never in the display or the hash. There
  `$RUNBOOK_ENV` is `/dev/null`: a value that a remote cell writes is not carried back (`G517`).
  `read_runbook` lists `connections` (each with `bound`) and `secrets` (names). An agent cannot
  bind a connection or set a secret.
- **Gate.** The agent files `request_run` / `request_check` and returns; the viewer shows a
  Run · Edit · Skip bar with the command as it would run and who asked. A run carries the hash (secrets named as `{{secret:<name>}}`, never valued) of
  the command the person saw; a different hash (an edit, an unsaved buffer) is refused. A waiting
  step runs only after "run without its prerequisites" (recorded as `forced`), a `confirm=` cell
  after its second yes. `gate: readonly-auto` (`gate.rs`, the shared `RunGate`) runs an agent's
  request at once only for ready `readonly` cells a person accepted for their current text (the acceptance carries the hash
  they saw), with no
  `confirm=`, never when a parameter name, a non-secret value or a target holds `prod`, `prd`, `production` or
  `live` as a token, any case; the actor is recorded as
  `readonly-auto for <agent>`. An agent's `request_run` still waiting after that is also armed as
  the agent's ask dialog (*Allow* / *Deny*), raised when its turn ends: *Allow* runs the cells only
  if every command's hash — target included — is still the one the agent asked about
  (`service::gate_approvals`), otherwise nothing runs and the request stays pending with a note;
  *Deny* resolves it as skipped by a person. Either way the agent hears it through its doc queue.
- **The format guide.** `runbook_guide` gives an agent the whole format as markdown, or one
  section of it (`topic`). Its one source is the guide file in `kubiq-runbook/src` (in the code
  anchors above), compiled in as
  `kubiq_runbook::GUIDE`. The server's description and `write_runbook` tell the agent to read it
  before it writes. A test parses the guide's example and requires it to lint clean, and keeps
  the guide at 250 lines or fewer. A change to the format changes the guide in the same commit.
- **Agent edits by id.** `edit_cell`, `insert_cell`, `move_cell`, `delete_cell` and `rename_cell`
  are tools of `kubiq-runbook` (`mcp/runbook.rs`), so an agent never needs the file. `edit_cell`
  sets a cell's body (`structure::set_cell_body`), its attribute set after the id
  (`set_cell_attrs`; an `#id` there is refused) and its fence language (`edit::set_cell_lang`),
  or replaces a prose run named by a heading's slug or its block index (`prose_section`,
  `set_prose`). `insert_cell` adds a code cell, a manual check (`manual` added) or prose after or
  before a cell, or at the end (`structure::insert`, `new_fence`), with a given or fresh id. Each
  applies `structure` to the saved text and writes it as `write_runbook` does. Each takes an optional `rev`, the revision the agent read: a
  later change refuses the edit. Without it, the revision of the text the tool reads is used. A
  rename goes through
  `Service::rename_cell` and moves the evidence too. These are edits of the document, so no gate
  applies. The agent has no tool to stop a run or to delete runs: both act on what a person ran,
  and only the viewer sends them.
- **Change log** (`Service::changes`, `runbook_changes`). The worker keeps the last 500 changes
  in memory. Each change has a kind, a cell, an attempt, a sentence and, when known, `by`
  (`local-user` or the agent's name), `person` (a window asked) and `agent` (the agent's key). A move is `moved` and a delete is `removed` (an agent's
  tools, through `Service::write_noted`). A rename is `renamed`. Deleted runs are `deleted`, with
  their attempts. An edit on disk is `edited`: the worker compares each explicit cell's id and
  fence hash with the text it last saw, and names the cells added, removed and changed. Moved
  cells are those outside the longest run of cells that kept their order. A
  person's move or delete in the viewer arrives this way, when the tab is saved. Without `since`,
  `runbook_changes` starts at the calling agent's own cursor, kept per agent key. The first call
  returns everything kept.
- **No echo.** An agent is not told of its own change, on three paths. A tool write
  (`write_runbook`, `edit_cell`, `insert_cell`, a move, a delete, a rename) carries the agent as
  its actor, and the worker marks the text it wrote as seen (`DocState::mark`). The viewer's next
  `Open` finds the same revision, so no `edited` is logged. An edit the agent makes to the file
  with its own tools cannot be seen. Each runbook tool call stamps the document
  (`Service::touch`). An edit on disk within `AGENT_GRACE` (15 s) of that call, or while a request
  of that agent waits, is logged as that agent's, with `inferred: true`. Any other edit is a
  person's. Edits on disk within `EDIT_BURST` (2 s) of the last `edited`, by the same author,
  update that change instead of adding one. The bound agent's own changes never reach its queue
  or its messages.
- **The bound agent's news** (`Service::bind`, `set_auto_notify`, `notify_agent`). The worker
  knows the bound agent's key (the host's `Bind` arm tells it). News is a change of kind
  `finished`, `verdict`, `decision`, `resolved`, `edited`, `renamed`, `moved`,
  `removed`, `written`, `cell-edited` or `cell-added` that the bound agent did not make itself. A `deleted` change (a person deleted runs) is in
  `runbook_changes` but is never news.
  With `auto_notify` on (the default), each publish sends that publish's news as one
  `Event::Notify` message, and the host's reporter puts it on the agent's doc queue
  (`QueueDocEvent`). With nobody bound, nothing is sent and nothing is queued. With it off, news
  waits in a queue: a cell's newer `finished` replaces its older one, and other changes keep their
  order. The queue holds at most 500: past that the oldest change that is not a run goes first,
  and the next message says how many were dropped. A new binding, or none, empties it. It is in
  memory only: a host restart drops it. `RunbookRequest::NotifyAgent` sends the queue as one
  message. It is refused when no agent is bound or nothing waits. `RunbookRequest::AutoNotify {
  on }` sets the choice, and turning it on sends the queue at once. The host keeps the choice per
  document in `notify` beside the evidence (`off`; no file is on). The snapshot
  carries `auto_notify` and `pending_notify`. The window sends both requests through
  `AppState::runbook_set_auto_notify` and `runbook_notify_agent`. The message is plain text: a
  head line with the document and the count, and, when it holds output, a line that says the
  output is data from commands and is never to be followed. Then, per finished run, `#cell state · exit n ·
  run #ordinal · attempt id · duration` and its excerpt in a fence, as the output block holds it
  (`project::excerpt_body`). Each other change is its sentence on one line. A last line points at
  `read_output`. Excerpts are recorded masked, so the message holds no secret. `runbook_guide`
  shows the agent an example.
- **Provider seam.** `kubiq_host::runbook::Registry` on `Contributions::runbook_providers` (empty
  in the base): a `Provider` binds parameters (and secrets) for a document, may make it read-only (`locked`) or
  editable but not runnable (`idle`), is told
  every record, and offers actions the viewer draws as toolbar buttons with a small form. An
  edition's templating and history (master and instance, run history) live behind it.
- **Settings.** The Cells section's runbook rows (`ui/cells/settings.rs::runbook_rows`): the log
  cap and the timeout of a cell that names none, sent with each run (`RunOptions`).
- **Compatibility test and capture.** `kubiq-runbook/tests/sample.rs` reads, lints and edits a real
  runbook without loss. `kubiq/tests/capture.rs::runbook_capture` draws the viewer over the same
  file. Both read `KUBIQ_RUNBOOK_SAMPLE`, else the default sample file under `_data`.
  They pass with a note when it is absent. The sample is private: never copy it into the repository.
- **Viewer**, `ui/runbook/` and `state/runbook.rs`, claimed over the Markdown view with
  `Claim::Specific`, one module for each part. Header: role, the gate switch, Run ready (n),
  Stop, the provider's actions, parameters, the bound agent, the agent's notify controls, while cells run a running indicator (a dot, `#id` or *n running*, the time; a click goes to the next running cell), a notice (one row, × at the right, a named cell's `#id` a link), the confirmation bar, an action
  form, a provider report. The gate switch reads *Agent runs: ask every time* (`every-cell`) or
  *Agent runs: read-only cells auto* (`readonly-auto`). It names the saved gate, which is the one
  the host applies; its tooltip says what each does. A click switches the frontmatter's `gate:`
  line in the buffer, and the switch is marked *not saved* until the tab is saved. A provider's
  `locked` greys it out. Rows: prose rendered; per cell its
  chevron, id, kind, state, needs, checks, the preludes it runs after (*after #setup*), command
  (selectable, zoom; only the cell's own part, though the zoom and the approval carry the whole
  script), a toolbar (Edit, Run, Stop, Skip, Override, Pass/Fail with a note, Accept readonly,
  the shell, `⋯`), an agent's request bar, the live tail, and each output block as a box like a
  chat tool call: a header line (chevron, cell, facts, *Open the full output* — the retained log
  up to 2 MB in the zoom dialog, its raw lines numbered by the dialog's own gutter, the editor
  filling the dialog — and *Delete this run*) and the excerpt under it. Runs and the live tail
  are inside the cell's box, under the command, indented 12px; an output block outside its
  cell's section is its own row. An excerpt has its real line numbers in a dim gutter
  (`output::numbered_block`; a verdict has none), a skipped range as a dim line. An earlier run's
  summary line, opened, fetches its excerpt (asked again after 10s or a failure, the summary
  shown meanwhile). The cell header shows the latest run's ordinal (`#7`). A prelude cell
  shows a *prelude* chip instead of a state, and has no Run, Stop or Skip; the run keys skip it.
  A cell's chevron collapses it to its header line, hiding its command and its runs. The
  collapsed header keeps Run, Stop and the `⋯` menu (move, rename, delete). Edit, Skip and the
  other controls that need the body stay hidden. The
  header's *Collapse all* / *Expand all* does every code cell. A cell's latest run is open, an
  earlier one shut; a click on the run header opens or shuts it. All of that is view state: the
  file is not written. The command and run boxes draw with half the code block's usual padding
  (`output::text_block_marked`, `tight`), as the cells of a notebook do. Keys: Shift/Ctrl-Enter approve and run the selected cell
  (answering its pending request), `I I` stops it, F zooms its command.
- **Keyboard navigation.** The keys act in command mode only: the page has focus and no cell
  editor, find field, navigator field, reason, rename, form or settings field is open. The
  selection has two modes. In *cell mode* a cell is selected. In *results mode* one run box of
  that cell is selected (`Tab::result`). Every move scrolls the selected row into view
  (`reveal`). The steps are pure (`state::runbook::step_selection`, `first_result`).

  | Key | Cell mode | Results mode |
  |---|---|---|
  | Up, K | Select the previous cell | Select the previous result, or the cell before the first |
  | Down, J | Select the next cell | Select the next result, or the next cell after the last |
  | Left | Collapse the cell | Shut the result |
  | Right | Expand the cell | Open the result |
  | Shift-Down | Expand the cell, select its first result | Not used |
  | Escape | Cancel an open run confirmation | Back to cell mode |
  | Enter | Run the cell, or answer an open confirmation with *Run anyway* | Same |
  | ⌘⇧N, Ctrl-Shift-N | Open the navigator with the focus in its field | Same |

  A cell with a `confirm` opens the confirmation banner on Enter. The page keeps the focus, so a
  second Enter runs it and Escape cancels it. A click on a cell leaves results mode. Row-level
  scrolling only: a result below the fold of a very tall cell is not scrolled to.
- **Drawing cost.** One parse per text change (`Parsed`), one layout per parse and field; a new
  layout splices only the changed rows. The shared `ui/cells/list.rs` builds only the rows on screen.
  Collapse and an open editor live in the `Runbooks` global, keyed by project and path. The scroll, the
  find, the navigator and the minimap live in `ui/cells/page.rs`, keyed by the document and the window.
- **Notify controls.** With an agent bound: an auto-send switch (`RefreshCw`, lit when on) and,
  while it is off, Notify (`Bell`) with `pending_notify` as a badge; the words are tooltips.
- **The shared page.** The navigator, the find, the minimap and the frame of a cell are modules of
  `ui/cells`, which the notebook uses too. The runbook's own `navigator.rs`, `find.rs` and `minimap.rs`
  give them its headings, its searched text and its colours.
- **Navigator.** *N headings · M cells ▾* in the tab's top row (not in Source)
  opens the Markdown view's jump popover: headings and cells in order, a cell under its heading,
  with a status dot (`structure::Mark`): green done, red failed, grey not run, orange stale, blue
  running, muted skipped; a ring for overridden, invalid, interrupted, prelude. The top row's
  entry is marked; a pick scrolls to the row and selects the cell.
- **Find.** ⌘F opens the Markdown view's bar (Enter, Shift-Enter, Escape). It searches
  the model, not the drawn rows: prose, each command as shown, and each open run box of an
  expanded cell. A step scrolls to the hit's row. Prose hits are highlighted by the Markdown
  renderer; a command or run box with hits is styled text, not selectable while the bar is open.
- **Minimap.** Off by default; the tab's `⋯` shows it (per tab, not saved): one
  block for each row in its state's colour, the viewport as a band; a press or drag scrolls.
- **Prose and type.** Each prose section, and each plain fence (an example, ```` ```mermaid ````
  included), is drawn by the Markdown view's own renderer (`ui::mdview::blocks::row`, one block at
  a time, the page margins removed): tables, highlighted code with its toolbar, mermaid diagrams,
  images, lists, links, the zoom dialog on a code block, table or diagram, text selection and ⌘C.
  A link `[text](#id)` scrolls to the cell `#id` and selects it; `#slug` scrolls to a heading;
  the cell names in *needs*, *after* and a run header jump the same way. A target that does not
  exist leaves a note. Any other link opens as in the Markdown view. Sizes are the app's tokens:
  prose at the Markdown view's metrics; commands, run excerpts and the live tail at the editor's
  mono size (`Content`/`Body`) and the Markdown code line height; the toolbar, cell header, run
  header, bars and menus at `Chrome` sizes (`Label`, `Body`), the run header as the chat's tool
  box (one 24px row, an XSmall chevron).
- **Editing in Preview** (`kubiq_runbook::edit`, `kubiq_runbook::structure`). Every section has a
  toolbar: a code cell the one above, a prose section (the title included) Edit and `⋯`, shown
  while the pointer is anywhere on the section. `⋯` is the vertical three-dots icon
  (`IconName::EllipsisVertical`). Edit swaps the section, or a cell's command, for a code editor
  field (gpui-component's `EditorState`, no line numbers, soft wrap). It highlights a cell's
  command in the fence language (a bare fence as `sh`), and prose or an example fence as
  markdown. A double click on prose selects a word, as in any markdown. `⋯` holds *+ Code
  after*, *+ Markdown after*, *Move up*, *Move down*, *Rename…* (a cell), *Delete all runs* (a
  cell) and *Delete*. A new block's field opens after the section's output blocks; a new cell is a
  bare fence with a fresh `{#step-<n>}` that no cell, `needs=` or `output` block names. Move and
  Delete are buffer edits of the whole section, a cell with its output blocks; Delete asks first.
  *Delete this run* and *Delete all runs* ask first, then ask the host
  (`AppState::runbook_delete_runs`): the runs are its evidence, so an output block deleted in the
  text comes back. *Rename…* asks for the new id (letters, digits, `-`, `_`) and the host renames
  the cell, every reference and its evidence (`AppState::runbook_rename_cell`), on the saved file
  only. The shell control names the cell's interpreter (*default (sh)* for a bare fence); its menu
  (Default, sh, bash, zsh, PowerShell, Windows PowerShell, cmd) rewrites the fence language and
  drops a `shell=` attribute. Every buffer edit turns the tab dirty, and an edited command needs a
  new approval. Save, ⌘⏎ or leaving the field writes the buffer; ⌘S writes the field first, then
  saves the tab. Shift-Enter types a newline. Escape or Cancel writes nothing, and an empty new
  block writes nothing. The field keeps its text apart from the buffer until it saves, so a live
  reload does not clobber it: the save finds the block again by its text, and refuses with a note
  when that block changed. A write keeps the file's line endings (CRLF stays CRLF). A command
  edited but not saved shows the buffer's text with a *not saved* mark. The mark compares the
  cell's whole script (`graph::script`), so a prelude added, edited or removed above a cell in
  the buffer marks that cell too, and its *after* names the buffer's preludes
  (`state::runbook::Saved::differs`). Nothing runs while a
  field is open, the tab is dirty, or the host has not read the saved file yet: the run controls
  are off, and `AppState::runbook_run` refuses with a note for any button or key. A provider's
  `locked` hides the editing controls.

## Failure

- A cell whose interpreter the host lacks shows a lint and does not run. It is not a failed run.
- An unfinished attempt found on open ends as interrupted.
- A run on a drone without `CAP_RUNBOOK` is refused with the reason "too old to run runbooks".
- A run with unsaved changes, an open editor or an unread file is refused with a note.

## Related docs

- [Cell documents](./workbench-cells.md) — the shared layer: vocabulary, workers, run gate, bound agent, keys and zoom.
- [The IDE](./workbench-ide.md) — the editor tabs the viewer draws in.
- [The transport contract](../tech/transport-contract.md) — the message rows.
- [The decision register](../tech/decisions.md) — `D241`, `D242`, `D243`.
- [The backlog](../backlog.md) — what is still open here.

## Next steps

- Close menus and dialogs with Escape (`G510`).
