---
id: workbench-runbooks
title: The runbook editor
summary: Open, read, edit and run a runbook, a Markdown file whose code blocks run as commands with a log of every run.
keywords: [runbook, runbook.md, cell, prelude, run ready, approval, gate, evidence, ops, deploy, notebook, playbook]
order: 55
status: current
related: [workbench-editor, guides-write-and-run-a-runbook, how-to-run-a-cell-on-a-remote-host, how-to-use-env-variables-and-secrets, how-to-let-an-agent-work-on-a-runbook, faq-workbench]
---

A runbook is a file named `*.runbook.md`. It opens in the runbook editor, not in the Markdown viewer.
Prose explains the steps. Each fenced code block with an attribute group is a *cell* that runs as its
own command. Kubiq keeps a log of every run, so the runbook shows what was done and what came out.

Each cell is a new process in the project folder. Shell state does not pass from one cell to the
next. A *prelude* cell carries the state the others need.

## The parts

| Part | What it does |
|---|---|
| **Run ready (n)** | Runs every cell that is ready now, in parallel where the order allows |
| **Stop** | Ends the running cells; a running indicator beside it names the cell, and a click goes to it |
| **Agent runs** switch | Chooses **ask every time** or **read-only cells auto** for an agent's run requests; it is *not saved* until you save the tab |
| Settings button | Opens **Runbook settings**: environment, secrets and connections |
| Agent controls | With an agent bound: the auto-send switch, and a **Notify** bell with a count while auto-send is off |
| **N headings · M cells** | Opens a list of headings and cells; a dot shows each cell's state; a pick scrolls there |
| **Collapse all** / **Expand all** | Folds or opens every cell |
| Cell header | The chevron, the id, the state, **required N**, the connection picker, the shell and the last run's `#7` |
| **required N** | Names how many steps this cell waits for; click it for a list of links to them |
| Connection picker | Chooses where the cell runs: **Local** or a connection from the settings |
| Cell toolbar | **Edit**, **Run**, **Stop**, **Skip**, **Override**, **Pass** and **Fail**, **Accept**, and the **More** menu |
| Run box | One run: its output, its numbered lines, **Open the full output** and **Delete run** |
| Request bar | An agent's request, with the command as it would run: **Run**, **Edit** or **Skip** |
| Section **More** menu | **Code after**, **Markdown after**, **Move up**, **Move down**, **Rename…**, **Delete all runs**, **Delete** |

Press **⌘F** / **Ctrl+F** to find text in the prose, the commands and the open runs. The tab's **More**
menu has **Show minimap**: one block for each row in its state's colour, and a press or drag scrolls.

A cell folds to its header line with its chevron. **Collapse code** shows only the first 2 lines of
a long command. A run's header opens or shuts that run. The latest run is open, and earlier runs are shut.
Folding changes only what you see, not the file.

A cell's state is one of: waiting, ready, running, checking, done, failed, skipped, overridden,
cancelled, timed-out, interrupted, stale and invalid. A cell is *stale* when its command or one of
its preludes changed, or a step it needs ran again.

A prelude applies from its place downward. It goes before every later cell of the same shell family
that runs in the same place. A prelude with `target=prod-db` goes only into the cells that run on `prod-db`.
Each run shows its place among all runs of the runbook as `#7`.

## What you can do here

- Do one task from an empty file to a read result: [Write and run a runbook](guides-write-and-run-a-runbook).
- Run a cell on another machine: [Run a cell on a remote host](how-to-run-a-cell-on-a-remote-host).
- Set variables and keep passwords out of the file: [Use env variables and secrets](how-to-use-env-variables-and-secrets).
- Have an agent edit the runbook and ask for runs: [Let an agent work on a runbook](how-to-let-an-agent-work-on-a-runbook).
- Rename a cell, and every link to it follows: **Rename…** in the cell's **More** menu. The new id has letters, digits, `-` and `_`. The tab must have no unsaved changes.

## When something goes wrong

- **Run is off**: the tab has unsaved changes, a field is open, or Kubiq has not read the saved file. Save the tab. A run uses the saved command.
- A cell shows an error and does not run: read the lint on it. A missing shell, an unknown id in `needs=`, a cycle, an unbound parameter and a connection with no profile all block the cells they touch and nothing else.
- A cell shows **Missing profile** or **Not bound on this host**: bind the connection in **Runbook settings**.
- A run you deleted does not come back, but an `output` block you delete in the text does. The log is the record, not the text.
- A run from before you quit shows *interrupted*. Run the cell again.
- A cell that waits asks "without its prerequisites" before it runs early. A cell with `confirm=` asks twice.
