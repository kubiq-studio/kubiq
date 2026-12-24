---
id: inbox-online-tasks
title: Proposal — online tasks, how a person works with remote items and pull requests
kind: proposal
status: proposal
summary: One model for local and remote work, from two questions — where the item lives, and where its steps live. It gives four ways to work with one default for the project, and missions run unchanged. An activity joins one item, one branch, one workspace, one pull request and its agents, and it is derived from evidence. The Tasks mode has a Kubiq board, a work items panel and a pull requests panel, across every connected project, with a browser dialog to pick from. Reviews are drafted locally and published by a person. Holds the staging and what the owner settled.
read_when: you are designing how remote work items, issues, cards or pull requests appear in the Tasks mode, how missions use them, or the order in which this is built
updated: 2026-12-24
depends_on: [inbox-upstream-projects, inbox-task-sources, feat-workbench, tech-transport, tech-version-control, tech-decisions, inbox-editions]
---

# Proposal — online tasks, how a person works with remote items and pull requests

> **Implementation status, 2026-12-24: partially implemented.** Built for GitHub and the Trello tracker half. Some providers, the review poll and the chat `@` menu are not.
> This block was checked against the code. Where the text below states another status, this block is correct.
>
> **Done**
>
> - Project providers with a tracker half and a forge half, rights computed in the host and no live copy (`crates/kubiq-host/src/tasksrc/`, `D301` to `D304`).
> - The item browser, Work items and Pull requests (`state/items_dialogs.rs` `BrowseFor`, `ui/items/`, `ui/pulls/`).
> - Work on this, missions of live items, steps and copies (`tasksrc/projects/verbs.rs`, `steps.rs`, `copies.rs`).
> - Local review drafts, publish and Address the threads (`projects/drafts.rs`, `ui/pulls/`).
> - The `kubiq-items` MCP server gives an agent its item and pull request (`projects/agents.rs`).
>
> **Missing**
>
> - GitLab, Jira, Bitbucket and Gitea providers (`G640`).
> - The slow poll and notification for a review request (`G641`).
> - The `@` menu of a chat does not open the item browser (`G650`).
>
> **Built in a different shape**
>
> - The interface calls an upstream a project provider.
> - The base has no Azure DevOps provider. An edition registers one.

**Built (`D301` to `D307`):** the four ways to work, the three kinds of tab, the browser, the pull requests, the
review draft and the agent tools, for GitHub, with the tracker half for Trello.
**Not built:** the other providers (`G640`), the poll for review requests (`G641`) and the chat `@` menu (`G650`).

A team that runs its work in Azure DevOps, GitHub, GitLab, Jira or Trello has its task list there. This
proposal makes that tracker the source of truth, and makes Kubiq the place where the work on its items
happens.

Two documents hold the whole design:

| Document | Answers |
|---|---|
| This one, `O1` to `O10` | How a person works, what the screens show, and in which order it is built |
| [`upstream-projects-proposal`](./upstream-projects-proposal.md), `U1` to `U9` | How a project is connected, what is common to all providers, and what each one adds |

An **upstream** is one connected remote project: a project, a repository or a board. An **item** is what the
team talks about: a story, a bug, an issue, a card. A **step** is a part of an item.

## 1. The model

### O1 — Where the item lives, and where its steps live

| Way to work | The item | The steps | Kubiq task | For |
|---|---|---|---|---|
| **Local** | Kubiq | Kubiq | Yes | Work with no tracker |
| **Live** | Upstream | Upstream, when there are any | None | A person or one agent on one item. The team sees everything |
| **Live with local steps** | Upstream | Kubiq, and disposable | A thin one that stands for the item | An item big enough for a plan and several agents |
| **Copy** | Kubiq, with a link to the original | Kubiq | Yes, the user's own to edit | Work offline, or on an item the user cannot write |

**The project has a default, so nobody chooses for each item.** It is **Live with local steps**. An item has
one main button, **Work on this**, and the button follows the default. The other ways are in its menu, for the
one item that is different. A project with no upstream is **Local** and sees none of this.

**An item becomes a mission only when somebody works on it.** To browse, filter, comment or change a state makes
nothing in Kubiq. **Work on this** makes the mission, and a small item can skip the plan: the agent then works on
the mission itself, with no steps.

*Settled.* The user meets the four words once, in the settings, with a sentence for each. **Cost:** each item in
work has a mission on the Kubiq board, so a finished one is archived with its steps.

### O2 — A live item has no copy, so it has no sync

A write goes to the provider first, and the card shows a pending mark until the answer. The host keeps the last
answer of each view as a read cache. *Recommended.* There is one truth, so there is no drift and no conflict.
**Cost:** offline, a live item can be read and not changed, and the view says how old it is.

### O3 — Break down gives a live item local steps

**Work on this** makes one Kubiq mission that stands for the item. For an item that is worked on **Live**, **Break
down** makes the same mission later. The mission runner sees a normal mission, so
its code does not learn about trackers.

| Part | Owner | In Kubiq |
|---|---|---|
| Title, description, assignee, state | Upstream | Shown, and locked, as a pull-only task is today |
| Phase: planning, running, review | Kubiq | The mission's own status. The tracker never sees it |
| Plan, steps, runs, agents | Kubiq | Unchanged mission logic |

**Upstream steps are the first draft of the plan**, when the item has any. New steps follow a setting of the
project:

- **Disposable** (the default). They stay in Kubiq. At the end Kubiq offers to change the item's state, to post a
  summary as a comment, and to discard the steps.
- **Upstream**. Each step is linked to a child item. The children are created when the plan is approved, and a
  finished step moves its child to a done state. It needs a provider whose steps are items (`U3`).

One chosen step can always be published. *Settled*, with disposable steps as the default. **Cost:** the item can change while a mission runs.
Kubiq marks the mission *The item changed* and shows the difference. It does not rewrite the plan.

### O4 — A copy moves only when the user says so

**Copy to Kubiq** makes a normal task with a link, and it can become a mission. **Push** and **Pull** show what
changed on each side, and the user ticks the fields to move. A field changed on both sides shows both values.
The card has a mark when either side is ahead.

*Recommended.* One rule replaces a direction, an authority and a timer. Those stay as **Keep in step
automatically**, which is off for a new upstream. **Cost:** a copy gets old when nobody pulls.

### O5 — The activity is the unit of work

An **activity** joins one item, one branch, one workspace, one pull request and the agents in that workspace.
Each part is optional except one. The idea is that of [`flow-manager`](https://github.com/mdnmdn/flow-manager),
which also gives the rule that each verb repairs what is missing. A worktree for each activity replaces its
stash.

**The host derives the join and stores only a gap.** The first row that answers wins:

1. The binding of the workspace, which Kubiq wrote (`WorkspaceBinding` gains a remote item).
2. The provider's own link between an item and a branch or a pull request.
3. The source branch of an open pull request.
4. The branch name, through the project's branch pattern. It is drawn as a guess.
5. A link that the user made by hand.

*Recommended.* Work that began in the browser, or with a colleague, appears with no import. **Cost:**
`WorkAgent` has an `activity` field with another meaning, and that field needs another name first.

| Verb | What it does |
|---|---|
| **Work on this** | Creates or finds the branch, the workspace and the mission, binds them, assigns the item and moves it to its working state. It is also *resume* |
| **Open pull request** | Pushes, and creates a draft linked to the item, with the text filled in |
| **Update** | Merges the base branch into the workspace |
| **Finish** | After the merge: moves the item to done when the provider did not, and offers to remove the workspace and the branch |

**Each verb asks before it writes upstream, every time.** One small dialog lists the writes, each with a tick:
*Assign to me*, *Change the state from New to Active*. The project settings say which are ticked at first. One
click confirms them all. With no tick the verb still does its local part, and with nothing to write there is no
dialog. *Settled.* **Cost:** one more click for each item. The dialog is also where the user picks another state.

## 2. The screens

One set of parts serves all of them: the filter bar, the row, the card, the preview and **Work on this**. Each
screen is a frame around those parts, and none of them knows which provider it shows (`U7`).

### O6 — The browser is a dialog to pick from

```text
 Work items                                               [ All ▾  Shop · web · Launch ]
 [ search title or #id ]   Assignee: me, none ▾ State: open ▾   Sprint: current ▾   + Filter
 ───────────────────────────────────────────┬──────────────────────────────────────────
 ▢ Shop #4711   Story  Retry failed payments│ #4711 Retry failed payments        ↗ open
      Active · Ada · Sprint 12 · 2 of 3     │ Story · Active · Ada · Sprint 12
 ▢ web #88      Issue  Crash on empty input │ In: Checkout
      Open · unassigned · v2.1              │ Description …
 ▢ Launch       Card   Write the press note │ Steps · 2 of 3 done
      Doing · Ada · due Friday              │ Branch, pull request, comments (4)
 1–50 of 214 · load more                    │ [ Work on this ▾ ]
 ───────────────────────────────────────────┴──────────────────────────────────────────
```

It opens from the Tasks mode, the command palette, the New workspace and New mission dialogs, and the `@` menu
of a chat, where a pick becomes context for the agent. The caller says what a pick does and whether several are
allowed. Each filter is a searchable list that asks the provider as the user types.

**The assignee filter takes several people.** *Me* and *Unassigned* are at the top and are ticked at first. Then come
the people of the team, and a search finds anyone else. The browser and the **Work items** panel have the same
filter, and each remembers its last choice. With several upstreams, a person is matched in each one by account.

An id or a pasted URL goes straight to its item, even outside the filters.

### O7 — The Tasks mode has three kinds of tab

| Tab | Shows | For |
|---|---|---|
| **Tasks** | The Kubiq board, as today | Local tasks, copies and missions |
| **Work items** | Upstream items, as a board or a list, with the preview beside it | A place to stay: move, comment, start, resume |
| **Pull requests** | *Needs my review*, *Mine*, *All open* | Review, checks and threads |

**Work items** starts on **My work**: the active items that are mine, then those with a workspace on this
machine, then the next ones. A card has an activity line: workspace, branch, pull request, checks, and the
agent that runs. A mission of a live item is in **Tasks** with the item's key, and its progress is on the
item's card. A click on either opens the same mission.

**A pull request opens as a tab** with four parts: overview (description, linked items, reviewers, merge), files
(Kubiq's diff viewer, with the threads in the margin), threads (open ones first) and checks (failed ones first).
**Check out** opens it in a workspace.

*Recommended.* **Cost:** the board view reads `TaskRecord` directly, so it needs a small card model that both
sources fill.

### O8 — Several upstreams show together, or one at a time

Every screen has the same selector: **All**, or some of them. Each tab remembers it.

| | One upstream | All |
|---|---|---|
| Columns | Its own states | The neutral categories (`U4`). The card shows the state's real name |
| Filters | Standard and custom fields | Standard fields. *Me* is resolved for each connection |
| Moving a card | To a state | To a category. A menu asks when several states are in it |
| Key | `#4711` | `Shop #4711`, with the upstream's colour |
| New item | Here | Asks where, and offers the last one |

One upstream that is slow or refused does not empty the screen. The others show, and a line says which one is
missing and why. *Recommended.* **Cost:** each upstream is paged on its own and the rows are merged by date, so
*load more* can add a row above the last one seen.

### O9 — A review is a local draft, and a person publishes it

1. **Review** opens the head of the pull request in a workspace of its own. The diff is local, so navigation and
   tests work on it.
2. The user, an agent, or both add to one **draft**: a summary, replies, line comments, a proposed verdict. An
   agent writes through MCP tools, not through a file that must be parsed.
3. The host checks each entry: the thread exists, and the line is in the diff.
4. The user edits, drops or accepts each entry, picks the verdict, and publishes.

**Address the threads** is the other direction: an agent in the activity's workspace gets the open threads as its
task, and its replies are a draft too. *Recommended.* **Cost:** a provider that cannot publish a review as one
gets the entries one by one. A failure in the middle leaves a part published, and the draft marks it.

### O10 — Agents and refresh follow the same rules as a person

An MCP server gives an agent its activity: the item, the comments, the pull request, the threads, the failed
checks. Its writes pass the same rights as a button (`U7`), and ask by default. The token never reaches the
agent. Remote text is marked as data, not as instructions.

The host refreshes what a window shows, each minute, and nothing for a hidden view. An action refreshes its own
item at once. **Cost:** a notification for a review request needs a slow poll, which is off until the user turns
it on.

## 3. Staging

GitHub and Azure DevOps come together in every slice. They are unlike each other, which keeps the common ground
honest, and Trello exists already as the third. A slice is done when the contract test of `U9` passes for all of
the providers it touches.

| # | Slice | Useful alone |
|---|---|---|
| 0 | Connections: `G633`, `G441`, a clone token that goes only to its own host, and the connect page (`U8`) | Yes |
| 1 | The neutral item, fields and rights (`U5` to `U7`), and a list of upstreams (`U1`). The current binding becomes the first | No |
| 2 | The tracker half of both, the upstream settings (`U2`), and the browser with its preview, to read only (`O6`) | Yes. An item becomes context, or a task |
| 3 | The card model, and the **Work items** panel with its writes, for one upstream or all (`O7`, `O8`) | Yes |
| 4 | Activities, the mission of an item with disposable steps, **Work on this** and **Finish** (`O3`, `O5`) | Yes. The default way to work is complete |
| 5 | Upstream steps for a mission (`O3`), then **Copy**, **Push** and **Pull** (`O4`) | Yes. The four ways to work are complete |
| 6 | The forge half of both: the **Pull requests** panel and viewer, then **Open pull request** and merge | Yes |
| 7 | The review draft, publish, and **Address the threads** (`O9`) | Yes |
| 8 | The MCP server (`O10`), and **Publish** for a local task or a step | Yes |

GitLab, Jira, Bitbucket and Gitea follow as rows of the same table, with no new screen.

## 4. What the owner settled

| Subject | Settled |
|---|---|
| Order | GitHub and Azure DevOps come together, in each slice |
| Default way to work (`O1`) | **Live with local steps** |
| Steps (`O3`) | Disposable, unless the project says **Upstream** |
| Writes upstream (`O5`) | A verb asks each time, in one dialog |
| First view (`O6`, `U2`) | A searchable assignee filter that starts on *Me* and *Unassigned* |
| Types that are tasks (`U3`) | A setting of each upstream. It starts with User Story, Bug and Product Backlog Item |
| Connect page (`U8`) | Two steps |
| Edition | The provider layer, GitHub and the pull requests are in the base |

## Related docs

- [`upstream-projects-proposal.md`](./upstream-projects-proposal.md) — the other half of this design
- [`task-sources-proposal.md`](./task-sources-proposal.md) — the sync layer that exists, and its decisions `R1` to
  `R16`
- [`features/workbench-tasks.md`](../../features/workbench-tasks.md) — the board and the mission as they are
- [`features/workbench-git.md`](../../features/workbench-git.md) — workspaces and the hand-off row

## Next steps

- Cut slice 0 and slice 1 as cards
- Check the evidence rows of `O5` on one real project of each of the first two providers
