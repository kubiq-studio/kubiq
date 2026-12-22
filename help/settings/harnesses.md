---
id: settings-harnesses
title: Harnesses and isolation
summary: The Harnesses and Isolation sections — which harnesses you use, their accounts, and confining an agent.
keywords: [harness, accounts, isolation, confinement, sandbox, home, acp, registry, command, grants, hide]
order: 40
status: current
related: [settings, agents-accounts, concepts-harnesses, agents-definitions]
---

**Harnesses** lists the agent programs you use, each with the account it runs as; **Isolation**
decides what an agent may reach. Both are sections of [Settings](settings). What a harness is is in
[Harnesses](concepts-harnesses), and the accounts are explained in [Accounts](agents-accounts).

## The parts

| Setting | What it changes for you |
|---|---|
| The list | One row per harness entry: the **default** one, which uses your own configuration, and the **named** ones, each with a sign-in of its own. [Accounts](agents-accounts) explains the buttons |
| **Hide** / **Show** | Takes an entry out of the agent dialogs, or puts it back |
| **Add harness** | Adds a named entry and signs it in, or the missing default entry of a harness |
| **Command** | On an entry's page: the command Kubiq starts that harness with. All the entries of the harness use it |
| **ACP connection** | On the page of a tool that has a native and an ACP version; off, only the native one is offered, which states more about context and spend |
| **Capabilities** | On the page of a harness that speaks ACP: what it reported it supports. [Inside a conversation](agents-conversation) describes it |
| **Unload after** | At the bottom of the list: how long an agent that finished may stay idle before Kubiq stops it. **1 hour** unless you change it, and **Never** turns it off. The conversation stays, and your next message starts the agent again |
| **Registry** | A second tab that finds more harnesses from the Agent Client Protocol registry; **Check** looks for them on this machine, **Locate…** points Kubiq at one's command, **Download**, **Install** and **Update** fetch it, and **Show … more** lists those not found |
| **Confine agents to their project** | An agent reads and writes only its project's folder plus a throwaway configuration of its own; off, it can reach the whole machine |
| **The agent's home** | Which home folder a confined agent runs with: **Your home**, **A fresh one each run**, or **A named home** kept between runs |
| **Extra grants** | Folders an agent may reach beyond its limits, such as a toolchain or a shared cache; click a grant to switch between `ro` and `rw`, remove it with its remove button, add a path with the plus button |

## What you can do here

- Add an account and sign a harness in: [Accounts](agents-accounts).
- Save a harness, account and model as one pick: [Agent definitions](agents-definitions).
- Choose how much an agent may do without asking: [Switch a harness's permission mode](how-to-switch-permission-mode).
- Set up accounts for several clients end to end: [Accounts and agent definitions for several clients](guides-accounts-and-definitions).

## When something goes wrong

- **A red line under a harness.** Kubiq could not read it. The line gives the cause, such as a command that
  does not start or a model list that failed. Repair the tool in a terminal, then press **Refresh**.
- **A harness is not found.** Install it, or set its command: press **Add harness**, pick it and choose **Default**.
- **A sign-in has expired.** Press **Sign in again** on its row.
- **A harness is missing from the start menus.** Look for **Hidden** on its row and press **Show**. If it is the
  ACP version of a tool, turn on **ACP connection** on the page of that tool.
- **The confinement switch is dimmed and does nothing.** A line above it reads **Confinement is macOS
  and Windows only — agents here run unconfined**; on macOS and Windows it reads **Confinement
  available on this machine** instead.
- **A confined agent cannot find its tools.** Its home holds nothing you installed; use **Your
  home**, or add the tool's folder under **Extra grants**.
