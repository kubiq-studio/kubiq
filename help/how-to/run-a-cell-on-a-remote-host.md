---
id: how-to-run-a-cell-on-a-remote-host
title: Run a cell on a remote host
summary: Bind a runbook connection to an SSH profile, then pick that connection on a cell.
keywords: [runbook, ssh, remote, connection, target, web-1, linux]
order: 110
related: [workbench-runbooks, settings-hosts, guides-remote-machine]
---

Use this when a cell must run on a Linux machine such as `web-1`, not on your own. First add an SSH profile in **Settings**, then **SSH hosts** (see [Hosts](settings-hosts)).

1. In the runbook, press the settings button, **Runbook settings: environment, secrets and connections**.
2. Under **Connections**, add a name such as `web-1`.
3. Press **Choose a profile** beside the name and pick an SSH profile. The name now reads **Bound**. If the list says **No SSH profiles: add one in Settings**, add a profile first.
4. Press **Save**. The names go into the file, and the binding stays on this machine only.
5. In the cell's header, open the connection picker, which reads **Local**. Pick `web-1`. The cell now runs on that host. The change edits the file, so save the tab and approve the new command.

The picker adds `target=web-1` to the cell. A prelude with that target goes only into cells that run on `web-1`. A cell that names a connection with no profile shows **Not bound on this host** and does not run.

The cell runs on `web-1` and its output comes back as usual. A drone has no SSH profiles, so connections do not work there. The far side must be Linux or another Unix. A value a remote cell writes to `$RUNBOOK_ENV` is not carried back to later cells.
