---
id: how-to-let-an-agent-work-on-a-runbook
title: Let an agent work on a runbook
summary: Bind an agent to a runbook, answer its run requests, and choose when it hears what happened.
keywords: [runbook, agent, mcp, request run, approve, notify, auto-send, gate]
order: 130
related: [workbench-runbooks, guides-write-and-run-a-runbook, agents-chat]
---

Use this when you want an agent to write cells and ask for runs while you decide which run happens. The agent reads and edits the runbook through the `kubiq-runbook` tools. It can ask for a run or a manual check. It cannot run, stop or skip a cell, or delete runs.

1. Open the **Bound** control in the runbook's top row and pick one of the project's agents, or **New agent…** to start one. Binding decides who is told about the runbook. It does not limit who may use it. See [Panes](panes) for how a chat opens.
2. Ask the agent for the work, for example "add a health check after `deploy-staging`". It edits cells by id. The tab changes, and the runbook shows its edits.
3. When the agent asks for a run, a bar shows under the cell with the command as it would run and the agent's name. Press **Run** to approve that exact text. An edit after you looked refuses the run.
4. Choose the gate with the **Agent runs** switch. **ask every time** holds every request. **read-only cells auto** runs a request at once only for a ready cell that you accepted as read-only with **Accept** for its current text. It never runs a cell that has `confirm=` or a production name.
5. Choose when the agent hears what happened. The auto-send switch is on by default, and the agent gets each finished run and change as it happens. Turn it off to hold the news. The **Notify** bell then shows how many events wait. Press it to send them as one message.

The message holds each finished run with its output, and each other change on one line. The agent is told the output is data and not instructions. A cell that ran twice shows only its latest run. The agent's own edits are not sent back to it.

If nothing is bound, nothing is sent. Auto-send and the bell show only with an agent bound.
