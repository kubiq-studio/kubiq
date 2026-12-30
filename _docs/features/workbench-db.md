---
id: feat-workbench-db
title: DB mode — connections, tables and SQL
kind: feature
status: draft
summary: The rail's opt-in DB mode — the project's saved database connections (PostgreSQL, MySQL/MariaDB, SQLite, SQL Server, Databricks, MongoDB, Azure Cosmos DB) and the Databases section that edits them, the explorer tree, table tabs that page, filter and edit rows, SQL tabs with a timer, Stop, Explain and a read-only guard enforced in three layers by the host, the DBML export, where `db.toml` and the sealed passwords live, and the `kubiq-db` engine and host sessions behind it.
read_when: you are changing the DB mode — the explorer, a table or SQL tab, the connection form, the Databases settings section, the host's database sessions, how a password is kept, or the `kubiq-db` engine
updated: 2026-12-30
verified: 2026-12-23
code_anchors: [crates/kubiq/src/state/db/open_file.rs, crates/kubiq/tests/db_open_file.rs, crates/kubiq-db/src/lib.rs, crates/kubiq-db/src/sql/readonly.rs, crates/kubiq-db/src/edit.rs, crates/kubiq-db/src/driver/mod.rs, crates/kubiq-db/src/dbml.rs, crates/kubiq-host/src/mcp/sql/confirm.rs, crates/kubiq-db/src/driver/structure.rs, crates/kubiq-db/src/doc.rs, crates/kubiq-db/src/driver/doc.rs, crates/kubiq-db/src/driver/mongo.rs, crates/kubiq-db/src/driver/cosmos.rs, crates/kubiq-db/src/conn/mongo.rs, crates/kubiq-db/src/conn/cosmos.rs, crates/kubiq-host/src/db/docs.rs, crates/kubiq-host/src/mcp/sql/docs.rs, crates/kubiq-host/src/mcp/store/mod.rs, crates/kubiq-host/src/mcp/store/confirm.rs, crates/kubiq-host/src/data/agent.rs, crates/kubiq-proto/src/db.rs, crates/kubiq-host/src/db/mod.rs, crates/kubiq-host/src/db/session.rs, crates/kubiq-host/src/db/jobs.rs, crates/kubiq-host/src/db/store.rs, crates/kubiq-host/src/db/secrets.rs, crates/kubiq-host/src/db/agent.rs, crates/kubiq-host/src/db/editors.rs, crates/kubiq-host/src/db/tunnel.rs, crates/kubiq/src/state/db/mod.rs, crates/kubiq/src/state/db/tree.rs, crates/kubiq/src/state/db/table.rs, crates/kubiq/src/state/db/sql.rs, crates/kubiq/src/state/db/pending.rs, crates/kubiq/src/app/db/mod.rs, crates/kubiq/src/app/db/table.rs, crates/kubiq/src/app/db/sql.rs, crates/kubiq/src/ui/db/mod.rs, crates/kubiq/src/ui/db/explorer.rs, crates/kubiq/src/ui/db/table.rs, crates/kubiq/src/ui/db/sql.rs, crates/kubiq/src/ui/db/conn_form.rs, crates/kubiq/src/ui/db/settings.rs, crates/kubiq-host/src/db/queries.rs, crates/kubiq/src/state/db/queries.rs, crates/kubiq/src/app/db/queries.rs, crates/kubiq/src/ui/db/queries.rs, crates/kubiq/tests/db_queries.rs, crates/kubiq/src/state/db/docs.rs, crates/kubiq/src/state/db/form.rs, crates/kubiq/src/app/db/docs.rs, crates/kubiq/src/app/db/explorer.rs, crates/kubiq/src/app/db/settings.rs, crates/kubiq/src/ui/db/docs.rs]
depends_on: [feat-workbench, tech-transport, tech-ui, tech-architecture]
review_cycle: monthly
---

# DB mode — connections, tables and SQL

## Purpose

DB is the rail mode a project's databases are read and edited in: the saved connections and their
structure down the left, one tab per open table in the centre, and SQL editor tabs beside them.
It is off until a project asks for it, and it never opens a connection from the window: every
connection, statement and password belongs to the host, and the interface sends messages
([the database family](../tech/transport-contract.md)). The chrome around it — the rail, the dock,
the tabs and the settings dialog — belongs to [the workbench](./workbench.md); the decisions behind
the engine, the TLS providers and the password key are `D199`, `D200`, `D201` and `D202` in
[the decision register](../tech/decisions.md).

## Behaviour

**DB is a `PROJECT` mode directly after Git, drawn only once a project switches it on.** Its
`Availability` is `OptIn`: the tile appears in project settings > General > Modes unlit, and the
rail shows the mode once it is lit (`ViewPrefs::opted_in_modes`). The first visit opens the explorer
on the left, the "No table open" page in the centre (where table and SQL tabs land), and an empty right and
bottom. Opening a project in DB asks the host for its connection list once.

**A SQLite file in the IDE explorer opens here.** A double-click on a `.db` or `.sqlite*` file
(`.sqlite`, `.sqlite3`, `.sqlitedb`, any case), or that file's right-click **Open as SQLite**, reads
the file's first 16 bytes through the file family (`ReadProjectFile`, `max_bytes` 16) and checks
for `SQLite format 3\0`. Without it, a dialog says `Not a SQLite database: <file> has no SQLite
header` and nothing else happens. With it, DB is switched on for the project if it was not
(`show_mode`, the same switch the Modes tile flips), the window enters DB, and the connection list
is searched for a SQLite connection whose path is the file — absolute, as the host lists a path
inside the project. None is saved, named after the file, with no password and no agent access.
The connection is then selected in the explorer and dialled. Every other double-click opens the file in the
editor as before.

**A connection is a name and an engine's fields.** PostgreSQL, MySQL/MariaDB and SQL Server take a
host, port, database, user and password; SQLite takes a file.

**Databricks is a SQL warehouse** (`D280`). Its form has the workspace host, the warehouse HTTP
path, a default catalog and an optional default schema. It has no port, SSL or SSH tunnel row,
because it always speaks HTTPS to the workspace. A **Sign in** choice offers four ways: a personal
access token (the password, sealed as for any engine), a **Microsoft Entra** connection (a Kubiq
connection, redeemed for the Databricks resource), an OAuth service principal (client id and
secret, **M2M**) and the Azure CLI. The tree is catalog, schema, table. The catalog is the
database level, so the database picker lists catalogs. Databricks has no server read-only
transaction, so a read-only connection is guarded by the parser alone. A connection string
`databricks://token:<pat>@<host>/<catalog>?http_path=…` or the JDBC form fills the fields.

**MongoDB and Cosmos DB are document stores** (`D282`, `D283`). `DbKind::is_document` names them.
Their tree is database, collection or container, then index, with no schema level. Their data is
documents, not rows: canonical extended JSON, with `{"$oid": …}` and `{"$date": …}` for the types JSON
lacks. A MongoDB connection holds the parts of a connection string. A string `mongodb://…` or
`mongodb+srv://…` fills the fields, and every URI option (`authSource`, `replicaSet`, `tls`) stays as
written. A string with `readonly=true` makes the connection read-only. A Cosmos DB connection
holds the account host, an optional default database and an auth kind of five (the form has a choice for it): the account key
(the password), a Kubiq **Microsoft Entra** connection (redeemed for `https://cosmos.azure.com`), the
Azure CLI, a service principal (tenant, client id and secret) and a connection string
(`AccountEndpoint=…;AccountKey=…;`). `params["emulator"]` targets the local emulator. Its empty
endpoint is `localhost:8081`, and its empty key is the emulator's public key. The driver accepts the
emulator's self-signed certificate on a loopback host only, or on another host with
`params["trust_cert"]`. It always uses the configured endpoint, never the account metadata's.

**A document connection is read-only by the host's gate.** No document driver has a server-side
read-only mode (`DocCaps::server_read_only`). On a read-only connection, or in a run the tab locks,
a query that writes is refused before the driver: a pipeline with `$out` or `$merge` at any depth, or
a text that is not one `SELECT`. An edit batch on a read-only connection is refused too. A MongoDB
connection can use an SSH tunnel only with one host: a seed list, `+srv` and a TLS host check are
refused with a message, and the host sets `directConnection=true`. A Cosmos DB connection cannot use
a tunnel, because it speaks HTTPS to its own host name. 

**The document tab** (`PanelKind::DbDocs`, `kubiq.db.docs`, key `dbdoc:<conn>:<db>:<coll>`) opens
from a collection in the explorer. The tree goes connection, database, collection, then Indexes and
each index, with the menus `DocConnection`, `DocDatabase` and `Collection`. One tab shows one
collection. The tab has a mode switch (`D288`): Find and Aggregate for MongoDB, SQL for Cosmos DB.
- **Result.** A Grid or JSON toggle. The grid takes its columns from the sampled documents, and a
  note counts the shapes it saw. A Cosmos DB page shows its RU charge. Load more continues by skip
  (MongoDB) or by continuation token (Cosmos DB). Explain shows the engine's plan.
- **Edits.** The lower JSON pane shows the selected document. Edit then Save replaces the document by
  its id, and Cosmos DB takes the partition key from the document. Insert adds a document. Delete
  removes the selected one, behind a confirm. The host refuses all three on a read-only connection.
  An edit whose text changed marks the tab dirty. Run, Refresh, the lock, Explain and a new
  selection refuse until Save or Cancel, and a close asks on the "Unsaved changes" confirm. Edit
  and Insert wait while a first page is on its way. A first page that lands during an unsaved edit
  keeps the edit, and the edit follows its document by id.

The connection form shows a MongoDB row set (an SRV switch and a read-only options line) or a Cosmos DB
row set (the five sign-in choices, tenant and client id for a service principal, an Emulator switch,
and a Trust switch for a remote emulator). Databricks offers
Entra and the Azure CLI only for a host that ends in `.azuredatabricks.net`. Changing the engine clears
the form's `params`. A Cosmos DB emulator with no key saved asks for no password: the driver fills
the emulator's public key.

**A Microsoft Entra token goes only to an Azure host** (`D291`). The host name comes from the shared
`db.toml`, so the drivers check it before they ask for a token. Databricks with Entra or the Azure
CLI connects only to `*.azuredatabricks.net`, `*.databricks.azure.cn` or `*.databricks.azure.us`. Cosmos
DB with Entra, the Azure CLI or a service principal connects only to `*.documents.azure.com`,
`*.documents.azure.cn` or `*.documents.azure.us`. Any other host is refused with a message. A
personal access token, OAuth M2M and an account key go to any host.

A connection may be flagged read-only,
and carries a SSL choice. The Databases section of project settings lists them — name, engine,
where it points (elided), a read-only chip, and whether a password is Saved, "No password saved"
or held for the Session only — each with Test (its answer is a status line under the row) and Edit
as icon actions with tooltips, and an **Add connection** button in the section bar. A warning
banner says so when this install cannot keep a password. Before the project exists, the section
says "Create the project first." Add and Edit drill into one page in place of the list, with
Back, a pinned footer (**Delete** with an inline confirm, Cancel, Save) and a discard question when
Back finds changes. The page holds: the engine, a box that takes a pasted connection string and fills the
fields, the per-engine fields, SSL, an **SSH tunnel** choice for a server (`None` or one of the
SSH hosts saved in Settings; a profile since deleted is named as gone), read-only, an **Agents** section (access `None` / `Read-only` /
`Read-write` — read-write is unavailable while the connection is read-only, and flagging it
read-only drops an `rw` choice to `ro` — a **Default for agents** checkbox, disabled at `None`, a
one-line description, and on SQL Server a warning that read-only is best-effort so the login should
hold read-only rights; Save always sends these), on PostgreSQL and SQL Server an **Advanced mode** checkbox
(disabled while the connection is read-only), and Test with its answer inline. A SQLite file is
chosen through the host browse picker, or created with **New database…**, which picks a folder and
asks for a file name. The explorer's header carries the same two entry points, **+** and a gear
that opens the settings dialog on the Databases section.

**A server connection may go through an SSH tunnel.** One naming an SSH profile is dialled — by a
session and by Test alike — through the system `ssh` with `-N -L 127.0.0.1:<free port>:<host>:<port>`,
built from the profile by the same argv the drone dial uses (`kubiq_proto::ssh`): `BatchMode=yes`
unless a secret is filed, which the askpass helper supplies, plus the shared host-key and
keep-alive options (`StrictHostKeyChecking=accept-new`, `ServerAliveInterval=15`). The host and port in the form are as
the SSH machine sees them. The driver dials the local end; the `ssh` lives as long as the session's
connection, or the Test's thread, and is killed when it goes. A SQLite connection ignores it.

**A connection parameter may bind the workspace** (§11, `D271`): a dial and a Test put the shown
workspace into `{workspace}` (its name, `main` for the main one) and `{branch}` (git's branch in its
folder, or the short commit id on a detached `HEAD`), made safe and kept distinct (`feat_storage`
stays, `feat/storage` → `feat_storage_943e49`). A session is bound when it is made, and serves one
workspace. A job from another one dials again. Agents and an edition's reach bind the main workspace.

**A password is typed and never read back.** The form's password field is empty on open even when
one is saved; beside it a word says `saved` or `not saved`. Saving with nothing typed keeps the
saved password, typing replaces it, and *Forget password* clears it. *Remember* decides whether a
typed password is kept on disk at all. A connection whose password is missing — a reset keychain,
a copied config root — is never an error: the explorer prompts for it, and answering with
*Remember* seals it again.

**The explorer is a lazy tree.** `connection → database → [schema] → object group → object →
folder → column or part`, one request per first expansion, and a filter bar over it that narrows what is *loaded* by
name, case-insensitive, keeping each match's ancestors, and never fetches. A connection row says
where it stands with `kit::root_status`, a small decorator at the row's right end: a spinner while it connects or loads, a green dot when connected, a red triangle on failure (with a retry) and a struck eye when it needs a password, each with a tooltip. A `read-only` tag shows too. Every explorer section (databases, storage, knowledge base) uses the same decorator, and the same `kit::section_loading` row while its list loads. The empty pages scroll when the section is short. A and a table row
carries its approximate row count, right-aligned (`~12.3k`); a synonym's own name is never truncated — its `-> target` label shrinks instead. The label leaves out the database, and then the schema, that the target shares with the synonym. The tooltip has the full `db.schema.object`. Double-click on a table or view opens
its tab. The right-click menu is per row: a connection offers Connect or Disconnect (with New SQL
editor and Refresh when connected), Edit connection…, **Enable advanced mode** or **Disable advanced mode** (connected or idle, only on a PostgreSQL or SQL Server connection that is not read-only) and Remove; a database or schema, New SQL
editor and Refresh counts; a table or view, Open data, Open in SQL editor (its `SELECT`
prefilled), Copy name and Refresh; a column, a constraint, an index, a trigger or a type, Copy name. Down and Tab step from the filter onto the
tree, Escape clears the query, Enter opens what the query landed on.

**The object groups follow the engine** (`DbKind::object_kinds`). An empty group is left out.

| Engine | Groups |
|---|---|
| PostgreSQL | Tables, Views, Materialized views, Sequences, Functions, Procedures, Types |
| SQL Server | Tables, Views, Synonyms, Sequences, Functions, Procedures, Types |
| MySQL, MariaDB | Tables, Views, Functions, Procedures, Events |
| Databricks | Tables, Views, Functions |
| SQLite | Tables, Views |

**A table opens on folders.** One `DbNode::Table` listing fills Columns, which starts open, and
Constraints, Indexes and Triggers. An empty folder is left out. A view and a synonym open the same
way, and a synonym has its target's. Each kind of row has its own icon, from the `db` category of
`assets/icons/icons.yaml`. What each engine lists is the table in `driver/parts.rs`. SQLite lists no
check constraints. Databricks lists keys only.

**The structure opens with no connection.** The host keeps each listing (`db/kept.rs`), and an
expansion while the connection is down takes the kept one. It dials only when nothing is kept. The
connection's tooltip says when the structure was read, and a Connect button is on the row. A
disconnect leaves the tree as it is. When the connection comes up, the open rows are read again in
place. Refresh always asks the server. While the tree's session is quiet, the host reads in the
background the connection's own database and the tables of each schema that opens. It does not do
this for Databricks, where a query keeps a billed warehouse awake, nor for a document store. A
connection that now names another server, database or user finds nothing kept. Removing a connection
removes what was kept for it.

**A table opens in one object tab.** A double-click on a table or view row, or **Open data**,
opens the object's tab on **Data** (`PanelKind::DbItem`, `state/db/item.rs`). An object that is
open already brings its tab forward, on Data. The tab key is the table key, and the active subtab
is the table tab's own view, never the key. On a plain connection the tab has Data only, and the
subtab row is hidden. An advanced connection adds Structure and DDL ([DB advanced
mode](./workbench-db-advanced.md)). A saved layout writes `kubiq.db.item` with the key. The names
from before the object tab, `kubiq.db.table` and `kubiq.db.object`, restore as the object tab of
their key. A restored table opens on Data.

**A table tab pages, filters and edits.** The toolbar holds a WHERE and an ORDER BY field, each
validated as it is typed, Refresh, the page-size choice (50 to 1000, 200 by default), paging and
the count: "~N rows (estimate)" until the exact count arrives with the first page. The grid
edits in place (double-click, Enter or F2 on a cell) or, in the **Form** arrangement of the
Inline | Form switch, through a side form with one input per column. NULL and the empty string are
different cells: backspace on an empty nullable field makes it NULL, a space on a NULL text field
makes it `''`, a boolean is a dropdown, a date a calendar picker, and a JSON column (or any text
cell holding an object or array, or one forced with the `{ }` button) opens a JSON dialog with
Format, Minify and Set NULL. Edits are pending, never sent as typed: an edited cell is bold and its
row tinted by its mark (edited, inserted, deleted), the **SQL preview** shows the statements Apply
will run, and Apply sends them as one batch. The first pending edit opens the preview, and the
toolbar's SQL preview toggle hides or shows it. It always shows the whole batch. Its **Copy SQL**
copies that text, and **Open in SQL editor** opens it in a new SQL tab, to run there on its own.
The edits stay pending in the table tab. A table with no primary key says so with a badge ("edits match on all columns"). Paging, refresh and filtering refuse while edits are pending.

**The table tab has keys and a row menu.** The keys are cmd on macOS and ctrl elsewhere, and they
also work while a field or a cell of the tab holds the caret. Cmd-R reads the page again, as
Refresh does. On Structure and DDL it reads the properties again. Cmd-Enter is Apply. It first takes
the value of the cell that is being edited, and an invalid value stops it. In the WHERE or ORDER BY
field with nothing pending, it filters. Cmd-D duplicates the selected row: the new row is pending and
holds the values shown. A computed column, an auto-increment column and a key with a default are left
to the database. A right-click on a row selects it and opens a menu with **Duplicate row**, **Delete
row** (**Keep row** on a row marked for deletion), **Undo changes to this row** and **Undo all pending
changes**. A read-only tab has no row menu.

**A close never drops pending changes silently.** `⌘W`, ×, *Close others*, *Close all* and a dock
removal bring back an object tab with pending edits or a pending batch, an admin tab with a batch, or a document tab with an unsaved edit, and ask on the
"Unsaved changes" confirm. Discard closes it. A query tab closes at once: a store file's text is
written as it is typed, and its last text is written on the close.

**Read-only is visible, and enforced elsewhere.** A table tab is read-only when its connection is,
when it shows a view or synonym, or when its lock is on; the lock toggles on a read-write
connection's table. A read-only tab hides `+ Row`, Delete and Apply, and its side form inspects a
row without editing it.

**An advanced connection adds administration.** Its property views, the pending batch,
the Admin group and the admin tab, the object panels, and the maintenance, backup, restore, import and
export jobs belong to [DB advanced mode](./workbench-db-advanced.md).

**A SQL tab runs what the cursor is on.** Several tabs can be open at once in the centre, each
with its own connection, database picker and text. **Run** takes the selection, else the statement
under the cursor, which carries a highlight ground and is named in the toolbar (`▸ 2/5 UPDATE`);
**Run all** takes every statement, one result tab each (`1 · SELECT`, `2 · UPDATE`). A timer counts
while it runs and **Stop** cancels it. **Explain** shows the plan of the statement as an indented
tree, the costliest node tinted and named, with the engine's raw text beside it; **Explain
analyze** executes the statement and measures it, so it asks first. On PostgreSQL the question
names the statement's class (writes, may write, unknown), and the statement runs in a transaction
that is rolled back. Inside a read-write transaction the session left open, every analyze asks
(`DbFailureKind::NeedsConfirm`, then a confirmed resend), because it runs in that transaction under
a savepoint that is rolled back to. On SQL Server the question says that a `COMMIT` in the batch
keeps the changes. A PostgreSQL or SQL Server plan adds its three worst findings
and **Open in analyzer**. The raw text of every engine is selectable, and its **Copy** takes the
engine's exact output (see [the plan analyzer](./workbench-db-plan.md)). The toolbar is flush chrome
(buttons full height, icon beside each label, no margin). The result grid is dense: the explorer's
row height, the `Dense` text role, 6px cell padding. A read-only toggle sits in the toolbar as an
icon-only button, yellow (`warning`) while on, locked on for a read-only connection; its tab takes
a distinct ground and a READ-ONLY chip. A write statement asks before it runs. Syntax errors, and each statement the read-only check
refuses, are editor diagnostics. Run is cmd/ctrl-Enter, Run all cmd/ctrl-shift-Enter, Stop
cmd/ctrl-`.`. F2 edits the selected table cell.

**A query is a file** (`inbox-unified-explorer` §7.2, §7.3). A query file opens as an item tab
(`kubiq.item`). Its **Query** facet is the SQL tab above: the editor, Run, Run all, Stop, Explain
and the results. A query file lives in one of two places. A project file whose name ends in `.sql`
shows in the DB lens through the leaf filter, and its tab has the Content facet and the Query
facet. The Query facet edits the file's own buffer, so the file saves the way every file saves.
The **query store** is a private folder in the project's data directory. It is the explorer's
**Queries** section in the DB lens and in All. It is a tree: folders first, then files, each
sorted. The host lists every folder, so an empty folder stays. A press on a folder opens or closes
it, and the open folders are window state. The bar has a `+` that makes a new query and a folder
button that makes a new folder at the top level. A right-click on a file offers **Open** and
**Rename…**. A right-click on a folder offers **New query**, **New folder…** and **Rename…**, and a
right-click on the empty area offers the first two at the top level. Rename asks for a new name and
keeps the file or folder in its folder of the store. A typed name without an extension keeps a
file's old one. A folder rename carries every file under it, and their open tabs follow on the
host's answer. **A drag moves a row**: a file or folder dropped on a folder row moves into it, and
one dropped on the empty area moves to the top level. A drop on a file row goes to that file's
folder. A drop where the row already is, or of a folder into itself, does nothing. A drag of a
query row is its own payload, so it never crosses with a project file drag.
A store file has the Query facet only, and its text is written to the store 1.5 s after typing
stops. Its editor is read-only until its text arrives, and it stays read-only with an error when
the read fails, so no typing is lost. A save never creates a file: a file that is gone refuses it.
Every new query is a store file named after its connection (`main.sql`, then `main 2.sql`):
*New SQL*, *Open in SQL editor* and every other gesture that opened a SQL tab make a store file.
**The host chooses the name** from the store it holds, and the tab opens on its answer. A create
that fails opens no tab. The `+` waits for the store's listing. The file names no connection. The toolbar's connection name is the **connection picker**: a press opens
the project's connections, and a choice applies at once and updates the **connection cache**. A
file with no cache entry shows "Choose a connection" and its first Run or Explain asks for one
instead of running. A connection that leaves the list leaves its query tabs open and asks again. A
move of a project file or folder inside Kubiq carries its cache entries. A rename outside Kubiq
loses them, and that costs one choice in the picker. A rename or a delete of a store file applies in
the window only when the host confirms it. Every window of the project gets the store's listings,
its renames and deletes, and the text of each save. A window whose tab of the file holds no unsaved
typing takes the new text. A tab with unsaved typing keeps it, and its next save wins (G564). A
store file's tab menu offers **Hide**, which closes the tab and keeps its SQL tab and results for
the next open, and **Close**, which ends its session. The old SQL tabs' drafts move into the store
once per window, when the view blob, the connection list and the store listing have all arrived:
one file each, named by the host, with the draft's connection and database cached, its tab opened as
the file's item tab. A draft leaves the view blob only when the host confirms its file, so a failed
create keeps it for the next start. The tab's place in the saved layout is not kept. The agent's
shared editor stays a `DbSql` tab of its own.

**An agent can drive a SQL tab.** `DbEditorChanged` opens the tab for the editor's session if the
window has none (`DbEditorsListed`, answering the `DbEditors` asked once the connections load, opens
the ones that already exist) and sets its text; it raises the tab only when `reveal` is set and
never takes focus or changes the rail mode. Such a tab is marked: a left edge, a ◆ and the ink on
the tab label, a "Controlled by <title>" tooltip and an "Agent · <title>" chip in the toolbar, in
the `agent_controlled` tokens. The user may type in it: after 250 ms of quiet the text goes as a
`DbEditorEdit` with the tab's `rev`, and only when it differs from what the host last held, so the
host's broadcast of that edit does not come back as one; a refused (stale) edit's answer replaces
the text. `DbAgentRun` shows the run in progress with the timer, the `DbQueryResult`s that follow
fill the tab's results, and Stop sends `DbCancel`. An agent tab is never saved as a draft.

**Three layers keep a read-only session from writing, all in the host.** First, every statement
passes an AST check before anything is sent (`check_read_only`, fail closed); a refusal names the
rule. Second, the engine is told to refuse a write itself: a read-only transaction on PostgreSQL
and MySQL, `query_only` on SQLite, a rolled-back transaction on SQL Server. On PostgreSQL a probe
(`now() = statement_timestamp()`, which raises no server error) finds a transaction the session
left open first, aborted ones included, and the statement is then refused: a `BEGIN READ ONLY`
inside that transaction would make it read-only, and the closing `ROLLBACK` would end it. On a
read-only connection that transaction holds no write, so it is rolled back and the statement runs.
Third, a timeout (30
seconds for the tree and pages, 5 minutes for the SQL editor), a row cap (1 000 by default, 10 000
at most, and 16 MiB of cells) that sets a *truncated* flag, and a log line per executed statement.
The interface runs the same AST check for its diagnostics and badge, but only the host's answer
decides.

## Contract

The messages, ids and failure kinds are the database family of
[the transport contract](../tech/transport-contract.md); this section holds what is not there.

| Fact | Value |
|---|---|
| Rail slug, help context | `db`, `rail.db` |
| Document engines | `DbKind::MongoDb` (`mongodb`, port 27017) and `DbKind::Cosmos` (`cosmos`, port 443). `DocCaps::of(kind)` says what each speaks: MongoDB `find`, `aggregate` and `explain`, Cosmos DB SQL only. Neither has a server read-only guard |
| Cosmos DB config | `params["auth"]` is `key` (default), `entra`, `azure_cli`, `service_principal` or `connection_string`. `params["connection"]` is the Kubiq connection id, `params["tenant_id"]` and `params["client_id"]` the service principal. The password is the key, the client secret or the connection string |
| Document limits | a page 1 000 documents (`MAX_DOCS`), a sample 1 000, an `edit_documents` call 200 edits |
| Panel kinds | the Databases section of the one `Explorer` (`kubiq.explorer`, Edge / Left), `DbItem` (the object tab, `kubiq.db.item`, Centre), `DbSql` (an agent's shared editor, `kubiq.db.sql`, Free / Bottom), a query file's item tab (`kubiq.item`, Centre), the Queries section of the one `Explorer` |
| Object and SQL tab payloads | `db:<conn>:<database>:<schema>:<name>` (a relation) or `dbobject:<conn>:<object>` (an object of an advanced connection), `dbsql:<session id>`, `queries://<path>` (a query store file's item tab) |
| Settings slot | `ext_ids::PROJECT_DB`, section *Databases*, drawn like the knowledge base's |
| Connection list | `<data dir>/db.toml`, tracked, no secret — follows the project's storage mode (`D173`) |
| Sealed passwords | `<config root>/projects/<ulid>/local/db-secrets.toml`, per machine, never tracked |
| Agent settings | `description` in `db.toml` (omitted when empty); `access` (`none`, `ro`, `rw`) and `default` in `<config root>/projects/<ulid>/local/db-agents.toml`, `[[agent]] id, access, default`, per machine, never tracked — a connection it does not name has no agent access |
| Advanced mode | `advanced = true` in `db.toml`, omitted when off. `SaveDbConnection` carries it as `advanced`. It is in effect only when `DbConnection::is_advanced` (PostgreSQL or SQL Server, never read-only). The store's `normalise` and the connection form use the same test, `kubiq_proto::db::engine_has_advanced` |
| SSH tunnel | `ssh = "<SSH profile id>"` on the same `[[agent]]` row of `db-agents.toml` — a profile is this machine's app setting — absent is a direct connection; the record and `SaveDbConnection` / `TestDbConnection` carry it as `ssh` |
| Workspace binding | `{workspace}` and `{branch}` in `host`, `instance`, `database`, `user` or a SQLite `path`, kept literally in `db.toml`. The host substitutes at dial time (`db::session::bind_workspace`), with the root id the window sent, before the coordinator turns it into the owner's (`Ctx::workspace`). No message carries it |
| Agent invariants | on every save and load: a read-only connection's `rw` reads `ro`; `none` is never the default; saving a default clears every other; several defaults on disk — the first in `db.toml`'s order wins |
| Shared editors | host memory only, keyed `(agent, name)` per project; `rev` bumped per change of text, identical text no change |
| Password key | one per install, 32 bytes, in the OS keychain as `db` / `secrets-key` |
| Sealing | AES-256-GCM through `ring`, a fresh 96-bit nonce per write, associated data `kubiq-db:v1:<project id>:<connection id>` |
| Log | target `kubiq_db::sql` and `kubiq_host::db`, subsystem Database; SQL cut at 2 000 characters; no connection string or password |
| Kept structure | `<config root>/projects/<ulid>/local/db-structure.sqlite`, one row per listing, by connection and `DbNode`, under a hash of what the connection reaches. A cache: private, never in the project folder, and made again when it is lost |
| Query store | `<data dir>/local/queries/`, one file per query, store paths relative to it with `/`; private, never tracked |
| Connection cache | `<data dir>/local/query-connections.toml`, `version = 1`, a `[connections]` table from a query file's address (`queries/<path>` or `files/<path>`) to a connection id, and a `[databases]` table from an address to the database it selects first; missing or broken reads as empty |
| Query address | `kubiq://<project>/queries/<path>` (`View::Query`), opened in the DB lens |
| Old drafts | `db_sql_drafts` in the view blob is read once per window and moved into the store. Each draft leaves the blob when the host confirms its file (`DB_SQL_DRAFT_MAX`, 64 KiB, was its limit) |

A `db.toml` drops every parameter that names a secret (`password`, `pwd`, `sslpassword`, `sslkey`)
and stores a SQLite path inside the project relative to its root. A file written by a newer version
is never overwritten.

## Implementation

**The engine, `crates/kubiq-db`.** A leaf crate that names no Kubiq crate but `kubiq-process` (`D349`). By default the model
(`model.rs`, `plan.rs`) and the pure engine: `conn.rs` and `conn/databricks.rs` (configuration, connection-string
parsing and `DatabricksAuth`), `value.rs` (`DataType`, `Value`, `parse_input`), `sql.rs` with `sql/readonly.rs` (analysis,
`statement_at`, `check_read_only`), and `edit.rs` (`select_table`, `count_table`,
`validate_fragment`, `RowEdit`, `render_batch`). The `drivers` feature adds `driver/` — the
`Connection` trait, `connect` and the engines (`sqlite.rs`, `postgres.rs`, `mysql.rs`,
`mssql.rs`) and the Databricks driver (`databricks.rs`, REST over blocking `ureq`, no JDBC), plus the `EXPLAIN` parsers in `driver/plan.rs` and the structure queries in
`driver/structure.rs`, and the constraints, indexes and triggers of a table in `driver/parts.rs`. `dbml.rs` is the structure model and `to_dbml`, in the default half. The interface links the default half
and `just ui` fails if a driver crate reaches its tree; only the host enables `drivers`.
`crates/kubiq-proto/src/db.rs` re-exports the model and adds the records the contract owns.

**The document engines.** `doc.rs` (default half) is the model: `Doc`, `CollRef`, `DocQuery`, `Page`,
`DocPage`, `DocEdit`, `DocCaps`, `check_read_only` and `sample_fields`. `conn/mongo.rs` and
`conn/cosmos.rs` are the configurations and the connection-string parsers. `driver/doc.rs` is the
`DocConnection` trait, and `driver::connect_doc` dispatches by kind. `driver/mongo.rs` uses the
`mongodb` sync API and `bson`. `driver/cosmos.rs` is REST over blocking `ureq`: the key signature,
bearer tokens, the retry on `429` and the partition key ranges. A cross-partition query that the
gateway refuses runs once for each range with no merge (`D284`). A Cosmos Entra token comes through
the same `TokenLookup` as Databricks, for the resource `https://cosmos.azure.com`.

**The host, `crates/kubiq-host/src/db/`.** `mod.rs` is `Db`, a concrete service the coordinator owns
behind the `db` feature (part of `full`), and installs `aws-lc-rs` as the process's default TLS
provider (`D200`). `store.rs` reads and writes `db.toml`; `secrets.rs` seals and opens passwords, with the
key taken from the connector family's secret store (`connectors/store.rs`). `kept.rs` is the kept structure
and the background read that fills it. `session.rs` is one
worker thread per table or SQL tab, plus one *meta* session per `(window, connection)` for the tree,
each holding one driver connection and a job queue, connecting on its first job; the list itself
runs on one ordered admin thread, and Test and file creation on one-off threads. `jobs.rs` turns
each message into a job and applies the read-only layers. A cancel publishes the running query's
handle and `DbCancel` fires it on a one-off thread. `Db::client_gone`, closing a session, a
disconnect and a saved edit or removal of a connection drop its sessions. `tunnel.rs` opens a
connection's SSH forward before the driver dials (`route` rewrites the config to the local end) and
kills it on drop; the profile is looked up in the host settings at dial time. A Databricks connection with
the `entra` auth gets its bearer token through `TokenLookup`, a closure the coordinator installs
with `Db::set_tokens`. It calls `token_for` of the connector family (see
[`connectors.md`](./connectors.md)) with the Databricks resource
`2ff814a6-3304-4ab8-85cb-cd0e6f879c1d`. The driver asks for a token before each request and once
more after a `401`, through `connect_with_token`. `connect` refuses `entra`. `docs.rs` runs every job of a document session: the tree, a page, a sample, edits and a plan. It
holds both layers of the read-only gate and the page caps. A session holds a relational or a document
connection, and refuses the other kind's jobs `Unsupported`. `kubiq-drone` is built
without the `db` feature and answers the whole family `Unavailable`.

**The agents' half of the host.** `store.rs`'s `split` and `join` are the one place that says
which agent setting lives in which file. `agent.rs` is `AgentDb`, a cloneable handle on the same
service (`Db::agent_handle(everyone)`) whose methods block, for the SQL MCP threads: `connections`,
`run`, `tree`, `dbml`, and the editor calls `open_editor`, `read_editor`, `edit_editor` and `run_editor`.
Its sessions are keyed by agent and connection, answer to `Mailbox::nowhere()` so no connection
state or password prompt reaches a window, and are dropped after 10 minutes idle, swept on the
next agent call. A run checks the connection's access (none is not found; a write needs `rw` on a
connection that is not read-only), selects its database every time, applies the parser gate and
`ExecOptions.read_only` when read-only, caps rows at `row_limit` (10 000 at most) and waits its
timeout plus 10 seconds before cancelling. A run shown in a panel is announced as `DbAgentRun` and
its results follow as `DbQueryResult`, both to every window; it is registered with no owning
window, so `DbCancel` from any window stops it. `editors.rs` holds the shared editors: an agent's
change broadcasts `DbEditorChanged` (revealed when new); the editor has *changed since an agent's
last write* when its `rev` is past the one that write left, or, for an agent that never wrote,
when it is past 0. `force` writes; `overwrite_return_previous` writes and returns the replaced
text when it had changed; `keep_if_user_changed` writes nothing when it had. `Db::handle` answers
`DbEditors` and `DbEditorEdit` inline: an edit whose `base_rev` is not the editor's is stale, and
the asker alone is told the editor as it stands; an accepted one is broadcast.

**The interface.** `state/db/` holds the state on the open project: `mod.rs` (`DbState`, the list,
keystore, connection states, the open tabs and the password prompt), `tree.rs` (nodes, `visible`,
the filter and `db_menu_entries`, all pure; `Node` implements the generic tree's `TreeNode`, so
`visible` and the cursor moves are `state/tree.rs`'s, `DbTreeState::view` is its `TreeState` (the
filter, the cursor by node id, the scroll and the focus), and `Node::uri` and `Node::describe` give a
node's `data/<conn>/…` address and its shared `state/node.rs` form), `table.rs`, `sql.rs` (including `pick`, the pure Run
rule), `pending.rs` (the edit buffer), `changes.rs` (the pending batch of the property views and the Roles page), `roles.rs` (the Roles page: `DbRolesTab`, the role edits and `role_ddl`), `docs.rs` (`DbDocsTab`, the document tab), `form.rs` and `open_file.rs` (a project file opened as
SQLite: `is_sqlite_name`, the header, and `DbState::sqlite_step`, which answers wait, reveal,
create or missing as the header and the list arrive; `app/db/explorer.rs` drives it from the
`ProjectFileContents` and `DbConnectionsListed` arms, and a header read is not queued for an
editor tab). `app/db/` holds the handlers: `mod.rs` is
the only place a `Db*` message is built and `receive_db` the only place its replies arrive, called
from `app/wire.rs`; `close_active_db_tab()` answers `⌘W` (`close_active_editor()` asks it first) and
raises `FileDialog::DiscardChanges` for a tab with pending edits, as `closed_db_panel` does for a × or a dock close, and `discard_db_tab` is the answer Discard; `explorer.rs`, `table.rs`, `sql.rs`, `docs.rs` and `settings.rs` own their gestures, `table_props.rs` the property views' batch, and `roles.rs` the Roles page (`receive_db` routes a `DbAdminApplied` to the panel that sent it, by request).
`ui/db/` draws: `explorer.rs`, `item.rs` (the object tab and its subtab row), `table.rs` with `grid.rs`, `cell_input.rs`, `json.rs` and
`table_props.rs` (the Structure view strip and the property views of an advanced connection) and
`table_edit.rs` (the Pending strip, the property dialogs and the apply confirm), `roles.rs` (the Roles page), `docs.rs` (the document tab), `sql.rs`
with `results.rs` and `plan.rs` (and `render_query`, the Query facet, with its connection picker), `queries.rs` (the explorer's
Queries section), `conn_form.rs`, `settings.rs`, and `keys.rs` for the actions and
bindings in the `DbTable` and `DbSql` key contexts. Widgets that need a `Window` are queued and built
in `render`. A query file's SQL tab is a `DbSqlTab` whose `file` is its address. `app/db/queries.rs`
makes one for each query item tab (`ensure_query_tabs`), writes a store file (`save_query_file`),
opens a new file's tab on the host's answer (`created_query_file`), answers the row menu
(`pick_query_action`), the rename question (`confirm_query_rename`) and the new-folder question
(`confirm_query_folder`), moves a dropped row (`drop_query_on`), follows a confirmed rename of a file
or folder, or a delete (`edited_query_file`), takes another window's save (`query_file_text`),
answers the picker (`pick_query_connection`), carries a project move (`moved_project_query_path`)
and migrates the old drafts (`migrate_db_sql_drafts`). `state/db/queries.rs` holds the window's copy
of the store and the cache (`QueryStore`), draws its tree (`QueryStore::rows`) and says where a drop
moves a row (`move_target`). On the host, `db/queries.rs` is the store and the cache,
run on the `Db` service's ordered admin thread. A table or SQL tab mints a `DbSessionId` when it opens and every request carries it, so
a reply for a closed tab is discarded by id; a run mints a `DbQueryId`, which is also what
Stop cancels by. The mode is registered in `ui/rail.rs`'s `modes()` straight after Git, with
`RailMode::DB` (`state/workbench.rs`), `View::Db` (`state/nav.rs`) and the `PanelKind` arms in
`state/dock.rs` (`DbItem`, `DbSql`, `DbAdmin`, keyed `dbadmin:<conn>`, one per connection, and `DbJobs`, one per window, not restored). The object tab is `item.rs` in `state/db/`, `app/db/` and `ui/db/`. The admin tab is `admin.rs` there. Its pages are `activity.rs`, `roles.rs`, `tablespaces.rs` and `pg_settings.rs` there. Its colours are the `db_*` theme tokens, listed in
[UI and design](../tech/ui-and-design.md).

## The SQL MCP servers

Two servers, `kubiq-sql-read` and `kubiq-sql-write` (`mcp/sql/`, `D202`), let an agent use the
connections a user opened to agents. Neither is in a default set: an agent definition names them.
The read server sees every `ro` and `rw` connection and always runs read-only (the parser gate and
the engine's guard); the write server sees `rw` connections only and adds `execute`,
`apply_changes`, `edit_rows` and `edit_documents`. The read server refuses these four by name (`write_only`).

| Tool | What it does |
|---|---|
| `list_connections` | name, engine, database, access, default, `advanced`, description |
| `list_objects`, `describe_table` | databases, schemas, tables, views, sequences and functions (with their identity `args`), and a table's columns |
| `table_properties` (advanced) | one table's properties as TOON, in the engine's own shape: general, columns, constraints, indexes, privileges, statistics, DDL |
| `object_properties`, `object_ddl` (advanced) | one database, schema, view, sequence or function (`kind`, `name`, `schema?`, `database?`, `args?`) as TOON, or its DDL only. An overloaded function without `args` is refused, and the refusal lists the overloads |
| `list_roles` (advanced) | every role of the server (`Principals`); on SQL Server `database?` picks the database whose users and roles it reads |
| `list_tablespaces`, `list_settings` (advanced) | every `PgTablespace`; every `PgSetting`, `filter?` on the name |
| `list_activity` (advanced) | the `PgActivity` of the server: sessions, locks, prepared transactions, counters; `database?`. SQL Server fills the same shape from its DMVs |
| `cancel_backend`, `terminate_backend` (write only, advanced, confirmed) | `pg_cancel_backend` or `pg_terminate_backend` of one `pid`. On SQL Server `terminate_backend` runs `KILL <pid>`, and `cancel_backend` is refused |
| `run_maintenance` (write only, advanced, confirmed) | `VACUUM`, `ANALYZE`, `REINDEX` or `CLUSTER` on a database, schema, table or index; `options?`, `timeout_ms?` (default 15 min). The report has the statement, the time and the server's notices (the first 100 and the last 100 lines). No `database` is the connection's configured one |
| `backup_database`, `restore_database` (write only, advanced, confirmed) | `pg_dump` to, or `pg_restore` / `psql` from, a `file` inside the project; `options?` (`DumpOptions`, `RestoreOptions`), `timeout_ms?` (default 1 h). The confirm shows the command line. The report has the command, the time and the tool's output (the first 100 and the last 100 lines) |
| `export_table` (advanced) | `COPY … TO STDOUT` of one table, view, materialized view or foreign table to a `path` inside the project; `columns?`, `options?` (`CopyOptions`), `timeout_ms?` (default 15 min). Both servers, not confirmed: it reads the table and writes only that file, and only a new one. A file that is there, or a path under `.git`, is refused |
| `import_table` (write only, advanced, confirmed) | `COPY … FROM STDIN` of a file inside the project into one table; the same arguments. The confirm names the table, the file and the database, and says whether `on_error_ignore` skips rows. A file that changed after the confirm does not run. The report has the rows, the statement and the server's notices |
| `preview_changes` | a JSON list of `PgChange` or, with `engine` `sqlserver`, of `MsChange`, rendered with `Render::Preview` (secrets masked); runs nothing, needs no connection |
| `export_dbml` | the structure as DBML text (see below); `schema?`, `tables?[]`, `timeout_ms?` |
| `query` | one read-only statement |
| `explain` (PostgreSQL) | the plan id and digest of one statement: totals, the five slowest nodes and the findings with their ids; `analyze?`, `buffers?`. Without `analyze` it runs under `BEGIN READ ONLY` with no confirm (planning can still run a function, see [the analyzer](./workbench-db-plan.md)). With `analyze` it is confirmed on both servers: it answers a request id, and the plan or the refusal is the next prompt. A statement that may write needs `rw` access too |
| `analyze_plan` | the same of a plan the agent gives, in any format, `query?`; needs no connection |
| `read_plan`, `compare_plans`, `save_plan` | a kept plan's node, subtree or raw text; the delta of two plans; a new `*.pgplan.md` file. A plan is an id, a `kubiq://…/db/plan/<id>#node=<n>` link or a `*.pgplan.md` path (the analyzer) |
| `show_plan`, `annotate_plan`, `propose` | show the plan's tab on a node, put a note on a node, add a proposal card. None runs anything, and none takes focus |
| `try_index` (HypoPG) | a kept plan's statement planned again, read-only, as if `index` (one `CREATE INDEX`) existed: the delta, `index_used` and the what-if plan's id. Nothing is built |
| `execute` (write only, confirmed) | up to 20 statements, each autocommitted, stopping at the first failure |
| `apply_changes` (write only, advanced, confirmed) | up to 50 `PgChange`s or `MsChange`s, `timeout_ms?` for the whole batch (each statement runs with the time that is left), run as the window's batch is: one transaction unless a `CONCURRENTLY` index change, `CREATE`/`DROP TABLESPACE`, `CREATE`/`DROP DATABASE` or `ALTER DATABASE … SET TABLESPACE` forbids it, and such a change runs alone |
| `edit_rows` (write only, confirmed) | up to 200 row edits of one table (`insert`, `update`, `delete`), as `RowEdit`s in one transaction; a key must name every primary key column |
| `collections` | a document connection: with no `database` its databases, else the collections or containers of one with kind, estimated count and partition key |
| `find`, `aggregate` | MongoDB: `filter`, `projection`, `sort` in extended JSON, or a `pipeline`, on one `collection`; `skip`, `max_docs` (1 000 at most), `timeout_ms?`. A pipeline with `$out` or `$merge` is refused. A cut answer sets `more` |
| `sample_schema` | the field paths of a sample of one collection, one level deep, with types and the count of documents that hold each; `sample` (default 100) |
| `query` on Cosmos DB | the SQL text runs as a document query (`collection`, `continuation?`), with no parameters (`G599`). On MongoDB `query` answers that `find` or `aggregate` is the tool |
| `edit_documents` (write only, confirmed) | up to 200 edits (`insert`, `replace`, `delete` by `id`, with a `partition` on Cosmos DB) of one collection, in order. The first failure stops the batch |
| `get_blob` | the rest of a cut or binary cell, by id |
| `open_editor`, `read_editor`, `edit_editor`, `run_editor` | the named query editors shared with the user; a writing `run_editor` is confirmed |

An *advanced* tool needs a connection whose advanced mode is on (`AgentConn::advanced`,
from `StoredConnection::advanced`). Only `table_properties`, `list_roles`, `preview_changes` and
`apply_changes` serve SQL Server. Every other advanced tool refuses it by name. A change travels as its serde JSON: an object with one key,
the change kind, whose value holds the fields (`{"AddColumn": {"table": {"schema": "public",
"name": "t"}, "column": {...}}}`). The tool description lists every kind and its fields.
`edit_documents` is confirmed as `edit_rows` is: the dialog names the collection and the count of edits (`Write::Docs`), and the thread that runs the applied writes calls `docs::run_confirmed`.
`edit_rows` reads each value as JSON against the column's type with `kubiq_db::value::parse_input`
and runs the batch through `AgentDb::apply_edits` (`Job::AgentEdits`, the window's `apply_edits`).

**Every write is confirmed by the user** (`D262`, `mcp/sql/confirm.rs`). A write tool runs nothing.
It checks its arguments, renders the SQL, files a `PendingWrite` in `confirm::Writes` and arms a
confirm dialog against the calling conversation in `armed::Armed` (`D210`). The tool returns at
once and tells the agent to end its turn. A terminal pane has no conversation to ask in, so its
write is refused. The dialog rises when the turn ends: the question names the connection and the
database, and the *Apply* option's preview holds every statement. *Reject* runs nothing. An
*Apply* pick with "Other" text, a chat and a closed dialog run nothing either. The coordinator
records the decision (`Writes::decide`, `Writes::dismiss`) before the armed table settles the row.
An answer whose ask id another conversation holds is dropped (`Coordinator::ask_belongs`). A
conversation has at most 10 writes waiting (`confirm::MAX_PENDING`), and the next is refused.
When the batch is complete (`G362`), `Coordinator::settle_batch` runs the applied writes on a
thread of its own (`kubiq-sql-confirm`), in the order the dialogs were raised. Its one report (the
answers, then each write's TOON result, statements run, rows changed, or failing change) goes back
to the run loop, which delivers it as an answer (`answer_as_turn`, held during a turn, `D234`). A
wait past `timeout_ms` plus the grace reports the outcome as unknown. A typed prompt and a gone
conversation forget the conversation's writes. `run_editor` confirms only text that fails the
read-only gate, as it stood when called, and runs it on that editor's own session, as `execute`
with a `panel` does. Text that only reads runs at once, under the guard.

`query` and `execute` require `max_rows` (1 to 10 000) and `max_field_size` (0 to 100 000), take
`timeout_ms` (100 to 300 000, default 30 000) and an optional `panel` of at most 64 characters,
which also shows the statements and their results to the user in the editor of that name. An
omitted `connection` is the default, else the only eligible one; on the write server an `ro`
default is an error. A connection that needs a password answers `NeedsPassword` with a hint to ask
the user to open it once.

The answer is TOON (`toon-format`, text sent as it is rather than JSON-quoted): `connection`,
`engine`, `read_only`, `duration_ms`, `row_count`, `more_rows`, `truncated_fields`,
`binary_blobs`, then `columns[N]{name,type,nullable}` and `rows[N]{...}` keyed by the column
names, with duplicates renamed (`id`, `id_2`). Several statements are `statements[N]`; a statement
that changed rows says `affected`. Null, integers, finite floats and booleans are native; every
other cell, a decimal included, is a string. A text cell over `max_field_size` characters is cut
and ends in `[blob:<id>:<total chars>]`; a binary cell is always `[blob:<id>:<bytes>]`. The whole
answer is capped at 200 000 characters: trailing rows are dropped and the statement says
`cut_by_output_cap`. A failure is an in-band error holding what ran before it.

`get_blob(id, offset, length)` counts characters for text and bytes for binary, which come back
base64. The cache is keyed `(agent, id)`, so no agent reads another's, and holds at most 1 024
blobs, 64 MiB in all and 16 MiB each; a blob expires 10 minutes after it was last read.

Each SQL `tools/call` runs on a thread of its own (`kubiq-sql-call`), at most 8 at once; a ninth is
refused as busy. A confirmed write runs later, on `kubiq-sql-confirm`, outside that cap. The host waits `timeout_ms` plus 10 seconds, then cancels. The editors'
`agent_title` is the calling agent's name in the MCP registry.

## The storage MCP servers

Two servers, `kubiq-store-read` and `kubiq-store-write` (`mcp/store/`), let an agent use the
Storage mode's object stores (S3, Azure Blob, SFTP). Neither is in a default set: an agent
definition names them. Each connection has an agent access, `none` (the default), `ro` or `rw`,
picked in the storage connection form's Access group. It is this machine's choice, kept in
`data-local.toml` (`StoreConnection::agent`), never in the shared `data.toml`. The form saves `rw`
as `ro` on a read-only connection. The read server sees every `ro` and `rw` connection. The write
server sees `rw` connections only and adds the change tools, which the read server refuses by name
(`write_only`).

| Tool | What it does |
|---|---|
| `connections` | name, driver, access, read-only |
| `roots` | the buckets, containers, or `/` |
| `list` | one page under `root` and `prefix`: name, key, kind, size, modified, and the next `cursor` |
| `stat` | size, modified, ETag, content type, the driver's own pairs |
| `read_text` | a text object whole. An object over `max_bytes` (at most 200 000, the SQL servers' output cap) is refused, and so is a binary one: a NUL byte or bytes that are not UTF-8 |
| `download` | the object into the project at `path` |
| `upload` (write only, confirmed) | a project file to `root`/`key` |
| `delete` (write only, confirmed) | up to 100 keys of one root, in order. The first failure stops the rest |
| `copy` (write only, confirmed) | `root`/`key` to `to_root`/`to_key` on the same connection |
| `mkdir` (write only) | a folder, at once |
| `presign` (write only) | a GET URL, `ttl_secs` default 3 600, at most 7 days, at once |

**Every call goes through the `data` service.** `data::agent::AgentData` sends the window's own
`Store*` message to `Data::handle` with a mailbox that delivers into a channel, and the call thread
waits on it. So an agent's call uses the connection's session, its read-only gate, and the guarded
project paths of a transfer: `download` and `upload` refuse a path that leaves the project, in the
tool and again in the session. `AgentData` refuses a connection whose access is `none`, and a
change without `rw`. A change on a read-only connection is refused by the tool, before any dialog,
and by the session's gate.

**`upload`, `delete` and `copy` wait for the user's Apply**, on the SQL servers' path (`D262`).
The tool files a `StoreWrite` in `store::confirm::StoreWrites` and arms a "Store write" dialog. The
coordinator decides, dismisses, forgets and takes these rows beside the database writes, and
`settle_batch` runs the applied ones on the same `kubiq-sql-confirm` thread, after any database
write of the batch. A conversation has at most 10 changes waiting. A terminal pane cannot file
one. `mkdir` and `presign` change nothing that was there, so they run at once.

Answers are TOON. `read_text` answers the text itself. Each call runs on a thread of its own as a
`ServiceReach`, at most 8 at once. A listing, a stat or a read is waited for 2 minutes, a transfer
30 minutes, after which the transfer is cancelled.

## DBML export

A connection's structure, reverse-engineered from the catalog and written as DBML. A window asks
with `DbExportDbml` on its tree session; an agent with `export_dbml` on either SQL server, whose
answer is the DBML text itself, not TOON. Both read the catalog only, so neither needs the
read-only guard, and neither moves the session's current database. The scope is a whole database,
one schema, or a list of tables (`name` or `schema.name`). An agent's omitted `database` is the
connection's configured one.

**In the explorer.** The right-click on a connection (while connected), database, schema or table
offers `DBML: Copy to clipboard` and `DBML: Open in new file` (the menu is flat, so a prefix stands
for a submenu). The scope follows the node (`Node::dbml_scope`): connection and database
ask for the whole database (`database` set on a database node), a schema for `schema`, a table for
`schema` plus `tables: [name]`. The window mints a `DbExportId`, sends `DbExportDbml`, and keeps
`(sink, "<label>.dbml")` in `DbState::dbml_pending` until `DbDbmlReady` arrives. Copy writes the
clipboard and raises a quiet notification; open pushes an untitled editor buffer named
`<label>.dbml` (`-2`, `-3` when taken), which a save-as turns into a file; a failure raises an error
notification with the host's text. An unknown or already-answered request id is dropped.

`Connection::structure` fills `kubiq_db::dbml::Structure` with five catalog queries per engine
(`driver/structure.rs`); `to_dbml` writes it, a pure function.

| Engine | Comments | Enums | Index method | Left out |
|---|---|---|---|---|
| PostgreSQL | `obj_description`, `col_description` | `pg_enum` types | `pg_am` | partitions (the parent is written), partial-index predicates, `INCLUDE` columns |
| MySQL / MariaDB | `TABLE_COMMENT`, `COLUMN_COMMENT` | each `enum(...)` column gets `Enum <table>_<column>_enum` | `INDEX_TYPE` | functional key parts (the whole index), foreign keys to another database |
| SQLite | none | none | none | expression indexes |
| SQL Server | `MS_Description` extended properties | none | none | included columns, filter predicates |

Views, sequences, triggers and check constraints are never written. The DBML's rules:

- The default schema (`public`, `dbo`) is not written; any other prefixes the name
  (`audit.events`). MySQL and SQLite have no schema level and write no prefix.
- A single-column primary key is the column's `pk`; a composite one is `(a, b) [pk]` under
  `Indexes`. A single-column unique index is the column's `unique`, without its name.
- Column settings, in order: `pk`, `increment`, `not null`, `unique`, `default`, `note`. A default
  is a number, a `'string'`, `true`/`false`, `null` or a `` `expression` ``. A serial's `nextval`
  default is dropped for `increment`.
- An index method of `hash` is `type: hash`; `btree` is left out; any other becomes
  `note: 'using <method>'`.
- `Ref <name>: a.b > c.d [delete: …, update: …]`, composite as `t.(a, b)`. A `no action` action is
  left out, and a Ref is written only when both tables are in the export.
- Identifiers that are not plain words, or that are DBML keywords, are double-quoted; notes are
  single-quoted, triple-quoted when they span lines, with quotes and backslashes escaped.

## Failure

| Situation | What happens |
|---|---|
| The mode is not switched on for a project | The rail does not draw it — until a SQLite file is opened from the IDE explorer, which switches it on |
| A file opened as SQLite lacks the header | A `Not opened` dialog: `Not a SQLite database: <file> has no SQLite header` |
| A file opened as SQLite cannot be read | A `Not opened` dialog: `Reading <file> failed: <cause>` |
| The list after the new connection's save does not hold the file | A `Not opened` dialog: `Connection not created: <file> is not in the list` |
| The host is a drone, or built without the `db` feature | Every request is answered `Unavailable`; the keystore reads `Unavailable` and nothing is saved |
| The keychain is unusable | Nothing is written to `db-secrets.toml`; a typed password is held in the host's memory for the run and lists as `session` |
| The key is missing or a sealed password does not open | The connection lists `Missing`; its next use answers `NeedsPassword` and the explorer prompts |
| A write reaches a read-only session | The AST check refuses it with `ReadOnly` naming the rule; failing that, the engine refuses it |
| A statement runs past its timeout | The reply is `Timeout` |
| Stop is pressed | The running statement ends `Cancelled` |
| A batch of edits fails at one statement | The whole batch rolls back. The failing edit's or change's index is reported: a table tab and the Roles page show that change's preview, a password masked |
| A result is past the row or size cap | The rows are cut and the result is marked truncated |
| A connection is removed or edited | Its sessions close and its open tabs are closed |
| A window closes | Its sessions are dropped |
| `db-agents.toml` is unreadable | Every connection reads as closed to agents, and it is logged |
| The SSH profile is gone, or `ssh` exits or is not up in 20 s | The connect or Test fails with `Config` or `Connect`, carrying `ssh`'s own error output |
| A SQL Server named instance with no port is tunnelled | Refused with `Config`: a tunnel needs the port |
| SSL `Verify` with an SSH tunnel | Refused with `Config` (the driver would check the certificate against `127.0.0.1`); the form warns when both are picked — use `Require` |
| A disconnect, closed tab or gone window while a tunnel is coming up | The dial ends silently: no `Connected` follows, and the tunnel is killed |
| The application quits, or its main thread panics | Every live tunnel's `ssh` is killed (`kill_all_tunnels`); a `SIGKILL` still leaves them running |
| A user's editor edit started from an older `rev` | Refused; that window is sent the editor as it stands |

## Related docs

- [The workbench](./workbench.md) — the rail, opt-in modes, the dock and the settings dialog
- [DB advanced mode](./workbench-db-advanced.md) — the PostgreSQL property views, Admin panels and jobs
- [The plan analyzer](./workbench-db-plan.md) — the PostgreSQL and SQL Server plan tab and `*.pgplan.md`
- [Transport contract](../tech/transport-contract.md) — the database family
- [Decision register](../tech/decisions.md) — `D199`, `D200`, `D201` and `D263`
- [UI and design](../tech/ui-and-design.md) — the `db_*` tokens and the kit the explorer is built from
- [Project structure](../tech/project-structure.md) — where `db.toml` and the sealed passwords sit

## Next steps

1. Per-person connections that stay out of a project-managed project's shared `db.toml`.
2. Server-side cursors for results past the row cap, in place of a cut and a truncated flag.
3. Closing idle sessions.
