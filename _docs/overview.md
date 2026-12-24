---
id: meta-overview
title: Documentation overview
kind: meta
status: current
summary: All the documentation of Kubiq on one page — each body of documents, its readers, its size, its condition, and what needs attention.
read_when: you want the state of the documentation as a whole, not the documents for one task
updated: 2026-12-24
verified: 2026-12-24
depends_on: [meta-librarian]
---

# Documentation overview

This page describes the documentation as a whole. To find the documents for a task, read
[`INDEX.md`](./INDEX.md). To find a proposal, read [`proposals.md`](./proposals.md).

The numbers are the state of 2026-12-24.

## The bodies of documentation

| Body | Readers | What it holds | Size |
|---|---|---|---|
| `_docs/` | People and agents who change Kubiq | This library: the product, the features, the technical rules, the open work | 162 documents |
| `help/` | People who use Kubiq, and their agents | The user manual. Kubiq ships it and shows it in the Help panel | 107 pages |
| `crates/agent-manager/_docs/` | People who change the harness library | Every fact about harness configuration, accounts and launches | 34 documents |
| `.claude/skills/` | Agents that change Kubiq | Eight skills, one for each area: the rules, the module maps and the recipes | 23 files |
| `AGENTS.md` | Agents that change Kubiq | The preamble that is always loaded: the architecture rules and the domain rules | 1 file |
| `README.md` | Everyone | What Kubiq is and how to start | 1 file |

When two bodies disagree, `_docs/` wins over a skill. The code wins over an implementation section.
A decision or a rule wins over the code, and the difference is a row in the backlog.

## The library, by folder

| Folder | Documents | Condition |
|---|---|---|
| `product/` | 3 | Good. One non-goal is in conflict with the tree (below) |
| `features/` | 22 | Good, but six areas are too long to read in one pass |
| `tech/` | 11 | Good. `decisions.md` and `transport-contract.md` are reference registers, not texts to read through |
| `references/` | 4 | External specifications, kept verbatim. They change only when the protocol does |
| `help/` | 4 | Good. `coverage.md` marks each place of the interface as documented |
| `wip/` | 27 | Mostly finished work. 22 of the 27 are ready to leave the folder |
| `inbox/` | 84 | 18 implemented, 45 partially implemented, 16 proposed only, 5 notes |
| `_meta/` | 4 | The rules of this library |
| `backlog.md` | 1 | About 500 open gaps, with 8 open questions and 10 deferred items |

"Good" means that a review compared the main claims with the code and corrected what it found. It
does not mean that each sentence was checked. The `verified` date of a document gives the last full
check.

## Where to start

| You want to | Read |
|---|---|
| Know what Kubiq is | [`product/overview.md`](./product/overview.md), then [`product/features.md`](./product/features.md) |
| Understand how it is built | [`tech/architecture.md`](./tech/architecture.md), then [`tech/project-structure.md`](./tech/project-structure.md) |
| Build, test or release it | [`tech/operations.md`](./tech/operations.md) |
| Know why something is as it is | [`tech/decisions.md`](./tech/decisions.md) |
| See what is missing | [`backlog.md`](./backlog.md) |
| Use Kubiq | [The manual](../help/index.md) |
| Write or change a document | [`_meta/authoring.md`](./_meta/authoring.md) |

## What needs attention

1. **Capabilities with no feature document.** The knowledge base, the project index, the Storage mode
   (`G601`), project discovery and the execution model. For the first two, a working note in `wip/`
   is the only description.
2. **Finished working notes.** 22 documents in `wip/` describe work that is in the tree. Each one says
   so at the top. `P34` in [`_meta/feedback.md`](./_meta/feedback.md) lists them.
3. **Long documents.** `features/workbench.md` has more than 3100 lines, and the ceiling is 500.
   `features/workbench-tasks.md`, `features/workbench-ide.md` and `tech/ui-and-design.md` each have
   more than 1200. `P33` has the list.
4. **One conflict.** `product/overview.md` has the non-goal "One person, one machine, one window". The
   tree has several windows, remote hosts and drones.
5. **Duplicate backlog ids.** `G103`, `G244`, `G245`, `G247`, `G249`, `G250` and `G251` each name two
   rows. `P8` has the reason that they are not renumbered.

## Keep this page true

Update it when a body of documentation appears or goes, or when an item of the last list closes. Do
not update it for each new document. `INDEX.md` lists those.

## Related docs

- [`_meta/librarian.md`](./_meta/librarian.md) — how the library is maintained
- [`_meta/review-log.md`](./_meta/review-log.md) — what each maintenance pass did
