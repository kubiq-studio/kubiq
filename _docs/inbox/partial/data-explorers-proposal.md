---
id: inbox-data-explorers
title: Proposal — data explorers, the interface and agent usage of data connectors
kind: proposal
status: proposal
summary: How a person and an agent use the data connectors that `inbox-data-connectors` defines. A new opt-in Storage rail mode browses object stores and file servers — a connection tree of roots and prefixes, a listing tab with paging, filter, preview, download, upload, copy, delete and presigned links. DB mode keeps its explorer, table and SQL tabs and gains a document tab (a grid from the sampled schema, a JSON view per document, a find and aggregate editor) for document stores. Every connection form is drawn from the driver's `DriverSpec`, so the interface has no per-driver code and a driver an edition registers needs no screen. Credentials pick a Kubiq connection, an SSH profile or a sealed secret. Agents get `kubiq-store-read` and `kubiq-store-write` MCP servers and a document mode in the SQL servers, all gated by the host.
read_when: you are building or changing the Storage mode, the document tab in DB mode, a data connection form, or the MCP servers agents use to reach a data source
updated: 2026-12-24
depends_on: [inbox-data-connectors, feat-workbench-db, feat-workbench, tech-ui, inbox-editions]
---

# Proposal — data explorers

> **Implementation status, 2026-12-24: partially implemented.** Storage mode, the document tab and the store MCP servers are built. Some actions and the generic database form are not.
> This block was checked against the code. Where the text below states another status, this block is correct.
>
> **Done**
>
> - Storage mode browses S3, Azure Blob and SFTP with a listing, preview, transfers, delete and links (`crates/kubiq/src/ui/store/`, `app/store.rs`).
> - The storage connection form is drawn from `DriverSpec` (`ui/store/conn_form.rs`).
> - DB mode has a document tab with grid, JSON, find and aggregate (`PanelKind::DbDocs`, `D288`).
> - Agents reach stores through `kubiq-store-read` and `kubiq-store-write` (`crates/kubiq-host/src/mcp/store/`).
>
> **Missing**
>
> - The database connection form is not drawn from a driver spec.
> - Open in editor with upload back, and Copy to (`G592`).
> - A consent button in the database form (`G588`).
> - A list of data connections under each connector, with a confirm before the connector is deleted.
> - The theme tokens of section 7. `crates/kubiq/src/theme.rs` has none of them.
>
> **Built in a different shape**
>
> - Storage is a section of the Explorer under a lens, not a `StoreExplorer` panel (`D286`).
> - The preview reads the first bytes with `StoreRead` and does not open large files in IDE viewers.
> - Agent access is in `data-local.toml`, and `mkdir` and `presign` are not confirmed (`D289`).

This is the **usage half**. The engines, credentials, host service and wire are
[`inbox-data-connectors`](./data-connectors-proposal.md). This half adds no driver knowledge to
the interface. It reads `DriverSpec` values from `DataDriversListed` and draws from them.

## Implementation status

The tree implements the Storage mode and the DB mode host half. Sections 1 to 9 are the design as
proposed, and the decisions below replace the parts that differ.

- **U1** is done for the storage connection form only. The form reads `DriverSpec`. The Databases
  form is not on `DriverSpec` and stays as it was.
- **U2 and U3** are done: S3, Azure Blob and SFTP in the Storage mode. The mode is a section of the
  one Explorer under a lens, with a `StoreListing` tab, and no separate `StoreExplorer` kind (`D286`).
  A temporary copy lives in `.kubiq-tmp/` (`D287`). The `StorePreview` panel and drag and drop
  are done. The preview reads the first bytes with a `StoreRead` message, not a ranged
  `StoreGet` to a temporary file, and draws text and small images in the panel itself. The Storage
  lens draws the project files too, so a drag has both ends on screen. Edit-and-upload-back and
  Copy to… are not built (`G592`).
- **U4**: the host and MCP half is done. MongoDB and Cosmos DB answer the `DbDoc*` messages and the
  document tools (`D282`, `D283`). The DB mode document tab is done, and the pipeline is a mode of that tab (`D288`).
- **U5** is done for both forms: the Kubiq connection choice is in the storage form and the
  Databricks form. The consent button is in the Storage listing. The DB form has no consent button
  (`G588`).
- **U6** is done: `kubiq-store-read` and `kubiq-store-write`
  ([`feat-workbench-db`](../../features/workbench-db.md#the-storage-mcp-servers)). The agent access is in
  `data-local.toml`, not a renamed `data-agents.toml`, and `mkdir` and `presign` are not confirmed
  (`D289`).

## 1. Rules the usage half follows

- **No driver id in interface code.** A screen branches on `DataModel` and `Caps`, never on
  `kubiq.s3` or any other id. A driver an edition registers works with no edit here.
- **No path from the host machine in the interface.** A download names a project path or a path
  picked through the host browse dialog. The host does the transfer.
- **The guard is the host's.** The interface hides a write control when the connection is
  read-only, but it is a convenience. The host refuses the write anyway.
- **Every colour is a token.** New tokens are listed in §7.

## 2. The connection form

One form for every driver, in the Databases section and the new Storage section of project
settings:

1. **Driver** — a picker grouped by `DataModel`, with the driver's label and icon.
2. **Fields** — one control per `FieldSpec`: text, port, path, toggle, choice or URL. Required
   fields block Save. `help` is the field's hint line.
3. **Credential** — a segmented control over the driver's `auth` kinds:
   - *Kubiq connection* — a picker of the user's connections at a matching provider. "New
     connection…" opens the connectors flow and returns here. The resource is the driver's, and
     the user never types it.
   - *SSH profile* — the drone profile picker.
   - *Secret* — one masked field per part (for example access key id and secret). Saved sealed.
   - *Ambient* — a line that says which chain the host will try.
   - *None*.
4. **Read-only** — on by default for a new connection.
5. **Tunnel** — an SSH profile, when the driver is a network driver.
6. **Test** — `TestDataConnection`. A `NeedsConsent` answer shows a button that opens the
   consent URL.

The section is a list of records with this form as the detail, the pattern from
[`wip/settings-ux`](../completed/settings-ux.md).

## 3. Storage mode (new rail mode)

An opt-in rail mode after DB, registered as `kubiq.storage` with `Availability::OptIn`. It
appears when the project has a storage connection or the user turns it on.

```
┌ rail ┬─ Storage explorer ─────┬─ listing tab: s3-prod / assets / img/ ───────────────────────┐
│      │ ▾ s3-prod        (RO)  │ ⟵ ⟶  assets / img /            [filter……]  ⬆ Upload  ⋯        │
│ IDE  │   ▾ assets             │ ─────────────────────────────────────────────────────────────  │
│ Git  │     ▸ img/             │  Name            Size     Modified           Type             │
│ DB   │     ▸ docs/            │  ▸ thumbs/        —        —                  folder           │
│ ▣    │   ▸ logs               │    logo.svg       4.1 KB   2026-12-01 10:02  image/svg+xml    │
│      │ ▸ build-box (SFTP)     │    hero.png       812 KB   2026-11-28 16:40  image/png        │
│      │ + Add connection       │  ⋯ 1 000 of many — Load more                                  │
│      │                        ├─ preview: hero.png ── 812 KB · etag 9f3… · Download · Link ─  │
└──────┴────────────────────────┴───────────────────────────────────────────────────────────────┘
```

**Panel kinds.** Three, the same layout as DB mode:

| Kind | Slot | Payload |
|---|---|---|
| `StoreExplorer` | Edge / Left | — |
| `StoreListing` | Centre | `store:<conn>:<root>:<prefix>` |
| `StorePreview` | Free / Bottom | `storeobj:<conn>:<root>:<key>` |

These are built-in `PanelKind` variants, like DB mode's. They do not wait for a panel-kind
registry, because a storage driver from an edition reuses them.

**Explorer.** Connection → root (bucket, container, or `/`) → prefixes. A prefix expands lazily
with `StoreList`. The right-click menu: Open, New folder, Upload here, Copy path, Refresh,
Connection settings.

**Listing tab.** A paged table over `StoreListed`, with **Load more** on the cursor (a flat
bucket can hold millions of keys). The filter is a prefix filter sent to the host, not a client
search. Columns sort within the loaded page only, and the header says so. Multi-select drives
the toolbar: Download, Copy to…, Delete, Get link. Delete asks once and names the count.
Drag from the IDE explorer onto the listing uploads. Drag from the listing to the IDE explorer
downloads into that folder.

**Preview.** `StoreStat` metadata, then a ranged `StoreGet` of the first bytes. Text, JSON,
CSV, Markdown and images under the size limit open in the IDE's own viewers through `OpenFile` on
a temporary copy. Anything else shows metadata only, with Download. "Open in editor" on a text
object downloads, opens, and on Save asks to upload back (a write, so the guard applies).

**Transfers.** A transfer strip at the bottom of the listing shows each `StoreTransfer` with a
bar and Cancel. A finished download offers Reveal in explorer.

**Get link.** Shown when the driver has `Caps::Presign`. A TTL picker (15 min, 1 h, 1 day), then
the URL goes to the clipboard.

## 4. DB mode for document stores

DB mode keeps its explorer, table tabs and SQL tabs for relational drivers. A document driver
changes three things:

**Explorer.** Connection → database → collection → indexes. No schema level and no columns.
A collection's tooltip shows its estimated count.

**Document tab** (a new `PanelKind::DbDocs`, Centre, payload `dbdoc:<conn>:<db>:<coll>`):

```
┌─ orders (shop) ───────────────────────────────── [ Grid | JSON ] ──── RO ──┐
│ { "status": "open", "total": { "$gt": 100 } }        sort { "_id": -1 }  ▶ │
│ ────────────────────────────────────────────────────────────────────────── │
│  _id            status   total   customer.name   items        ⚠ 3 shapes │
│  6575a1…        open     142.0   Rossi           [3 items]                │
│  6575a0…        open     310.5   —               [1 item]                 │
├─ document 6575a1… ─────────────────────────────────────────────────────────┤
│ { "_id": {"$oid":"6575a1…"}, "status": "open", "items": [ … ] }            │
└────────────────────────────────────────────────────────────────────────────┘
```

- The filter, projection and sort lines take extended JSON and run `Run::Find`.
- **Grid** draws the columns `sample_schema` returns. Nested fields flatten to dotted names up to
  one level. Arrays and objects show a summary cell. The header shows how many shapes the sample
  found.
- **JSON** draws one document per row, folded.
- The lower pane shows the selected document in the Markdown/code viewer's JSON mode. When the
  connection is writable, Edit makes it editable and Save sends `DataApply::Docs` with a replace
  by `_id`. Insert and Delete are toolbar actions.

**Query tab.** The SQL tab's document sibling, `PanelKind::DbPipeline`, Free / Bottom. It takes a
collection and an aggregation pipeline as a JSON array, with Run, Stop and the timer. Explain
shows the driver's plan as JSON when the driver has `Caps::Explain`.

**Catalog level.** A relational driver that returns `ObjectKind::Catalog` adds one level above
schemas in the tree. Nothing else changes.

## 5. Agents — MCP servers

Agents reach data sources through the host, the same gate as the interface.

| Server | Tools | Gate |
|---|---|---|
| `kubiq-sql-read` / `kubiq-sql-write` (exist) | gain `find`, `aggregate`, `collections`, `sample_schema` for document connections | per-connection agent access in `db-agents.toml` (exists) |
| `kubiq-store-read` (new) | `roots`, `list`, `stat`, `read_text` (size-capped), `download` (into the project) | the same agent-access file, renamed `data-agents.toml` |
| `kubiq-store-write` (new) | `upload` (from the project), `delete`, `copy`, `mkdir`, `presign` | off by default, and never on a read-only connection |

Output follows the SQL servers' TOON shape. `read_text` refuses a binary object and an object
over the cap. No tool takes a path outside the project.

## 6. Settings and the rail

- Project settings gain a **Storage** section (`kubiq.project.storage`), beside **Databases**.
  Both draw the form of §2, filtered by `DataModel`.
- The rail's Storage mode appears under the same opt-in rule as DB mode.
- The connectors section lists, under each connection, the data connections that use it. A
  connection that data connections use asks before Delete.

## 7. Theme tokens and icons

New tokens, each with a value in both palettes: `store_folder`, `store_object`,
`store_transfer_bar`, `store_transfer_track`, `doc_key`, `doc_string`, `doc_number`,
`doc_shape_warn`.

New icons through the `kubiq-icons` loop: `bucket`, `folder-cloud`, `object`, `upload`,
`download`, `link-timed`, `collection`, `document-json`.

## 8. Phases

Each phase follows the connector phase it needs.

| # | Needs | Work |
|---|---|---|
| U1 | connectors P1 | The generic form from `DriverSpec`. The Databases section moves to it. DB mode is unchanged for the user. |
| U2 | connectors P3 | Storage mode, the three panel kinds, the Storage section, transfers. |
| U3 | connectors P4 | SFTP in the same screens. No new screen. |
| U4 | connectors P5 | The document tab, the pipeline tab, the document gate in the MCP servers. |
| U5 | connectors P6 | The *Kubiq connection* credential choice and the consent button. |
| U6 | U2 | `kubiq-store-read` and `kubiq-store-write`. |

## 9. Decisions for the user

1. **A Storage rail mode**, or storage connections inside DB mode's explorer. A separate mode
   keeps DB mode about databases and gives storage its own layout. Recommended: a separate mode.
2. **Document tab inside DB mode**, or a third "Docs" mode. Recommended: inside DB mode. A
   document database is a database, and the explorer already groups by connection.
3. **Edit-and-upload-back** for text objects in U2, or later. It is the most useful action and the
   most dangerous one.

## Related docs

- [`inbox-data-connectors`](./data-connectors-proposal.md) — the connector half.
- [`feat-workbench-db`](../../features/workbench-db.md) — DB mode as built.
- [`feat-workbench-ide`](../../features/workbench-ide.md) — the viewers a preview reuses.
- [`wip/settings-ux`](../completed/settings-ux.md) — the settings record pattern.
