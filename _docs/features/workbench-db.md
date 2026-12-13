---
id: feat-workbench-db
title: DB mode — connections, tables and SQL
kind: feature
status: draft
summary: The rail's opt-in DB mode — the project's saved database connections (PostgreSQL, MySQL/MariaDB, SQLite, SQL Server) and the Databases section that edits them, the explorer tree, table tabs that page, filter and edit rows, SQL tabs with a timer, Stop, Explain and a read-only guard enforced in three layers by the host, the DBML export, where `db.toml` and the sealed passwords live, and the `kubiq-db` engine and host sessions behind it.
read_when: you are changing the DB mode — the explorer, a table or SQL tab, the connection form, the Databases settings section, the host's database sessions, how a password is kept, or the `kubiq-db` engine
updated: 2026-12-13
verified: 2026-11-10
code_anchors: [crates/kubiq/src/ext/db_admin.rs, crates/kubiq-host/src/db/reach.rs, crates/kubiq/src/state/db/open_file.rs, crates/kubiq/tests/db_open_file.rs, crates/kubiq-db/src/lib.rs, crates/kubiq-db/src/sql/readonly.rs, crates/kubiq-db/src/edit.rs, crates/kubiq-db/src/driver/mod.rs, crates/kubiq-db/src/dbml.rs, crates/kubiq-db/src/pg/mod.rs, crates/kubiq-db/src/pg/ddl.rs, crates/kubiq-db/src/pg/acl.rs, crates/kubiq-db/src/pg/change.rs, crates/kubiq-db/src/pg/scram.rs, crates/kubiq-host/src/mcp/sql/confirm.rs, crates/kubiq-db/src/driver/postgres/props.rs, crates/kubiq-db/src/driver/structure.rs, crates/kubiq-proto/src/db.rs, crates/kubiq-host/src/db/mod.rs, crates/kubiq-host/src/db/session.rs, crates/kubiq-host/src/db/jobs.rs, crates/kubiq-host/src/db/store.rs, crates/kubiq-host/src/db/secrets.rs, crates/kubiq-host/src/db/agent.rs, crates/kubiq-host/src/db/editors.rs, crates/kubiq-host/src/db/tunnel.rs, crates/kubiq/src/state/db/mod.rs, crates/kubiq/src/state/db/tree.rs, crates/kubiq/src/state/db/table.rs, crates/kubiq/src/state/db/sql.rs, crates/kubiq/src/state/db/pending.rs, crates/kubiq/src/state/db/changes.rs, crates/kubiq/src/state/db/roles.rs, crates/kubiq/src/app/db/roles.rs, crates/kubiq/src/ui/db/roles.rs, crates/kubiq/src/app/db/table_props.rs, crates/kubiq/src/ui/db/table_edit.rs, crates/kubiq/src/app/db/mod.rs, crates/kubiq/src/app/db/table.rs, crates/kubiq/src/app/db/sql.rs, crates/kubiq/src/ui/db/mod.rs, crates/kubiq/src/ui/db/explorer.rs, crates/kubiq/src/ui/db/table.rs, crates/kubiq/src/ui/db/table_props.rs, crates/kubiq/src/ui/db/sql.rs, crates/kubiq/src/ui/db/conn_form.rs, crates/kubiq/src/ui/db/settings.rs, crates/kubiq-db/src/pg/plan/mod.rs, crates/kubiq/src/ui/db/analyzer.rs, crates/kubiq-db/src/pg/maintenance.rs, crates/kubiq-db/src/pg/version.rs, crates/kubiq-db/src/driver/postgres/notice.rs, crates/kubiq-host/src/db/maintenance.rs, crates/kubiq/src/state/db/maintenance.rs, crates/kubiq/src/state/db/jobs.rs, crates/kubiq/src/app/db/maintenance.rs, crates/kubiq/src/ui/db/maintenance.rs, crates/kubiq/src/ui/db/jobs.rs, crates/kubiq-db/src/pg/dump.rs, crates/kubiq-host/src/db/utility.rs, crates/kubiq-host/src/mcp/sql/utility.rs, crates/kubiq/src/state/db/utility.rs, crates/kubiq/src/app/db/utility.rs, crates/kubiq/src/ui/db/utility.rs, crates/kubiq-db/src/pg/copy.rs, crates/kubiq-db/src/driver/postgres/copy.rs, crates/kubiq-host/src/db/copy.rs, crates/kubiq-host/src/mcp/sql/copy.rs, crates/kubiq/src/state/db/copy.rs, crates/kubiq/src/app/db/copy.rs, crates/kubiq/src/ui/db/copy.rs, crates/kubiq-db/src/pg/objects.rs, crates/kubiq-db/src/driver/postgres/objects.rs, crates/kubiq/src/state/db/object.rs, crates/kubiq/src/app/db/object.rs, crates/kubiq/src/ui/db/object.rs]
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
host, port, database, user and password; SQLite takes a file. A connection may be flagged read-only,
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
hold read-only rights; Save always sends these), on PostgreSQL an **Advanced mode** checkbox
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

**A password is typed and never read back.** The form's password field is empty on open even when
one is saved; beside it a word says `saved` or `not saved`. Saving with nothing typed keeps the
saved password, typing replaces it, and *Forget password* clears it. *Remember* decides whether a
typed password is kept on disk at all. A connection whose password is missing — a reset keychain,
a copied config root — is never an error: the explorer prompts for it, and answering with
*Remember* seals it again.

**The explorer is a lazy tree.** `connection → database → [schema] → object group → object →
column`, one request per first expansion, and a filter bar over it that narrows what is *loaded* by
name, case-insensitive, keeping each match's ancestors, and never fetches. A connection row says
where it stands — `connecting`, `failed` with a retry, a lock and `read-only` — and a table row
carries its approximate row count, right-aligned (`~12.3k`); a synonym's own name is never truncated — its `-> target` label shrinks instead, with the full `db.schema.object` in its tooltip. Double-click on a table or view opens
its tab. The right-click menu is per row: a connection offers Connect or Disconnect (with New SQL
editor and Refresh when connected), Edit connection… and Remove; a database or schema, New SQL
editor and Refresh counts; a table or view, Open data, Open in SQL editor (its `SELECT`
prefilled), Copy name and Refresh; a column, Copy name. Down and Tab step from the filter onto the
tree, Escape clears the query, Enter opens what the query landed on.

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

**A close never drops pending changes silently.** `⌘W`, ×, *Close others*, *Close all* and a dock
removal bring back a table tab with pending edits or a Roles panel with a batch, and ask on the
"Unsaved changes" confirm. Discard closes it. A SQL tab closes at once (its text is a draft).

**Read-only is visible, and enforced elsewhere.** A table tab is read-only when its connection is,
when it shows a view or synonym, or when its lock is on; the lock toggles on a read-write
connection's table. A read-only tab hides `+ Row`, Delete and Apply, and its side form inspects a
row without editing it.

**An advanced PostgreSQL connection adds property views to its table tabs.** A connection is
advanced when its Advanced mode is on, it is PostgreSQL and it is not read-only. Its explorer row
carries an `ADVANCED` badge in the accent colour. Its table tab gets a view strip: **Data** (the
grid above), General, Columns, Constraints, Indexes, Privileges, Statistics and SQL (the
reverse-engineered DDL, with Copy and **Open in SQL editor**). The first other view reads
`DbTableProps` once, and Refresh reads it again. General shows the owner, tablespace, comment, kind,
persistence and partition facts.

**The property views edit, as a pending batch.** On a tab that can edit, General's Name, Comment,
Owner and Tablespace edit in place. Columns, Constraints and Indexes have Add, and each row has Drop
(with Cascade for a column or a constraint) and, for a column, Edit. A column name that an existing
or a pending column holds is refused. Privileges is one row per grantee, the union of the grants of
all its grantors, with a box per privilege and one for the grant option. With several grantors, a
note says that a revoke removes only the grants of the role that runs it. The grant option is per
privilege. A new grant carries it only when the user sets it, and it is not taken off here. The
Grant dialog reads `public` as `PUBLIC`. No edit runs. Each is a `PgChange` in the tab's
`ChangeBatch` (`state/db/changes.rs`), keyed by a `Slot`. A later edit of the slot replaces it, and
an edit back to the original removes it. A pending value is bold on the grid's edit tint.

**The Pending strip shows the batch**: each change as its `Render::Preview` SQL in run order, each
with a remove. A change that does not render shows its reason in the danger colour, and Apply is
off. The actions are Discard, **Copy SQL**, **Open in SQL editor** and Apply. The copied SQL holds a
change with a password only as a `--` comment: a password is set only through Apply. **The run order
is by phase** (`changes::phase`): drops, column renames, column adds and alters, constraint and
index adds, privileges and comments, the table rename, then owner and tablespace. A change that runs
after a rename is sent with the new name. A constraint or an index names columns by their new names.
A drop, a revoke, a column type change or a role that loses SUPERUSER or LOGIN asks first, on a
danger confirm. Apply sends one `DbAdminApply`. Success clears the batch and reads the properties
again. A renamed table's tab opens again under the new name, unless it holds row edits. A failure
keeps the batch, and the strip says "Change n failed" with that change's preview. A dialog Save
during Apply keeps the dialog open. A tab or Roles panel whose connection leaves the advanced mode
keeps its batch on screen, with Apply off.

**An advanced connection has an Admin group in the explorer** with one row, **Roles**, which opens
the **Roles panel** (`Roles · <connection>`, one per connection). It reads `DbRoles` on open and on
Refresh. The list has a filter, **Add role** (`+`) and **Show built-in roles**. A row says `login ·
N sessions` or `group · N members`, with `superuser` and `expired` badges. The detail's sections are
General (name, the seven attributes, a masked **New password**, valid until, connection limit,
comment), Membership, Parameters (`ALTER ROLE … [IN DATABASE d] SET`, a per-database row badged
`in d`, the Add dialog with a database picker) and SQL (`role_ddl`). A built-in role is
read-only. Every edit is a pending change, with the table tab's Pending strip and confirm. The
attributes are one `AlterRole`, the password another. **Add role** makes a pending `CreateRole`,
edited in place, whose name is read-only. **Drop role** takes the role's other changes with it.
Unticking a held ADMIN is a `RevokeAdminOption`, in its own slot: a membership revoke while it is
pending does not run it, and the revoke's undo keeps it. On PostgreSQL 16 a revoke names each
grantor (`GRANTED BY`). When the read after Apply still shows a revoked membership or admin
option, a warning toast names the grant that remains. The password lives only in the batch: every rendering shows
`'xxxxxx'`, and Apply, Discard and closing the panel drop it.

**The Admin group is a container** (`ext::db_admin`, `Contributions::db_admin_providers`, `D265`).
Its rows are the container's group entries in registration order: the base seeds Activity, Roles,
Tablespaces and Settings, and an edition's rows follow them. A press runs the entry's `open` with a
`DbAdminTarget` (project, connection, label, database, table). The project is `None` when the
window shows none: the base's rows still open their panels. The container's menu group is empty
in the base. An edition's menu entries follow the base's own on every advanced row below the
connection, after a separator, as `DbAction::Ext(index)`. An edition's host code reaches a saved
connection through `kubiq_host::db::DbReach`: `connections` lists them without secrets, and `open`
dials one as a session does, the sealed password opened and the SSH tunnel up. It blocks, and it
never crosses the bus. The `Opened` it gives has private fields: `connection()` lends the
connection, `config()` is the dialled config without the password, and `read_only()` and
`advanced()` say what the saved connection says. `connect()` dials one more `Opened` through the
same tunnel, which ends when the last of them is dropped. A read-only connection is dialled from
its read-only config, so the driver runs every query and statement read-only. The handler must
not call `signal_backend` or `copy_in` on it, which the driver does not guard. An edit, a delete
or a disconnect of the saved connection closes every `Opened` of it: each later call answers
`Disconnected`.

The Admin rows **Tablespaces** and **Settings** open two more panels per connection. The
**Tablespaces panel** (`dbtablespaces:<conn>`, `state/db/tablespaces.rs`) reads `DbTablespaces`:
name, owner, location, size, options and comment. Name, owner and comment edit as pending changes,
**New tablespace** (`+`) makes a pending `CreateTablespace` (not a `pg_` name, nor a name taken now
or by a pending rename), and a drop asks first. `CREATE
TABLESPACE` and `DROP TABLESPACE` must each be alone in a batch (`runs_alone`): the strip says so and
Apply waits. `pg_default` and `pg_global` are read-only. The **Settings panel** (`dbsettings:<conn>`,
`state/db/pg_settings.rs`) reads `DbSettings` and shows `pg_settings` read-only, grouped by category
(folding), with a filter on name, description and category. A value with a unit also shows the
size or time it makes (`16384 × 8kB = 128 MB`, `value_text`). A table row of an advanced connection
adds **Properties** (the table tab on its General view) and **Copy DDL** (a `DbTableProps` whose
`ddl` goes to the clipboard, `DbState::ddl_copies`) to its menu. The DDL follows the relkind: a
view is `CREATE OR REPLACE VIEW … AS`, a materialized view `… AS … WITH NO DATA`, a foreign table
`CREATE FOREIGN TABLE … SERVER … OPTIONS`. On those three, only the Privileges view edits.

A database, a schema, a view, a materialized view, a sequence or a function of an advanced
connection opens an **object panel** (`dbobject:<conn>:<kind>:<database>:<label>`,
`state/db/object.rs`, a `PanelKind::DbObject` never saved in a layout): from **Properties** on its
row, or a double-click on a sequence or a function. The explorer lists sequences and functions
(`ObjectKind::Sequence`, `ObjectKind::Function`) under a PostgreSQL schema. They have no
children. A function row shows its identity arguments, so each overload is its own row. The list
leaves out aggregates and the functions of an extension. **Copy DDL**
on these rows puts `PgObjectProps::ddl` on the clipboard. The panel reads `DbObjectProps` and has
the views General, Definition (a view or a function), Privileges and SQL. General edits the name,
the owner, the comment, a database's connection limit, *Allow connections* and *Template database*,
a sequence's increment, minimum, maximum, cache, cycle and current value (`setval`), and a view's
`security_barrier` and `security_invoker` (PostgreSQL 15). It lists the read-only facts, offers
**Refresh** and **Refresh concurrently** on a materialized view and **Drop** on a database or a
schema. Definition edits a view's query (`CREATE OR REPLACE VIEW`) or a function's whole
`CREATE OR REPLACE` statement. A materialized view's and an aggregate's definition are read-only.
The view replace carries the pending option changes. The function text must keep the function's
schema, name and identity arguments, or the change is refused: another name or other arguments
would create another function. A sequence that a column owns (`serial`, identity) takes its
table's owner, so its Owner is read-only. Privileges is one row of boxes per grantee, and *Add
grantee* lists the roles that hold nothing. As in the Tablespaces panel, every edit is a pending
change, and an edit back to the original removes it. The other changes name the original name and
run first. Then the rename runs, and the owner runs last against the new name. The apply confirm
also asks for a database that stops connections, a sequence value or range change, a refresh
`WITH NO DATA` and a replaced view or function definition. A database's batch runs in the
maintenance database (`postgres`, or `template1` for `postgres` itself). Before it runs, the host
closes the connection's own pooled session on a database that the batch renames, moves or drops.
After it, the host moves the connection back and closes the maintenance session, because a session
on `template1` blocks `CREATE DATABASE`. When a change fails because other sessions use the
database, the error says so and the strip offers **Open Activity**. After a rename, the panel opens
again under the new name. After a drop, the panel closes with the panels of the objects inside the
dropped database or schema. Both fetch the explorer node that lists the object again.

**Activity** is the first Admin row. It opens the **Activity panel** (`Activity · <connection>`, keyed
`dbactivity:<conn>`, `state/db/activity.rs`). The panel polls `DbActivity` every 1, 2, 5, 10 or 30 s,
only while it is drawn, with one request in flight. Pause stops the poll. It has a database picker,
**Hide idle**, a filter, four stat tiles with sparklines (sessions, TPS, blocks hit, temp, the
`db_chart_1..4` tokens, `kit::spark`) and the views Sessions, Locks and Prepared. TPS comes from two
samples of the same database. A blocked row names its blocker (`prepared` for a prepared
transaction), and a row open for 60 s is marked. A request with no reply is given up after three
intervals (at least 30 s), or when the connection goes down. A list draws 2 000 rows and counts the
rest (`G536`). **Cancel** and **Terminate** send `DbSignalBackend` behind a confirm. The host runs it on a
session of its own (`Key::Signal`), so it never waits behind the tree or a slow statement. That
session is closed after 60 s with no signal. It refuses the tree's session (`Key::Meta`), which
reads the panel. It carries the
session's `backend_start`. Before it sends, the panel checks that the latest round still lists that
pid with that start. Kubiq's own session has no actions. **Ask agent** opens a new agent with the
read SQL server and the session's facts.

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
a savepoint that is rolled back to. A PostgreSQL plan adds its three worst findings and **Open in analyzer** (see
*Advanced mode — the plan analyzer*). The toolbar is flush chrome
(buttons full height, icon beside each label, no margin). The result grid is dense: the explorer's
row height, the `Dense` text role, 6px cell padding. A read-only toggle sits in the toolbar as an
icon-only button, yellow (`warning`) while on, locked on for a read-only connection; its tab takes
a distinct ground and a READ-ONLY chip. A write statement asks before it runs. Syntax errors, and each statement the read-only check
refuses, are editor diagnostics. Run is cmd/ctrl-Enter, Run all cmd/ctrl-shift-Enter, Stop
cmd/ctrl-`.`, and F2 edits the selected table cell. A SQL tab survives a restart as its connection,
database and text, with no result. The panel is a centre kind (`T-285`): a layout saved while it
sat in the bottom dock has it moved to the centre on load.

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
| Panel kinds | `DbExplorer` (`kubiq.db.explorer`, Edge / Left), `DbTable` (`kubiq.db.table`, Centre), `DbSql` (`kubiq.db.sql`, Free / Bottom) |
| Table and SQL tab payloads | `db:<conn>:<database>:<schema>:<name>`, `dbsql:<session id>` |
| Settings slot | `ext_ids::PROJECT_DB`, section *Databases*, drawn like the knowledge base's |
| Connection list | `<data dir>/db.toml`, tracked, no secret — follows the project's storage mode (`D173`) |
| Sealed passwords | `<config root>/projects/<ulid>/local/db-secrets.toml`, per machine, never tracked |
| Agent settings | `description` in `db.toml` (omitted when empty); `access` (`none`, `ro`, `rw`) and `default` in `<config root>/projects/<ulid>/local/db-agents.toml`, `[[agent]] id, access, default`, per machine, never tracked — a connection it does not name has no agent access |
| Advanced mode | `advanced = true` in `db.toml`, omitted when off. `SaveDbConnection` carries it as `advanced`. It is in effect only when `DbConnection::is_advanced` (PostgreSQL, not read-only) |
| SSH tunnel | `ssh = "<SSH profile id>"` on the same `[[agent]]` row of `db-agents.toml` — a profile is this machine's app setting — absent is a direct connection; the record and `SaveDbConnection` / `TestDbConnection` carry it as `ssh` |
| Agent invariants | on every save and load: a read-only connection's `rw` reads `ro`; `none` is never the default; saving a default clears every other; several defaults on disk — the first in `db.toml`'s order wins |
| Shared editors | host memory only, keyed `(agent, name)` per project; `rev` bumped per change of text, identical text no change |
| Password key | one per install, 32 bytes, in the OS keychain as `db` / `secrets-key` |
| Sealing | AES-256-GCM through `ring`, a fresh 96-bit nonce per write, associated data `kubiq-db:v1:<project id>:<connection id>` |
| Log | target `kubiq_db::sql` and `kubiq_host::db`, subsystem Database; SQL cut at 2 000 characters; no connection string or password |
| Draft limit | a SQL tab's text is kept to 64 KiB (`DB_SQL_DRAFT_MAX`) |

A `db.toml` drops every parameter that names a secret (`password`, `pwd`, `sslpassword`, `sslkey`)
and stores a SQLite path inside the project relative to its root. A file written by a newer version
is never overwritten.

## Implementation

**The engine, `crates/kubiq-db`.** A leaf crate that names no Kubiq crate. By default the model
(`model.rs`, `plan.rs`) and the pure engine: `conn.rs` (configuration and connection-string
parsing), `value.rs` (`DataType`, `Value`, `parse_input`), `sql.rs` with `sql/readonly.rs` (analysis,
`statement_at`, `check_read_only`), and `edit.rs` (`select_table`, `count_table`,
`validate_fragment`, `RowEdit`, `render_batch`). The `drivers` feature adds `driver/` — the
`Connection` trait, `connect` and the four engines (`sqlite.rs`, `postgres.rs`, `mysql.rs`,
`mssql.rs`), plus the `EXPLAIN` parsers in `driver/plan.rs` and the structure queries in
`driver/structure.rs`. `dbml.rs` is the structure model and `to_dbml`, in the default half. The interface links the default half
and `just ui` fails if a driver crate reaches its tree; only the host enables `drivers`.
`crates/kubiq-proto/src/db.rs` re-exports the model and adds the records the contract owns.

**The host, `crates/kubiq-host/src/db/`.** `mod.rs` is `Db`, a concrete service the coordinator owns
behind the `db` feature (part of `full`), and installs `ring` as the process's default TLS provider
(`D200`). `store.rs` reads and writes `db.toml`; `secrets.rs` seals and opens passwords, with the
key taken from the connector family's secret store (`connectors/store.rs`). `session.rs` is one
worker thread per table or SQL tab, plus one *meta* session per `(window, connection)` for the tree,
each holding one driver connection and a job queue, connecting on its first job; the list itself
runs on one ordered admin thread, and Test and file creation on one-off threads. `jobs.rs` turns
each message into a job and applies the read-only layers. A cancel publishes the running query's
handle and `DbCancel` fires it on a one-off thread. `Db::client_gone`, closing a session, a
disconnect and a saved edit or removal of a connection drop its sessions. `tunnel.rs` opens a
connection's SSH forward before the driver dials (`route` rewrites the config to the local end) and
kills it on drop; the profile is looked up in the host settings at dial time. `kubiq-drone` is built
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
the filter and `db_menu_entries`, all pure), `table.rs`, `sql.rs` (including `pick`, the pure Run
rule), `pending.rs` (the edit buffer), `changes.rs` (the pending batch of the property views and the Roles panel), `roles.rs` (the Roles panel: `DbRolesTab`, the role edits and `role_ddl`), `form.rs` and `open_file.rs` (a project file opened as
SQLite: `is_sqlite_name`, the header, and `DbState::sqlite_step`, which answers wait, reveal,
create or missing as the header and the list arrive; `app/db/explorer.rs` drives it from the
`ProjectFileContents` and `DbConnectionsListed` arms, and a header read is not queued for an
editor tab). `app/db/` holds the handlers: `mod.rs` is
the only place a `Db*` message is built and `receive_db` the only place its replies arrive, called
from `app/wire.rs`; `close_active_db_tab()` answers `⌘W` (`close_active_editor()` asks it first) and
raises `FileDialog::DiscardChanges` for a tab with pending edits, as `closed_db_panel` does for a × or a dock close, and `discard_db_tab` is the answer Discard; `explorer.rs`, `table.rs`, `sql.rs` and `settings.rs` own their gestures, `table_props.rs` the property views' batch, and `roles.rs` the Roles panel (`receive_db` routes a `DbAdminApplied` to the panel that sent it, by request).
`ui/db/` draws: `explorer.rs`, `table.rs` with `grid.rs`, `cell_input.rs`, `json.rs` and
`table_props.rs` (the view strip and the property views of an advanced connection) and
`table_edit.rs` (the Pending strip, the property dialogs and the apply confirm), `roles.rs` (the Roles panel), `sql.rs`
with `results.rs` and `plan.rs`, `conn_form.rs`, `settings.rs`, and `keys.rs` for the actions and
bindings in the `DbTable` and `DbSql` key contexts. Widgets that need a `Window` are queued and built
in `render`. A table or SQL tab mints a `DbSessionId` when it opens and every request carries it, so
a reply for a closed tab is discarded by id; a run mints a `DbQueryId`, which is also what
Stop cancels by. The mode is registered in `ui/rail.rs`'s `modes()` straight after Git, with
`RailMode::DB` (`state/workbench.rs`), `View::Db` (`state/nav.rs`) and the `PanelKind` arms in
`state/dock.rs` (`DbExplorer`, `DbTable`, `DbSql`, `DbRoles`, `DbTablespaces`, `DbSettings` and `DbActivity`, keyed `dbroles:<conn>`, `dbtablespaces:<conn>`, `dbsettings:<conn>` and `dbactivity:<conn>`, and `DbJobs`, one per window, not restored). The Tablespaces and Settings panels are `tablespaces.rs` and `pg_settings.rs` in `app/db/` and `ui/db/`. Its colours are the `db_*` theme tokens, listed in
[UI and design](../tech/ui-and-design.md).

## The SQL MCP servers

Two servers, `kubiq-sql-read` and `kubiq-sql-write` (`mcp/sql/`, `D202`), let an agent use the
connections a user opened to agents. Neither is in a default set: an agent definition names them.
The read server sees every `ro` and `rw` connection and always runs read-only (the parser gate and
the engine's guard); the write server sees `rw` connections only and adds `execute`,
`apply_changes` and `edit_rows`. The read server refuses these three by name (`write_only`).

| Tool | What it does |
|---|---|
| `list_connections` | name, engine, database, access, default, `advanced`, description |
| `list_objects`, `describe_table` | databases, schemas, tables, views, sequences and functions (with their identity `args`), and a table's columns |
| `table_properties` (advanced) | one table's `TableProps` as TOON: general, columns, constraints, indexes, privileges, statistics, DDL |
| `object_properties`, `object_ddl` (advanced) | one database, schema, view, sequence or function (`kind`, `name`, `schema?`, `database?`, `args?`) as TOON, or its DDL only. An overloaded function without `args` is refused, and the refusal lists the overloads |
| `list_roles` (advanced) | every `PgRole` of the server |
| `list_tablespaces`, `list_settings` (advanced) | every `PgTablespace`; every `PgSetting`, `filter?` on the name |
| `list_activity` (advanced) | the `PgActivity` of the server: sessions, locks, prepared transactions, counters; `database?` |
| `cancel_backend`, `terminate_backend` (write only, advanced, confirmed) | `pg_cancel_backend` or `pg_terminate_backend` of one `pid` |
| `run_maintenance` (write only, advanced, confirmed) | `VACUUM`, `ANALYZE`, `REINDEX` or `CLUSTER` on a database, schema, table or index; `options?`, `timeout_ms?` (default 15 min). The report has the statement, the time and the server's notices (the first 100 and the last 100 lines). No `database` is the connection's configured one |
| `backup_database`, `restore_database` (write only, advanced, confirmed) | `pg_dump` to, or `pg_restore` / `psql` from, a `file` inside the project; `options?` (`DumpOptions`, `RestoreOptions`), `timeout_ms?` (default 1 h). The confirm shows the command line. The report has the command, the time and the tool's output (the first 100 and the last 100 lines) |
| `export_table` (advanced) | `COPY … TO STDOUT` of one table to a `path` inside the project; `columns?`, `options?` (`CopyOptions`), `timeout_ms?` (default 15 min). Both servers, not confirmed: it reads the table and writes only that file, and only a new one. A file that is there, or a path under `.git`, is refused |
| `import_table` (write only, advanced, confirmed) | `COPY … FROM STDIN` of a file inside the project into one table; the same arguments. The confirm names the table, the file and the database, and says whether `on_error_ignore` skips rows. The report has the rows and the statement |
| `preview_changes` | a JSON list of `PgChange`, rendered with `Render::Preview` (secrets masked); runs nothing, needs no connection |
| `export_dbml` | the structure as DBML text (see below); `schema?`, `tables?[]`, `timeout_ms?` |
| `query` | one read-only statement |
| `explain` (PostgreSQL) | the plan digest of one statement: totals, the worst nodes and the top findings; `analyze?`, `buffers?`. The read server refuses an analyze of a statement that is not read-only. On the write server that analyze is confirmed |
| `analyze_plan` | the same digest of an `EXPLAIN (FORMAT JSON)` output the agent gives; needs no connection |
| `execute` (write only, confirmed) | up to 20 statements, each autocommitted, stopping at the first failure |
| `apply_changes` (write only, advanced, confirmed) | up to 50 `PgChange`s, run as the window's batch is: one transaction unless a `CONCURRENTLY` index change, `CREATE`/`DROP TABLESPACE`, `CREATE`/`DROP DATABASE` or `ALTER DATABASE … SET TABLESPACE` forbids it, and such a change runs alone |
| `edit_rows` (write only, confirmed) | up to 200 row edits of one table (`insert`, `update`, `delete`), as `RowEdit`s in one transaction; a key must name every primary key column |
| `get_blob` | the rest of a cut or binary cell, by id |
| `open_editor`, `read_editor`, `edit_editor`, `run_editor` | the named query editors shared with the user; a writing `run_editor` is confirmed |

An *advanced* tool needs a connection whose PostgreSQL advanced mode is on (`AgentConn::advanced`,
from `StoredConnection::advanced`). `PgChange` travels as its serde JSON: an object with one key,
the change kind, whose value holds the fields (`{"AddColumn": {"table": {"schema": "public",
"name": "t"}, "column": {...}}}`). The tool description lists every kind and its fields.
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

## Advanced mode — the property read

A window asks `DbTableProps` on the connection's tree session. The host runs `Job::TableProps`: it
re-reads the stored record and answers `Unsupported` unless the connection is advanced (the switch
cannot be bypassed from a window), then calls `Connection::table_props`. Only the PostgreSQL driver
overrides it (`driver/postgres/props.rs`, PostgreSQL 13 to 18); every other engine answers
`Ok(None)`, which is also `Unsupported`. The table's `database` picks the session, as for `columns`.
The read is catalog queries only and unlogged: `pg_class`, `pg_attribute`, `pg_constraint`,
`pg_index`, `aclexplode(relacl)` (an empty `relacl` is `acldefault`), `pg_stat_user_tables` and
`pg_size_pretty`. A partitioned table has no `pg_stat_user_tables` row, so its counters are left
out. `TableProps::ddl` comes from the pure `pg::ddl::render_table`, in pgAdmin's layout. A generated
column is written `STORED` or, when `PgColumn::generated_virtual` (`attgenerated = 'v'`, PostgreSQL
18), `VIRTUAL`. An index no constraint owns is written `CREATE INDEX`. A partition's index made
from its parent's index (`PgIndex::inherited`, from `pg_inherits`) is written `CREATE INDEX IF NOT
EXISTS`, because creating the partition makes it again. A column whose default calls `nextval` and that owns the sequence (`PgColumn::owned_sequence`,
`pg_depend` type `a`) gets `CREATE SEQUENCE` before the table and `ALTER SEQUENCE … OWNED
BY` after it. The `CREATE` writes the type, increment, minimum, maximum, start, cache and cycle from
`pg_sequence` (`PgOwnedSequence`). It has no `IF NOT EXISTS`: a sequence of the same name makes the
script fail, rather than being owned by the new table. The live suite runs
the DDL of every relation kind again in an empty database and reads back the same properties.

`DbObjectProps` names a `PgObjectRef` (database, schema, view, sequence or function) and has the
same gate. `Job::ObjectProps` calls `Connection::object_props` (`driver/postgres/objects.rs`), in
the database the reference names. The answer is a `PgObjectProps`: the server version, the role
and tablespace names for the choices, a `PgObject` and its DDL. A view reuses `props::read`, so it
is a `TableProps`, and a materialized view adds `populated`. The read is version-gated: the locale
provider and locale on 15 and later, ICU rules on 16, sequences need 10 (`pg_sequence`), `prokind`
and procedures need 11. A database's size is read only with `CONNECT`. Privileges come from
`aclexplode` with `acldefault` for an empty ACL. The DDL (`pg::objects::*_ddl`) adds
`REVOKE ALL … FROM PUBLIC` when `PUBLIC` lacks its default privileges, so the DDL makes the same
grants again. The live suite runs each DDL again and reads back the same properties.

## Advanced mode — changes and roles

**A change is a structure, never SQL.** A window sends `DbAdminApply` with a `Vec<PgChange>`
(`kubiq-db/src/pg/change.rs`): table, column, constraint, index, privilege and role changes. The
interface renders the changes for its preview with `render(.., Render::Preview)`. The host renders
them again with `Render::Run` and runs the result, so the host stays the authority. SQL fragments (a
type, a default, a constraint body, an index predicate, a `USING`) must not be empty and must not
hold a `;`, a comment marker, a `$`, an `E'…'` string or an open quote outside quotes, nor a
backslash inside a string literal: the simple protocol runs every statement it is given. A privilege
must be in `acl::TABLE_PRIVILEGES` or be `ALL`. The grantee `PUBLIC` is never quoted. `quote_ident`
quotes every key word that is not unreserved. `quote_literal` writes a text with a backslash as
`E'…'`, backslashes doubled.

**The transaction rule.** A batch runs between `BEGIN` and `COMMIT`, and the first failure rolls all
of it back. A `CONCURRENTLY` index change cannot run in a transaction, so it must be alone in its
batch (`validate_batch`, inside `render_batch`) and runs in autocommit. A statement may run for 15
minutes from a window (`ADMIN_TIMEOUT`) and for `timeout_ms` from an agent. `DbEditFailure.index` is
the failing **change**, for a rendering and a run error alike.

**Object changes** (`pg/objects.rs`): create, rename, owner, options, tablespace, comment and drop
of a database; create, rename, owner, comment and drop of a schema; `ReplaceView`, `SetViewOption`,
rename, owner, comment and `RefreshMaterializedView [CONCURRENTLY]`; `AlterSequence`,
`SetSequenceValue` (`setval`), rename, owner and comment; rename, owner, comment and
`ReplaceFunction` of a function or a procedure; and `GrantOn` / `RevokeOn` on a database, schema,
sequence or function. `ReplaceView` and `ReplaceFunction` take the text through `one_statement`:
one statement, no `;` outside quotes, no comment, no `E'…'`. A `$` right after a dollar quote or a
number starts a dollar quote, as the server reads it. `ReplaceFunction` also refuses a text whose
schema, name or identity arguments differ from the target's (`same_routine`). It ignores case,
white space, an `IN` mode, defaults and a function's `OUT` arguments, and refuses a type spelled
another way. A view option takes every boolean spelling the server takes (`pg_bool`) and renders
`true` or `false`. `CREATE DATABASE`, `DROP DATABASE`
and `ALTER DATABASE … SET TABLESPACE` run alone. Before it runs a batch, the host reads the
server version and refuses a change the version cannot run (`gate_batch`: `DROP DATABASE … FORCE`
on 13, `LOCALE_PROVIDER` on 15, `builtin` on 17, `security_invoker` on 15, sequences and `AS` on
10, procedures on 11). A batch that holds a database-level change closes the connection's pooled
sessions as the object panel's batch does (`database_left`, `Connection::close_database`). An
agent batch with no `database` and a database-level change runs in its maintenance database
(`batch_database`). A failure that says other sessions use the database gets a hint
(`failure_hint`) that points to the Activity panel. A failure that says the change ran in the
current database gets a hint to run it from another database.

**DDL comments.** Every name in a `--` line of the reverse-engineered DDL passes
`ddl::comment_safe`: a line break or another control character becomes a visible escape, so a
name cannot end the comment. The database DDL names `TEMPLATE = template0`, as `pg_dump` does. The
DDL of an identity sequence has a comment that names its column instead of `OWNED BY`.

**Masking.** A role password is `RolePassword`. Its `Debug` prints no text. `Render::Preview` writes
`PASSWORD 'xxxxxx'`. `Render::Run` writes its SCRAM-SHA-256 verifier (`pg::scram`, a fresh salt), as
psql's `\password` does. For a change that `carries_secret`, the host logs and reports the preview
text, and `ExecOptions::secret` makes the driver log a placeholder. sqlx's own statement log is off.
`valid_until: Some(None)` renders `VALID UNTIL 'infinity'`.

**Roles.** `DbRoles` runs `Connection::roles` (`driver/postgres/roles.rs`): `pg_roles`,
`pg_auth_members` in both directions, one membership per role (PostgreSQL 16 keeps one row per
grantor) with the admin option of any grant and, on 16 and later, the grantor names
(`grantors`, `admin_grantors`), the role's own `pg_db_role_setting` rows
(`parameters`) and its per-database rows (`db_parameters`), the role comment and the open sessions
from `pg_stat_activity`. A list GUC (`LIST_PARAMETERS`, e.g. `search_path`) renders item by item,
each item a string literal: the case stays as typed, and the catalog's `"$user", public` and a
typed `'$user', public` both render `'$user', 'public'`.
A role is built-in when its name starts with `pg_`. `DbTablespaces` and `DbSettings` run
`Connection::tablespaces` and `Connection::settings` (`driver/postgres/server.rs`) with the
`DbRoles` gate. A size is read only where the role may read it, one query per tablespace: a
size that fails (a missing directory) is empty, and the list still reads. `DbRoles` and `DbAdminApply` run on the window's tree session and
have the same gate as `DbTableProps`. `DbAdminApply` also refuses a read-only connection. An agent
reaches the same code through `AgentDb::apply_changes`, `AgentDb::roles` and `AgentDb::table_props`
(`kubiq-host/src/db/agent.rs`). `apply_changes` needs agent access `rw`.

**Activity.** `DbActivity` runs `Connection::activity` (`driver/postgres/activity.rs`) into a
`pg::activity::PgActivity`: client backends of `pg_stat_activity`, the locks of `pg_locks` without
the panel's own, `pg_prepared_xacts`, and the sums of `pg_stat_database` with the server's
`clock_timestamp`. A database name filters all four. `pg_blocking_pids` is read only for a
session that waits for a lock. A query is cut at 2 000 characters on the server, and
`redact_passwords` replaces the value after each `PASSWORD` keyword with `'xxxxxx'`. It reads the
query as tokens: a `password` inside a string, a quoted identifier or a comment is not the keyword,
and comments may stand between the keyword and the value. The value is a literal of any kind
(`'…'`, `E''`, `U&''`, dollar-quoted with any tag), together with the literals that continue it.
`NULL`, a parameter (`$1`), `,`, `)` and `;` stay. Any other value is replaced to the end of the
statement. A secret in any other place of a query is not found. `in_transaction` is an idle-in-transaction state, or an
active one with `xact_start < query_start`. At most 2 000 locks come, and `locks_more` counts the
rest. A lock of a prepared transaction has pid 0 and its `gid`. The match is on the virtual
transaction of the prepared transaction's own `transactionid` lock. After a batch that `carries_secret`, the session runs `SELECT 1`, so the password is not
its last statement.

`DbSignalBackend` runs `guarded_signal_sql`: one statement that signals the pid only if it is a
client backend, not the session that runs it, not the `reader` pid when given, and started at
`backend_start` when given. The window's signal runs on `Key::Signal`, so its `reader` is the pid
of the window's `Key::Meta` session. That session records its pid when an Activity round on it
reads its own row (`Origin::activity_pid`). An agent reads the activity and signals on the same
session, so it gives no `reader`. `signal_outcome` turns any other target into a failure that
names why. The reader and the session that runs the statement get the same "this session" failure. The answer is
`DbBackendSignaled` with the server's boolean (`false`: no such pid). Both have the `DbRoles` gate,
and the signal also refuses a read-only connection. Agents reach them through `AgentDb::activity`
and `AgentDb::signal_backend` (access `rw`). `cancel_backend` and `terminate_backend` read the
activity when the agent files the write: the dialog names the target's user, application, database,
state and query, and the run carries its `backend_start`. A signal that has not started when the
agent's wait ends never runs (`jobs::Claim`). A session closed while it dials answers each queued
job with a failure.

## Advanced mode — maintenance and jobs

A database, schema or table row of an advanced connection has **Maintenance: Vacuum…**,
**Analyze…**, **Reindex…** and **Cluster…** in its menu. A schema row has only Reindex. Each opens
the **Maintenance dialog** (`ui/db/maintenance.rs`, `Layer::DbMaintenance`). It shows only the
options the server version has: `kubiq_db::pg::version` holds one gate per option (`PARALLEL` 13,
`PROCESS_TOAST` 14, `BUFFER_USAGE_LIMIT` 16, …). A server whose version is unknown gets only the
options every version has. The footer shows the exact statement, which `pg::maintenance` renders,
or why it cannot run (`FULL` with `PARALLEL`, for example). `VACUUM FULL`, `CLUSTER` and a
`REINDEX` without `CONCURRENTLY` lock the table, so Run asks with the danger confirm first.

Run mints a `DbJobId`, sends `DbMaintenance`, closes the dialog and opens the **Jobs panel**
(`PanelKind::DbJobs`, bottom). The host runs the job on the window's **admin session** of the
connection (`Key::Admin`), autocommitted, so a SQL tab is never blocked. The admin session's dial
sends no `DbConnectionState`: a failed dial fails the job, not the connection. Each job first
selects its database, the one it names or else the one the connection opened on
(`Connection::home_database`), so it never inherits the previous job's. A window's job runs under
`SET statement_timeout = 0`, so a role or database default cannot end it. The host reads
`server_version_num`, renders the statement again for that version, and answers `DbJobStarted`,
`DbJobOutput` batches and `DbJobFinished`. The batch thread is joined before `DbJobFinished`, so
no output follows it. sqlx 0.9 has no notice handler: it writes each `NoticeResponse` as a
`tracing` event on the target `sqlx::postgres::notice`. `driver/postgres/notice.rs` installs a
scoped dispatch around the statement that catches those events and forwards every other event,
and a `WARNING` or `ERROR` notice too, to the previous dispatch. It rebuilds the callsite cache
when it ends, so the global level does not stay at `TRACE`. The severity comes from the event
level, so `INFO` and `LOG` both read `INFO`.

Stop sends `DbJobCancel` (`Runs::cancel_job`). A queued job is marked and ends `Cancelled` without
`DbJobStarted`. A running job gets `pg_cancel_backend` from a side session, sent only while that
job still runs (`CancelHandle::cancel_if`), and sent again after 1 s if it still runs, for a Stop
that came before the statement reached the server. A job that starts between the last check and
the server's action can still be hit. The jobs live in the window's memory (`state/db/jobs.rs`, at
most 5 000 lines each, the log names how many older lines it dropped). The list shows the
statement, the state (`queued` until `DbJobStarted`) and the time since the start. The log shows
the statement, the notices, then "Done in 4.2 s", the error or "Cancelled". One redraw loop per
window runs while any project has a job queued or running. A finished job raises a quiet
notification. A job still running when its window closes ends on the server on its own.

An agent reaches the same runner through `run_maintenance` and `AgentDb::maintenance`. The tool
resolves the database when it files the write, so the confirm names it. All agents share one admin
session per connection (`Key::Admin(None, _)`), closed after `IDLE` like theirs. A job waits
behind another agent's, and that wait counts against its timeout. The report keeps the first 100
and the last 100 notices, with "… N lines omitted" between them.

## Advanced mode — backup and restore

A database row of an advanced connection has **Backup…** and **Restore…**. Each opens a dialog
(`ui/db/utility.rs`, `Layer::DbUtility`) with the file, the options of `pg_dump` or `pg_restore`,
the schema and table patterns, and the command line as a preview, password masked
(`PGPASSWORD=••••`). A backup proposes `backups/<database>.dump`, which follows the format. A
restore's preview takes a file whose name ends in `.sql` for a plain SQL script (`dump::by_name`),
and shows only Single transaction for it. A restore always asks with the danger confirm, which
names the target database. With Create database on, the confirm says that the database is dropped
(with Clean) and made again from the archive. Run sends `DbBackup` or `DbRestore` and the job shows
in the Jobs panel. The job's command line is the `DbJobStarted` statement, and each output line is
a `DbJobOutput` line with no severity.

`kubiq_db::pg::dump` builds the argument lists. It is pure and tested without a server. Every gate
is checked against the lower of the tool's version and the server's (`--no-comments` 11,
`--rows-per-insert` 12, `--large-objects` 16, else `--blobs`). `--jobs` goes only with the
directory format. The database name goes in a conninfo string (`--dbname "dbname='x'"`), so a
name with `=` adds no option. The conninfo also carries `sslmode` and the connection's
`sslrootcert`, `sslcert`, `sslkey` and `connect_timeout`. The password never goes on the command
line. `pg_restore --create` connects through `postgres` (`template1` when the target is
`postgres`), because it drops and makes the target. A plain SQL file runs as it is written, so
`psql_args` refuses every `pg_restore` option but Single transaction, by name.

The host (`db/utility.rs`) runs the job on the window's admin session, like a maintenance job. It
finds the tool in `PATH`, then in the platform's install folders. It reads each candidate's
`--version` and takes the first that fits. A `pg_dump` older than the server is refused, with the
version it needs. The tool connects with the config the session dialled, so an SSH tunnel's local
port carries it too. The host removes every `PG*` variable of its own environment from the child's,
so none overrides the endpoint. Then it sets `PGPASSWORD`, `PGAPPNAME=kubiq-job-<job>` and, for a
restore, `PGOPTIONS=-c lock_timeout=30s`: a statement that waits 30 s for a lock fails.

The host sniffs a restore file: a folder, `PGDMP` or a tar header goes to `pg_restore`, anything
else to `psql`. A file whose bytes and name disagree is refused, so the tool that runs is the one
the preview showed. With Create database, the host reads the archive's database name
(`pg_restore --list`, `dbname:`) and refuses an archive of another database. `psql` runs only if it
has `\restrict` (14.24, 15.19, 16.15, 17.11, 18.6 and later). The host sends
`\restrict <random key>` before the file with `-X`, so no backslash command in the file runs.
Otherwise the job is refused and the message says to read the file in a SQL tab. Before the run,
the host reads the whole file (`dump::PlainScan`). A file with `CREATE`, `DROP` or `ALTER DATABASE`,
or a `\connect` line, is refused with the same message. `psql` goes on after a failed line, so a
plain restore fails if any output line says `error:`, in any case. The errors of the file's own
`\restrict` and `\unrestrict` lines do not count.

The tool leads a process group of its own (a Job object on Windows), so `--jobs` workers end with
it. Stop, a closed session and an agent's timeout send SIGTERM to the group, then SIGKILL after
3 s. They also end the job's server sessions: `pg_terminate_backend` on the sessions with the job's
`application_name` and the same user. The quit ends every group (`utility::kill_all`). The output
readers get 2 s after the tool ends, never more. A backup writes `<file>.part` (a folder for the
directory format), and only a backup that succeeds replaces `<file>`. A failed or stopped backup
removes the `.part`, so a file that was there before stays as it was.

An agent reaches the same runner through `backup_database` and `restore_database` on the write
server, both confirmed (`D264`). The file is relative to the project and must land inside it
(`files::path`). An agent's backup refuses a file that is already there. An agent restores an
archive only: a plain SQL file is refused, and the agent runs its statements with `execute`, which
shows each one. The confirm keeps the archive's SHA-256, and the run refuses an archive that
changed after the confirm. With `create`, the call's `database` must be the archive's database
name, so the confirm names the database that is dropped and made again.

## Advanced mode — import and export

A table row of an advanced connection has **Import data…** and **Export data…**. A table tab's Data
view has **Import…** and **Export…** in its view strip. Each opens the **Import / Export dialog**
(`ui/db/copy.rs`, `Layer::DbCopy`): the file, the format (CSV, text, binary), the header line, the
delimiter, the columns, the NULL text and the encoding. An import adds "Skip rows that do not
convert" (`ON_ERROR ignore`, 17), the `DEFAULT` text (16) and the reject limit (18). An export in
CSV adds "Quote every value". The footer shows the statement `kubiq_db::pg::copy` renders, gated
on the server version like maintenance. The file is a path on the host's machine, typed as text,
and a relative path is in the project's folder (`<table>.csv` by default). The default follows a
change of format, and a `/` in the table's name becomes `_`. The window never opens it. The text
format offers the header line from PostgreSQL 15 only. An export of a query is not offered: the
driver sends the statement over the simple protocol, so a query pasted into `COPY (…)` could carry
more statements.

Run sends `DbCopy` and the job shows in the Jobs panel. The host (`db/copy.rs`) runs it on the
admin session, like a maintenance job. It reads or writes the file itself and streams it through
the driver's COPY protocol (`Connection::copy_in`, `copy_out`, on `sqlx-postgres`'s `copy_in_raw`
and `copy_out_raw`). No server-side path and no `psql` are involved, so a tunnel works the same. An
import is one `COPY` in autocommit: every row goes in, or none. With `ON_ERROR ignore`, a row that
does not convert is skipped and the others go in. An export writes a new file beside the target,
`.<file>.<job>.part`, made with `create_new`, and renames it over the file only on success.
`DbJobProgress` gives the bytes, of the file's size on import, and the Jobs panel draws a meter
when the total is known. The end is one log line, "2000 rows imported, 1.5 MB read". Stop is seen
between two chunks, and it sends `pg_cancel_backend` to the server's statement. An import then
sends `CopyFail`. When the server failed the import first (a row it rejected), the driver closes
the session and the job fails as disconnected, because the session is out of step with the server.
The next job opens a new session. An export reads the rest of the stream, so the session stays
usable. Its own cancel goes out only while the export still runs. Export is allowed on a read-only
connection, import is not. The agents' `export_table` writes a new file only: a file that is
there, or a path under `.git`, is refused. Gaps are `G544`.

## Advanced mode — the plan analyzer

**Open in analyzer** on a PostgreSQL plan opens a centre tab, `Plan · <first words>`, on its own
session (`D263`). Its toolbar has the views **Graph**, **Table**, **Stats** and **Raw**,
**Re-explain**, the **Analyze** and **Buffers** toggles and **Ask agent**. The graph draws one card
for each node, with its exclusive time, a meter and its findings. The left edge of a card has the
colour of its worst finding (`danger`, `warning`, `info`). The detail pane shows the selected
node's figures, its findings and every field, grouped. The findings list at the bottom selects a
node on click. The arrow keys walk the tree, Enter opens or closes the detail, and cmd/ctrl-Enter
re-explains (key context `DbPlan`). **Ask agent** opens a new agent with `kubiq-sql-read` and a
brief that holds the statement, the digest and the findings.

The capture is `EXPLAIN (FORMAT JSON, …)` with the options the server version supports
(`pg::plan::capture::explain_options`: `SETTINGS` from 12, `WAL` and `BUFFERS` without `ANALYZE`
from 13). The PostgreSQL driver's `explain_with` runs it. A statement that `capture::classify` finds
read-only runs in `BEGIN READ ONLY`, and so does a plain plan under the read-only guard
(`ExplainOptions::read_only`). Every analyze is rolled back. Re-explain reads the SQL tab's lock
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
CSV-quoted cell or quoted lines, force-wrapped lines and an `auto_explain` log head. The text
reader mends a wrapped line by its parentheses, and a parenthesis inside a `'…'` literal does not
count. A line that starts a node, an `InitPlan`, a `SubPlan`, a `CTE` or a `Worker` continues the
line before only when it first closes a parenthesis that line left open. An Incremental Sort's
`Full-sort Groups` and `Pre-sorted Groups` nest as in JSON. The text reader runs in linear time
and takes at most 4 MiB (`text::MAX_TEXT`). The analysis runs on the UI thread. A paste with
several plans gives one **Plan n** pill for each. **Analyze a pasted plan** (the DB explorer's
header) and **Paste plan** (the analyzer's toolbar) open a tab over the clipboard's text, with no
connection, so it has no Re-explain and no toggles. The
`analyze_plan` tool takes every format too. **Save plan…** writes the tab as a `*.pgplan.md`
document (`pg/plan/doc.rs`): front matter, the `sql` block and the plan verbatim in a `pgplan`
block. It opens an untitled tab and the Save as question, seeded with `plans/<title>.pgplan.md`.
A second untitled tab of the same name is numbered before the compound suffix
(`<title>-2.pgplan.md`), so the viewer still claims it. The front matter is read to the end of each
line: a `#` in a title is text. A `*.pgplan.md` file opens in the **Plan analyzer** viewer
(`ui/db/plan_doc.rs`, `D266`), which draws its first `pgplan` block. Its layouts are Preview, Split
and Source, and an edit re-runs the analysis. The viewer keeps its plan tab in the `PlanDocs`
global, keyed by the project and the file tab. The editor drops the entry when the file tab closes
or Save as moves it to another path.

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
| A batch of edits fails at one statement | The whole batch rolls back. The failing edit's or change's index is reported: a table tab and the Roles panel show that change's preview, a password masked |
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
- [Transport contract](../tech/transport-contract.md) — the database family
- [Decision register](../tech/decisions.md) — `D199`, `D200`, `D201` and `D263`
- [UI and design](../tech/ui-and-design.md) — the `db_*` tokens and the kit the explorer is built from
- [Project structure](../tech/project-structure.md) — where `db.toml` and the sealed passwords sit

## Next steps

1. Per-person connections that stay out of a project-managed project's shared `db.toml`.
2. Server-side cursors for results past the row cap, in place of a cut and a truncated flag.
3. Closing idle sessions.
