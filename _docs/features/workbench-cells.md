---
id: feat-workbench-cells
title: Cell documents — notebooks and runbooks
kind: feature
status: draft
summary: The shared cell layer behind Jupyter notebooks (`.ipynb` on a native kernel) and runbooks (`*.runbook.md`, which have their own document) — the `kubiq-cells` vocabulary, the host workers that own each open document, the message families, the always-served MCP servers and their run gates, binding an agent to a document and the doc queue that tells it, the shared cell viewer with Jupyter's keymap, and the notebook with its local and Jupyter Server kernels, tables, charts, widgets, saving and the news for its bound agent.
read_when: you are changing a notebook or a runbook — the document model, a kernel or a cell run, a Jupyter Server, the run policy, an MCP tool, the bound agent, the cell viewer, its outputs (a table, a chart, a widget), the zoom dialog or the cell keymap
updated: 2027-01-01
verified: 2027-01-01
code_anchors: [crates/kubiq-notebook/src/table.rs, crates/kubiq-notebook/src/chart.rs, crates/kubiq-notebook/src/widgets.rs, crates/kubiq-notebook/src/server.rs, crates/kubiq-host/src/notebook/news.rs, crates/kubiq-host/src/notebook/server.rs, crates/kubiq/src/app/notebook.rs, crates/kubiq/src/app/notebook_outputs.rs, crates/kubiq/src/state/notebook_widgets.rs, crates/kubiq/src/state/notebook_charts.rs, crates/kubiq/src/ui/cells/page.rs, crates/kubiq/src/ui/cells/list.rs, crates/kubiq/src/ui/cells/frame.rs, crates/kubiq/src/ui/cells/find.rs, crates/kubiq/src/ui/cells/navigator.rs, crates/kubiq/src/ui/cells/minimap.rs, crates/kubiq/src/ui/notebook/actions.rs, crates/kubiq/src/ui/notebook/editing.rs, crates/kubiq/src/ui/notebook/header.rs, crates/kubiq/src/ui/notebook/outputs.rs, crates/kubiq/src/ui/notebook/table.rs, crates/kubiq/src/ui/notebook/chart.rs, crates/kubiq/src/ui/notebook/widgets.rs, crates/kubiq/assets/web/plotly/app.js, crates/kubiq-cells/src/lib.rs, crates/kubiq-cells/src/process.rs, crates/kubiq/src/state/explorer/templates.rs, crates/kubiq/src/ui/cells/settings.rs, crates/kubiq-notebook/src/lib.rs, crates/kubiq-notebook/src/nbformat.rs, crates/kubiq-notebook/src/doc.rs, crates/kubiq-notebook/src/env.rs, crates/kubiq-notebook/src/wire.rs, crates/kubiq-proto/src/notebook.rs, crates/kubiq-host/src/notebook/mod.rs, crates/kubiq-host/src/notebook/kernel.rs, crates/kubiq-host/src/env_resolver.rs, crates/kubiq-host/src/cells.rs, crates/kubiq-host/src/mcp/notebook.rs, crates/kubiq-host/src/plan/queue.rs, crates/kubiq/src/ui/cells/mod.rs, crates/kubiq/src/ui/cells/zoom.rs, crates/kubiq/src/ui/cells/keys.rs, crates/kubiq/src/ui/notebook/mod.rs, crates/kubiq/src/state/notebook.rs]
depends_on: [feat-workbench-ide, tech-transport, tech-architecture]
---

# Cell documents — notebooks and runbooks

## Purpose

Two kinds of document are made of cells that run: a **notebook** — a Jupyter `.ipynb` whose code
cells run on one persistent kernel, outputs saved in the file — and a **runbook** — a markdown
`*.runbook.md` whose fenced cells run as fresh processes, with an evidence log. They keep opposite
state models on purpose (a kernel's hidden state against a reproducible log), and share everything
else: the vocabulary, who owns the document, how a window and an agent reach it, how an agent's
run is gated, who is told when something happens, how a cell and its output are drawn, zoomed and
driven from the keyboard. This document states the shared layer once and the notebook. The
runbook has [its own document](./workbench-runbooks.md). Both open in the IDE's editor tabs ([the IDE](./workbench-ide.md)).

## Behaviour

- **Opening.** A `.ipynb` opens in the Notebook viewer, a `*.runbook.md` in the Runbook viewer.
  The host reads the document; a notebook has no size cap (a file full of plots opens whatever its
  size).
- **One document, many viewers.** Two tabs, two windows and any number of agents work on the same
  cells. An edit from any of them reaches every open view at once. An agent's edit is marked with
  the agent's name on the cell (the origin badge); a cell a person is typing in is never
  overwritten under the cursor.
- **Running.** A person runs a cell from its row or the keyboard. Outputs stream into the row as
  they arrive, for every viewer, whoever asked for the run. A cell shows its run state by colour:
  queued, running, ok, error, stopped, stale, or *waiting for you* (an agent's run held for a yes).
  **Stale** marks a cell whose source changed since it ran, or that ran before a cell above it ran
  again — a mark, never a block.
- **Agents.** Every hosted agent can read, edit and run cells through the kind's MCP server
  (`kubiq-notebook`, `kubiq-runbook`), served to every agent whatever its definition names. An
  agent's run passes the document's **run gate**; under the default it becomes a question —
  *Allow*, *Allow for this session*, *Deny* — both in the viewer's header and as the agent's own
  ask dialog, raised when its turn ends; the first answer wins, and the agent is told it is
  pending meanwhile. **An approval covers the code it showed**: a notebook question records each
  cell's source, *Allow* runs only if every cell still holds it (otherwise the question stays open
  with a note), an approved run whose cell is edited before it starts does not run, and an agent
  cannot edit a cell while a run of it waits. *Allow for this session* covers the asking agent
  alone, until the kernel ends for any reason.
- **Nothing in the project runs on opening it.** A notebook lists the project's own interpreters
  by path; they are run (to probe for `ipykernel`, or `uv python find`) only after *Detect
  kernels*, a consent that lasts for the host's run. Picking a kernel runs that one. Without the
  consent a run with no kernel asks for a pick rather than starting a default.
- **The bound agent.** The header's *Bound* control picks which of the project's agents is *told*
  about the document — binding never limits who may use it. *New agent…* there opens the new-agent
  dialog and binds the agent it starts. A question a person asks about a cell,
  a run they approved or declined, and a run the agent asked for finishing are queued for the bound
  agent and delivered at its next turn boundary, in the same one prompt as its annotated documents'
  comments (`D207`).
- **The bound agent's news.** A person's finished runs and edits in a notebook are news for the
  bound agent. The news waits in a queue, and *Notify* in the header sends all of it in one message.
  The switch beside it sends the news as it happens. It is off by default, and each notebook keeps
  its own setting. With the switch on, edits wait until no cell changed for 10 seconds. An agent
  never receives news of its own changes.
- **Outputs.** Text (stdout, stderr, `text/plain`, tracebacks) is drawn with ANSI codes removed
  and `\r` progress lines collapsed, selectable and copyable in place. PNG, JPEG, GIF and SVG draw
  as images. `text/markdown` renders. HTML with no other form shows its text. Any other rich type
  shows a placeholder that names its MIME types beside its plain text. No HTML or script of a
  notebook runs.
- **Tables.** A data frame draws as a grid. A click on a header sorts up, then down, then stops the
  sort. A field filters the rows. *Copy* gives tab-separated text, and the zoom button opens the
  grid at full size. A line gives the size of the data frame, and says when the kernel printed only
  a part of it. The sort and the filter act on the printed rows only.
- **Charts.** A Plotly figure shows a card with its title, its traces and the picture that the
  output carries, if there is one. *Open chart* draws the interactive chart in a tab of its own, in
  the colours of the theme. A new run of the cell updates an open tab. A chart on a map shows a
  notice instead of the map, because its outlines are on the internet.
- **Widgets.** The controls of `ipywidgets` draw in the output and move the models in the kernel:
  sliders, fields, choices, buttons, progress bars, text, layouts, tabs and `Output`. A control moves
  at once, and every window shows the new value. *Play*, *DatePicker*, *ColorPicker*, *FileUpload*
  and *Image* are not drawn. A control whose kernel ended says so and shows its plain text.
- **Zoom.** Every text output carries a zoom button; an image zooms on a click; `F` zooms the
  selected cell's outputs (or its source when it has none). The dialog fills most of the window:
  text in a read-only editor with line numbers, find, selection and copy, *Copy all* in its header;
  an image fitted to the window. Esc, ×, or a click outside closes it.
- **The cell viewer.** Both kinds draw in the same page: a header, one box for each cell with its
  results inside, prose sections as in the Markdown view, a find bar, a navigator and a minimap. A
  notebook cell has a toolbar and a `⋯` menu: run above, run from here, add, move, duplicate, copy,
  cut, paste, change the type, clear the outputs, ask the bound agent, delete.
- **Typing in a notebook.** One cell editor is open at a time in a window. Enter, a click in the
  code or a double click on markdown opens it. Typed text goes to the host about 300 ms after the last
  key, and before each action that runs, saves, changes or sends cells. If somebody else changes the
  open cell, the field keeps the typed text. A note then offers *Keep my text* and *Use the new text*.
- **The notebook clipboard.** Copy, cut, paste and duplicate take the whole cell with its outputs.
  Each window has one clipboard, and all its notebooks share it.
- **Saving.** ⌘S on the tab writes the document through the host. A notebook is written the way
  Jupyter writes it, and an unedited notebook re-saves byte for byte, whichever tool wrote it. A save
  compares the file with the version that Kubiq last read or wrote. If they differ, nothing is
  written, and the header shows *The file changed on disk.* with *Reload* and *Overwrite*. *Reload*
  asks first, because it drops the unsaved edits. A tab with unsaved edits shows the dot, and its close
  opens the same dialog as a text file. *Discard* reloads the file, also for every other window.
- **Jupyter Server.** *Jupyter Server…* in the kernel list takes an address and a token, and lists
  the kernels of that server. A dialog names the server before the first run there. The address must
  be HTTPS, or HTTP for a server on the host's own machine. The host keeps the token in memory until it
  exits, and sends it to that server only. A lost connection ends the kernel for the notebook.
- **Stopping the kernel.** *Shut down the kernel* ends the kernel list, and asks first while a cell runs.
  The close of a tab leaves the kernel. The close of the last window that opened the notebook
  stops it, unless a run is active.
- **Creating one.** The explorer's right-click offers *New file*, *New folder*, the drawings,
  *New notebook* and *New runbook* — flat while there are at most four *New* entries, folded into
  *New ▸* beyond that (today six, so folded). A typed entry asks for a name seeded `Untitled.ipynb`
  (`Untitled 2.ipynb` when taken), writes a valid empty document, and opens it in its viewer.
- **Preferences.** Settings › System › *Cells*: the agent policy a new notebook starts with, saving
  notebooks without outputs, how many lines of a text output a cell draws; the runbook's rows
  follow.
- **Outside changes.** A clean document re-reads a file changed on disk, keeping each cell's state
  by id. A document with unsaved edits keeps them and says that the file changed. The host checks an open
  notebook once a second, also while its kernel prints.

### Keyboard

One key context, `CellsView`, for both kinds; Jupyter's keys, so muscle memory transfers.
**Command mode** (Esc; the list has focus) and **edit mode** (Enter; a cell's editor has focus):
letters act on cells only in command mode, so an editor never loses a key.

| Keys | Does |
|---|---|
| Shift-Enter | Run, select the next cell (adds one at the end). Edit mode too |
| Ctrl/Cmd-Enter | Run in place. Edit mode too |
| Alt-Enter | Run, insert a cell below. Edit mode too |
| Esc | Edit mode: command mode. Command mode: leave the results |
| Enter | Notebook: edit the selected cell. Runbook: run it |
| J, K, ↑, ↓ | Next / previous cell, or result in results mode |
| ←, → | Collapse / expand the cell, or the selected result |
| Shift-↓ | Enter results mode: select the first result of the cell |
| F | Zoom the selected result, else the cell's outputs or source |
| I, I | Interrupt (runbook: Stop) |
| Ctrl/Cmd-F | Find in the document |
| Ctrl/Cmd-Shift-N | Open the navigator |
| Ctrl/Cmd-S | Save |
| A / B | Notebook: insert above / below |
| D, D | Notebook: delete the cell |
| M / Y / R | Notebook: change to markdown / code / raw |
| C / X / V / Shift-V | Notebook: copy / cut / paste below / paste above |
| Shift-D | Notebook: duplicate the cell |
| Alt-↑, Alt-↓ | Notebook: move the cell. Edit mode too |
| Z / Shift-Z | Notebook: undo / redo the last cell operation |
| O | Notebook: hide or show the outputs |
| 0, 0 | Notebook: restart the kernel |

For a runbook the run keys approve or run per its gate: still a human key press, and `confirm=`
still asks. Its own rules are in [Runbooks](./workbench-runbooks.md). Inside a field, a slider or a
table of an output, the letters and the arrows are not commands.

### Checking it by hand

The tests drive the viewer with a fake host. These checks need a real window, kernel or server.

1. Open a JupyterLab-saved, a VS Code-saved and a Colab-saved `.ipynb`; save each untouched; `git
   diff` shows nothing.
2. Open a notebook over 2 MiB (a few large plots): it opens, scrolls and saves.
3. Open a notebook in a fresh clone: nothing in the project runs (no `python` process) until
   *Detect kernels*. Pick a kernel from the header: the project's `.venv` is first; a uv project without `ipykernel`
   shows the three offers, and *Run without installing* starts a kernel with nothing written.
4. Shift-Enter through `print(1+1)`, `40+2`, a PNG display, `1/0`, `input("x? ")`: outputs, the
   count gutter, the error in danger colour, the inline prompt.
5. `import time; time.sleep(30)` then I, I: the run ends as stopped; 0, 0 restarts; *Restart and
   run all* reruns top to bottom.
6. Edit a cell above one that ran, run it: the one below shows *stale*.
7. Select text in an output and copy it; zoom a 5 000-line output: line numbers, find, Copy all,
   Esc closes; click a plot: it fits the window.
8. With the policy on *ask*, have an agent call `run_cells`: the header asks; *Allow for this
   session* lets its next run through until a restart; *deny* refuses.
9. Bind an agent; ask about a cell; approve its run: the agent receives one prompt carrying both.
10. Two windows on one notebook: an agent's edit appears in both, the badge names the agent, the
    cell being typed in keeps its cursor.
11. Every key in the table above, in command and in edit mode; typing `a`, `d`, `0` into a cell
    types them.
12. Cross-OS: the UI on macOS attached to a host on Windows — a `Scripts\python.exe` venv is found,
    interrupt stops a run, the kernel's connection file sits under that host's config root.
13. Right-click the empty explorer, a folder and a file: *New ▸* lists New file, New folder, the
    drawings, New notebook, New runbook; *New notebook* twice gives `Untitled.ipynb` then
    `Untitled 2.ipynb`, each opening in its viewer with one empty cell.
14. Settings › System › *Cells*: set the notebook policy to *deny*, open a new notebook — an
    agent's `run_cells` is refused; tick *Save without outputs*, save — the file has no outputs and
    the open notebook still shows them; pick 100 lines — a long output folds after 100.
15. Under *ask*, an agent's `run_cells` raises the ask dialog when its turn ends; *Allow* runs the
    cells and the header's question disappears; answering in the header first leaves the dialog
    with nothing to do.
16. *Bound* › *New agent…*: start one from the dialog — the chip names it without a second pick.
17. On a Windows host: interrupt a `time.sleep(30)` cell (the `JPY_INTERRUPT_EVENT` path), and
    Restart a kernel that started a child process — no orphan python remains.
18. Edit a cell, change the file in another editor, then save: nothing is written and the bar shows.
    *Overwrite* writes the notebook. Repeat with *Reload*: the dialog asks, then the file's cells show.
19. Show a pandas data frame of 1 000 rows: sort a column, filter, copy, open the full-size view.
    Type `a`, `d`, `0` in the filter: no cell changes.
20. Show a Plotly figure and press *Open chart*: the chart moves and zooms in its tab. Change the
    theme: the colours follow. Run the cell again with other data: the tab follows.
21. Show an `IntSlider` with an `observe` callback that writes to an `Output` widget. Drag it: the
    output follows. Restart the kernel: the control says that it needs a running kernel.
22. Start `jupyter server` with a token. Connect from *Jupyter Server…*, run a cell, interrupt one.
    Stop the server: the kernel shows *stopped* with the reason.
23. Bind an agent, run a cell and edit another: the bell counts two. *Notify* sends one message.
24. Open a notebook of 500 cells: it scrolls without a stop, and find, navigator and minimap reach
    cells that are off the screen.

## Contract

- **Shared vocabulary**, `kubiq-cells`: `Origin` (human, `agent:<id>`, disk), `RunStatus`,
  `RunState` (a row's state), `RunMarks` (staleness), `CellDocument` (cells in order, their
  source and kind), `RunGate` / `GateDecision` (run, ask, refuse), `DocEvent` (an event for the
  bound agent) — re-exported through each kind's message records.
- **Messages.** One pair per kind, by project and project-relative path: `Notebook` /
  `NotebookEvent` (`kubiq-proto/src/notebook.rs`) and `Runbook` / `RunbookEvent`. A snapshot answers
  the window that opened; every change goes to every window. A widget crosses as its own event, and a
  window that opens later receives the live models. `QueueDocEvent` — from a window or
  from the host's own workers — puts a `DocEvent` on the bound agent's doc queue. The rows are in
  [the transport contract](../tech/transport-contract.md).
- **MCP.** `kubiq-notebook` and `kubiq-runbook` are in `catalogue::ALWAYS_MCPS`; each is a
  `ServiceReach` answered by its worker on a thread of its own. `read_output` of `kubiq-notebook`
  pages through the full text of one output by cell and number: `head`, `tail` (the default), `range`
  or `grep`, at most 64 KiB in one call. `mime` selects another text type of a rich output.
- **TOON results.** `kubiq-notebook`, `kubiq-runbook` and `kubiq-doc` send object and array results
  as TOON (`toon-format`) instead of JSON. Rows of one shape write their keys once. A tool that
  returns a string sends it unchanged. `speaks_toon` in `mcp/server.rs` lists the three servers.
  Every other server still answers in JSON.

## Implementation

- **Shared, host.** `kubiq-host/src/cells.rs` holds `CellExecutor`, the shape of what runs a cell
  (the notebook's kernel implements it; a runbook runs cells in parallel processes and keeps its
  own service). `kubiq_cells::process` (feature `process`) starts a cell's process as a group and
  interrupts or kills it as one: a process group and signals on Unix; on Windows a Job object
  (tree kill), `CTRL_BREAK_EVENT`, and for a Jupyter kernel the inheritable event handed over in
  `JPY_INTERRUPT_EVENT`. An agent's gated run is also armed as its `ask_user_question` dialog
  (`Message::ArmCellGate`); the coordinator hands the answer to the document's worker
  (`decide_cell_gate`). The doc queue (`plan/queue.rs`, `DocQueue::push_event`) carries document events
  beside comment threads; the coordinator's `QueueDocEvent` arm queues and delivers.
- **Shared, interface.** `ui/cells/` holds the page that both viewers draw in. A viewer gives it rows
  and keeps its own model.

  | Module | Holds |
  |---|---|
  | `page` | `Page`, what one window keeps of one document: the list, the selections, the find, the navigator, the minimap |
  | `list` | The virtualised body (`gpui::list`): only the rows on screen are built, and only changed rows are measured again |
  | `frame` | The cell's box, a result's box, the toolbar buttons, a prose section, the running indicator, the notice |
  | `find`, `navigator`, `minimap` | ⌘F over the viewer's rows, the jump popover, and the strip of row colours |
  | `keys` | `CellsView`, the actions, and the one key table. Its bindings come after `gpui_component::init` |
  | `zoom` | The dialog, one `Global`, drawn last by the viewer that hosts it |
  | `output` | The selectable text block, the highlighted code block, the image cache, markdown, the placeholder |
  | `agent` | The bound-agent control and the notify controls |
  | `settings` | The *Cells* section (`state::cells::CellsSettings` in the interface's settings) |

  `run_chip` gives the colour of a run state. The explorer's typed *New* entries are
  `state::explorer::templates`.
- **Environment resolver**, `kubiq-host/src/env_resolver.rs` over `kubiq_notebook::env`: which
  interpreter runs code for a file. `.venv/` then `venv/` walking up to the project root (`bin/python`
  or `Scripts\python.exe`), then uv (`pyproject.toml` + `uv.lock` → `uv python find`, bounded at
  5 s), then the machine's Jupyter kernelspecs (listed, never written); a manual pick. The machine's
  folders follow Jupyter's order: `JUPYTER_PATH`, the environment that the host runs in, the user, the
  system. With consent, the kernelspecs inside a project environment are listed too.
  `KernelSpec::launch_argv` fills `{connection_file}` and `{resource_dir}`, the folder of the
  `kernel.json`. The `import ipykernel` probe is cached per interpreter. A kernelspec is synthesised
  (`<python> -m ipykernel_launcher -f {connection_file}`); a uv project lacking `ipykernel` also gets
  `uv run --no-sync --with ipykernel …`. Nothing is installed without a click (`EnvAction`).

### The notebook

- **Engine**, `kubiq-notebook` (a leaf): `json` keeps key order and number text so a file prints
  back in its writer's style (indent width read off the file, sorted keys kept sorted, new keys
  appended to an unsorted object); `nbformat` keeps each cell's raw object and overwrites only the
  fields it owns; ids minted for pre-4.5 files are written, with `nbformat_minor` raised to 5, only
  once the notebook is edited; `doc` holds id-addressed `CellOp`s, the notebook undo and redo stacks (a
  person's typing is the cell editor's own history; an agent's source edit is one notebook step),
  run marks and reload by id; `wire` is the Jupyter message (HMAC-SHA256) and ZMTP 3.0 framing.
  `html` reads HTML as tokens and runs nothing. `table` and `chart` take a data frame and a Plotly
  figure from it, or from their JSON types. `widgets` holds the live models of a kernel. `server`
  frames the same message for a Jupyter Server's WebSocket.
- **Kernel**, `kubiq-host/src/notebook/kernel.rs`: Kubiq's own client of the wire protocol over
  blocking loopback sockets (`zmtp.rs`), a reader thread per channel (`D239`). Connection file at
  `<config root>/runtime/kernels/kernel-<id>.json`, mode 0600, swept at start; the argv in its own
  process group, cwd the notebook's folder; ready is a heartbeat plus `kernel_info_reply` with iopub
  proven live; interrupt is SIGINT to the group, else `interrupt_request`; shutdown asks on control,
  waits 3 s, kills. The `kernel_info_reply` names the language, which highlights the code cells. A
  cell that ends in an error after an interrupt is *stopped*, whatever the kernel names the error.
- **Jupyter Server**, `kubiq-host/src/notebook/server.rs`, behind the `jupyter-server` feature (part
  of `full`; `server_none.rs` stands in without it). REST starts, interrupts and deletes the kernel,
  and one thread owns one blocking WebSocket for its channels. The token goes in the `Authorization`
  header only, never into an address, an error or a log line. Redirects are not followed. A kernel
  that Kubiq started is deleted when the notebook leaves it. A connection that is silent for 90 s
  ends, and nothing reconnects it. Without a token, Kubiq sends one random value as the `_xsrf` cookie
  and as `X-XSRFToken`, which satisfies the server's check. A server with a password login refuses the request.
- **Worker**, `kubiq-host/src/notebook/mod.rs`: documents keyed by (project, path), at most one
  kernel each; kernel output applied in batches; a run queue per document; the per-notebook agent
  policy (`ask`, `allow`, `deny`) in the project's `local/notebook-policy.json`; the bound agent; a
  clipboard for each window. `save` compares a digest of the file's bytes, not its time. `check_disk`
  runs by the clock once a second, and not only when the worker is idle. An open document follows a
  rename or a move made in Kubiq, with its edits and its kernel. Each run gets its `Done` before the
  `Kernel` event that ends its kernel. Another kernel ends the current run and keeps the queue.
- **News**, `notebook/news.rs`: the auto-send switch is in `local/notebook-notify.json`. The queue
  holds 500 items, with one line of changes and the latest run for each cell. A message carries at most
  8 000 bytes of one run's outputs, and 48 000 bytes of all. A new bound agent starts with an empty queue.
- **Widgets.** The worker gives each comm message to `kubiq_notebook::widgets`, which merges the changes
  of a model in each batch. A model holds at most 1 MiB, all the models of a kernel 64 MiB, and a kernel
  20 000 models. Binary buffers are dropped. Models live as long as the kernel and are not written to the
  file. `state/notebook_widgets.rs` turns a model into a `Control`. It holds a moved value for 900 ms
  against a late answer, and sends a drag at most each 60 ms. `ui/notebook/widgets.rs` draws it.
- **Viewer**, `ui/notebook/` and `state/notebook.rs`: a contributed viewer the base
  registers, drawing from its own mirror of the host's cells, never the tab's buffer; ⌘S routes to
  the host (`AppState::save_file`). `Tab` is the mirror that the windows of the process share, and `View`
  is what one window has of it. Each window sends `Open`. The host answers with a snapshot, then the
  widgets, the open questions, the live runs, the stdin prompt and the conflict. `app/notebook.rs` sends the typed text (`TYPING_PAUSE`).
  `needs_typed_text` lists the requests that the text goes before. `actions.rs` answers the keys with the
  verbs of `menu.rs`, and `editing.rs` holds the one open editor.
- **Outputs**, `ui/notebook/outputs.rs`: one `Store` keeps what an output was read into, so a row that
  scrolls away loses nothing. `table.rs` draws the grid: at most 20 000 rows, 500 columns and 400 000
  cells, with 32 MiB of text in all. A figure counts 50 trace types by name, and the others as `other`. The key context `CellsControl` turns off the plain command keys inside an output's fields. **Add each
  new plain command key to its list** in `outputs::key_bindings`, or the key acts on cells while a person
  types in a field.
- **Charts**, `ui/notebook/chart.rs` and `app/notebook_outputs.rs`: the tab is the extension panel
  `kubiq.chart`, over the web tenant `plotly` (`D104`). The library is `plotly.js-strict-dist-min` 4.4.0,
  which needs no `unsafe-eval`. The local host downloads it at the first *Open chart*. Only the data, the
  layout and the frames of a figure cross (`ToChart`). The page's policy names no remote origin.
- **Tests.** `kubiq/tests/notebook.rs` and `notebook_outputs.rs` drive the viewer, and
  `kubiq-host/src/notebook/tests.rs` the worker. `kubiq-host/tests/notebook_kernel.rs` runs a real kernel
  and a real Jupyter Server. `kubiq-app/tests/notebook_kernel.rs` joins the window state, the host and a
  real kernel. Both are ignored, and need `KUBIQ_TEST_PYTHON`.

## Failure

- A kernel that will not start, or dies, shows *stopped* with the last of what it printed; queued and
  running cells end as stopped.
- A Jupyter Server that refuses the address or the token, or that does not answer, gives a notice with
  the reason. A connection that ends stops the kernel, and a new start makes a new kernel.
- A widget that is above a limit is not kept, and the host logs it.
- A chart library that does not download, or a figure that plotly.js refuses, leaves the reason, the
  figure's plain text and *Try again* in the tab. The card in the notebook does not change.
- A run with no kernel starts the default candidate; with none that has `ipykernel`, the header
  says so and offers the choices.
- An unparseable notebook opens nothing and says why; a project served by a drone answers that
  kernels run on the host's own machine.
- An agent run under `deny`, or an interrupt or restart under anything but `allow`, is refused
  with the reason.

## Related docs

- [Runbooks](./workbench-runbooks.md) — the runbook kind: format, graph, evidence, viewer and agent tools.
- [The IDE](./workbench-ide.md) — the editor tabs these viewers draw in, `D204`'s viewer seam.
- [The transport contract](../tech/transport-contract.md) — the message rows.
- [The decision register](../tech/decisions.md) — `D239`, `D240`, `D241`, `D242`, `D243`.
- [The backlog](../backlog.md) — what is still open here.

## Next steps

- Completion and inspection from the live kernel.
- An idle timeout for a kernel that no window shows.
- The widgets that are not drawn, and the output of a callback with no `Output` widget.
- The notebook-pin and project-kernel rows of the resolver, with `D230` trust.
- Command-palette entries *New notebook* / *New runbook*.
