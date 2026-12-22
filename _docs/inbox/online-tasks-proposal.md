---
id: inbox-online-tasks
title: Proposal — online tasks, with the remote tracker as the main task handler
kind: proposal
status: proposal
summary: One model for local and remote work, from two questions — who owns the item, and who owns its steps. It gives four ways to work, chosen for each item — Local, Copy, Live, and Live with disposable local steps — and missions run unchanged in the three that have a Kubiq task. An activity joins one item, one branch, one workspace, one pull request and its agents. A tracker trait and a forge trait are built for GitHub and Azure DevOps together, reviews are drafted locally and published by a person, and the connect page is restructured.
read_when: you are designing remote work items or issues in the Tasks mode, pull requests, reviews, or how a workspace relates to a remote item
updated: 2026-12-22
depends_on: [inbox-task-sources, feat-workbench, feat-connectors, tech-transport, tech-version-control, tech-decisions, inbox-editions]
---

# Proposal — online tasks, with the remote tracker as the main task handler

A team that runs its work in Azure DevOps or GitHub has its task list there. For that team, Kubiq is
the place where the work on those items happens. This proposal makes the remote tracker the source of
truth, and makes the pull request a part of the same picture.

Decisions are `O1` to `O14`. Each one has a recommendation and a cost.

## 1. One model: who owns the item, and who owns its steps

There are not four systems. There are two questions about each piece of work, and each one has two
answers. The **item** is the thing the team talks about: a story, a bug, an issue. The **steps** are how
Kubiq and its agents split it: the subtasks of a mission.

| Way to work | The item lives in | The steps live in | Kubiq task | For |
|---|---|---|---|---|
| **Local** | Kubiq | Kubiq | Yes, with no link | Work with no tracker |
| **Copy** | Kubiq, with a link to the original | Kubiq | Yes, the user's own to edit | Taking an item away to work on it, and updating the tracker sometimes |
| **Live** | The tracker | None | None | An item one person or one agent does in one go |
| **Live with steps** | The tracker | Kubiq, and disposable | A thin one that stands for the item | An item big enough for a plan and several agents |

**The way to work belongs to the item, and not to the project.** One project can have all four at once.
A project setting picks only the board that opens first. Nobody has to choose a mode before they start:
every item from a tracker is **Live**, and one action moves it:

| Action | From | To |
|---|---|---|
| **Break down** | Live | Live with steps |
| **Discard steps** | Live with steps | Live |
| **Copy to Kubiq** | Live, or Live with steps. The steps come along | Copy |
| **Push**, then **Unlink copy** | Copy | Live. The user picks whether the Kubiq task stays as Local |
| **Publish** | Local | Live, or Live with steps when it has subtasks |

**Missions work in three of the four, with no change to their logic.** A mission is a Kubiq task with
subtasks, and only **Live** has no Kubiq task. **Break down** makes one at the moment it is needed (`O7`).

Three pieces of work follow, and the rest of this document names them:

| Path | What it is |
|---|---|
| **A. Connections** | A sign-in that works for each provider, with the right address and scopes |
| **B. Copy** | The layer of [`task-sources-proposal`](./task-sources-proposal.md): a Kubiq task with a linked remote item |
| **C. Live** | The remote item itself on a board, with or without local steps |

## 2. What exists

| Piece | State |
|---|---|
| Tracker clients | `TaskProvider` has containers, lanes, facets, query, fetch, create, update and comment. Trello implements it in the base |
| Boards | A project has a default board and named boards, each one a centre tab (`PanelKind::Board`) |
| Workspaces | A worktree with a branch and a base. It has a binding to a task or a mission (`D249`, `D252`) |
| Git writes | Fetch, push, checkout and merge run on the git worker (`GitWriteOp`) |
| Diff | `DiffBase::Commits` compares two commits of one path |
| Pull requests | `git::pr_url` builds the provider's page. Nothing reads a pull request |
| Review | An agent review exists for missions (`submit_review`). It never leaves Kubiq |

### What flow-manager teaches

[`flow-manager`](https://github.com/mdnmdn/flow-manager) (`fm`) is a command line for the same
workflow, over Azure DevOps and GitHub.

| `fm` | Here |
|---|---|
| An **Activity** is a work item, its branch and its pull request, as one unit | Kept, and it gains a workspace and agents (`O3`) |
| The current branch says which activity is active. A cache covers branches with another name | Kept as one kind of evidence of several (`O4`) |
| Every command is idempotent and repairs what is missing | Kept: **Start** is also **Resume** (`O6`) |
| `hold` stashes and switches back | Dropped: a worktree per activity needs no stash |
| A context document in, a review file out, validate, then apply | Kept as a draft in the interface and MCP tools (`O9`) |
| Neutral filter, string ids, capability flags | Kept: the task-source layer has the same three |
| `IssueTracker` and `VCSProvider` are separate, so Jira and Bitbucket can pair | Kept (`O5`) |
| `VCSProvider` also holds local git (checkout, stash, commit) | Not kept: local git is the git worker's |
| A GitHub issue type is a `type:` label, and the state is only open or closed | A default of the GitHub provider, not a rule of the layer (`O2`) |

## 3. The paradigm

```text
 tracker             forge                       this machine
 ┌───────────┐       ┌──────────────┐            ┌───────────────────────┐
 │ work item │───────│ pull request │────────────│ workspace = branch    │
 │ state     │       │ checks       │            │   + folder            │
 │ comments  │       │ threads      │            │ agents, terminals     │
 └───────────┘       └──────────────┘            └───────────────────────┘
       └───────────────────── one activity ─────────────────┘
```

### O1 — A live item has no copy, so it has no sync

A remote board shows `RemoteItem`s. The host keeps a **read cache** of the last answer for each board,
and no `TaskRecord` exists. A write goes to the provider first, with the item's revision where the
provider takes one. The card shows the new value with a pending mark, and goes back when the provider
refuses.

*Recommended.* There is no drift, no authority switch and no link table, because there is one truth.
**Cost:** offline, the board is read-only and says how old it is. A provider with no conditional write
can overwrite a change made in the same second.

**Copy is the other choice, and the user makes it item by item.** An automatic import of a whole tracker
is not a way to work: it gives every item a second version and the conflict rules of a copy (`O14`).

### O2 — The columns are the tracker's own states

The seven Kubiq lanes do not apply to a remote board. The columns are what `lanes()` answers, in the
provider's order. Each lane also carries a neutral **category**, and only the category drives
behaviour, such as which action the footer offers:

| Category | Azure DevOps state category | GitHub default |
|---|---|---|
| `Proposed` | Proposed | open, with no activity |
| `Active` | In Progress | open, with an activity |
| `Review` | Resolved | open, with an open pull request |
| `Done` | Completed | closed as completed |
| `Dropped` | Removed | closed as not planned |

*Recommended.* A person sees the words their team uses. **Cost:** GitHub has no state between open and
closed, so its middle columns are derived and a drag into them has no write. A card there moves
because its pull request moved. A GitHub Projects status field gives real columns, and it is a later
addition because it needs GraphQL.

### O3 — The activity is the unit of work

An **activity** is the join of one work item, one branch, zero or one workspace, zero or one open pull
request, and the agents that run in that workspace. Each part is optional except one. A pull request
with no work item is an activity, and so is a branch that nobody pushed.

*Recommended*, with the word that `fm` uses. The glossary gains one term. **Cost:** `WorkAgent` has an
`activity` field with another meaning, and that field needs another name first.

### O4 — An activity is derived from evidence, and only a gap is stored

The host computes the join. The first row that answers wins:

1. The binding of the workspace, which Kubiq wrote.
2. The provider's own link: an Azure DevOps artifact link, or a GitHub closing reference.
3. The source branch of an open pull request.
4. The branch name, through the project's branch pattern.
5. A link that the user made by hand.

*Recommended.* A branch or a pull request made in the browser, or by a colleague, appears with no
import. `WorkspaceBinding` gains `Remote(RemoteRef)`, where the reference names the provider, the
container and the item. The binding stays on the workspace, as `D252` says. **Cost:** the binding is
no longer `Copy`. A branch pattern can match by accident, so a branch-name match is drawn as a guess
until a stronger row confirms it.

### O5 — Two provider traits: a tracker and a forge

| Trait | Owns | Azure DevOps | GitHub | Atlassian |
|---|---|---|---|---|
| **Tracker** — `TaskProvider`, extended | Items, lanes, comments, hierarchy | Boards | Issues | Jira |
| **Forge** — new | Pull requests, threads, reviewers, checks, merge | Repos, Pipelines | Pull requests, Actions | Bitbucket |

A project binds one of each, and each one names its own connection. Usually both name the same one.
The forge binding is filled from the git remote, so most users never set it.

*Recommended.* The forge trait holds **no local git**: fetch, checkout and push stay with the git
worker. Every write has a capability flag, and the interface disables what the provider cannot do.
**Cost:** two registries. A forge is useful with no tracker at all, which is what makes it a trait of
its own.

```rust
pub trait Forge: Send + Sync {
    fn caps(&self) -> ForgeCaps; // drafts, thread_resolve, votes, merge strategies, auto_merge
    fn list(&self, who: &Identity, repo: &RepoRef, filter: &PrFilter) -> Result<Page<PullRequest>>;
    fn detail(&self, who: &Identity, pr: &PrRef) -> Result<PullRequestDetail>; // reviewers, items
    fn checks(&self, who: &Identity, pr: &PrRef) -> Result<Vec<Check>>;
    fn threads(&self, who: &Identity, pr: &PrRef) -> Result<Vec<Thread>>;
    fn create(&self, who: &Identity, draft: &PrDraft) -> Result<PullRequest>;
    fn update(&self, who: &Identity, pr: &PrRef, patch: &PrPatch) -> Result<PullRequest>;
    fn publish_review(&self, who: &Identity, pr: &PrRef, review: &Review) -> Result<ReviewReceipt>;
    fn merge(&self, who: &Identity, pr: &PrRef, how: &MergeRequest) -> Result<()>;
}
```

The tracker side needs three additions: a page of results in place of a whole list, a `me` identity
for the "assigned to me" filter, and a lane category. A thread anchor names a path, a side, a line and
the commit it was made against, because each provider anchors to a different one.

### O6 — Four verbs, and each one repairs

| Verb | What it does |
|---|---|
| **Start** | Creates the branch and the workspace, binds it, and sets the item to an `Active` lane. If a branch or a workspace exists, it uses that one, so Start is also Resume |
| **Open pull request** | Pushes, creates a draft pull request linked to the item, and fills the text from the item |
| **Update** | Fetches the base and merges it into the branch, in the workspace |
| **Finish** | After the merge: sets the item to `Done` if the provider did not, and offers to remove the workspace and the branch |

*Recommended.* Each verb shows its steps before it writes to the provider, and each step is a setting
of the project. There is no Hold: the user opens another workspace. **Cost:** the draft pull request
starts at the first push, not at Start as in `fm`, because GitHub refuses a pull request with no
commits.

### O7 — Break down gives a live item local steps

**Break down** on a live item makes one Kubiq mission that **stands for** the item, and opens it for
planning. It is a thin task: a link, and what the mission runner needs.

| Part | Owner | In Kubiq |
|---|---|---|
| Title, description, assignee, labels | The tracker | Shown, and locked. The task form already locks a pull-only task |
| State of the item | The tracker | Shown with the tracker's word. Kubiq offers a change, and does not map its lanes |
| Phase of the mission: planning, running, review | Kubiq | The mission's own status. The tracker never sees it |
| Plan, steps, prerequisites, runs, agents | Kubiq | Unchanged mission logic |

The steps are **disposable**. They never appear on the live board as items. The item's card shows them as
progress: *3 of 7 steps*. When the mission ends, Kubiq offers three things: change the item's state, post
a summary as a comment, and discard the steps. **Discard** archives the mission. **Publish as child items**
sends chosen steps to the tracker when the team needs to see them, and each one then is a live item.

*Recommended.* The mission runner sees a normal Kubiq mission, so its code does not learn about trackers.
**Cost:** the item can change while a mission runs. Kubiq marks the mission *The item changed* and shows
the difference. It does not rewrite the plan. Another person's machine does not see the steps.

### O14 — A copy moves only when the user says so

**Copy to Kubiq** makes a normal Kubiq task from the item, with its link. From then on Kubiq owns it: every
field can change, it can become a mission, and it works offline. Two actions talk to the tracker:

- **Push** shows what changed in Kubiq and writes the fields the user keeps ticked. The steps stay local.
- **Pull** shows what changed in the tracker and takes the fields the user keeps ticked.

A field that changed on both sides shows both values, and the user picks one. The card carries a mark when
either side is ahead.

*Recommended.* One rule replaces three settings. The task-source layer decides with a direction, an
authority and a lane map, and it runs on a timer. Those stay as **Keep in step automatically**, an option of
the binding that is off for a new one. **Cost:** a copy gets old when nobody pulls. That is the meaning of
a copy, and the mark says it.

*Why keep it beside Live with steps:* the two differ in one point, which is who owns the item's own fields.
Live with steps is the default for a team. Copy is for work offline, for a rewrite of the item before
anyone sees it, and for a tracker where the user can read but not write.

## 4. The interface

### O8 — A board has a source, and the Tasks mode draws both

No new rail mode. `boards.toml` gains a source for each board: Kubiq, or a tracker binding with a
saved filter. A remote board is one more centre tab beside **Tasks**. A project setting says which
board opens first. A project that works only online hides the default board.

| Surface | Kubiq board | Remote board |
|---|---|---|
| Columns | Seven lanes | The tracker's states (`O2`) |
| Views | Board | Board, and a list for long results |
| Filter | Local | The provider's, saved per tab: *Mine*, *This iteration*, a query |
| Card | Task marks | Type, key, state, assignee, then the activity line: branch, pull request, checks |
| Detail | The task form | The item's fields, its comments, its activity with the verbs of `O6`, and its steps |
| Holds | Local tasks, copies, and the missions of live items | Live items |

**Pull requests** is another tab of the same mode, with the lists *Needs my review*, *Mine* and *All
open*. A row opens a pull request tab: the description, the checks, the reviewers, the threads and the
changed files.

A mission that stands for a live item is on the Kubiq board with the item's key, and its progress is on the
item's card on the remote board. A click on either opens the same mission.

*Recommended.* **Cost:** the board view reads `TaskRecord` directly, so it needs a small card model
that both sources fill. That refactor is the first slice, and it changes no behaviour.

### O9 — A review is a local draft, and a person publishes it

1. **Review** fetches the head of the pull request and opens it in a workspace of its own, detached.
   The diff is local, so go-to-definition and tests work on it.
2. The user, an agent, or both add to one **review draft**: a summary, replies, new line comments and a
   proposed verdict. An agent writes through MCP tools, not through a file that must be parsed.
3. The host checks each entry against the pull request: the thread exists, and the line is in the diff.
4. The user edits, drops or accepts each entry, picks the verdict and presses **Publish**.

The other direction is the same surface. **Address the threads** starts an agent in the activity's
workspace with the open threads as its task. Its replies are a draft too.

*Recommended.* **Cost:** an agent cannot approve or publish by itself. An automatic mode is a policy
question, and not a part of this proposal. A provider that has no batch publish gets the entries one
by one, so a failure in the middle leaves a part published. The draft marks what went out.

### O10 — Agents read the remote, and propose writes

One MCP server gives an agent the current activity: the item, its comments, the pull request, its
threads and its failed checks. The write tools (comment, set state, open a pull request) ask the user,
unless the agent definition allows them. The token never reaches the agent.

*Recommended.* The text of an item or a thread comes from outside, so the server marks it as data and
not as instructions. **Cost:** an agent that has its own `gh` or `az` sign-in can go around this. That
is the isolation policy's matter.

### O11 — Refresh by view, not by project

The host refreshes what a window shows: the open board, the open pull request, and the activities that
have a workspace. The interval is one minute for a view on screen and none for a hidden one. An action
by Kubiq refreshes its own item at once.

*Recommended.* It keeps the calls within a provider's rate limits with many projects open. **Cost:** a
notification for a review request needs one slow poll per connection, which is off until the user
turns it on.

### O12 — GitHub and Azure DevOps come first, together

Neither provider is the pilot for the other. A slice that adds a remote call is done when both
providers pass it. GitHub is in the base: its API is open to every user, and one connection answers
both traits. Azure DevOps implements the same two traits through the registries.

*The order is settled. The base is recommended.* Two unlike providers from the first slice keep the
traits honest: Azure DevOps has real states, a hierarchy and conditional writes, and GitHub has none
of the three. **Cost:** each slice is larger. [`editions-proposal`](./editions-proposal.md) §7 lists
GitHub as an example of a paid task source, so the owner confirms this row before slice 2.

### O13 — The connect page asks for the way in first, and then only for what it needs

The page asks for the application, then the instance, then the way in, then the name. Only the way in
decides whether the first two matter. The faults that follow from this order:

| What the user sees | Why it is wrong |
|---|---|
| **Application** before **How** | A pasted token uses no application. The row warns about a browser flow that the user did not choose |
| **Another instance…** in the **Application** picker | It is not an application. It means *no registration, type an address*, so one control answers two questions. With a pasted token it answers neither |
| `https://gitlab.example.com` as the example for every provider | It is wrong for each provider but one |
| **Open a browser** for Azure DevOps, with no application in the build | Microsoft registers no new application for that flow, so a new user cannot finish it |
| **Paste a token**, then a second page for the token | Nothing says which permissions the token needs, or where to make it |
| **Connect** is disabled | The reason is a tooltip, and the missing row can be below the fold |

The page becomes two steps.

**Step 1 — the provider.** A list with one row for each provider: its icon, its name, and what Kubiq uses
it for, such as *Repositories, issues, pull requests*. A click opens step 2.

**Step 2 — one form for that provider.** The way in comes first, and a recommended one is picked.
The rows below it change with it.

```text
 ← Connectors › Azure DevOps             ← Connectors › GitHub

 Sign in with                            Sign in with
 [● Access token] [  Microsoft  ]        [● Access token] [  Code in browser  ]

 Organization URL                        Where
 [ https://dev.azure.com/contoso   ]     [● github.com] [  Enterprise server  ]

 Access token         Create one ↗       Access token         Create one ↗
 [ ••••••••••••••••••••••••••••••• ]     [ ••••••••••••••••••••••••••••••• ]
 Work items: read and write              Issues: read and write
 Code: read and write · Build: read      Pull requests: read and write
                                         Contents: read and write · Checks: read
 Name                                    Name
 [ contoso                         ]     [ GitHub                          ]

                  Cancel  [ Connect ]                     Cancel  [ Connect ]
```

| Way in | Rows it asks for |
|---|---|
| Access token | The address if the provider needs one, the token, the name |
| Microsoft (Azure DevOps) | The organization URL, the Microsoft identity, the name. **Add an identity** signs in on this page and comes back to it |
| Code or browser | The address if the provider needs one, the name. **Application** shows only when there is a choice to make |

The address row, for each provider:

| Provider | Label | Example | When it shows |
|---|---|---|---|
| GitHub | Server URL | `https://github.example.com` | Only for **Enterprise server** |
| GitLab | Server URL | `https://gitlab.example.com` | Only for **Own server** |
| Gitea | Server URL | `https://gitea.example.com` | Always |
| Azure DevOps | Organization URL | `https://dev.azure.com/contoso` | Always. A server collection URL is accepted |
| Atlassian | Site URL | `https://contoso.atlassian.net` | Always |
| Microsoft (Entra ID) | Tenant | `contoso.com` | Always, and it can be empty |
| Google Workspace, Trello | None | None | Never |

The rules behind the form:

- **Another instance… goes away.** The address is a row of its own. **Application** lists applications
  only, and it shows only for a code or browser way in.
- **Each provider declares its own words**: the label, the example and the help of its address, the
  permissions a token needs, and the page where a token is made. The interface has no text that is
  written for one provider and shown for another.
- **A way in that cannot work is disabled, and its reason is under it.** *This build has no GitHub
  application. Register one.* The link opens the registration and comes back.
- **The name is filled in**, from the organization or the provider. The user can change it.
- **Connect is always enabled.** With a row missing, it marks that row and scrolls to it.
- **A failure stays on the form**, beside the row that caused it. The user corrects one value and tries
  again. The token stays in the field until the page closes.
- **The end is a check, not only a saved row**: *Signed in as Ada Lovelace. Work items ✓, code ✓, build ✗
  — the token has no build permission.* The connection is kept, and the message says what will not work.

*Recommended.* The host's flows and messages stay: the interface holds the token and answers the host
when it asks. **Cost:** the check needs one read of each kind, and a new message for its answer. A
provider's token page and its permission names change, so they are text to maintain.

## 5. The two first providers

| Need | GitHub | Azure DevOps | What the layer takes from it |
|---|---|---|---|
| Address | The cloud, or an Enterprise URL. The repository comes from the git remote | An organization URL and a project. A repository is inside the project | The connection holds the address. The binding holds the container |
| Sign-in | Pasted token, or a device code | Pasted token, or Entra through another connection | `Identity` hides the difference from both traits |
| Item | Issue. Its type is a label | Work item, with a type from the project's process | The type is text, and `kind_hint` maps it |
| States | Open and closed | A list for each type, with a category | `lanes()`, plus the category of `O2` |
| Filter | Search syntax | WIQL | Shared fields, plus one text field in the provider's own language |
| Safe write | No precondition: read again, then write | The server refuses an old revision | `Revision`, and a flag that says how strong it is |
| Item to pull request | A closing reference | An artifact link | Row 2 of `O4` |
| Checks | Check runs and commit statuses | Branch policies and builds | One `Check`: name, state, required, URL |
| Verdict | Approve, or request changes | A vote with five values | Approve, approve with notes, wait, reject. A flag for each |
| Thread | Resolved or not. A change to that needs GraphQL | A status on each thread | Open or resolved. `thread_resolve` is a flag |
| Merge | Merge, squash or rebase. Auto-merge | The same, and a rebase with a merge commit. Auto-complete | The list of strategies in `ForgeCaps` |

**One contract test runs against both.** Each provider has recorded answers for the same scenario: list,
open, change a state, meet a conflict, read a pull request, publish a review. A need that only one
provider can express becomes a capability flag, and never a branch on the provider's name.

## 6. Staging

| # | Slice | Path | Useful alone |
|---|---|---|---|
| 0 | Connections: an organization for each Azure DevOps connection (`G633`), Trello in the picker (`G441`), and the clone token sent only to its own host. Then the connect page of `O13` | A | Yes |
| 1 | A card model between the board view and `TaskRecord`. A source on each board | C | No |
| 2 | The tracker half of both providers, and a read-only remote board with filters, a list and the detail | B, C | Yes. The same client gives path B its GitHub sync |
| 3 | Writes on a remote board, for both: state, assignee, comment and new item | C | Yes |
| 4 | Activities: the evidence join, `WorkspaceBinding::Remote`, **Start** and **Finish** | C | Yes. This is the slice that makes the paradigm visible |
| 5 | **Break down** and the end of a mission (`O7`), then **Copy to Kubiq**, **Push** and **Pull** (`O14`) | B, C | Yes. The four ways to work are complete |
| 6 | The forge trait, with both providers: the pull request lists, detail and checks, then **Open pull request** and merge | C | Yes |
| 7 | The review draft, publish, and **Address the threads** | C | Yes |
| 8 | The MCP server (`O10`), and **Publish** for a local task or a step | C | Yes |

Path B's own remainder runs beside these: **Unlink** on a card, comments and checklists, default lane maps
for the automatic option, and an HTML body turned into markdown. Slice 2 needs the last one too.

## 7. For the owner to decide

1. **§1** — the four ways to work, chosen for each item, with **Live** as the start for a tracker item.
2. **O7** — the steps of a live item are disposable, and only a chosen one is published.
3. **O14** — a copy moves only by **Push** and **Pull**, and the automatic sync is an option.
4. **O12** — GitHub and the forge trait are in the base.
5. **O6** — whether Start sets the item's state and assignee with no question.
6. **O13** — whether the connect page is the two steps above. The check at the end can come later.

## Related docs

- [`task-sources-proposal.md`](./task-sources-proposal.md) — path B, the trait that `O5` extends
- [`features/workbench-tasks.md`](../features/workbench-tasks.md) — the board, its named boards and the
  mission
- [`features/connectors.md`](../features/connectors.md) — the identity that both traits use
- [`features/workbench-git.md`](../features/workbench-git.md) — workspaces and the hand-off row
- [`tech/decisions.md`](../tech/decisions.md) — `D249` to `D254`, the workspace model

## Next steps

- Settle §7, then cut slice 0 and slice 1 as cards
- Check the evidence rows of `O4` against a real Azure DevOps project and a real GitHub repository
