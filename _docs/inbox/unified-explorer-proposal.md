---
id: inbox-unified-explorer
title: Proposal — one exploring paradigm for files, knowledge base, databases, storage and agents
kind: proposal
status: proposal
summary: IDE, KB, DB, Agents and the proposed Storage mode each carry their own explorer tree, their own centre tab kinds and their own mode gate, yet all five do the same thing — browse a tree of things and open one in a tab. This proposal explores seven paradigms (one explorer with sections, lenses, everything-is-a-filesystem, objects with facets, Miller columns, address bar with quick-open, search-first) and recommends a combination. One node model (`NodeUri`, kind, capabilities, facets) under every source. One generic explorer tree with a root per source. One centre tab kind, an item opened on a facet, which replaces the File, Kb, DbTable, DbSql and listing tabs. Rail modes become lenses — a filter over the roots plus a layout — so tabs survive a mode switch. Queries become files bound to a connection. A source may expose mixed node kinds, so a lakehouse shows tables and files under one connection. A cross-source quick-open and `kubiq://` addresses reach every node. The workspace (git worktree) is a third axis beside lens and node: workspace-scoped sources (files, query files, agents, missions) follow it, data connections bind to it through `{branch}` parameters, tabs keep their workspace across a switch, the All lens shows every open worktree as a root, and a Compare facet diffs a node across two checkouts.
read_when: you are adding an explorer, a centre tab kind or a rail mode, changing how a mode gates its tabs, or deciding how a new kind of source (storage, a data platform, agents) appears in the workbench
updated: 2026-12-12
depends_on: [feat-workbench, feat-workbench-ide, feat-workbench-db, feat-workbench-agents, wip-kb, inbox-data-explorers, inbox-data-connectors]
---

# Proposal — one exploring paradigm

## 1. What the tree does today

Five project modes browse a tree and open a node in the centre:

| Mode | Explorer (Edge panel) | Centre tabs | Tree state |
|---|---|---|---|
| IDE | `Explorer` — project files | `File(path)`, viewers by kind | `state/explorer/` |
| KB | `KbExplorer` — sources: folder, git repo, wiki | `Kb("kb:{src}:{path}")`, the same viewer | `state/kb.rs` |
| DB | `DbExplorer` — connection → database → schema → object | `DbTable(..)`, `DbSql(..)` | `state/db/tree.rs` |
| Agents | `AgentsExplorer` — Missions, then sessions grouped by workspace, then agents | `Chat`, `Mission`, `MissionView` | `ui/agents/sidebar.rs` |
| Storage (proposed) | connection → root → prefix | listing, preview | — |

What they share today:

- The **row primitives** in `ui/kit/files.rs` (`file_row`, `twisty`, `filter_bar`).
- The **viewer pipeline**. A KB document is an `OpenFile` with `kb_source` set, and it is drawn
  by the same `ViewerSpec` dispatch as an IDE file.

What each mode repeats:

- **Three copies of tree state** (IDE, KB, DB), each with its own flattening and keys. The DB
  explorer's own header calls itself "the KB explorer's shape with the IDE explorer's filter and
  keys". The agents sidebar is a fourth tree.
- **A `PanelKind` pair per mode** (an explorer and a tab kind) with its own payload scheme.
- **Mode gating** in `PanelKind::is_drawn`. A `File` tab is drawn only in IDE, a `Kb` tab only in
  KB. Switching mode swaps the whole dock blob (`ModeLayout`), so the user's open tabs vanish and
  come back.

The overlaps the user meets:

- A Markdown file is a `File` tab in IDE and a `Kb` tab in KB, with different menus.
- A SQL tab is a buffer with no file. It cannot be saved, diffed, committed or given to an agent
  as a path.
- Storage, IDE and KB all list folders and open files, with three explorers.
- A lakehouse platform (catalogs and tables beside volumes and workspace files) does not fit one
  `DataModel`. It needs DB mode and Storage mode at once.
- An agent's work touches files, tables and documents, but nothing links a mission to them.

## 2. What a good answer keeps

1. **Muscle memory.** The rail stays. A user who only uses IDE sees no change.
2. **Focus.** A mode is a way to hide what does not matter now. Losing that turns the workbench
   into one huge tree.
3. **Scale.** A bucket with millions of keys and a database with thousands of tables stay lazy
   and paged.
4. **The architecture rules.** The interface sees ids and byte streams, never a host path. The
   host owns every guard.
5. **Extension.** An edition adds a source or a facet through a registry, not an enum arm.

## 3. The common model

Every paradigm below needs the same model. It is the real proposal, and the paradigms are ways to
present it.

```
Source      a root the user configured: the project folder, a KB source, a DB connection,
            a storage connection, the project's agents
  Node      a thing inside a source: folder, file, table, collection, prefix, object,
            mission, agent, conversation
    Facet   one way to look at a node: Content, Data, Schema, Query, Metadata, History,
            Chat, Terminal, Changes
```

```rust
pub struct NodeUri(String);            // kubiq://<project>/<source>/<path…>
pub struct Node {
    pub uri: NodeUri,
    pub kind: NodeKind,                // Folder, File, Table, View, Collection, Prefix, Object,
                                       // Mission, Agent, Conversation, Contributed(SlotId)
    pub label: String,
    pub badges: Vec<Badge>,            // git mark, read-only, row estimate, phase chip
    pub caps: NodeCaps,                // HasChildren, Rename, Delete, Write, Drag, Drop
    pub facets: Vec<FacetId>,          // in preference order; the first is the default
}

pub trait NodeSource {                 // interface side, fed by host messages
    fn roots(&self) -> Vec<Node>;
    fn children(&mut self, at: &NodeUri, page: Option<Cursor>) -> Pending<Page<Node>>;
    fn menu(&self, at: &NodeUri) -> Vec<MenuItem>;
}
```

A `FacetSpec` is the `ViewerSpec` widened from "claims a path" to "claims a node":

```rust
pub struct FacetSpec {
    pub id: FacetId,                   // kubiq.content, kubiq.data, kubiq.schema, kubiq.query, …
    pub claims: fn(&Node) -> Claim,
    pub render: RenderFn,              // draws one facet of one node in a centre tab
}
```

The current viewers become the `Content` facet's sub-dispatch, unchanged. `DbTable` becomes the
`Data` facet of a `Table` node. The listing becomes the `Content` facet of a `Prefix` node.

Addresses:

| Source | Example |
|---|---|
| Project files | `kubiq://p/files/src/main.rs` |
| KB | `kubiq://p/kb/handbook/onboarding.md` |
| Database | `kubiq://p/data/prod-pg/shop/public/orders` |
| Storage | `kubiq://p/data/s3-assets/assets/img/hero.png` |
| Lakehouse | `kubiq://p/data/lake/catalog/sales/orders` and `…/lake/volumes/raw/2026/12/` |
| Agents | `kubiq://p/agents/mission/M-14/worker-2` |

The navigator already accepts `kubiq://` views, so this extends a scheme that exists.

## 4. Paradigms explored

### A. One explorer with sections

One Edge panel, with a collapsible section per source, like a file manager's sidebar.

```
┌ EXPLORER ─────────────── [⌕] ┐
│ ▾ PROJECT  kubiq             │
│   ▸ crates/   ▸ _docs/       │
│ ▾ KNOWLEDGE                  │
│   ▸ handbook (git)  ▸ wiki   │
│ ▾ DATA                       │
│   ▸ prod-pg   ▸ lake         │
│   ▸ s3-assets ▸ build-box    │
│ ▾ AGENTS                     │
│   ▸ M-14 Ship storage  ◆ 2/4 │
└──────────────────────────────┘
```

- **Gain:** one tree to learn, drag between sources (an object onto a project folder downloads it).
- **Cost:** a long panel. No focus. Every source loads at start unless sections fold.

### B. Lenses — modes become filters

The rail stays, but a rail icon no longer owns tabs. It is a **lens**: which explorer roots show,
which side panels are home, and the default layout. Tabs belong to the project, not to the mode.

```
rail          explorer roots shown           side furniture        tab dimming
IDE  ▣        PROJECT                        Outline, Search       none
KB   ▣        KNOWLEDGE                      Outline               none
Data ▣        DATA (relational + documents)  —                     none
Store▣        DATA (object sources)          Transfers             none
Agents▣       AGENTS                         —                     none
All  ▣        every section (paradigm A)     —                     none
```

- **Gain:** the user's request exactly: one mode with filters, presented as the modes they know.
  A Markdown tab opened in IDE stays open in KB. A filter chip row at the top of the explorer
  narrows further (`Files · KB · Data · Agents`).
- **Cost:** the per-mode dock blob changes meaning. Regions stay per lens, the tab set becomes
  per project. A user who liked separate tab sets per mode loses them.

### C. Everything is a filesystem (mounts)

Every source mounts as a folder in the project explorer. A table is a virtual file `orders.table`,
a collection is `orders.collection`, a bucket is a folder. The IDE explorer is the only explorer.

- **Gain:** the smallest concept count. Existing viewers dispatch on extension, so `.table` claims
  a grid viewer.
- **Cost:** a table is not a file. Rename, delete and drag mean different things. A mission and an
  agent do not fit at all. Millions of keys in a "folder" break the explorer's own filter walk.
  The project's git status sees mounts it must ignore.

### D. Objects with facets

Pick a node, get **one tab** for it, with facet tabs across its header. The tab is the object, the
facets are the ways to look at it.

```
┌─ orders  · prod-pg/shop/public ───── [ Data | Schema | Query | DDL | Agents ] ─ RO ─┐
│ …grid…                                                                               │
└──────────────────────────────────────────────────────────────────────────────────────┘
┌─ hero.png · s3-assets/assets/img ─── [ Content | Metadata | Link ] ──────────────────┐
┌─ M-14 Ship storage ───────────────── [ Plan | Agents | Changes | Touched ] ───────────┐
┌─ orders (Delta) · lake/sales ─────── [ Data | Schema | Files | History ] ─────────────┐
```

- **Gain:** the lakehouse case is natural: a Delta table has a `Files` facet that shows its storage
  prefix. A mission's `Touched` facet lists every file, table and object its agents changed, as
  links. One tab kind instead of five.
- **Cost:** a facet header on every tab. It must stay one row and hide when a node has one facet.

### E. Miller columns

A column per level, preview in the last column, like a column-view file manager.

- **Gain:** strong for deep, narrow drill-down: connection → database → schema → table → columns,
  or bucket → prefix → prefix → object. The path is always visible.
- **Cost:** uses horizontal space the dock needs. Weak for wide folders and for the agents tree.
  Fits a centre tab ("browse this source") better than the Edge panel.

### F. Address bar and quick-open

Every node has a `kubiq://` address. A breadcrumb over the centre tab shows it and each crumb is a
menu of siblings. ⌘P opens a quick-open over **every** source, with prefixes:

```
⌘P  ord▌
    ▤ orders            prod-pg · shop.public           table
    ▤ orders            lake · sales                    Delta table
    ▢ orders.md         KB · handbook/process
    ▢ order_router.rs   crates/kubiq-host/src/…
    ◆ M-9 Orders export Agents · Done
    prefixes:  f: files  k: kb  t: tables  o: objects  @ agents  # missions
```

- **Gain:** the fastest path for a user who knows the name. Agents can be given an address. A link
  in a Markdown document can point at a table.
- **Cost:** needs an index per source. Tables and KB are small. Buckets are not indexed, only
  searched by prefix on demand.

### G. Search-first

The explorer is secondary. The main surface is a query box with typed results and saved
searches, like a launcher.

- **Gain:** scale. A million objects never need a tree.
- **Cost:** a poor fit for a desktop IDE where the tree is the daily surface. Better as F's
  quick-open than as the main paradigm.

### Comparison

| | Focus | Scale | Lakehouse | Agents fit | Change cost | Muscle memory |
|---|---|---|---|---|---|---|
| A sections | low | mid | good | good | mid | mid |
| B lenses | high | mid | good | good | mid | high |
| C mounts | mid | low | mid | poor | low | high |
| D facets | — | high | best | best | mid | mid |
| E Miller | high | mid | good | poor | mid | low |
| F address | — | high | good | good | low | high |
| G search | — | best | good | mid | mid | low |

D and F are not layouts. They combine with A or B.

## 5. Recommendation — lenses over one tree, items with facets, addresses everywhere

**B + A + D + F**, on the model of §3.

1. **One node model, one generic tree.** `NodeSource` per source: Files, Kb, Data (one per data
   connection), Agents. The three tree states and the agents sidebar become one `TreeState<NodeUri>`
   plus one row renderer on the `kit::files` primitives. Git marks, the filter walk and drag are
   capabilities, not IDE-only code.
2. **One explorer panel with sections.** `PanelKind::Explorer` draws every section the current lens
   allows. The `KbExplorer`, `DbExplorer` and `AgentsExplorer` kinds go.
3. **Lenses.** A `RailModeSpec` gains `roots: LensFilter` (source kinds shown) and keeps its
   `default_layout` and `furniture`. `is_drawn` stops gating item tabs by mode. The rail keeps its
   icons. A new **All** lens shows every section. Storage is a lens, not a mode with its own panels.
4. **One item tab.** `PanelKind::Item { uri, facet }` replaces `File`, `Kb`, `DbTable`, `DbSql`
   and the proposed listing and document tabs. `Chat`, `Mission`, `Terminal` stay as they are:
   they are live sessions, not nodes. An agent node's default action is **reveal**: it brings the
   agent's column to the front in the Agents lens, or its `Chat` panel elsewhere. The Agents
   centre stays a row of columns outside the dock. A mission node opens as an item with the
   facets `Plan`, `Agents`, `Changes` and `Touched`, and its `Agents` facet links to the columns.
   A node can carry a live status mark (the hexagon), so the generic tree draws agents too.
5. **Queries are files.** A SQL, aggregation or Spark query is a file in the project (or in a
   per-project scratch folder under the data dir), bound to a connection by a first-line
   directive: `-- kubiq: data=prod-pg db=shop`. Opening it in the `Query` facet adds Run, Stop,
   Explain and results under it. It can be saved, diffed, committed and handed to an agent as a
   path. The current `DbSql` buffers migrate as scratch files.
6. **Mixed sources.** A data source returns node kinds of any model. A lakehouse connection shows
   `Catalogs` and `Volumes` side by side. In `inbox-data-connectors`, `DriverSpec::model` becomes a
   set, and a driver may implement both the relational and the object trait.
7. **Addresses and quick-open.** `kubiq://` addresses for every node, a breadcrumb on the item tab,
   and ⌘P over every source with the prefixes of §4F. A Markdown link to `kubiq://…` opens the node.
8. **Cross-links.** Each facet may name related nodes. A file shows the missions that touched it.
   A table shows the query files bound to it. A mission's `Touched` facet lists the nodes its
   agents changed.

What it looks like in the Data lens:

```
┌ rail ┬ EXPLORER  Files·KB·[Data]·Agents ┬─ kubiq › data › lake › sales › orders ─────────────────┐
│ IDE  │ ▾ prod-pg            postgres RO │ orders (Delta)  [ Data | Schema | Files | History ]   │
│ KB   │   ▸ shop                         │ …grid, paged…                                          │
│▶Data │ ▾ lake               lakehouse   │                                                        │
│ Store│   ▾ Catalogs                     │                                                        │
│Agents│     ▾ sales                      ├─ queries/top-orders.sql  (data=lake) ── ▶ Run ─────────┤
│ All  │       ▤ orders  ▤ customers      │ SELECT … FROM sales.orders …                           │
│      │   ▸ Volumes                      │ 12 rows · 1.8 s                                        │
│      │ ▸ s3-assets          s3          │                                                        │
└──────┴──────────────────────────────────┴────────────────────────────────────────────────────────┘
```

## 6. The worktree dimension

Today a project shows **one workspace at a time** (a folder plus a branch; the main folder or a
linked git worktree). The workspace menu switches it, and the root left behind keeps its
terminals and agents running (`feat-workbench`, the workspace menu). The agents sidebar already
groups sessions under `⎇ branch` headings (`D254`), and a mission is bound to a workspace.

The model gets a third axis. A lens says **what kind** of thing, a node says **which** thing, and
the workspace says **in which checkout**:

```
kubiq://<project>@<workspace>/<source>/<path…>     workspace-scoped node
kubiq://<project>/<source>/<path…>                 project-scoped node (no checkout)
```

### 6.1 Which sources follow the workspace

| Source | Scope | Why |
|---|---|---|
| Project files, git | workspace | each worktree is its own checkout |
| Query files | workspace | they are files |
| KB folder source inside the project | workspace | it is a folder of the checkout |
| KB git repo or wiki source | project | it has its own clone or store |
| Data and storage connections | project, with per-workspace **bindings** (§6.3) | one server, many checkouts |
| Agents and missions | workspace | an agent runs in one root, a mission is bound to one |

### 6.2 Three ways to show it

**W1 — Scope switch (today, kept as the default).** The explorer header pill `⎇ main ▾` is the
workspace menu. Every workspace-scoped section follows it. Project-scoped sections do not move.

**W2 — Workspaces as top-level nodes (the All lens).** Each open workspace is a root, with its
workspace-scoped sources under it. Shared sources sit in one `SHARED` section.

```
┌ EXPLORER  All ───────────────────── ⎇ ▾ ┐
│ ▾ ⎇ main                          ● 2   │
│   ▸ Files   ▸ Queries   ▸ Agents (1)    │
│ ▾ ⎇ feat/storage   M-14 ◆ build   ● 1   │
│   ▸ Files  ±7   ▸ Queries   ▸ Agents (3)│
│ ▸ ⎇ fix/login     detached              │
│ ▾ SHARED                                │
│   ▸ KB  ▸ prod-pg  ▸ lake  ▸ s3-assets   │
└─────────────────────────────────────────┘
```

The worktree row shows what matters across checkouts: its mission and phase, its live agents, and
its change count. That is the Agents lens and the IDE lens on one line.

**W3 — Compare across workspaces.** Any workspace-scoped node gets a facet **Compare with ⎇ …**.
For a file it is the diff between the two checkouts. For a folder it marks the children that
differ. For a mission it is the change set the worktree adds over its base. A pinned second
workspace can tint the tree: a node that differs from the pinned workspace shows a mark.

### 6.3 Data bindings per workspace

A data connection stays one record, but a parameter may name the workspace:

```toml
[[connection]]
name   = "dev-pg"
driver = "kubiq.postgres"
params = { host = "localhost", database = "shop_{branch}" }
```

`{workspace}` and `{branch}` resolve when a session opens. A query file in `⎇ feat/storage`
therefore runs against `shop_feat_storage`, and the same file in `⎇ main` runs against
`shop_main`. The same holds for a schema per branch, a lakehouse dev catalog, or a storage prefix.
The read-only default does not change. A connection with no placeholder is the same in every
workspace.

### 6.4 Tabs and the workspace

- An item tab keeps the workspace in its `NodeUri`. A switch does not close it.
- A tab from a workspace that is not shown wears the branch mark, like the rail badge today.
- **Follow** re-points a tab to the same path in the shown workspace. **Open in ⎇ …** does the
  reverse.
- Picking an agent or a mission node offers **Scope to its workspace**. The explorer then shows
  what that agent sees.

## 7. What this changes in the other proposals

- `inbox-data-explorers` keeps the connection form, the transfers, the guard and the MCP servers.
  Its Storage mode with three panel kinds and DB mode's document tab become **lenses and facets**:
  the `Content` facet of a `Prefix` node is the listing, the `Data` facet of a `Collection` node is
  the document grid, and the `Query` facet of a query file is the pipeline editor.
- `inbox-data-connectors` changes in one place: `DriverSpec::model` becomes a set (§5.6).

## 8. Phases

| # | Work | User-visible change |
|---|---|---|
| U0 | `Node`, `NodeUri`, `NodeSource`. The generic `TreeState` and row renderer. IDE, KB and DB explorers move onto it. | none |
| U1 | `PanelKind::Item` and `FacetSpec`. `File` and `Kb` tabs become items on the `Content` facet. Dock blobs migrate. | a Markdown file has one tab kind and one menu |
| U2 | Lenses. `is_drawn` stops gating items. One explorer with sections. The **All** lens. | tabs survive a mode switch |
| U3 | `DbTable` becomes the `Data` facet. Query files replace `DbSql`. | SQL is saved as a file |
| U4 | Data sources of the connector proposal appear as sections. Storage is a lens. Mixed-model drivers. | storage and lakehouse browse in place |
| U5 | The agents sidebar becomes the Agents source. Mission facets, `Touched` cross-links. | a mission links to what it changed |
| U6 | `kubiq://` addresses, the breadcrumb, cross-source ⌘P. | quick-open over everything |
| U7 | The workspace in `NodeUri`. Tabs keep their workspace, Follow. Workspaces as roots in the All lens. `{branch}` bindings. The Compare facet. | every checkout in one tree |

The workspace part of `NodeUri` lands in U0 already, set to the shown workspace, so U7 adds no
migration.

U0 is a refactor with no change for the user, and it pays for itself: three trees become one.

## 9. Decisions for the user

1. **Tabs per project or per lens.** Recommended: per project, regions per lens. The alternative
   keeps today's separate tab sets and loses most of the gain.
2. **Keep the rail icons as lenses**, or replace them with one Explore mode and the filter chips
   only. Recommended: keep the icons. The chips are for narrowing inside a lens.
3. **Query files location.** In the project tree (shared through git), in a per-project scratch
   folder (private), or both with the scratch folder the default.
4. **Agents as a source.** Moving the agents sidebar onto the generic tree is the largest UI change
   here. It can wait until after U4 without blocking the rest.
5. **Miller columns** as an optional "Browse" facet on a source root. Not in the plan. Cheap to add
   once the node model exists.
6. **A workspace switch and open tabs.** Recommended: tabs keep their workspace and wear the
   branch mark. The alternative follows the switch and re-points every tab, which is today's
   behaviour for files.
7. **`{branch}` placeholders in data connections.** Recommended: yes, opt-in per field. It makes
   a per-branch database a binding instead of a second connection record.

## Related docs

- [`feat-workbench`](../features/workbench.md) — the rail, the dock, `ModeLayout`.
- [`feat-workbench-ide`](../features/workbench-ide.md) — the explorer and the viewers.
- [`feat-workbench-db`](../features/workbench-db.md) — DB mode.
- [`feat-workbench-agents`](../features/workbench-agents.md) — the agents sidebar and missions.
- [`wip/kb`](../wip/kb.md) — the KB explorer and documents.
- [`inbox-data-explorers`](./data-explorers-proposal.md), [`inbox-data-connectors`](./data-connectors-proposal.md).
- [`inbox-component-reuse`](./component-reuse-proposal.md) — the `gpui_component` `Tree` evaluation.
