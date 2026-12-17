---
id: feat-workbench-db-plan
title: Plan analyzer — PostgreSQL and SQL Server plans
kind: feature
status: draft
summary: DB mode's plan analyzer — the centre tab a PostgreSQL plan or a SQL Server showplan opens in (graph, table, stats and raw views, findings, Re-explain, Ask agent), the capture and pev2-style enrichment, the readers for JSON, XML, YAML and text plans and for showplan XML, a pasted plan, and the `*.pgplan.md` document and its viewer.
read_when: you are changing the plan analyzer — its tab, the plan capture, the enrichment or the finding rules, a plan format reader, the showplan reader or its rules, the plan tools and "Ask agent", or a `*.pgplan.md` document
updated: 2026-12-15
verified: 2026-11-10
code_anchors: [crates/kubiq-db/src/pg/plan/mod.rs, crates/kubiq-db/src/pg/plan/compare.rs, crates/kubiq-db/src/pg/plan/hypo.rs, crates/kubiq-db/src/pg/plan/redact.rs, crates/kubiq-db/src/pg/plan/answer.rs, crates/kubiq-db/src/mssql/plan/mod.rs, crates/kubiq-db/src/mssql/plan/findings.rs, crates/kubiq-db/src/mssql/plan/redact.rs, crates/kubiq-host/src/mcp/sql/plan_tools.rs, crates/kubiq-host/src/mcp/sql/plans.rs, crates/kubiq/src/ui/db/analyzer.rs, crates/kubiq/src/ui/db/analyzer/showplan.rs, crates/kubiq/src/ui/db/analyzer/raw_text.rs]
depends_on: [feat-workbench-db, tech-decisions]
review_cycle: monthly
---

# Plan analyzer — PostgreSQL and SQL Server plans

## Purpose

The plan analyzer reads a PostgreSQL plan or a SQL Server showplan and shows where its time goes. A SQL tab's plan opens
it, and so do a pasted plan and a `*.pgplan.md` file. The SQL tab and its **Explain** belong to
[DB mode](./workbench-db.md). The decisions behind the analyzer are `D263`, `D266` and `D267` in
[the decision register](../tech/decisions.md).

## Behaviour

**Open in analyzer** on a PostgreSQL or SQL Server plan opens a centre tab, `Plan · <first words>`, on its own
session (`D263`). Its toolbar has the views **Graph**, **Table**, **Stats** and **Raw** (and
**Compare** when the tab holds two plans), **Re-explain**, the **Analyze** and **Buffers** toggles,
the toggles the server version allows (**Generic plan** from 16, off with Analyze and a tooltip that
says why, **Memory** from 17, **Serialize** from 17 with Analyze, **Timing** with Analyze), **Save
plan…** with **Redact literals**, **Export…**, **Analyze a plan…** and **Ask agent**. A statement
with a `$n` and no Generic plan fails with an error that names Generic plan, and says to turn
Analyze off when it is on. The Raw view is selectable text, with a **Copy** of the engine's exact
output. JSON and a showplan are indented for reading, and Copy keeps the original. A text over
1 MiB is drawn line by line, with Copy but no selection. The SQL tab draws its raw plan with the
same view, for every engine. A
re-explain keeps the plan it replaces, and **Compare** shows the totals and each node's figures
side by side, before and after. The graph draws one card
for each node, with its exclusive time, a meter and its findings. The left edge of a card has the
colour of its worst finding (`danger`, `warning`, `info`). The detail pane shows the selected
node's figures, its findings and every field, grouped. The findings list at the bottom selects a
node on click. The arrow keys walk the tree, Enter opens or closes the detail, and cmd/ctrl-Enter
re-explains (key context `DbPlan`).

**A SQL Server plan** uses the same tab. The graph shows each operator's own time, or its own cost
and its share of the statement's cost when the plan has no times. An estimated plan shows no rows,
no times and no reads. The detail pane lists the operator's fields in SQL Server's words: the
operators, the object, the costs, the rows, the executions, the times, the reads, the predicates,
the output columns and the warnings. The root operator also shows the statement: its text, the
degree of parallelism, the memory grant, the waits and the parameter values. A batch gives one
**Plan n** pill for each statement with a plan. Re-explain keeps the statement on screen and
compares it. Re-explain and Analyze take the SQL tab's path, with its lock and its confirm. On SQL
Server the confirm says that a `COMMIT` in the batch, or in a procedure it calls, keeps the changes
(`capture::MSSQL_ROLLBACK_LIMITS`). The options of PostgreSQL's `EXPLAIN` (**Buffers**, **Generic plan**, **Memory**, **Serialize**,
**Timing**) are not drawn on a SQL Server connection, and **Try** and its probe never run there.
Save plan…, Export…, Redact literals, Compare and Ask agent work on a showplan. An agent gets the
statement on screen alone, so another pill is another plan for agents, and the notes go. An agent
that waits on an applied proposal is told when the user picks another pill, or when the statement is
redacted and cannot run again. The findings are the optimizer's missing indexes (with the `CREATE INDEX`), spills to tempdb, a missing
join predicate, type conversions, missing statistics, a key or RID lookup that runs more than 1 000
times, and a misestimate of more than 10 times on 1 000 rows or more. A broadcast exchange has no
misestimate, because it counts each row once for each thread. A MySQL or SQLite plan has no
analyzer.

**Agents** work on the same plan (`D267`). **Ask agent** is in the toolbar (the whole plan), in a
node card's context menu (**Ask agent about this node**), on each finding (to fix it) and on the
SQL tab's plan summary, which opens the plan in the analyzer first. It sends the plan to the host
under a plan id, redacted when **Redact literals** is on (the title too), and a short prompt with
a `kubiq://<project>/db/plan/<id>#node=<n>` link. The prompt never pastes the plan. A plan over
4 MiB is not sent. The running agent bound to the plan gets the prompt, queued while its turn
runs. With no bound agent, a send panel opens on the tab. It says that the plan goes to the
agent's model provider and what Redact literals does, lists the project's running agents, and
offers **New agent…**, which opens the new-agent dialog with the prompt and `kubiq-sql-read`
ticked. On a connection closed to agents the panel sends nothing: it says so, and **Open
connection settings** opens the connection's form, whose Agents section gives access. The first
agent that reads, shows, annotates or proposes on a plan binds it. A tab with a bound agent is
marked agent-controlled: a left edge and a ◆ in `agent_controlled`, and an **Agent · <title>**
chip. A card counts the notes on its node (`✎ n`), and its tooltip holds each note in full. The
detail pane shows the notes with each agent's name, and the open proposals: the kind, the SQL,
the reason, the finding ids, **Try** (an index, with HypoPG), **Apply** (with a connection) and
**Dismiss**. **Apply** opens the SQL in a SQL tab on the plan's connection, where the user runs it
under the tab's own lock and write confirm. Either button drops the card, and the host prompts
the agent that proposed it once: an applied proposal is "opened in a SQL tab", a dismissed one is
not to be proposed again. Then the loop (§12.3) waits for that SQL tab's next run. When it
succeeds, the plan tab explains again and opens Compare, sends the new plan to the host under the
same plan id, and reports to the proposer: what ran and the delta of the totals and the findings
(`compare::summary`). A failed run or Re-explain is reported instead. An agent's plan that has no
tab in the window opens one and never takes focus. A plan whose tab the user closed opens again
only on `show_plan`, which also shows the tab and selects its node.

**Try** tests an index without building it, with the HypoPG extension. A plan tab with a connected
connection asks once, read-only, whether `hypopg` is in its database, and offers **Try** only then:
on an `index` proposal, on a finding with a `CreateIndex` suggestion, and in a node's context menu.
Try runs `DbRun::WhatIf` on the tab's session and shows Compare: the plan on screen against the
plain plan with the hypothetical index, with a line that says nothing was built. The plan on screen
stays. A Try counts as a run: it blocks Re-explain, and **Stop** cancels it. The UI Try is local:
a Try on an agent's proposal sends nothing to the agent. Compare's "before" is the plan on screen,
which can be an analyzed plan against the estimate-only what-if (`G553`). `try_index` is the same
for agents, and plans "before" again plainly.

The tools are on both SQL servers (`mcp/sql/plan_tools.rs`, the store `mcp/sql/plans.rs`). A plan
is named by its id, by the link, or by a `*.pgplan.md` path in the project, which keeps one entry
for each file by its resolved path. The host keeps at most 32 plans and 32 MiB of plan text for
each project, in memory, and a plan of at most 4 MiB. A forgotten project's plans go. A plan
captured on a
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
also opens a shared editor (`rewrite · <title>`) with the statement. `try_index` takes a kept plan
with a connection and an unredacted statement, and one `CREATE INDEX`. It runs two plain plans,
read-only: as the server stands and with the hypothetical index. A statement with a `$n`
parameter gets `GENERIC_PLAN` (PostgreSQL 16 and later). It keeps the second under a new
plan id and answers the comparison, `index_used` (the plan names a HypoPG index) and its id.
The Activity snapshot an agent reads is `list_activity`, on the read server: §12.4's
`read_activity` is that tool.

## Implementation

The capture is `EXPLAIN (FORMAT JSON, …)` with the options the server version supports
(`pg::plan::capture::explain_options`: `SETTINGS` from 12, `WAL` and `BUFFERS` without `ANALYZE`
from 13). The PostgreSQL driver's `explain_with` runs it. A statement that `capture::classify` finds
read-only runs in `BEGIN READ ONLY`, and so does a plain plan under the read-only guard
(`ExplainOptions::read_only`). `capture::ExplainGates` decides which of `GENERIC_PLAN`, `MEMORY`,
`SERIALIZE` and `TIMING OFF` a server and the Analyze toggle allow, and the tab shows only those
toggles. Every analyze is rolled back. On SQL Server a `COMMIT` in the batch escapes that rollback.
Re-explain reads the SQL tab's lock
again each time. `BEGIN READ ONLY` does not make a plain plan free of effects: planning evaluates
`IMMUTABLE` and `STABLE` functions on constants, and what such a function does outside the
transaction stays (an advisory lock, `set_config(…, false)`, a `dblink` call). An agent's plain
`explain` is not confirmed for that reason alone (`D267`).

A what-if plan is `Connection::explain_hypothetical` (`pg/plan/hypo.rs`). On one session, outside
any open transaction: the extension's schema from `pg_extension` (none: an error that says to
install HypoPG), `BEGIN READ ONLY`, `hypopg_create_index('<CREATE INDEX …>')`, the plain
`EXPLAIN`, then the cancel is disarmed, `ROLLBACK`, and `hypopg_drop_index(<indexrelid>)` whatever
happened. HypoPG keeps a hypothetical index in the backend's memory only, so the read-only
transaction allows it, also on a read-only connection. A rollback does not drop it, so the drop
does. The drop removes only the Try's own index: the user's own hypothetical indexes on the session
stay. `reset()` in `crates/kubiq-db/src/pg/plan/hypo.rs` is the fallback when the drop fails. When both fail, the plan is an error
that says the session can still hold the index. A statement with a `$n` parameter (the prepare
counts them) gets `GENERIC_PLAN`. An older server answers with a hint. The index text is checked first
(`hypo::check_index`: exactly one `CREATE INDEX`, which parses) and goes as one quoted literal.
HypoPG itself refuses any other statement. A Try's index comes from Kubiq's own `CreateIndex`
suggestion or from an agent's `index` proposal, and both pass the same check.

The model, the enrichment and the rules are `kubiq-db`'s `pg/plan/` (`model.rs`,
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

**The showplan reader** is `kubiq-db`'s `mssql/plan/`. It maps one `RelOp` to one `PgNode` and one
`QueryPlan` to one `PgPlan`, with `Engine::SqlServer` on the plan. `pg::plan::analyze_as` sends a
showplan there, so every caller reads both engines. What PostgreSQL's fields cannot hold is in
`mssql::plan::Operator` and `Statement`. PostgreSQL's enrichment and rules do not run on it. The
figures follow the showplan. The counters are for each thread: rows, reads, CPU time and executions
are summed, and the elapsed time is the slowest thread's. A row-mode operator's time includes its
children, and a batch-mode operator's time is its own. So the own time of a row-mode operator is its
time minus its children's, never negative. In a parallel plan that is an approximation, because the
two sides of an exchange run at the same time. `EstimateRows` is for one execution. A parallel
operator that each thread ran once counts as one execution, except on the inner side of a loop. The
own cost is the subtree cost minus the children's. The reads are the operator's own, in pages of
8 kB. The reader starts at the first `<ShowPlanXML` tag, so a paste with the `sqlcmd` heading opens.
A dropped UTF-16 file, as SSMS saves it, is decoded by its byte order mark (`xml::decode`).
`mssql/plan/redact.rs` redacts the XML with a T-SQL reader: the statement text, every expression,
each constant and each parameter value. A `RemoteQuery` becomes one placeholder, because it is in
the linked server's dialect. The reader takes a `"…"` as a literal, because T-SQL can read it as a
string, and it drops comments, free text and the text before the showplan. The views' own words for a showplan are in `ui/db/analyzer/showplan.rs`.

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
override changes), a showplan too, and a format override, a query field, and an optional connection that gives the
tab Re-explain and the toggles. Escape closes it. An empty plan field with a query and a
connection explains the query (`AppState::db_plan_explain`): a plain plan, generic when the query
has a `$n` parameter (`capture::has_parameters`) and the server takes `GENERIC_PLAN`. On a server
older than 16 such a query fails with a hint: write the values in the statement. A regular file
dropped on the analyzer's body replaces its plan, read only up to `MAX_PASTE`, and a `*.pgplan.md`
file gives its first `pgplan` block. The `analyze_plan` tool takes every format too. **Save
plan…** writes the tab as a `*.pgplan.md` document (`pg/plan/doc.rs`): front matter with the
connection's `server_version`, the `sql` block and the plan verbatim in a `pgplan` block. With
**Redact literals** on, `pg/plan/redact.rs` replaces each literal in the statement and the plan's
expressions with a `$n` parameter, and the front matter's `options` list says `redacted`. A
literal is `'…'`, `E'…'`, `$tag$…$tag$` or a number (also `0x`, `0o`, `0b`, `_`). A literal with
a line break is one parameter. A comment keeps its marks and loses its words. The expression keys
include `Conflict Filter` and `Remote SQL`. **Export…** writes the plan alone, in its own format,
redacted when Redact literals is on. The title and the file name are then made from the redacted
statement. A plan that cannot be read cannot be redacted: with Redact literals on, a sentence takes
its place in Save plan…, Export… and Ask agent. Save plan… opens an untitled tab and the Save as question,
seeded with `plans/<title>.pgplan.md`. A second untitled tab of the same name is numbered before
the compound suffix (`<title>-2.pgplan.md`), so the viewer still claims it. The front matter is
read to the end of each line: a `#` in a title is text. A `*.pgplan.md` file opens in the **Plan
analyzer** viewer (`ui/db/plan_doc.rs`, `D266`), which draws its first `pgplan` block. A document
with two or more `pgplan` blocks compares the first two (`pg/plan/compare.rs`, nodes paired in
pre-order), with the headings above the blocks as labels. Its layouts are Preview, Split
and Source, and an edit re-runs the analysis. The viewer keeps its plan tab in the `PlanDocs`
global, keyed by the project and the file tab. The editor drops the entry when the file tab closes
or Save as moves it to another path.

## Related docs

- [DB mode](./workbench-db.md) — the SQL tab, **Explain** and the SQL MCP servers' tool table
- [DB advanced mode](./workbench-db-advanced.md) — the PostgreSQL administration views
- [Decision register](../tech/decisions.md) — `D263`, `D266` and `D267`
- [Backlog](../backlog.md) — `G550` and `G551`
