---
id: feat-workbench-cells
title: Cell documents — notebooks and runbooks
kind: feature
status: draft
summary: The shared cell layer behind Jupyter notebooks (`.ipynb` on a native kernel) and runbooks (`*.runbook.md`, which have their own document) — the `kubiq-cells` vocabulary, the host workers that own each open document, the message families, the always-served MCP servers and their run gates, binding an agent to a document and the doc queue that tells it, the cell viewers with their zoom dialog and Jupyter's keymap, and the notebook.
read_when: you are changing a notebook or a runbook — the document model, a kernel or a cell run, the run policy, an MCP tool, the bound agent, the cell viewer, its outputs, the zoom dialog or the cell keymap
updated: 2026-12-08
verified: 2026-12-08
code_anchors: [crates/kubiq-cells/src/lib.rs, crates/kubiq-cells/src/process.rs, crates/kubiq/src/state/explorer/templates.rs, crates/kubiq/src/ui/cells/settings.rs, crates/kubiq-notebook/src/lib.rs, crates/kubiq-notebook/src/nbformat.rs, crates/kubiq-notebook/src/doc.rs, crates/kubiq-notebook/src/env.rs, crates/kubiq-notebook/src/wire.rs, crates/kubiq-proto/src/notebook.rs, crates/kubiq-host/src/notebook/mod.rs, crates/kubiq-host/src/notebook/kernel.rs, crates/kubiq-host/src/env_resolver.rs, crates/kubiq-host/src/cells.rs, crates/kubiq-host/src/mcp/notebook.rs, crates/kubiq-host/src/plan/queue.rs, crates/kubiq/src/ui/cells/mod.rs, crates/kubiq/src/ui/cells/zoom.rs, crates/kubiq/src/ui/cells/keys.rs, crates/kubiq/src/ui/notebook/mod.rs, crates/kubiq/src/state/notebook.rs]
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
  alone, until the kernel restarts.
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
- **Outputs.** Text (stdout, stderr, `text/plain`, tracebacks) is drawn with ANSI codes removed
  and `\r` progress lines collapsed, selectable and copyable in place. PNG, JPEG, GIF and SVG draw
  as images. `text/markdown` renders. An HTML table falls back to its `text/plain`; any other rich
  type shows a placeholder naming its MIME types beside its plain text.
- **Zoom.** Every text output carries a zoom button; an image zooms on a click; `F` zooms the
  selected cell's outputs (or its source when it has none). The dialog fills most of the window:
  text in a read-only editor with line numbers, find, selection and copy, *Copy all* in its header;
  an image fitted to the window. Esc, ×, or a click outside closes it.
- **Saving.** ⌘S on the tab writes the document through the host. A notebook is written the way
  Jupyter writes it, and an unedited notebook re-saves byte for byte, whichever tool wrote it.
- **Creating one.** The explorer's right-click offers *New file*, *New folder*, the drawings,
  *New notebook* and *New runbook* — flat while there are at most four *New* entries, folded into
  *New ▸* beyond that (today six, so folded). A typed entry asks for a name seeded `Untitled.ipynb`
  (`Untitled 2.ipynb` when taken), writes a valid empty document, and opens it in its viewer.
- **Preferences.** Settings › System › *Cells*: the agent policy a new notebook starts with, saving
  notebooks without outputs, how many lines of a text output a cell draws; the runbook's rows
  follow.
- **Outside changes.** A clean document re-reads a file changed on disk, keeping each cell's state
  by id; a document with unsaved edits says the file changed and keeps the edits.

### Keyboard

One key context, `CellsView`, for both kinds; Jupyter's keys, so muscle memory transfers.
**Command mode** (Esc; the list has focus) and **edit mode** (Enter; a cell's editor has focus):
letters act on cells only in command mode, so an editor never loses a key.

| Keys | Does |
|---|---|
| Shift-Enter | Run, select the next cell (adds one at the end). Edit mode too |
| Ctrl/Cmd-Enter | Run in place. Edit mode too |
| Alt-Enter | Run, insert a cell below. Edit mode too |
| Esc / Enter | Command mode / edit the selected cell |
| A / B | Insert above / below |
| D, D | Delete the cell |
| M / Y / R | Markdown / code / raw (runbook: prose / cell) |
| J, K, ↑, ↓ | Previous / next cell |
| C / X / V | Copy / cut / paste a cell |
| Z | Undo the last cell operation |
| I, I | Interrupt (runbook: Stop) |
| 0, 0 | Restart the kernel (notebook only) |
| O | Hide or show the outputs |
| F | Zoom the cell's outputs or source |
| Ctrl/Cmd-S | Save |
| ←, →, Shift-↓, Ctrl/Cmd-Shift-N | Runbook only: collapse, expand, enter results, go to a cell. Enter runs the cell there. See [Runbooks](./workbench-runbooks.md) |

For a runbook the run keys approve or run per its gate: still a human key press, and `confirm=`
still asks.

### Checking it by hand

The viewer cannot be exercised from an agent shell; these are the manual checks.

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

## Contract

- **Shared vocabulary**, `kubiq-cells`: `Origin` (human, `agent:<id>`, disk), `RunStatus`,
  `RunState` (a row's state), `RunMarks` (staleness), `CellDocument` (cells in order, their
  source and kind), `RunGate` / `GateDecision` (run, ask, refuse), `DocEvent` (an event for the
  bound agent) — re-exported through each kind's message records.
- **Messages.** One pair per kind, by project and project-relative path: `Notebook` /
  `NotebookEvent` (`kubiq-proto/src/notebook.rs`) and `Runbook` / `RunbookEvent`. A snapshot answers
  the window that opened; every change goes to every window. `QueueDocEvent` — from a window or
  from the host's own workers — puts a `DocEvent` on the bound agent's doc queue. The rows are in
  [the transport contract](../tech/transport-contract.md).
- **MCP.** `kubiq-notebook` and `kubiq-runbook` are in `catalogue::ALWAYS_MCPS`; each is a
  `ServiceReach` answered by its worker on a thread of its own.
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
- **Shared, interface.** `ui/cells/`: `zoom` (the dialog, one `Global`, drawn by the hosting
  viewer last), `output` (selectable text block, image cache, markdown, placeholder), `agent` (the
  bound-agent control), `keys` (the context, the actions, the bindings registered after
  `gpui_component::init`), `run_chip` (state colour), `settings` (the *Cells* section;
  `state::cells::CellsSettings` in the interface's settings). The explorer's typed *New* entries
  are `state::explorer::templates`.
- **Environment resolver**, `kubiq-host/src/env_resolver.rs` over `kubiq_notebook::env`: which
  interpreter runs code for a file. `.venv/` then `venv/` walking up to the project root (`bin/python`
  or `Scripts\python.exe`), then uv (`pyproject.toml` + `uv.lock` → `uv python find`, bounded at
  5 s), then the machine's Jupyter kernelspecs (listed, never written); a manual pick. The
  `import ipykernel` probe is cached per interpreter. A kernelspec is synthesised
  (`<python> -m ipykernel_launcher -f {connection_file}`); a uv project lacking `ipykernel` also gets
  `uv run --no-sync --with ipykernel …`. Nothing is installed without a click (`EnvAction`).

### The notebook

- **Engine**, `kubiq-notebook` (a leaf): `json` keeps key order and number text so a file prints
  back in its writer's style (indent width read off the file, sorted keys kept sorted, new keys
  appended to an unsorted object); `nbformat` keeps each cell's raw object and overwrites only the
  fields it owns; ids minted for pre-4.5 files are written, with `nbformat_minor` raised to 5, only
  once the notebook is edited; `doc` holds id-addressed `CellOp`s, the notebook undo stack (a
  person's typing is the cell editor's own history; an agent's source edit is one notebook step),
  run marks and reload by id; `wire` is the Jupyter message (HMAC-SHA256) and ZMTP 3.0 framing.
- **Kernel**, `kubiq-host/src/notebook/kernel.rs`: Kubiq's own client of the wire protocol over
  blocking loopback sockets (`zmtp.rs`), a reader thread per channel (`D239`). Connection file at
  `<config root>/runtime/kernels/kernel-<id>.json`, mode 0600, swept at start; the argv in its own
  process group, cwd the notebook's folder; ready is a heartbeat plus `kernel_info_reply` with iopub
  proven live; interrupt is SIGINT to the group, else `interrupt_request`; shutdown asks on control,
  waits 3 s, kills.
- **Worker**, `kubiq-host/src/notebook/mod.rs`: documents keyed by (project, path), at most one
  kernel each; kernel output applied in batches; a run queue per document; the per-notebook agent
  policy (`ask`, `allow`, `deny`) in the project's `local/notebook-policy.json`; the bound agent;
  outside changes checked once a second.
- **Viewer**, `ui/notebook/mod.rs` and `state/notebook.rs`: a contributed viewer the base
  registers, drawing from its own mirror of the host's cells, never the tab's buffer; ⌘S routes to
  the host (`AppState::save_file`).

## Failure

- A kernel that will not start, or dies, shows *dead* with the last of what it printed; queued and
  running cells end as stopped.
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

- Virtualise the notebook cell list (`gpui::list`) and debounce a cell's edits to the host.
- The notebook-pin and project-kernel rows of the resolver, with `D230` trust.
- Command-palette entries *New notebook* / *New runbook*.
