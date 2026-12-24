---
id: inbox-upstream-projects
title: Proposal — upstream projects, the common ground of the providers and how a project is configured
kind: proposal
status: proposal
summary: What Azure DevOps, GitHub, GitLab, Jira, Trello and others have in common, and one shape for what they do not. A Kubiq project connects to several upstreams, each with a tracker half, a forge half or both. Item types get a role, states get a category, and one neutral item carries standard fields plus the custom fields a provider declares. Capabilities become the rights of this user on this item before they reach the interface, which never asks which provider it shows. Also holds the settings of an upstream, the two provider traits and the restructured connect page.
read_when: you are adding a provider, or designing how a project is connected to one, the neutral work item, custom fields, provider capabilities, or the connect page
updated: 2026-12-24
depends_on: [inbox-online-tasks, inbox-task-sources, feat-connectors, tech-transport, tech-decisions]
---

# Proposal — upstream projects, the common ground of the providers and how a project is configured

> **Implementation status, 2026-12-24: partially implemented.** The common model is built with GitHub and Trello. GitLab, Jira, Bitbucket and Gitea providers are not.
> This block was checked against the code. Where the text below states another status, this block is correct.
>
> **Done**
>
> - A project has a list of providers with settings pages (`crates/kubiq/src/ui/providers/`).
> - The host has the neutral item, custom fields, roles, categories and rights (`crates/kubiq-proto/src/tasksrc.rs`, `tasksrc/rights.rs`).
> - `TaskProvider` and `Forge` are the two traits (`tasksrc/mod.rs`, `forge.rs`, `D301`).
> - A scenario test runs against providers (`tasksrc/scenario.rs`), and the connect page has two steps.
>
> **Missing**
>
> - GitLab, Jira, Bitbucket and Gitea providers (`G640`).
> - Writes for the priority, the cycle, the area and the estimate (`G638`).
>
> **Built in a different shape**
>
> - The base has no Azure DevOps provider. An edition registers one.

**Built (`D301` to `D307`):** the list of providers, their settings pages, the roles, the categories, custom
fields, rights, the two traits, the scenario test and the two-step connect page. The interface calls an upstream a
*project provider*.
**Not built:** GitLab, Jira and Gitea as providers (`G640`), and Bitbucket. `ItemWrite` cannot change the priority,
the cycle, the area or the estimate (`G638`). No provider was tried with a real account (`G634`).

[`online-tasks-proposal`](./online-tasks-proposal.md) says how a person works with a remote item, and holds the
staging and what the owner settled. This document says how a Kubiq project is connected to the places those items
come from, and what they have in common. Its decisions are `U1` to `U9`.

## 1. The common ground

Every tracker answers the same seven questions, each in its own words:

| Question | Azure DevOps | GitHub | GitLab | Jira | Trello |
|---|---|---|---|---|---|
| Where are the items? | Project | Repository | Project | Project | Board |
| Who shares them? | Team | | Group | Board | |
| What is an item? | Story, bug | Issue | Issue | Story, task, bug | Card |
| What are its steps? | Task | Sub-issue | Task | Sub-task | Checklist entry |
| What groups it? | Epic, feature | Milestone | Epic, milestone | Epic | List, label |
| Where has it got to? | A state for each type | Open or closed | Open or closed | A workflow for each type | A list |
| When is it planned? | Iteration | Milestone | Iteration, milestone | Sprint | Due date |

The answers differ in **four ways**, and the design has one place for each:

| Difference | Handled by |
|---|---|
| Another word for the same thing | A label that the provider declares. The interface says *Sprint* or *Milestone* |
| Another shape of the same thing | A small closed list: the kinds of step (`U3`), the kinds of state (`U4`) |
| Something that only some have | A capability that can be absent (`U7`) |
| Something that only one team has | A custom field, with a mapping (`U6`) |

A difference that fits none of the four is left out until a second provider needs it.

### What exists in Kubiq

| Piece | State | What is missing |
|---|---|---|
| `Binding`, `tasksrc.toml` | The file holds a list. The service writes a list of one | Several upstreams, roles, teams, rules |
| `RemoteItem` | Key, URL, lane, title, body, labels, assignees by name, parent, checklist, comments | A person's id, the iteration, a state category, custom fields |
| `ProviderCaps` | Twelve flags for the whole provider | Anything about this user or this item |
| `ConfigField`, facets | Settings a provider declares and the base draws | The same for the fields of an item |

The design extends these types. It adds no second layer beside them.

## 2. The connection between projects

### U1 — A Kubiq project has a list of upstreams, and each has two halves

An upstream has a short name, a colour, a connection and a container. Its **tracker** half gives work items and
its **forge** half gives pull requests. One of them can be off.

| Case | Upstreams |
|---|---|
| All in one place | `Shop` on Azure DevOps, or `web` on GitHub, both halves |
| Items and code apart | `Shop` on Jira for items, `web` on Bitbucket or GitHub for pull requests |
| Several teams | `Shop`, `Payments`, and an open-source `lib` on GitHub |

*Recommended.* The user adds one thing, and a mixed setup is not a special case. **Cost:** an item can arrive
through two upstreams of one container. The host knows it by connection, container and id, and shows it once.

### U2 — The settings of an upstream are the same groups for every provider

| Group | Settings | Default |
|---|---|---|
| **Scope** | The container, a team where there are teams, the repositories for pull requests | The repository that the git remote names |
| **Whose items** | A searchable list with several choices: *Me*, *Unassigned*, the team, any person, or everyone. It is where the assignee filter starts. And a change to another person's item: Ask, or Never | *Me* and *Unassigned*. Ask |
| **Types** | Which types are tasks, steps or groups (`U3`) | User Story, Bug and Product Backlog Item are tasks. The rest is from the provider |
| **States** | The category of each state, the hidden ones, and the state to set at the start, on a pull request and at the end (`U4`) | From the provider |
| **Filters** | The standard fields, the chosen custom ones, and a query in the provider's language where it has one | The current sprint or milestone, when there is one |
| **Fields** | Which custom fields are on the card, in the filters, in the detail (`U6`) | None |
| **New item** | Type, and a value for each required field | From the filters |
| **Work on this** | Which writes are ticked in its dialog (assign, change state), and the branch pattern | Both ticked. `feature/{key}-{slug}` |
| **Agents** | Read, comment, change state, open a pull request | Read. The rest asks |

**A new upstream needs two or three answers.** The rest is filled in, and the page shows what it means at once.
A closed group has its value in its title, so the page is readable with none open.

```text
 Settings › Project › Upstreams › Add

 Connection   [ contoso · Azure DevOps  ▾ ]      Connection   [ ada · GitHub           ▾ ]
 Project      [ Shop                    ▾ ]      Repository   [ contoso/web            ▾ ]
 Team         [ Web ×  Mobile ×         ▾ ]
 Use it for   [✓] Work items                     Use it for   [✓] Issues
              [✓] Pull requests: 2 repos                      [✓] Pull requests

 42 items match · 6 are yours                    18 items match · 3 are yours
 ▸ Types · story, bug are tasks                  ▸ Types · issue, sub-issue
 ▸ States · 5 mapped                             ▸ States · open, closed
 ▸ Filters · current sprint                      ▸ Filters · open
 ▸ Work on this · assign, activate, branch       ▸ Work on this · assign, branch
```

*Recommended.* The provider declares the labels and the lists, and the base draws the page. **Cost:** the
settings are of this machine. A team shares them by an export, which is a later step.

### U3 — Each type of item gets a role

| Role | Meaning in Kubiq |
|---|---|
| **Task** | An item a person picks and works on |
| **Step** | A part of a task, drawn inside it |
| **Group** | Context: a breadcrumb and a filter |
| **Hidden** | Never fetched |

**The user sets the role of each type in the settings of the upstream.** The page lists the types that the project
really has, custom ones included, and any of them can be a **Task**, an Epic too. The start is:

| Provider | Task | Step | Group |
|---|---|---|---|
| Azure DevOps | User Story, Product Backlog Item, Bug, and the main type of another process | Task | Epic, Feature |
| Jira | Story, Task, Bug | Sub-task | Epic |
| GitHub, GitLab | Issue | Sub-issue, Task | Milestone, Epic |
| Trello | Card | Checklist entry | |

A provider with no types has one, and it is a **Task**. When a task has a child that is also a task, such as an Epic
and its Story, each one is an item of its own, and the parent shows the child as a link. What a step can do is one capability, in place of the `hierarchy` and `checklist` flags:

| `steps` | A step has | Providers |
|---|---|---|
| `Items` | A key, a state, an assignee. An agent can take it, and a mission can link to it | Azure DevOps, GitHub, GitLab, Jira |
| `Checks` | A text and a tick | Trello, and a checklist in a description |
| `None` | Nothing upstream. Local steps still work | |

*Settled.* A mission stays at two levels, the item and its steps. **Cost:** a type set as a task with many children,
such as an Epic, does not bring them into its mission.

### U4 — Each state gets a category, and a provider says how a state changes

The five categories are **Proposed**, **Active**, **Review**, **Done** and **Dropped**. Only a category drives
behaviour. A person always reads the provider's own word.

| `states` | A change is | Providers |
|---|---|---|
| `Workflow` | To one of the states that this item can reach now. The provider is asked for them | Jira, Azure DevOps |
| `Columns` | To any column | Trello |
| `OpenClosed` | Open or close | GitHub, GitLab, Gitea |

**An open-or-closed tracker can use its labels as states.** Many teams write `status: doing` or
`workflow::review`. A setting names the labels, and they become columns that a card can be dragged to. With no
such labels, **Active** and **Review** come from the activity: a workspace, an open pull request. Nothing is
written upstream, and the board says that the column is derived.

*Recommended.* **Cost:** two people with different label settings see different columns.

## 3. The abstraction

### U5 — One neutral item, with standard fields

| Field | Content |
|---|---|
| `id`, `key`, `url`, `revision` | Identity, and a safe write |
| `title`, `body` | The body has a format, and a write goes back in the format it came in |
| `item_type` | The provider's name, its role, its colour |
| `state` | The provider's name, its category |
| `assignees`, `author` | A person: id, name, avatar, and whether it is me |
| `priority` | The provider's word, and a neutral rank |
| `cycle` | When it is planned: an iteration, a sprint, a milestone or a due date |
| `area` | Which part of the product: an area path, a component |
| `labels`, `estimate`, `created`, `updated` | |
| `parent`, `steps` | A short form: key, title, state |
| `comments`, `links` | With the detail. A link is a branch, a commit, a pull request or an item |
| `fields` | The custom fields (`U6`) |

A list answers the short form, and the detail answers the rest. A field that was not read says so, and an empty
value never stands for it.

### U6 — A custom field is declared by the provider and drawn by the base

The provider lists the fields that this upstream has. Each one has a key, a label, a kind (text, number, date, yes
or no, choice, several choices, person, rich text), its values as a searchable list, the types it applies to, and
whether it can be written.

| Provider | Where custom fields come from |
|---|---|
| Azure DevOps | The process of the project |
| Jira | The fields of the project and the type |
| Trello | The board's custom fields |
| GitHub | None on an issue. The fields of a GitHub project are a later step |
| GitLab | None at first |

The user picks where each one shows. **A custom field can also fill a standard one**: a *Squad* as the area, *Story
points* as the estimate, a *Severity* as the priority. Every screen then uses the standard field, and the view of
all upstreams can filter and sort by it.

*Recommended.* **Cost:** a kind that the base does not know is shown as text and cannot be edited.

### U7 — Capabilities become rights before they reach the interface

A capability of the provider is not enough. The host joins three levels:

| Level | Example | Known from |
|---|---|---|
| **Provider** | This tracker has no areas | Code |
| **Upstream** | This token cannot write code. This process has no estimate | A check when it is connected, and each refusal |
| **Item** | This item can go to *Resolved*, and it is not yours | The item, its type, and the rules of `U2` |

The interface gets one answer for each action:

| Right | The control is |
|---|---|
| `Absent` | Not drawn |
| `Denied(reason)` | Drawn and disabled, with the reason |
| `Ask` | Drawn, and it asks before it writes |
| `Allowed` | Drawn |

The actions are a closed list in the contract: change each standard field, write a custom field, comment, create an
item or a step, link, create a pull request, vote, resolve a thread, merge, run a check again. **No code in the
interface asks which provider it is.** An agent's tool call reads the same answer.

*Recommended.* **Cost:** a right can be wrong until the first refusal, because not every provider says what a token
may do. A refusal corrects the right and shows the provider's own words.

### The two traits

| Trait | Owns | Implemented by |
|---|---|---|
| **Tracker** — `TaskProvider`, extended | Containers, teams, types, states, fields, people, a paged query, the item, its writes, comments | Azure DevOps, GitHub, GitLab, Jira, Trello, Gitea |
| **Forge** — new | Pull requests, reviewers, checks, threads, a review, merge | Azure DevOps, GitHub, GitLab, Bitbucket, Gitea |

The forge has no local git: fetch, checkout and push stay with the git worker. It has the same rule for its own
differences:

| Difference | Neutral form |
|---|---|
| Approve and request changes, or a vote with five values, or approve only | Approve, approve with notes, wait, reject. Each one is a capability |
| Check runs, pipelines, branch policies, commit statuses | One check: name, state, required, URL |
| Thread states | Open or resolved. To resolve one is a capability |
| Merge, squash, rebase, and merge when ready | A list of strategies |
| How an item and a pull request are linked | A link of `U5`: an artifact link, or a closing word in the description |
| Where a line comment is anchored | A path, a side, a line and a commit |

## 4. Connections

### U8 — The connect page asks for the way in first, and then only for what it needs

Today the page asks for an application and an instance before it knows whether they matter. *Another instance…* is
an entry in a list of applications, but it means *type an address*. The example of the address is a GitLab URL for
every provider. The page becomes two steps: a list of providers, each with what Kubiq uses it for, then one form.

```text
 ← Connectors › Azure DevOps             ← Connectors › GitHub

 Sign in with                            Sign in with
 [● Access token] [  Microsoft  ]        [● Access token] [  Code in browser  ]
 Organization URL                        Where
 [ https://dev.azure.com/contoso   ]     [● github.com] [  Enterprise server  ]
 Access token         Create one ↗       Access token         Create one ↗
 [ ••••••••••••••••••••••••••••••• ]     [ ••••••••••••••••••••••••••••••• ]
 Work items, code: read and write        Issues, pull requests, contents: write
 Name [ contoso                    ]     Name [ GitHub                     ]
                  Cancel  [ Connect ]                     Cancel  [ Connect ]
```

| Provider | Address | Example | It shows |
|---|---|---|---|
| Azure DevOps | Organization URL | `https://dev.azure.com/contoso` | Always. A server collection is accepted |
| GitHub, GitLab | Server URL | `https://github.example.com`, `https://gitlab.example.com` | For an own server only |
| Gitea | Server URL | `https://gitea.example.com` | Always |
| Atlassian | Site URL | `https://contoso.atlassian.net` | Always |
| Microsoft (Entra ID) | Tenant | `contoso.com` | Always, and it can be empty |
| Google Workspace, Trello | None | | Never |

- **Each provider declares its own words**: the address, the permissions a token needs, the page that makes one.
- **Application** lists applications only. It shows for a browser or code way in, when there is a choice to make.
- **A way in that cannot work is disabled, with its reason under it.** Azure DevOps loses **Open a browser**:
  Microsoft registers no new application for that flow.
- **The name is filled in. Connect is always enabled**, and marks the row that is missing.
- **A failure stays beside the row that caused it.** The token stays in the field until the page closes.
- **The end is a check**: *Signed in as Ada. Work items ✓, code ✓, builds ✗*. It feeds the middle level of `U7`.

*Recommended.* The host's flows stay. **Cost:** the check needs one read of each kind and a new message. A
provider's token page and permission names change, so they are text to maintain.

### U9 — One contract test runs against every provider

Each provider has recorded answers for one scenario: list, filter, open, change a state, meet a conflict, add a
step, read a pull request, publish a review. A step that the provider cannot do must answer `Absent`, and not fail.
**A new provider is done when the scenario passes**, and the interface has no change.

*Recommended.* **Cost:** recorded answers get old, so each provider also has a live check that a person runs with a
real account.

## Related docs

- [`online-tasks-proposal.md`](./online-tasks-proposal.md) — the ways to work, the screens, the staging
- [`task-sources-proposal.md`](./task-sources-proposal.md) — the provider layer that this extends
- [`features/connectors.md`](../../features/connectors.md) — the identities as they are

## Next steps

- Check each provider's column in §1 and `U4` against its current API before its slice begins
- Try the roles and the categories on a real Azure DevOps project with a customised process
- Check what each provider says about the permissions of a token, for the middle level of `U7`
