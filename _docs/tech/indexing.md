---
id: wip-indexing
title: Indexing a project
kind: tech
status: current
summary: What Kubiq keeps about a project so a search need not re-read it — a per-project level defaulting from an application setting, a full-text index that selects candidate files for the existing content search rather than answering it, and at `full` an in-memory symbol table the nav worker answers go-to-definition from.
read_when: you are changing what Kubiq indexes, how a content search is answered, or what the indexing level means
updated: 2027-01-01
verified: 2026-12-27
code_anchors: [crates/kubiq-host/src/index/mod.rs, crates/kubiq-host/src/mcp/code_nav.rs, crates/kubiq-host/src/index/admit.rs, crates/kubiq-host/src/nav/references.rs, crates/kubiq-code/src/project.rs, crates/kubiq-host/src/index/text.rs, crates/kubiq-host/src/index/symbols.rs, crates/kubiq-host/src/nav/mod.rs, crates/kubiq-host/src/nav/lookup.rs, crates/kubiq-host/src/index/ceiling.rs, crates/kubiq-host/src/search/worker.rs, crates/kubiq-host/src/search/hits.rs, crates/kubiq-host/src/search/walk.rs, crates/kubiq-host/src/watch/mod.rs, crates/kubiq-host/src/coordinator.rs, crates/kubiq-proto/src/projects.rs, crates/kubiq-proto/src/settings.rs, crates/kubiq/src/ui/settings.rs, crates/kubiq/src/ui/sink/project.rs]
depends_on: [tech-architecture, tech-transport, tech-structure, feat-workbench]
---

# Indexing a project

Kubiq keeps two things about a project so that a question about it does not re-read every file: a
full-text index, which narrows a content search, and a symbol table, which answers a question about a
name. Both are on the host, both are derived from the project's files, and both can be deleted at any
time. The interface sends the same messages whether an index exists or not.

The Outline of the file in front of the user is a separate thing. `crates/kubiq/src/ui/outline.rs`
parses the buffer in the interface crate, needs no host, no index and no project, and works at every
level.

## The level

Indexing is a per-project choice, defaulting from an application-wide setting. The levels are
**cumulative**, not alternative — `full` is `light` plus symbols:

| Level | Content search | Symbols |
|---|---|---|
| `none` | the live walk | — |
| `light` (the default) | the full-text index | — |
| `full` | the full-text index | the symbol table, in memory |

Tantivy carries the content half at both `light` and `full`, for every kind of file — including
the ones a grammar exists for. A symbol table answers questions about *names* and never about
content, so it can never stand in for the other half. That is why the levels are cumulative and
why the full-text index is not optional above `none` (`D77`).

**What a level decides is what is kept, not what is noticed.** The filesystem watch runs at every
level, `none` included, so an unindexed project still refreshes its explorer and its Git state.
Nothing is written into the user's project folder at any level.

### How it resolves

`HostSettings::index_level` (schema 6) is the application-wide value, `Light` when unset.
`ProjectRecord::index` is an `Option<IndexLevel>` — **an override, not a value**, so absent means
"follow the setting" and moving the default moves every project that never said otherwise.
`coordinator.rs::index_level` is the one place the two are resolved, and `settle_index` acts on the
answer whenever either could have moved: the project's own `UpdateProject`, or a `SetSettings` that
moved the default under every open project.

`UpdateProject` carries the override as an `IndexChange` — `Inherit` or `Set(level)` — because
serde reads an absent field and an explicit `null` into the same `Option::None`, and "clear the
override" has to be distinguishable from "say nothing about it".

### What the user sees

Application settings' Search section offers Off / Full text / Full text + symbols
(`ui/settings.rs::index_level_choice`). A project's own settings dialog offers the same three plus
a Default row naming whichever the application says (`ui/sink/project.rs::index_row`), and is drawn
only for a project that has a record — the Sink form and Create mode are about a project
with no record to override.

A change is sent on the click rather than held until the dialog closes, and the host acts on it at
once: turning indexing off frees the disk while the dialog is still up.

## The symbol table

`crates/kubiq-host/src/index/symbols.rs`, `Table`. Per file: the definitions
`kubiq_code::symbols` finds (name, kind, line, column, container) and the supertypes
`kubiq_code::supertypes` records by name (`extends`, `implements`, a base list, `impl Trait for`,
a trait's bounds, Go's embedded types, Python's bases). Two maps beside them, name → files and
type → files, make a lookup one hash probe. It is the same extraction the Outline runs, so the
table and the Outline agree about what a definition is. The Outline adds rows of its own, such as
fields and constructors (`kubiq_code::outline`), and the table never holds them. The project tier parses under its own
limits, not the Outline's: a file up to `kubiq_code::PROJECT_MAX_BYTES` (1 MiB, the index's own
`MAX_FILE_BYTES`) and up to `PROJECT_MAX_DEFS` (50 000) definitions, counted in reading order after
a method that the grammar also names a function is counted once. The Outline keeps its 512 KiB and
2 000. Swift's and C++'s base lists are not read.

**It lives on the index thread.** `Job::Build` carries `symbols: bool`, which the coordinator
sets from `IndexLevel::keeps_symbols`. A fresh build at `full` fills the text index and then the
table, each by its own walk of the same files, with the parse on the walk's threads. Both sort what
their walk found by path before `FILES` cuts it, so both halves hold the same files on every
build. A table cut short says so, and every lookup it answers is `partial`. Keys are
project-relative and forward-slashed on every platform, as the watcher reports them. A second
`Build` for an open project builds or drops only the table, so `light` ↔ `full` never rebuilds
the text half. A rebuild after lost events fills both.

**A change goes through the build's rules.** The watcher filters by the root `.gitignore` and the
excludes, and names no hidden path to the index. `index/admit.rs` applies the rest of what the walk applies — hidden entries, every
nested `.gitignore` and `.ignore`, a nested repository's own rules — one directory at a time, so a
change to a file the build skips never enters either half. A path that is a directory is walked
again: what is under it is written, and what the table held under it and the walk does not find
is removed. A path that is gone removes the file, and every table entry under it when it was a
directory. Each other path is read once and written to both halves.

**It is in memory only.** Nothing is written to disk and nothing is stamped. A project that opens
builds it again. The table is published, behind an `RwLock`, only once it is complete, so the nav
worker never reads a half-built one.

**Below `full` the answer is the same, only slower.** The nav worker (`crates/kubiq-host/src/nav/`)
runs a whole-word search for the name — narrowed by the full-text index at `light`, a walk at
`none` — and parses only the files it names into a temporary table of the same shape. Receiver
narrowing asks for each supertype the same way. So the walk stays the answer when the index cannot
be one. The one difference is `ProjectSymbols`: below `full` it finds substring matches only,
because the files are chosen by the query's text.

The whole-word check runs before any ceiling: the nav worker asks the index for every candidate,
not content search's first `CANDIDATES`, matches each file again, and only then keeps the first
`MAX_PARSED` (2 000) in path order. A lookup that had to stop there answers `partial` rather than
quietly differing from `full`. A table answer is not re-read, but a file that is gone is
never offered.

**Agents read the same answers.** The `kubiq-nav` MCP server (`crates/kubiq-host/src/mcp/code_nav.rs`)
gives every hosted agent `find_definition`, `find_references` and `project_symbols`. The run loop
resolves the scope of the agent's folder as it does for a window's request: the folder, the excludes,
the index reader and the table. The call's own thread then runs `nav::lookup` and
`nav::references::collect`. So an agent gets the same ceilings, the same index level and the same
`partial` as the window (`_docs/tech/transport-contract.md`).

## The full-text index selects candidates; it never produces hits

This is the load-bearing decision (`D75`). Each document is a file's path and its trigrams — the
content is not stored. A query resolves to a set of paths, and `search::hits::scan_file` reads
those files back through the same `grep-searcher` sink the walk uses.

So there is **one** search implementation with a shortcut into it, not two kept in step. Cancel,
supersede, streaming, the batching ceilings, `case_sensitive`, `whole_word` and the highlight
ranges are untouched code. A `LineHit` is byte-identical whichever path chose the file, and the
interface is never told which ran — `SearchProject` gained no field and the search family gained
no variant.

Three things fall out of it:

- **A stale entry costs a read, never a wrong hit.** A candidate that does not match contributes
  nothing, so staleness degrades speed and not correctness.
- **`case_sensitive` and `whole_word` need no index support**, because the read re-checks them.
- **A regex query never consults the index**, because a term index cannot bound an arbitrary
  pattern. It walks.

### Trigrams, not words

`ngram(3,3)` with case folding, queried as the `AND` of the query's trigrams (`D76`). A word
tokenizer is the obvious choice and is wrong: it makes the candidate set a **subset** of what the
walk finds — `needl` would never return the file holding `needles` — and no re-reading recovers a
file the index did not name. Trigrams make it a **superset**, and the re-read discards the false
positives for free. The stemmer is disabled for the same reason.

Trigrams are computed over `chars`, not bytes: a byte window splits a multi-byte character and
emits terms the tokenizer never produced, which would silently answer "no candidates" for any
query containing a non-ASCII character.

Candidates are collected with `DocSetCollector` rather than a ranked `TopDocs`. The body is indexed
without positions or frequencies, so there is no score to rank by and a "top N" would be an
arbitrary order presented as a relevant one; sorting by path instead makes truncation deterministic.

### The filter applies to candidates too

An exclude naming a directory — `vendor` — matches the *directory*. The walk gets pruning free from
`ignore`, so no file inside is ever visited. The candidate path has no traversal to prune, and the
glob does not match the leaf `vendor/skip.txt`, so `worker::allowed` tests every ancestor directory
as well as the file. Missing this returns an excluded folder's files the moment a project is
indexed, and only then.

## Where the work runs

`crates/kubiq-host/src/index/` — one thread named `kubiq-index`, one unbounded queue, one open index
per project, on the same shape as `search/` and `watch/`. The thread owns every index, so a
writer is never shared and never locked; what leaves it is a read handle carrying no writer, so a
search can never block indexing. A `readers` map beside the queue is what lets the coordinator take
a handle on its own thread rather than queueing a request behind a build in flight.

The index lives in a host-owned `index/` directory under `projects/<ulid>/`, the mirror of the
interface's `ui/` workarea: the interface is never told it exists. Both sit under the project's own
directory, so Forget and the orphan collector remove them without knowing what either holds.

**The cold build runs `search::walk::walks`** — the same walk content search runs, so the two can
never disagree about what a project's files are. That walk is the project's own, then one per nested
git repository, each under its own `.gitignore` only, so a checkout listed in the outer `.gitignore`
is still indexed. It is triggered when a project opens, not at boot:
an index for a project nobody has open is work nobody asked for.

**A build empties the index first**, even when a stamped one is on disk. The walk overwrites every
file it finds, but nothing visits a file *deleted* while the project was closed, and its document
would survive as a candidate that cannot exist. Nothing is lost by this, because there is no
per-file reuse and a build re-reads the whole tree either way (`G154`).

### The watcher feeds it directly

The watch thread pushes `ProjectFilesChanged` straight to its client and the coordinator never sees
it, so there is nothing for the coordinator to relay. A `watch::Job` therefore carries an optional
sender into `index::Job::Changed` beside its mailbox — one extra send per flush, downstream of a
debounce that coalesced the burst.

Per path it is delete-then-add, which is one code path for create, modify and delete; a rename
arrives as two paths that each do the right thing. A burst that is too large for the interface still
names every path to the index, because to read those files costs less than to read the project.

**Changes that wait are joined.** Before the index thread takes a change, it joins every later change
of that project in its queue (`join_changes`), up to a `Build` or a `Drop`. A path that ten batches
name is read one time.

**Only lost events cause a rebuild.** `Job::Changed.truncated` says that the platform dropped events,
so nobody can name what changed. The project is then `stale`: the symbol table is unpublished and
searches walk until the rebuild ends. The project rests between two reads of the whole tree, for
`REBUILD_REST` times as long as the last one took. So a platform that drops events all the time
uses at most a tenth of the time for rebuilds.

**A read must never count as a change.** The index opens every file that it reads, and Linux reports
each open. If the watch sent those events, each rebuild would cause the next one and all cores would
stay busy. The watch drops them (`is_read` in `watch/mod.rs`), and
`tests/watch.rs::a_read_is_not_a_change` holds that.

Commits are debounced: the queue going quiet for `COMMIT_QUIET`, or `COMMIT_PENDING` paths piling
up, whichever comes first. A commit is the expensive part of an incremental update and an editor
saving a file produces a burst rather than one event.

### Disposal

One `STAMP`. A stamp that is missing, unreadable or from another build, or a directory tantivy
refuses to open, deletes the directory and builds cold. It is never repaired and never migrated:
repairing derived data is a second implementation of building it, and building it costs a walk.

## Ceilings

`crates/kubiq-host/src/index/ceiling.rs`. Files over `MAX_FILE_BYTES` and files with a NUL in their
first `BINARY_SNIFF_BYTES` are never indexed — they are still found by the walk, and by nothing
else. `FILES` bounds how many one project holds. `CANDIDATES` bounds one query's answer and sets
the same `truncated` flag the walk's own ceilings set, meaning the same thing. `MIN_QUERY_CHARS` is
three, below which there is no trigram to look up.

The search family's own ceilings in `search/ceiling.rs` are untouched, because both paths run the
same sink and the same accumulator.

## Failure

| When | What happens |
|---|---|
| The level is `none` | No index directory. The walk answers |
| The index is cold, building, or owes a rebuild after lost events | The walk answers, and nothing says which ran |
| The query is a regex, or shorter than three characters | The walk answers |
| The index errors, or its thread has gone | Logged once, and the walk answers |
| A file is over the size ceiling, or binary | Never indexed; found by the walk alone |
| `CANDIDATES` is hit | The reply carries `truncated`, drawn the way the walk's own truncation is |
| The stamp mismatches, or tantivy refuses the directory | Deleted, and the project builds cold |
| A commit fails | The batch is dropped and logged; a stale index cannot invent a hit |
| The index is stale | A candidate that does not match contributes nothing; a file that *became* a match is missed until it is touched or the project reopens |
| A project is closed or forgotten | The handle is dropped; the directory goes with the project's own |
| Two windows hold one project | Two watches, so every change is reported twice. Delete-then-add is idempotent, so the cost is a wasted read (`G155`) |
| The level is `full` | The full-text index, plus the symbol table once its build finishes. Until then the nav worker searches and parses |
| The symbol table is building, or owes a rebuild after lost events | Unpublished. The nav worker searches and parses, and the answer is the same |
| `FILES` is hit at `full`, or a lookup below it names more than `MAX_PARSED` files | `DefinitionsFound` and `SymbolsListed` carry `partial` |
| A nav thread panics on a request | The request answers empty, and the thread goes on to the next one |

## Rules

- **The index selects files; it never produces hits.** Anything that would have the index answer a
  query rather than narrow it is a second search implementation.
- **The candidate set is a superset, never a subset.** Any tokenizer change has to keep that, which
  is what rules out stemming and word tokenizing.
- **The walk is always the answer when the index cannot be one.** Every refusal falls through
  rather than erroring, and the interface is never told which path ran.
- **A level decides what is kept, not what is noticed.** The watch runs at every level.
- **The index is disposable by construction** — stamped, deleted rather than repaired, and never
  consulted to decide what a project's files are.

## Related docs

- [`./decisions.md`](./decisions.md) — `D75`, `D76` and `D77`, the three choices here
  that a reasonable person might reverse
- [`./architecture.md`](./architecture.md) — where the index thread sits among the
  host's workers, and how the watch feeds it
- [`./transport-contract.md`](./transport-contract.md) — `IndexLevel`, `IndexChange`
  and the settings schema
- [`../features/workbench.md`](../features/workbench.md) — what the setting looks like and what a
  change does
- [`../backlog.md`](../backlog.md) — `G154`, `G155` and `G653`, what the index lacks
