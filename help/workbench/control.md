---
id: workbench-control
title: The Dashboard
summary: Dashboard mode — what Kubiq is holding right now and what your agents have spent in tokens, across every project.
keywords: [control, stats, usage, tokens, spend, memory, uptime, cost, how much]
context: [rail.control]
order: 90
status: current
related: [workbench-modes, workbench-rail, agents-conversation, settings-harnesses]
---

**Dashboard** ![Dashboard](../img/ui/mode-control.png) is the first mode in the **APP** group of the
[rail](workbench-rail). It answers for the whole application rather than one project, so it works
with no project open. It has two pages, **General** and **AI**, in a strip along the top, and a line
beside the strip saying what the page reports.

## The parts

| Part | What it does |
|---|---|
| **General** | Five readings of what Kubiq is doing right now |
| **Memory** | How much memory Kubiq holds, or `unavailable` where the system will not say |
| **Uptime** | How long Kubiq has been running, as `1h 05m` or `04m 12s` |
| **Open projects** | How many projects have at least one pane running |
| **Agents live** | How many agents are alive now |
| **Agents this run** | Every agent started since Kubiq launched, including ones that have ended, so it only rises |
| **AI** | A table of what agents have spent, one row per hour, harness, model and subagent |

The **AI** table has the columns **Hour**, **Harness**, **Model**, **Subagent**, **In**, **Out**,
**Think**, **Other**, **Total**, **Msgs in**, **Msgs out** and **Tools**. The token columns count what
went in, what the harness wrote, its reasoning, and anything else; **Total** adds them. A row for a
harness's own work reads `itself` under **Subagent**, and a model the harness did not name reads
`unknown`.

Each agent row shows a hexagon with the agent's state, and a ring with how full its context window
is. An agent that waits for its subagents reads **Delegating** and counts as working. Click the
subagent count on its row to list the subagents that still run, and click one to open its transcript.

The **Limits** panel shows a ring for each harness entry you use, with how much of its plan limit is
used. No agent has to run. Each agent row shows the ring of its own login, and agents that share one
login share one reading. A reading is renewed about every ten minutes while the page is open. A harness that reports no limit shows no ring, and neither does an entry
you hid in [Settings](settings-harnesses).

A reading nobody has reported yet is drawn as an em dash, not as zero. The page refreshes each time
you enter the mode.

## What you can do here

- Talk to the **Kubiq agent**, one agent over every open project. **Kubiq agent**, at the end of the strip,
  opens it at the right, and so does **Kubiq** on [the rail](workbench-rail) from any mode. **Start the Kubiq
  agent** starts it. Its three-dots menu has **Agent tasks**, **Agent wiki** and **Agent settings…**
  ([Agent definitions](agents-definitions)).
- See which modes the rail offers: [Rail modes](workbench-modes).
- Check one conversation's own usage: [Inside a conversation](agents-conversation).
- Look at what is left of a plan, by account: [Harnesses and isolation](settings-harnesses).

## When something goes wrong

- Every reading is an em dash: the figures have not arrived yet. Leave the mode and come back.
- **AI** says `Nothing recorded`: no agent has reported spend yet. A harness that does not state its
  token counts, Codex among them, adds no rows.
- **Memory** says `unavailable`: the operating system declined to give it, so there is no number to
  show.
- The numbers do not match a harness's own bill: they cover only what Kubiq saw reported, from the
  moment it was recording.
