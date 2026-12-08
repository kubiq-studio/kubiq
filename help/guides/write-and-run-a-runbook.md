---
id: guides-write-and-run-a-runbook
title: Write and run a runbook
summary: Create a runbook, add a prelude, a build cell and a check, run it, approve an agent's request and read the output.
keywords: [runbook, deploy, build, cell, prelude, needs, check, approve, output]
order: 90
status: current
related: [workbench-runbooks, how-to-use-env-variables-and-secrets, how-to-let-an-agent-work-on-a-runbook]
---

## What you will end up with

A runbook named `deploy.runbook.md` with a prelude, a `build` cell, a `deploy-staging` cell and a check. You will run it, read each run, and see why the order holds.

## Before you start

A project is open in IDE mode. The steps use shell commands, so the project needs `sh`, or PowerShell on Windows. Swap `make build` and `./deploy.sh` for commands your project has.

## Steps

1. Create the file. In the explorer, click **+** (or right-click a folder) and choose **New runbook**. If the menu shows **New ▸**, the item is under it. Type `deploy` as the name and click **Create**. Kubiq adds the `.runbook.md` extension, and the file opens in the [runbook editor](workbench-runbooks).
2. Write the prose and the first cell in the file. Add the text below. A fence with `{...}` after its language is a cell. The `prelude` cell is not a step. It goes before every later `sh` cell, so each cell starts in `services/api` and stops on the first error.

   ````markdown
   # Deploy the API

   ```sh {#setup prelude}
   set -eu
   cd services/api
   ```

   ```sh {#build timeout=10m}
   make build
   echo "VERSION=$(cat VERSION)" >> "$RUNBOOK_ENV"
   ```
   ````

3. Add the deploy cell and its check below it. `deploy-staging` waits for `build` because a step with no `needs=` needs the step above it. It reads `VERSION` from `$RUNBOOK_ENV`, which `build` wrote. `confirm=` makes Kubiq ask a second time.

   ````markdown
   ```sh {#deploy-staging confirm="This deploys to staging"}
   ./deploy.sh --env staging --version "$VERSION"
   ```

   ```sh {#healthy check-of=deploy-staging retry=10x15s expect="ok"}
   curl -fsS https://api.staging.example/health
   ```
   ````

4. Switch to **Preview** if the editor shows **Source**. The cells draw as boxes. `build` is *ready*, `deploy-staging` is *waiting* and shows **required 1**. Click **required 1** to see the link to `build`. The `setup` cell shows a *prelude* chip and has no **Run**.
5. Press **Save** with **⌘S** / **Ctrl+S**, then press **Run ready (1)**. Kubiq runs `build` as a new process, and a live tail shows while it runs. A run uses the saved text, so an unsaved edit turns **Run** off.
6. Read the result. The cell shows its state and `#1`. The run box under the command shows the output with its line numbers. A long output shows the first 30 and the last 30 lines, with a line that says how many are not shown. Press **Open the full output** for the whole log.
7. Run `deploy-staging` with its **Run** button. Kubiq asks "This deploys to staging". Confirm it. Then the check `healthy` runs, and the step is *done* only when the check passes.
8. Change `build`'s command and save. `build` runs again as a new run, and `deploy-staging` shows *stale* because a step it needs ran again.
9. Approve an agent's request. With an agent bound, an agent's request shows a bar under the cell with the command as it would run, and the agent's name. Press **Run** to approve exactly that text, **Edit** to change it first, or **Skip** to set it aside. See [Let an agent work on a runbook](how-to-let-an-agent-work-on-a-runbook).

A run that fails stays in the log. Fix the command, save and run it again. A failing check blocks every step after it.

## What next

- [The runbook editor](workbench-runbooks) lists every control.
- [Use env variables and secrets](how-to-use-env-variables-and-secrets) for the staging host name and a token.
- [Run a cell on a remote host](how-to-run-a-cell-on-a-remote-host) to deploy from `web-1`.
