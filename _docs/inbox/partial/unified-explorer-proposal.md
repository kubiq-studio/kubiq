---
id: inbox-unified-explorer
title: Proposal — one exploring paradigm for files, knowledge base, databases and storage
kind: proposal
status: proposal
summary: IDE, KB, DB and the proposed Storage mode each carry their own explorer tree, their own centre tab kinds and their own mode gate, yet all four browse a tree of things and open one in a tab. This proposal keeps the rail and turns these four modes into lenses of one Explore workbench. A lens is drawn as a normal rail mode, but it is a filter — over the explorer's roots, over part of the leaves, and over the panels and tab kinds it shows — on one layout that every lens shares. Each lens remembers its last open tab. One node model (`NodeUri`, kind, capabilities, facets) under every source and one generic tree. One item tab opens a node, with its facets as subtabs, and any tab can be duplicated. The DB tabs fold into an object tab, a connection admin tab whose subtabs are the admin features, query files and standalone plan tabs. Queries are always files, in the project or in a Kubiq query store, and a cache remembers the last connection each one ran on. Every node has a `kubiq://` address, and a link may name a preferred lens. Reveal and link navigation try the preferred lens, the current lens, the node kind's home lens, then the All lens. Git, Tasks, Agents and Teams stay full modes. Phase 1 is all of that. Phase 2 adds the workspace (git worktree) axis.
read_when: you are adding an explorer, a centre tab kind or a rail mode, changing how a mode gates its tabs, or deciding how a new kind of source (storage, a data platform) appears in the workbench
updated: 2026-12-24
depends_on: [feat-workbench, feat-workbench-ide, feat-workbench-db, wip-kb, inbox-data-explorers, inbox-data-connectors]
---

# Proposal — one exploring paradigm

> **Implementation status, 2026-12-24: partially implemented.** Most of both phases is built. Addresses, facets, duplicate and several workspace details remain (G564, G565).
> This block was checked against the code. Where the text below states another status, this block is correct.
>
> **Done**
>
> - `NodeUri`, the generic `TreeState` and the shared tree row serve the KB and database sections (`state/node.rs`, `state/tree.rs`, `ui/kit/tree.rs`).
> - `PanelKind::Item` draws files, documents and query files through the `FacetSpec` registry (`ext/facet.rs`).
> - `LensSpec` gives the Explorer, IDE, KB, DB and Storage lenses one arrangement and one explorer.
> - Each database connection has one admin tab, and each object one tab with Data, Structure and DDL.
> - Queries are files with a query store and a connection cache.
> - Node addresses, `?lens=`, the breadcrumb and quick-open prefixes work.
> - Item tabs can read another workspace, with Follow, Open in, Compare and data bindings.
>
> **Missing**
>
> - Item tabs cannot be duplicated, and a breadcrumb part opens no sibling menu.
> - Knowledge base and database nodes have no address, and there is no `o:` object search.
> - `NodeSource` has no `children` or `menu`, and the files section does not use the generic tree.
> - The active subtab is not saved in the layout.
> - The Queries section has no rename or delete rows and no keyboard control.
> - Data bindings do not apply to ports, free parameters or agent sessions.
> - A folder compare does not mark the children that differ.
>
> **Built in a different shape**
>
> - Storage is a section of the one Explorer with a listing tab (D286).

## 1. What the tree does today

Four project modes browse a tree and open a node in the centre:

| Mode | Explorer (Edge panel) | Centre tabs | Tree state |
|---|---|---|---|
| IDE | `Explorer` — project files | `File(path)`, viewers by kind | `state/explorer/` |
| KB | `KbExplorer` — sources: folder, git repo, wiki | `Kb("kb:{src}:{path}")`, the same viewer | `state/kb.rs` |
| DB | `DbExplorer` — connection → database → schema → object, and an Admin group | `DbTable`, `DbSql`, `DbObject`, `DbPlan`, `DbRoles`, `DbActivity`, `DbTablespaces`, `DbSettings`, `DbJobs` | `state/db/tree.rs` |
| Storage (proposed) | connection → root → prefix | listing, preview | — |

What they share:

- The **row primitives** in `ui/kit/files.rs` (`file_row`, `twisty`, `filter_bar`).
- The **viewer pipeline**. A KB document is an `OpenFile` with `kb_source` set, and the same
  `ViewerSpec` dispatch draws it as an IDE file.
- The **admin registry** of the DB explorer (`ext/db_admin.rs`, `D265`). The base seeds the
  Admin rows, and an edition adds its own rows after them.

What each mode repeats:

- **Three copies of tree state**, each with its own flattening, keys and filter. The DB explorer's
  own header calls itself "the KB explorer's shape with the IDE explorer's filter and keys".
- **A `PanelKind` set per mode** with its own payload scheme. DB alone has nine.
- **Mode gating** in `PanelKind::is_drawn` (`state/dock.rs`). A `File` tab is drawn only in IDE,
  a `Kb` tab only in KB. Each mode has its own dock blob (`ModeLayout`), so a mode switch hides the
  user's open tabs and another set comes back.

The overlaps the user meets:

- A Markdown file is a `File` tab in IDE and a `Kb` tab in KB, with different menus.
- A SQL tab is a buffer with no file. It cannot be saved, diffed, committed or given to an agent
  as a path.
- A connection's admin features open as five separate tabs.
- Storage, IDE and KB all list folders and open files, with three explorers.
- A lakehouse (catalogs and tables beside volumes and files) does not fit one `DataModel`. It needs
  DB mode and Storage mode at once.

## 2. What a good answer keeps

1. **The rail.** A user who only uses IDE sees no change.
2. **Focus.** A mode hides what does not matter now. Losing that turns the workbench into one huge
   tree.
3. **Scale.** A bucket with millions of keys and a database with thousands of tables stay lazy
   and paged.
4. **The architecture rules.** The interface sees ids and byte streams, never a host path. The
   host owns every guard.
5. **Extension.** An edition adds a source, a lens or a facet through a registry, not an enum arm.

## 3. Paradigms considered

| Paradigm | Idea | Verdict |
|---|---|---|
| A — sections | one explorer, a section per source | kept, as the Explorer lens |
| B — lenses | rail modes become filters over one workbench | **kept, the base of the design** |
| C — mounts | every source mounts as a folder of the project tree | rejected: a table is not a file, and git sees the mounts |
| D — facets | one tab per node, facet subtabs in its header | **kept** |
| E — Miller columns | a column per level | rejected for now; cheap later as a facet of a source root |
| F — addresses | `kubiq://` for every node, cross-source quick-open | **kept** |
| G — search-first | a query box instead of a tree | rejected as the main surface; F covers it |

## 4. The common model

```
Source      a root the user configured: the project files, a KB source, a data connection,
            the query store
  Node      a thing inside a source: folder, file, document, query file, connection,
            database, schema, table, collection, prefix, object
    Facet   one way to look at a node, drawn as a subtab: Content, Data, Structure, DDL,
            Query, Activity, Roles, Backup, Metadata
```

```rust
pub struct NodeUri(String);            // kubiq://<project>/<source>/<path…>, §8
pub struct Node {
    pub uri: NodeUri,
    pub kind: NodeKind,                // Folder, File, Document, QueryFile, Connection, Database,
                                       // Schema, Table, View, Function, Collection, Prefix, Object,
                                       // Contributed(SlotId)
    pub label: String,
    pub badges: Vec<Badge>,            // git mark, read-only, row estimate
    pub caps: NodeCaps,                // HasChildren, Rename, Delete, Write, Drag, Drop
    pub facets: Vec<FacetId>,          // in preference order; the first is the default
}

pub trait NodeSource {                 // interface side, an adapter over host messages
    fn roots(&self) -> Vec<Node>;
    fn children(&mut self, at: &NodeUri, page: Option<Cursor>) -> Pending<Page<Node>>;
    fn menu(&self, at: &NodeUri) -> Vec<MenuItem>;
}
```

`NodeSource` is an adapter in the interface. It reads the file, KB and DB message families that
exist, and each new source adds its own family. The bus gets no generic "children" message.

A `FacetSpec` is the `ViewerSpec` widened from "claims a path" to "claims a node". Facets live in a
registry beside `ext/viewer.rs`, so an edition adds a facet the same way it adds a viewer:

```rust
pub struct FacetSpec {
    pub id: FacetId,                   // kubiq.content, kubiq.data, kubiq.db.activity, …
    pub claims: fn(&Node) -> Claim,
    pub render: RenderFn,              // draws one facet of one node in an item tab
}
```

The current viewers become the `Content` facet's sub-dispatch, unchanged.

## 5. Rail, lenses and full modes

The rail stays. Every icon on it looks and acts like a mode. Some modes are **lenses** of one
Explore workbench, and the others are **full modes**.

| Rail entry | Kind | Centre |
|---|---|---|
| All | lens (the default) | Explore workbench |
| IDE | lens | Explore workbench |
| KB | lens | Explore workbench |
| DB | lens | Explore workbench |
| Storage | lens (with `inbox-data-explorers`) | Explore workbench |
| Control, Git, Tasks, Agents, Teams, Sink | full mode | its own, as today |

All lenses share one tab set and one layout. A full mode keeps its own centre and its own
`ModeLayout`, as today.

### 5.1 What a lens is

A lens is a `RailModeSpec` (`ext/rail.rs`) with a lens part:

```rust
pub struct LensSpec {
    pub roots: SourceFilter,           // the sources the explorer shows
    pub leaves: Option<NodeFilter>,    // a narrower filter inside some roots
    pub panels: PanelFilter,           // the furniture and free panels it draws
    pub tabs: TabFilter,               // the item tab kinds it draws
    pub home_for: Vec<NodeKind>,       // node kinds whose home lens this is (§8.2)
}
```

The seeded lenses:

| Lens | Roots | Leaves | Tab kinds | Panels | Home for |
|---|---|---|---|---|---|
| All | every source | all | all | all | — |
| IDE | project files | all | all | Explorer, Outline, Search, References | Folder, File |
| KB | KB sources outside the project; project files under a KB folder | documents | documents only | Explorer, Outline | Document |
| DB | relational and document connections; the query store; project files | query files only, in project files | object, admin, query, plan | Explorer, Jobs | Connection, Database, Schema, Table, View, Function, Collection, QueryFile |
| Storage | object connections | all | listing, preview | Explorer, Transfers | Prefix, Object |

Free panels (chat, terminal, browser, help, mission) pass every lens filter by default, as they
are drawn on every project screen today. An edition registers its own lenses.

### 5.2 One layout, filtered

- **There is one layout for all lenses.** A region, a split and a tab group exist once. A lens does
  not move them.
- **A lens hides, it does not close.** A tab or a panel that the lens filter refuses stays open
  with its state, and it comes back in a lens that admits it. A region with nothing visible
  collapses while the lens is on screen.
- **A hidden tab with unsaved changes stays visible as a mark.** The tab strip of a group shows
  one mark with the count of its hidden unsaved tabs. A press lists them, and picking one opens it
  through §8.2. The mark is absent when no hidden tab has unsaved changes.
- **Each lens remembers its last active tab.** A switch to a lens activates that tab again. If it
  was closed meanwhile, the group shows its next visible tab.
- `is_drawn` stops gating item tabs by mode. It asks the lens filter.
- Migration: the IDE dock blob becomes the shared layout. The open KB and DB tabs join its centre
  group. Full modes keep their own blobs.

### 5.3 KB folders inside the project

A KB folder source inside the project is not a source of its own. The KB lens shows the project
files root, filtered to that folder and to documents. Each file therefore has one address, one
tab and one buffer. A KB source outside the project (a git repo, a wiki, a folder elsewhere)
stays a source of its own.

## 6. One explorer, one item tab

### 6.1 The explorer

The three tree states become one `TreeState<NodeUri>` and one row renderer on the `kit::files`
primitives. Git marks, the filter walk, drag and paging are capabilities, not IDE-only code.
`PanelKind::Explorer` draws a section per root that the lens admits. `KbExplorer` and `DbExplorer`
go. A section folds, and a folded section loads nothing.

### 6.2 The item tab

`PanelKind::Item(ItemKey)` replaces `File`, `Kb`, `DbTable`, `DbObject` and the admin panel kinds,
and the proposed listing and document tabs.

```rust
pub struct ItemKey {
    pub uri: NodeUri,
    pub facet: FacetId,                // the active subtab, saved with the layout
    pub copy: u16,                     // 0 for the first tab, n for a duplicate
}
```

- **One tab per node.** Opening a node that is already open activates its tab.
- **The facets are subtabs** in one row under the tab title. The row is hidden when the node has
  one facet.
- **Duplicate** opens a second tab on the same node (`copy` + 1), for example two parts of one
  file side by side, or Data beside DDL. A duplicated file is a second view on the same buffer,
  with its own cursor and scroll. It is not a second buffer.
- A breadcrumb over the tab shows the node's address. Each crumb is a menu of its siblings.

## 7. Databases

### 7.1 The DB tabs

| Tab | Node | Facets (subtabs) | Replaces |
|---|---|---|---|
| Object | table, view, function, schema, database… | Data · Structure · DDL | `DbTable`, `DbObject` |
| Admin | connection | Activity · Roles · Logins and users · Tablespaces · Settings · Backup · … | `DbRoles`, `DbActivity`, `DbTablespaces`, `DbSettings` |
| Query | query file | Query (editor, Run, Stop, Explain, results) | `DbSql` |
| Plan | — | — | `DbPlan`, unchanged |

- **Admin.** The facets of a connection node are the entries of the `D265` registry. The base
  seeds Activity, Roles, Logins and users, Tablespaces and Settings. An edition adds its entries
  (Backup, its advanced pages) after them. Each entry names the engines it serves, as today. The
  Admin rows in the explorer stay, and each opens the admin tab on its subtab.
- **Plan** stays a standalone tab, separate from the admin tab. Several are open at once, each a
  live analysis, never saved into a layout. A plan saved as a `*.pgplan.md` document is a file, and
  it opens as an item.
- **Jobs** (`DbJobs`) stays a panel of the DB lens: it is the window's job list, not a node.

### 7.2 Queries are files

- A query is always a file: SQL, an aggregation pipeline or another query language that a driver
  claims by extension. It can be saved, diffed, committed and given to an agent as a path.
- A query file lives in one of two places:
  - **The project**, as a regular file. A DBA project is a project of query files.
  - **The query store**, a per-project folder under Kubiq's data directory. It is private and
    persistent. It is the default for a new query, and the current `DbSql` buffers migrate into it.
- Both show in the DB lens: the query store as a root, project query files through the leaf filter
  on the project files.

### 7.3 Which connection a query runs on

- **The file names no connection.** No directive, no header.
- **A connection cache remembers** the last connection each query file ran on, keyed by its
  address. It is a separate TOML file in the project's data directory, written by the host like the
  other stores. Losing it costs one choice in the picker, nothing more.
- The query tab has a connection picker. A change applies at once and updates the cache.
- A file with no entry in the cache asks for a connection on its first Run.
- A rename or move inside Kubiq carries the entry along. A rename outside Kubiq loses it.
- The read-only default of a connection does not change.

## 8. Addresses and navigation

### 8.1 Addresses

Links today put the view first: `kubiq://<project-id>/<view>[/<item>][#<locus>]`
(`state/nav/text.rs`). A source slug takes the view's place in a node address, and a query
parameter names a preferred lens:

```
kubiq://<project-id>/<source>/<path…>[?lens=<lens>][#<locus>]
```

| Source | Example |
|---|---|
| Project files | `kubiq://<p>/files/src/main.rs` |
| KB (outside the project) | `kubiq://<p>/kb/handbook/onboarding.md` |
| Database | `kubiq://<p>/data/prod-pg/shop/public/orders` |
| Query store | `kubiq://<p>/queries/top-orders.sql` |
| Storage | `kubiq://<p>/data/s3-assets/assets/img/hero.png?lens=storage` |

- `ide/<path>` stays accepted as an alias of `files/<path>?lens=ide`, so old links still work.
- `db/plan/<id>` stays the plan tab's address.
- A bare lens slug with no item (`kubiq://<p>/db`) opens the lens, as a view link does today.

### 8.2 Which lens a node opens in

Opening a link and **Reveal in explorer** follow one rule. The first lens that shows the node wins:

1. the lens the link names (`?lens=`);
2. the current lens, when the current mode is a lens;
3. the node kind's home lens (`home_for`);
4. All.

"Shows the node" means that the lens admits the node's root, its leaf filter and its tab kind.
From a full mode, step 2 is skipped.

### 8.3 Quick-open

⌘P searches every source the current lens shows, with prefixes that widen or narrow it:
`f:` files, `k:` KB, `t:` tables, `q:` queries, `o:` objects, `*` every source. Tables and KB are
indexed. A bucket is searched by prefix on demand, never indexed. A Markdown link to `kubiq://…`
opens the node through §8.2.

## 9. Mixed sources

A data source may return node kinds of more than one model. A lakehouse connection shows
`Catalogs` and `Volumes` side by side: tables open as object tabs, files open on the `Content`
facet. A Delta table has a `Files` facet that lists its storage prefix. In
`inbox-data-connectors`, `DriverSpec::model` becomes a set, and a driver may implement both the
relational and the object trait.

## 10. Phase 1

| Step | Work | User-visible change |
|---|---|---|
| 1.1 | `Node`, `NodeUri`, `NodeSource`. The generic `TreeState` and row renderer. The KB explorer moves onto it first (the closest shape), then the DB explorer. `NodeUri` carries the shown workspace from the start. | none |
| 1.2 | `PanelKind::Item` and `FacetSpec`. `File` and `Kb` tabs become items on the `Content` facet. Duplicate. | one tab kind for a Markdown file; Duplicate |
| 1.3 | Lenses. One shared layout and its migration. Lens filters for roots, leaves, panels and tabs. The last active tab per lens. One explorer with sections. The Explorer lens. KB folders inside the project become a leaf filter. | tabs survive a lens switch |
| 1.4 | DB: the object tab, the admin tab on the `D265` registry, query files, the query store, the connection cache. `DbSql` buffers migrate. | SQL is a file; one admin tab per connection |
| 1.5 | Addresses, `?lens=`, the resolution rule, Reveal in explorer, the breadcrumb, cross-source ⌘P. | links and reveal land in the right lens |
| 1.6 | The sources of `inbox-data-connectors` as sections. The Storage lens. Mixed-model drivers. | storage and lakehouse browse in place |

Step 1.1 changes nothing for the user, and it pays for itself: three trees become one.

## 11. Phase 2 — the workspace axis

Today a project shows one workspace at a time: a folder plus a branch, the main folder or a
linked git worktree. Phase 2 makes the workspace a third axis beside lens and node:

```
kubiq://<project>@<workspace>/<source>/<path…>     workspace-scoped node
kubiq://<project>/<source>/<path…>                 project-scoped node
```

- **Scope.** Project files, query files in the project and KB folders inside the project follow
  the workspace. KB sources outside the project, data connections and the query store do not.
- **Scope switch.** The explorer header pill `⎇ main ▾` stays the workspace menu, and every
  workspace-scoped section follows it.
- **Workspaces as roots.** In the Explorer lens each open workspace is a root, with its
  workspace-scoped sources under it. Shared sources sit in one `SHARED` section.
- **Tabs keep their workspace.** A tab from a workspace that is not shown wears the branch mark.
  **Follow** re-points it to the same path in the shown workspace, and **Open in ⎇ …** does the
  reverse.
- **Compare facet.** A workspace-scoped node gets **Compare with ⎇ …**: a diff for a file, marks on
  the children that differ for a folder.
- **Data bindings.** A connection parameter may hold `{workspace}` or `{branch}`, opt-in per field,
  so a per-branch database is a binding instead of a second connection record. The branch name is
  made safe for the target (`feat/storage` → `feat_storage`).

Phase 1 already writes the workspace into `NodeUri`, so Phase 2 needs no migration.

## 12. What this changes in the other proposals

- `inbox-data-explorers` keeps the connection form, the transfers, the guard and the MCP servers.
  Its Storage mode with three panel kinds and DB mode's document tab become a **lens and facets**:
  the `Content` facet of a `Prefix` node is the listing, the `Data` facet of a `Collection` node is
  the document grid, and an aggregation pipeline is a query file.
- `inbox-data-connectors` changes in one place: `DriverSpec::model` becomes a set (§9).

## 13. Out of scope

- **Agents.** The Agents and Teams modes, the agents sidebar and missions stay as they are. They
  are live sessions, not nodes to browse.
- **Miller columns.** Cheap to add later as a `Browse` facet of a source root.

## 14. Decisions taken

1. Tabs belong to the Explore workbench, not to a lens. All lenses share one layout. A lens filters
   panels and tab kinds, and it remembers its last active tab. A mark counts the hidden tabs with
   unsaved changes. The KB lens shows document tabs only.
2. The rail stays. Each lens is drawn as a normal mode. All is the default lens.
3. Git, Tasks, Agents and Teams stay full modes.
4. A lens filters roots and, where it says so, part of the leaves. Each node kind has a home lens.
5. Reveal and links resolve: preferred lens, current lens, home lens, All.
6. One tab per node, facets as subtabs, Duplicate for a second tab.
7. The DB admin features are the subtabs of one admin tab per connection. The plan stays a
   standalone tab.
8. Queries are always files, in the project or in the query store. The connection is not in the
   file: a cache remembers the last one, and the tab can change it.
9. Phase 1 is everything except the workspace axis, which is Phase 2.

## Related docs

- [`feat-workbench`](../../features/workbench.md) — the rail, the dock, `ModeLayout`.
- [`feat-workbench-ide`](../../features/workbench-ide.md) — the explorer and the viewers.
- [`feat-workbench-db`](../../features/workbench-db.md) — DB mode.
- [`wip/kb`](../../wip/kb.md) — the KB explorer and documents.
- [`inbox-data-explorers`](./data-explorers-proposal.md), [`inbox-data-connectors`](./data-connectors-proposal.md).
- [`inbox-component-reuse`](./component-reuse-proposal.md) — the `gpui_component` `Tree` evaluation.
