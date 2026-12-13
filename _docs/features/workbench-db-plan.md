---
id: feat-workbench-db-plan
title: Plan analyzer — PostgreSQL plans
kind: feature
status: draft
summary: DB mode's plan analyzer — the centre tab a PostgreSQL plan opens in (graph, table, stats and raw views, findings, Re-explain, Ask agent), the capture and pev2-style enrichment, the readers for JSON, XML, YAML and text plans, a pasted plan, and the `*.pgplan.md` document and its viewer.
read_when: you are changing the plan analyzer — its tab, the plan capture, the enrichment or the finding rules, a plan format reader, the plan tools and "Ask agent", or a `*.pgplan.md` document
updated: 2026-12-13
verified: 2026-11-10
code_anchors: [crates/kubiq-db/src/pg/plan/mod.rs, crates/kubiq-db/src/pg/plan/compare.rs, crates/kubiq-db/src/pg/plan/redact.rs, crates/kubiq-db/src/pg/plan/answer.rs, crates/kubiq-host/src/mcp/sql/plan_tools.rs, crates/kubiq-host/src/mcp/sql/plans.rs, crates/kubiq/src/ui/db/analyzer.rs]
depends_on: [feat-workbench-db, tech-decisions]
review_cycle: monthly
---

# Plan analyzer — PostgreSQL plans

## Purpose

The plan analyzer reads a PostgreSQL plan and shows where its time goes. A SQL tab's plan opens
it, and so do a pasted plan and a `*.pgplan.md` file. The SQL tab and its **Explain** belong to
[DB mode](./workbench-db.md). The decisions behind the analyzer are `D263`, `D266` and `D267` in
[the decision register](../tech/decisions.md).

## Behaviour

**Open in analyzer** on a PostgreSQL plan opens a centre tab, `Plan · <first words>`, on its own
session (`D263`). Its toolbar has the views **Graph**, **Table**, **Stats** and **Raw** (and
**Compare** when the tab holds two plans), **Re-explain**, the **Analyze** and **Buffers** toggles,
the toggles the server version allows (**Generic plan** from 16, off with Analyze and a tooltip that
says why, **Memory** from 17, **Serialize** from 17 with Analyze, **Timing** with Analyze), **Save
plan…** with **Redact literals**, **Export…**, **Analyze a plan…** and **Ask agent**. A statement
with a `$n` and no Generic plan fails with an error that names Generic plan, and says to turn
Analyze off when it is on. The Raw view is selectable text. A
re-explain keeps the plan it replaces, and **Compare** shows the totals and each node's figures
side by side, before and after. The graph draws one card
for each node, with its exclusive time, a meter and its findings. The left edge of a card has the
colour of its worst finding (`danger`, `warning`, `info`). The detail pane shows the selected
node's figures, its findings and every field, grouped. The findings list at the bottom selects a
node on click. The arrow keys walk the tree, Enter opens or closes the detail, and cmd/ctrl-Enter
re-explains (key context `DbPlan`).

**Agents** work on the same plan (`D267`). **Ask agent** sends the plan to the host under a plan
id, redacted when **Redact literals** is on, and a short prompt with a
`kubiq://<project>/db/plan/<id>#node=<selected>` link. The prompt never pastes the plan. The agent
bound to the plan gets it, queued while its turn runs. With no bound agent, the new-agent dialog
opens with the prompt and `kubiq-sql-read` ticked. The first agent that reads, shows, annotates or
proposes on a plan binds it. A tab with a bound agent is marked agent-controlled: a left edge and
a ◆ in `agent_controlled`, and an **Agent · <title>** chip. A card counts the notes on its node
(`✎ n`). The detail pane shows the notes with each agent's name, and the open proposals: the kind,
the SQL, the reason, the finding ids, and **Apply** and **Dismiss**. **Apply** opens the SQL in a
SQL tab on the plan's connection, where the user runs it under the tab's own lock and write
confirm. Either button drops the card, and the host prompts the agent once: an applied proposal
asks it to explain again and `compare_plans`, a dismissed one tells it not to propose that again.
An agent's plan that has no tab in the window opens one and never takes focus. `show_plan` also
shows the tab and selects its node.

The tools are on both SQL servers (`mcp/sql/plan_tools.rs`, the store `mcp/sql/plans.rs`). A plan
is named by its id, by the link, or by a `*.pgplan.md` path in the project, which keeps one entry
for each file. The host keeps at most 32 plans for each project, in memory. A plan captured on a
connection the agent cannot see is refused. `explain` and `analyze_plan` answer the plan id and the
digest (`pg::plan::digest`), whose findings carry an `id`: their place in the plan's findings.
`explain` with `analyze` is armed (`D262`): the plan id and digest, or the refusal, are the next
prompt. `read_plan` answers one node (its figures, every field, its findings, its children and the
notes on it), a subtree (at most 200 rows) or the raw text (at most 200 000 characters);
`compare_plans` the totals with their change, the changed node pairs (at most 50) and the findings
each side has alone (`pg::plan::answer`). `save_plan` writes a new file only, by default
`plans/<title>.pgplan.md`. `annotate_plan` takes a note of at most 500 characters, 50 for each
plan. `propose` takes a kind (`index`, `rewrite`, `analyze`, `vacuum`, `setting`), the SQL, a reason
and finding ids, at most 20 open proposals for each plan. A `rewrite` on a plan with a connection
also opens a shared editor (`rewrite · <title>`) with the statement.

## Implementation

The capture is `EXPLAIN (FORMAT JSON, …)` with the options the server version supports
(`pg::plan::capture::explain_options`: `SETTINGS` from 12, `WAL` and `BUFFERS` without `ANALYZE`
from 13). The PostgreSQL driver's `explain_with` runs it. A statement that `capture::classify` finds
read-only runs in `BEGIN READ ONLY`, and so does a plain plan under the read-only guard
(`ExplainOptions::read_only`). `capture::ExplainGates` decides which of `GENERIC_PLAN`, `MEMORY`,
`SERIALIZE` and `TIMING OFF` a server and the Analyze toggle allow, and the tab shows only those
toggles. Every analyze is rolled back. Re-explain reads the SQL tab's lock
again each time. The model, the enrichment and the rules are `kubiq-db`'s `pg/plan/` (`model.rs`,
`enrich.rs`, `findings.rs`). The enrichment follows pev2: time × loops ÷ processes (the Gather's
launched workers plus one), exclusive time and cost without InitPlan subtrees, and the estimate
factor. A CTE's time and buffers are subtracted from the `CTE Scan` nodes that read it, the first
scan first, so the CTE counts once. A plan reads up to 1 000 JSON levels (`model::MAX_JSON_DEPTH`).
Every analysis runs on a thread with a 256 MiB stack, reserved and not committed, because a paste
can mix formats and its depth is known only once it is read. A `CreateIndex` suggestion names only columns a
condition compares directly, quoted by `pg::quote_ident`: a column only inside a function call
(`lower(email)`) gives none. The tab caches the graph layout and each node's findings when the plan
arrives, and the graph builds only the cards in sight. A saved layout keeps the tab's place
(`PanelKind::DB_PLAN`). After a restart its plan is gone and the panel stays hidden. The rules find hotspots, misestimates, rows removed by a filter, heap fetches, hash and sort
spills, temporary I/O, cache misses, slow I/O, nested loops, a worker shortfall, lossy bitmaps,
Memoize misses, disabled nodes, startup cost under a Limit, JIT, planning time, triggers and time
that no node accounts for. The tab's state is `state/db/analyzer.rs`, its handlers
`app/db/analyzer.rs`, and its view `ui/db/analyzer.rs`.

The analyzer reads every `EXPLAIN` format (`pg/plan/read.rs`): JSON, XML (`quick-xml`), YAML
(`serde-saphyr`, under depth and alias limits) and text (`pg/plan/text.rs`, a port of pev2's
`fromText`). The format is detected for each chunk, and each plan keeps the format of its chunk. A
paste is cleaned first: the psql `QUERY PLAN` header, the row count, `+` marks, table borders, a
CSV-quoted cell or quoted lines, force-wrapped lines and an `auto_explain` log head. An
`auto_explain` plan in a CSV log (`csvlog`) is read from the message field of each `duration:`
record. The text reader gives each child the `Parent Relationship` JSON gives it (`Outer`, `Inner`,
`Member`, `Subquery`), and reads an Aggregate's `Group Key`, `Hash Key` and `Sort Key` lines as
`Grouping Sets`. The text
reader mends a wrapped line by its parentheses, and a parenthesis inside a `'…'` literal does not
count. A line that starts a node, an `InitPlan`, a `SubPlan`, a `CTE` or a `Worker` continues the
line before only when it first closes a parenthesis that line left open. An Incremental Sort's
`Full-sort Groups` and `Pre-sorted Groups` nest as in JSON. The text reader runs in linear time
and takes at most 4 MiB (`text::MAX_TEXT`). The analysis of a paste, a dropped file, a re-explain
and a `*.pgplan.md` edit runs on a background executor (`PlanJob`). The tab shows **Reading the
plan…** until it is done, and an answer older than the tab's last job is dropped. A paste with
several plans gives one **Plan n** pill for each. **Analyze a plan…** (the DB explorer's header,
the analyzer's toolbar, and the `⌘K` navigator's command) opens a dialog: a plan field filled from
the clipboard (up to `read::MAX_PASTE`), the detected format (read again only when the text or the
override changes) and a format override, a query field, and an optional connection that gives the
tab Re-explain and the toggles. Escape closes it. A regular file dropped on the analyzer's body
replaces its plan, read only up to `MAX_PASTE`, and a `*.pgplan.md` file gives its first `pgplan` block. The
`analyze_plan` tool takes every format too. **Save plan…** writes the tab as a `*.pgplan.md`
document (`pg/plan/doc.rs`): front matter with the connection's `server_version`, the `sql` block
and the plan verbatim in a `pgplan` block. With **Redact literals** on, `pg/plan/redact.rs` replaces
each literal in the statement and the plan's expressions with a `$n` parameter, and the front matter's
`options` list says `redacted`. A literal is `'…'`, `E'…'`, `$tag$…$tag$` or a number (also `0x`,
`0o`, `0b`, `_`). A literal with a line break is one parameter. A comment keeps its marks and loses
its words. The expression keys include `Conflict Filter` and `Remote SQL`. **Export…** writes the
plan alone, in its own format, redacted when Redact literals is on. Save plan… opens an
untitled tab and the Save as question, seeded with `plans/<title>.pgplan.md`.
A second untitled tab of the same name is numbered before the compound suffix
(`<title>-2.pgplan.md`), so the viewer still claims it. The front matter is read to the end of each
line: a `#` in a title is text. A `*.pgplan.md` file opens in the **Plan analyzer** viewer
(`ui/db/plan_doc.rs`, `D266`), which draws its first `pgplan` block. A document with two or more
`pgplan` blocks compares the first two (`pg/plan/compare.rs`, nodes paired in pre-order), with the
headings above the blocks as labels. Its layouts are Preview, Split
and Source, and an edit re-runs the analysis. The viewer keeps its plan tab in the `PlanDocs`
global, keyed by the project and the file tab. The editor drops the entry when the file tab closes
or Save as moves it to another path.

## Related docs

- [DB mode](./workbench-db.md) — the SQL tab, **Explain** and the SQL MCP servers' tool table
- [DB advanced mode](./workbench-db-advanced.md) — the PostgreSQL administration views
- [Decision register](../tech/decisions.md) — `D263`, `D266` and `D267`
- [Backlog](../backlog.md) — `G550` and `G551`
