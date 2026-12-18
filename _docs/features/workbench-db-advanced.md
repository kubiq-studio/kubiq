---
id: feat-workbench-db-advanced
title: DB advanced mode — PostgreSQL administration
kind: feature
status: draft
summary: DB mode's advanced mode, PostgreSQL in full and SQL Server's table properties, principals, apply and Activity page — the engine-neutral wire and the `AdminFeature` gate, the object tab with its Data, Structure and DDL subtabs and the pending batch of its property views, the Admin group and the admin tab with its Activity, Roles, Tablespaces and Settings pages, the object panels, maintenance and the Jobs panel, backup and restore, import and export, and the host's property read, `PgChange` rendering and job runners behind them.
read_when: you are changing an advanced PostgreSQL connection — the object tab, a property view, the Pending strip, the admin tab or one of its pages, an object panel, a maintenance, backup, restore, import or export job, a `PgChange`, or an advanced SQL MCP tool
updated: 2026-12-17
verified: 2026-12-15
code_anchors: [crates/kubiq/src/state/db/item.rs, crates/kubiq/src/app/db/item.rs, crates/kubiq/src/ui/db/item.rs, crates/kubiq/tests/db_object_tab.rs, crates/kubiq/src/ext/db_admin.rs, crates/kubiq/src/state/db/admin.rs, crates/kubiq/src/app/db/admin.rs, crates/kubiq/src/ui/db/admin.rs, crates/kubiq/tests/db_admin.rs, crates/kubiq-host/src/db/reach.rs, crates/kubiq-db/src/admin.rs, crates/kubiq-db/src/mssql/mod.rs, crates/kubiq-db/src/mssql/version.rs, crates/kubiq-db/src/mssql/change.rs, crates/kubiq-db/src/mssql/ddl.rs, crates/kubiq-db/src/driver/mssql.rs, crates/kubiq-db/src/driver/mssql/props.rs, crates/kubiq-db/src/driver/mssql/principals.rs, crates/kubiq-db/src/driver/mssql/activity.rs, crates/kubiq-db/src/pg/mod.rs, crates/kubiq-db/src/pg/ddl.rs, crates/kubiq-db/src/pg/acl.rs, crates/kubiq-db/src/pg/change.rs, crates/kubiq-db/src/pg/scram.rs, crates/kubiq-db/src/driver/postgres/props.rs, crates/kubiq/src/state/db/changes.rs, crates/kubiq/src/state/db/ms_changes.rs, crates/kubiq/src/state/db/ms_principals.rs, crates/kubiq/src/app/db/ms_props.rs, crates/kubiq/src/app/db/ms_roles.rs, crates/kubiq/src/ui/db/ms_props.rs, crates/kubiq/src/ui/db/ms_roles.rs, crates/kubiq/src/state/db/roles.rs, crates/kubiq/src/app/db/roles.rs, crates/kubiq/src/ui/db/roles.rs, crates/kubiq/src/app/db/table_props.rs, crates/kubiq/src/ui/db/table_edit.rs, crates/kubiq/src/ui/db/table_props.rs, crates/kubiq-db/src/pg/maintenance.rs, crates/kubiq-db/src/pg/version.rs, crates/kubiq-db/src/driver/postgres/notice.rs, crates/kubiq-host/src/db/maintenance.rs, crates/kubiq/src/state/db/maintenance.rs, crates/kubiq/src/state/db/jobs.rs, crates/kubiq/src/app/db/maintenance.rs, crates/kubiq/src/ui/db/maintenance.rs, crates/kubiq/src/ui/db/jobs.rs, crates/kubiq-db/src/pg/dump.rs, crates/kubiq-host/src/db/utility.rs, crates/kubiq-cells/src/process.rs, crates/kubiq-proto/src/settings.rs, crates/kubiq-db/src/driver/postgres.rs, crates/kubiq-host/src/mcp/sql/utility.rs, crates/kubiq/src/state/db/utility.rs, crates/kubiq/src/app/db/utility.rs, crates/kubiq/src/ui/db/utility.rs, crates/kubiq-db/src/pg/copy.rs, crates/kubiq-db/src/driver/postgres/copy.rs, crates/kubiq-host/src/db/copy.rs, crates/kubiq-host/src/mcp/sql/copy.rs, crates/kubiq/src/state/db/copy.rs, crates/kubiq/src/app/db/copy.rs, crates/kubiq/src/ui/db/copy.rs, crates/kubiq-db/src/pg/objects.rs, crates/kubiq-db/src/driver/postgres/objects.rs, crates/kubiq/src/state/db/object.rs, crates/kubiq/src/app/db/object.rs, crates/kubiq/src/ui/db/object.rs]
depends_on: [feat-workbench-db, tech-transport, tech-ui, tech-decisions]
review_cycle: monthly
---

# DB advanced mode — PostgreSQL administration

## Purpose

The advanced mode makes a PostgreSQL connection an administration tool: the properties of its
tables and objects, its roles, sessions, tablespaces and settings, and its maintenance, backup and
COPY jobs. Every edit is a pending change that runs only on Apply. The base DB mode — connections,
the explorer, table and SQL tabs, the SQL MCP servers — belongs to [DB mode](./workbench-db.md),
and the plan analyzer to [the plan analyzer](./workbench-db-plan.md). The messages are the
database family of [the transport contract](../tech/transport-contract.md).

## Behaviour

**An advanced connection adds Structure and DDL to its object tabs.** A connection is advanced when
its Advanced mode is on, it is PostgreSQL or SQL Server and it is not read-only. Its explorer row
has no badge. The connection's right-click menu switches the mode: it saves the connection with
the switch flipped (`SaveDbConnection`, `SecretEdit::Keep`, agent and SSH settings kept) and resets
that connection's tree (`advanced_switch` in `state/db/tree.rs`, `DbAction::EnableAdvanced` and
`DisableAdvanced`). The views below are PostgreSQL's. A SQL Server table has its own views, described
under SQL Server below. A PostgreSQL table's object tab gets
the subtab row **Data** (the grid above), **Structure** and **DDL**. Structure has a view strip of
its own: General, Columns, Constraints, Indexes, Privileges and Statistics. DDL is the
reverse-engineered DDL, with Copy and **Open in SQL editor**. The first Structure or DDL view reads
`DbTableProps` once, and Refresh, at the right of the subtab row, reads it again. On Data, the
right of the row holds Import and Export. General shows the owner, tablespace, comment, kind,
persistence and partition facts.

**The property views edit, as a pending batch.** On a tab that can edit, General's Name, Comment,
Owner and Tablespace edit in place. Columns, Constraints and Indexes have Add, and each row has Drop
(with Cascade for a column or a constraint) and, for a column, Edit. A column name that an existing
or a pending column holds is refused. Privileges is one row per grantee, the union of the grants of
all its grantors, with a box per privilege and one for the grant option. The boxes are
`acl::table_privileges`: the seven table privileges, and `MAINTAIN` when the server is PostgreSQL
17 or later (`TableGeneral::maintain`). The Grant dialog and the DDL use the same list, so the DDL
omits the owner's default grant on each version. With several grantors, a
note says that a revoke removes only the grants of the role that runs it. The grant option is per
privilege. A new grant carries it only when the user sets it, and it is not taken off here. The
Grant dialog reads `public` as `PUBLIC`. No edit runs. Each is a `PgChange` in the tab's
`ChangeBatch` (`state/db/changes.rs`), keyed by a `Slot`. A later edit of the slot replaces it, and
an edit back to the original removes it. A pending value is bold on the grid's edit tint.
`ChangeBatch<C>` is generic over the `AdminChange` trait (`PgChange`, `MsChange`). `PendingBatch`
serves the Pending strip, Copy SQL and Apply for both engines. A tab and a panel hold `batch` and
`ms_batch` and expose `pending()`.

**The Pending strip shows the batch**: each change as its `Render::Preview` SQL in run order, each
with a remove. A change that does not render shows its reason in the danger colour, and Apply is
off. The actions are Discard, **Copy SQL**, **Open in SQL editor** and Apply. The copied SQL holds a
change with a password only as a `--` comment: a password is set only through Apply. **The run order
is by phase** (`changes::phase`): drops, column renames, column adds and alters, constraint and
index adds, privileges and comments, the table rename, then owner and tablespace. A SQL Server
batch has one engine for each tab (`TabBatch`, `Selection`). A change that runs
after a rename is sent with the new name. A constraint or an index names columns by their new names.
A drop, a revoke, a column type change or a role that loses SUPERUSER or LOGIN asks first, on a
danger confirm. Apply sends one `DbAdminApply`. Success clears the batch and reads the properties
again. A renamed table's tab opens again under the new name, unless it holds row edits. A failure
keeps the batch, and the strip says "Change n failed" with that change's preview. A dialog Save
during Apply keeps the dialog open. A tab or Roles page whose connection leaves the advanced mode
keeps its batch on screen, with Apply off.

**An advanced connection has an Admin group in the explorer** with the row **Roles**, which opens
the connection's admin tab on its **Roles page**. It reads `DbRoles` on open and on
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
option, a warning toast names the grant that remains. The password lives only in the batch: every
rendering shows `'xxxxxx'`, and Apply, Discard and closing the panel drop it.

**One admin tab per connection** (`PanelKind::DbAdmin`, keyed `dbadmin:<conn>`, `Admin ·
<connection>`, `inbox-unified-explorer` §7.1). Its subtabs are the container's group entries that
draw a page (`state/db/admin.rs`, `pages`): Activity, Roles (Logins and users on SQL Server),
Tablespaces and Settings, in registration order and for the engines each serves. The subtab row
has the facet row look of the item tab, and it is hidden when one page applies. Each page keeps
its own state under its own key (`dbroles:<conn>`, `dbactivity:<conn>`, `dbtablespaces:<conn>`,
`dbsettings:<conn>`), and its renderer is unchanged. `DbAdminTab::page` holds the active page, not
the tab key. A press on an Admin row, or on a subtab, runs `AppState::open_db_admin`: it gives the
page its state, opens the tab or reuses the open one, moves it to the page and reveals it. A page
that goes (its connection gone, or out of the advanced mode with nothing pending) drops its state,
and `settle_db_admin` closes the tab when no page is left. A close asks first while the Roles or
Tablespaces page holds a batch. An edition's Admin rows open their own panels, not a subtab. A
saved layout writes `kubiq.db.admin` with the tab key. The names from before the admin tab
(`kubiq.db.roles`, `kubiq.db.activity`, `kubiq.db.tablespaces`, `kubiq.db.settings`) restore as
the admin tab, on their page (`ui::dock::admin_pages_in`, `AppState::db_admin_pages`). Two pages
of one connection leave one tab. The active page is not saved: after a restart the tab opens on
the first page the connection serves.

**The Admin group is a container** (`ext::db_admin`, `Contributions::db_admin_providers`, `D265`).
Its rows are the container's group entries in registration order: the base seeds Activity, Roles,
Tablespaces and Settings, and an edition's rows follow them. A row is drawn for the engines that
serve its feature (`DbAdminPlace::GroupWhen`, a test on `DbKind`). The plain `Group` and `Menu`
places mean PostgreSQL. On SQL Server the group shows two rows, **Activity** and **Logins and
users** (`DB_ADMIN_LOGINS`, `AdminPanel::Logins`). A press runs the entry's `open` with a
`DbAdminTarget` (project, connection, label, database, table). The project is `None` when the
window shows none: the base's rows still open the admin tab. The container's menu group is empty
in the base. An edition's menu entries follow the base's own on every advanced row below the
connection, after a separator, as `DbAction::Ext(index)`. An edition's host code reaches a saved
connection through `kubiq_host::db::DbReach`: `connections` lists them without secrets, and `open`
dials one as a session does, the sealed password opened and the SSH tunnel up. It blocks, and it
never crosses the bus. The `Opened` it gives has private fields: `connection()` lends the
connection, `config()` is the dialled config without the password, `read_only()` says what the saved
connection says, and `advanced()` is true only when the engine serves `AdminFeature::Extensions`
(PostgreSQL), so an edition's extension features stay off on SQL Server. `connect()` dials one more `Opened` through the
same tunnel, which ends when the last of them is dropped. `tool_command(bin)` makes the command
of a PostgreSQL client tool as the backup runner does (no `PG*` variable of the host, no console
window), with the password in `PGPASSWORD` on the child only. `has_password()` says whether a
preview masks one. A read-only connection is dialled from
its read-only config, so the driver runs every query and statement read-only. The handler must
not call `signal_backend` or `copy_in` on it, which the driver does not guard. An edit, a delete
or a disconnect of the saved connection closes every `Opened` of it: each later call answers
`Disconnected`.

The Admin rows **Tablespaces** and **Settings** open two more pages of the admin tab. The
**Tablespaces page** (`dbtablespaces:<conn>`, `state/db/tablespaces.rs`) reads `DbTablespaces`:
name, owner, location, size, options and comment. Name, owner and comment edit as pending changes,
**New tablespace** (`+`) makes a pending `CreateTablespace` (not a `pg_` name, nor a name taken now
or by a pending rename), and a drop asks first. `CREATE
TABLESPACE` and `DROP TABLESPACE` must each be alone in a batch (`runs_alone`): the strip says so and
Apply waits. `pg_default` and `pg_global` are read-only. The **Settings page** (`dbsettings:<conn>`,
`state/db/pg_settings.rs`) reads `DbSettings` and shows `pg_settings` read-only, grouped by category
(folding), with a filter on name, description and category. A value with a unit also shows the
size or time it makes (`16384 × 8kB = 128 MB`, `value_text`). A table row of an advanced connection
adds **Properties** (the object tab on Structure) and **Copy DDL** (a `DbTableProps` whose
`ddl` goes to the clipboard, `DbState::ddl_copies`) to its menu. The DDL follows the relkind: a
view is `CREATE OR REPLACE VIEW … AS`, a materialized view `… AS … WITH NO DATA`, a foreign table
`CREATE FOREIGN TABLE … SERVER … OPTIONS`. On those three, only the Privileges view edits.

A database, a schema, a view, a materialized view, a sequence or a function of an advanced
connection opens an **object panel** (`dbobject:<conn>:<kind>:<database>:<label>`,
`state/db/object.rs`) in an object tab: from **Properties** on its row, or a double-click on a
sequence or a function. Both open the tab on Structure. A view has two object tabs: its relation
(`db:` key) with Data, and its object panel (`dbobject:` key) with the Definition editor. The explorer lists sequences and functions
(`ObjectKind::Sequence`, `ObjectKind::Function`) under a PostgreSQL schema. They have no
children. A function row shows its identity arguments, so each overload is its own row. The list
leaves out aggregates and the functions of an extension. **Copy DDL** on these rows puts
`PgObjectProps::ddl` on the clipboard. The panel reads `DbObjectProps`. Its object tab has the subtabs
Structure, with the views General, Definition (a view or a function) and Privileges, and DDL, the
SQL view. Refresh sits at the right of the subtab row. General edits the name, the owner, the
comment, a database's *Tablespace* (`ALTER DATABASE … SET TABLESPACE`, alone in its batch),
connection limit, *Allow connections* and *Template database*, a sequence's increment, minimum,
maximum, cache, cycle, current value (`setval`), *Type* (`smallint`, `integer`, `bigint`),
*Restart with* (`RESTART WITH n`) and *Owned by* (`table.column` of the same schema, split at the
last `.` outside double quotes, so `"my.t".id` works, empty is `NONE`), all in one `ALTER SEQUENCE`
(an identity sequence has no *Type* and no *Owned by*), and a view's `security_barrier` and
`security_invoker` (PostgreSQL 15). A schema's counts include *Types* (base, composite, enum and
range types, not the row types of tables nor array types) and *Domains*. General lists the
read-only facts, offers **Refresh** and **Refresh concurrently** on a materialized view and
**Drop** on a database or a schema. A pending *Drop database* shows *Force: end the other sessions
first* (`WITH (FORCE)`, PostgreSQL 13). A pending *Drop schema* shows *Cascade: drop every object in
the schema*. Both stay behind the destructive confirm. Definition edits a view's query (`CREATE OR
REPLACE VIEW`), a function's whole `CREATE OR REPLACE` statement or a materialized view's query.
Apply drops a materialized view and makes it again in one transaction: `CREATE MATERIALIZED VIEW …
[WITH (…)] [TABLESPACE …] AS <query> WITH [NO] DATA`, then its indexes (not those of a constraint),
owner, comment and grants with their grant options. The batch asks first. It fails while another
object depends on the view, and is refused while the view has what a drop loses (`rebuild_loses`:
column privileges or comments, extended statistics, column statistics targets). An aggregate's
definition is read-only. The view replace carries the pending option changes. A function's `BEGIN
ATOMIC … END` body may hold `;`. `AS case` and `t.case` open no block in it, and only white space
may follow its `END`. A view's definition stays one statement with no `;`. Each definition runs as a
prepared statement (`Connection::execute_one`), so the server itself refuses a second command. A
type alias (`int` is `integer`, `float(p)` is `real` up to 24) and a typmod such as `numeric(10,2)`
do not count against the function's schema, name and identity arguments, which the text must keep. A
sequence that a column owns (`serial`, identity) takes its table's owner, so its Owner is read-only.
Privileges is one row of boxes per grantee, and *Add grantee* lists the roles that hold nothing. A
*Grant option* column, when on, grants every privilege the role will hold that lacks `WITH GRANT
OPTION`. Off takes back only a pending option. `PUBLIC` takes no grant option. As in the Tablespaces
panel, every edit is a pending change, and an edit back to the original removes it. The other
changes name the original name and run first. Then the rename runs, and the owner runs last against
the new name. The apply confirm also asks for a database that stops connections, a sequence value or
range change, a refresh `WITH NO DATA` and a replaced view or function definition. A database's
batch runs in the maintenance database (`postgres`, or `template1` for `postgres` itself).
Afterwards the host moves the connection back and closes that session: one on `template1` blocks
`CREATE DATABASE`. When a change fails because other sessions use the database, the strip offers
**Open Activity** and **Terminate the sessions**. The second reads the database's sessions with
`DbActivity`, less Kubiq's own, and a confirm names their pids. Yes sends one guarded
`DbSignalBackend` (`terminate`, `backend_start`, `database`) for each, so a pid that names another
session or database by then is left alone. A rename or a drop of a database or a schema is refused
while a panel or a table tab inside it has pending changes or an apply in flight. After the rename,
those panels and table tabs open again under the new name, on the same view (off screen they close).
After a drop, they close. Both fetch the explorer node that lists the object again. The explorer
lists no extension's relation (`pg_depend` `deptype = 'e'`). A database row offers *New database…*
and *New schema…*. Each asks for a name and shows the statement. *Create* sends one `DbAdminApply`:
`CREATE DATABASE` from the maintenance database, or `CREATE SCHEMA` in the database of the row.
Success opens the new object's panel. A failure stays in the question.

**Activity** is the first Admin row. It opens the admin tab on its **Activity page** (keyed
`dbactivity:<conn>`, `state/db/activity.rs`). The page polls `DbActivity` every 1, 2, 5, 10 or 30 s,
only while it is drawn, with one request in flight. Pause stops the poll. Its toolbar is a filter
field and two `kit::ToolStrip`s. The filter field shrinks first. Then the database picker and
**Hide idle** (left strip) and the interval picker, Pause and Refresh (right strip) move into their
More panels. It has four stat tiles with sparklines (sessions, TPS, blocks hit, temp, the
`db_chart_1..4` tokens, `kit::spark`) and the views Sessions, Locks and Prepared. TPS comes from two
samples of the same database. A tile shows its figure over its caption, each on one line, cut with
an ellipsis when narrow. The sparkline stands at its right. A tile is at least 200 px wide: the
tile row wraps to two by two, then to one tile in each row, before a tile gets narrower. A blocked row names its blocker (`prepared` for a prepared
transaction), and a row open for 60 s is marked. A request with no reply is given up after three
intervals (at least 30 s), or when the connection goes down. The Sessions, Locks and Prepared lists
are virtualised (`gpui::uniform_list`). The panel draws only the rows in view, so it shows every
row the poll returns. A secret in a query, other than the value of a `PASSWORD` keyword, shows as
typed (`G554`). **Cancel** and **Terminate** send `DbSignalBackend` behind a confirm. The host runs it on a
session of its own (`Key::Signal`), so it never waits behind the tree or a slow statement. That
session is closed after 60 s with no signal. It refuses the tree's session (`Key::Meta`), which
reads the panel. It carries the session's `backend_start`. Before it sends, the panel checks that
the latest round still lists that pid with that start. Kubiq's own session has no actions. **Ask
agent** opens a new agent with the read SQL server and the session's facts.

The detail strip's expand button shows the session's whole query read-only in the zoom dialog
(`ui::cells::zoom`): SQL highlighting, selection with Cmd+C, Copy all in the header. Esc, the ×
and an outside click close it.

**SQL Server has the same page** (`DbActivityTab::engine`). Its tiles read sessions, batch
requests per second, buffer cache hit and tempdb in use. It has no Prepared view and no Cancel:
its one signal is Terminate, which runs `KILL <pid>` behind the same confirm. In place of Prepared
it has **Top queries**: the 50 heaviest cached statements, ordered by total CPU, total duration,
total reads or executions (the *Order by* choice, default total CPU). A row shows the statement,
its database, the runs, the total and average CPU, duration and logical reads, and the last run.
The filter matches the statement and the database. A row's expand button, or a double click on
the row, shows the whole statement in the same zoom dialog, with the runs and the averages on its
facts line. The poll reads the list only while it is on screen (`DbActivity::top`), and a new
order drops the round in flight and reads again at once.

## The property read

A window asks `DbTableProps` on the connection's tree session. The host runs `Job::TableProps`: it
re-reads the stored record and answers `Unsupported` unless the connection is advanced (the switch
cannot be bypassed from a window), then calls `Connection::table_props`. Only the PostgreSQL driver
(`driver/postgres/props.rs`, PostgreSQL 13 to 18) and the SQL Server driver
(`driver/mssql/props.rs`, through `Connection::as_mssql`) read it, and every other engine answers
`Ok(None)`, which is also `Unsupported`. The table's `database` picks the session, as for `columns`.
The read is catalog queries only and unlogged: `pg_class`, `pg_attribute`, `pg_constraint`,
`pg_index`, `aclexplode(relacl)` (an empty `relacl` is `acldefault`), `pg_stat_user_tables` and
`pg_size_pretty`. A partitioned table has no `pg_stat_user_tables` row, so its counters are left
out. `TableProps::ddl` comes from the pure `pg::ddl::render_table`, in pgAdmin's layout. A
generated column is `STORED` or, with `PgColumn::generated_virtual` (PostgreSQL 18), `VIRTUAL`. A
partition's index made from its parent's index (`PgIndex::inherited`) is written `CREATE INDEX IF
NOT EXISTS`, because creating the partition makes it again. A column whose default calls `nextval` and
that owns the sequence (`PgColumn::owned_sequence`, `pg_depend` type `a`) gets `CREATE SEQUENCE`
before the table and `ALTER SEQUENCE … OWNED BY` after it. The `CREATE` writes the type, increment,
minimum, maximum, start, cache and cycle from `pg_sequence` (`PgOwnedSequence`). It has no `IF NOT
EXISTS`: a sequence of the same name makes the script fail.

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

## Changes and roles

**A change is a structure, never SQL.** A window sends `DbAdminApply` with an `AdminBatch`
(`kubiq-db/src/admin.rs`). Its `Pg` variant holds a `Vec<PgChange>`
(`kubiq-db/src/pg/change.rs`): table, column, constraint, index, privilege and role changes. The
interface renders the changes for its preview with `render(.., Render::Preview)`. The host renders
them again with `Render::Run` and runs the result, so the host stays the authority. SQL fragments (a
type, a default, a constraint body, an index predicate, a `USING`) must not be empty and must not
hold a `;`, a comment marker, a `$`, an `E'…'` string or an open quote outside quotes, nor a
backslash inside a string literal: the simple protocol runs every statement it is given. A privilege
must be in `acl::TABLE_PRIVILEGES_17` or be `ALL`. A server before 17 refuses `MAINTAIN`. A grantee is a `Grantee`: `Public` renders `PUBLIC`,
a `Role` is quoted verbatim, also one named `PUBLIC`. `quote_ident` quotes non-unreserved key words.
`quote_literal` writes a text with a backslash as `E'…'`, backslashes doubled.

**The transaction rule.** A batch runs between `BEGIN` and `COMMIT`, and the first failure rolls all
of it back. A `CONCURRENTLY` index change cannot run in a transaction, so it must be alone in its
batch (`validate_batch`, inside `render_batch`) and runs in autocommit. A statement may run for 15
minutes from a window (`ADMIN_TIMEOUT`). An agent's `timeout_ms` is one deadline for the whole
batch: each statement runs with the time that is left. When the time is gone, the host rolls the
transaction back and answers `Timeout` for the statement that would come next. `BEGIN` and `COMMIT`
get the time left, at least 5 s. A `COMMIT` that times out or loses the connection has an unknown
outcome, and the failure says so. The agent waits the deadline plus 10 s. A window's admin apply
keeps a timeout for each statement. `DbEditFailure.index` is the failing **change**.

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
`true` or `false`. `CREATE DATABASE`, `DROP DATABASE` and `ALTER DATABASE … SET TABLESPACE` run
alone. Before it runs a batch, the host reads the server version and refuses a change the version
cannot run (`gate_batch`, for example `DROP DATABASE … FORCE` on 13 and `LOCALE_PROVIDER` on 15).
A batch that holds a database-level change closes the connection's pooled sessions as the object
panel's batch does (`database_left`, `Connection::close_database`). An
agent batch with no `database` and a database-level change runs in its maintenance database
(`batch_database`). When `postgres` is missing or refuses the connection, the host tries
`template1`, unless the batch acts on `template1` or creates a database from it. `CreateDatabase`
takes `icu_rules` (PostgreSQL 16), `strategy` (`wal_log` or `file_copy`, PostgreSQL 15) and `oid`
(PostgreSQL 15, 16384 or more), and the version gate refuses each on an older server. A failure
that says other sessions use the database gets a hint (`failure_hint`) that points to the Activity
panel. A failure that says the change ran in the current database gets a hint to run it from
another database.

**DDL comments.** Every name in a `--` line of the reverse-engineered DDL passes
`ddl::comment_safe`: a line break or another control character becomes a visible escape, so a
name cannot end the comment. The database DDL names `TEMPLATE = template0`, as `pg_dump` does. The
DDL of an identity sequence has a comment that names its column instead of `OWNED BY`. The DDL of
an aggregate (`object_ddl`) is `CREATE AGGREGATE` with its functions, state type, initial
condition, moving-aggregate support, `SORTOP` and `PARALLEL`, and its grants and comment follow as
for a function (gaps: `G546`).

**Masking.** A role password is `RolePassword`. Its `Debug` prints no text. `Render::Preview` writes
`PASSWORD 'xxxxxx'`. `Render::Run` writes its SCRAM-SHA-256 verifier (`pg::scram`, a fresh salt), as
psql's `\password` does. For a change that `carries_secret`, the host logs and reports the preview
text, and `ExecOptions::secret` makes the driver log a placeholder. sqlx's own statement log is off.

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
`DbRoles` gate. A tablespace size that fails is empty. `DbRoles` and `DbAdminApply` run on the
window's tree session and have the same gate as `DbTableProps`. `DbAdminApply` also refuses a
read-only connection. An agent reaches the same code through `AgentDb::apply_changes`,
`AgentDb::roles` and `AgentDb::table_props` (`kubiq-host/src/db/agent.rs`), with access `rw`.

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
statement. A secret in any other place of a query is not found. `in_transaction` is an
idle-in-transaction state, or an active one with `xact_start < query_start`. At most 2 000 locks
come, and `locks_more` counts the rest. A lock of a prepared transaction has pid 0 and its `gid`.
The match is on the virtual transaction of the prepared transaction's own `transactionid` lock.
After a batch that `carries_secret`, the session runs `SELECT 1`, so the password is not last.

**SQL Server fills the same `PgActivity`** from its DMVs (`driver/mssql/activity.rs`), in three
queries. The sessions are `sys.dm_exec_sessions` with `is_user_process = 1`, joined to
`dm_exec_requests`, `dm_exec_connections` and the text of `dm_exec_sql_text`. A session with a
request is `active`, one with an open transaction is `idle in transaction`, and any other one is
`idle`. The wait is the request's `wait_type`, and `blocked_by` is its `blocking_session_id`.
`backend_start` is the `login_time`. The locks are `sys.dm_tran_locks` of other sessions, less the
shared database lock that every session holds, with the schema and name of an `OBJECT` lock. The
counters come from `sys.dm_os_performance_counters` and are server-wide: `transactions` is the
cumulative `Batch Requests/sec`, the hit share is `Buffer cache hit ratio` over its base, and
`temp_bytes` is the tempdb space allocated now. A database name narrows the sessions and the
locks only. The Prepared list stays empty. When the request carries `top` (a `TopSort`), a
fourth query (`top_sql`) reads `sys.dm_exec_query_stats` with the text of `dm_exec_sql_text`,
cut to the statement by `statement_start_offset` and `statement_end_offset`, and the database
from the plan's `dbid` attribute. It returns the `TOP 50` by the chosen total into
`PgActivity::top`, each text cut at 16 000 characters and redacted. The database name narrows it
too. PostgreSQL ignores `top`. The queries need `VIEW SERVER STATE`.

`DbSignalBackend` runs `guarded_signal_sql`: one statement that signals the pid only if it is a
client backend, not the session that runs it, not the `reader` pid when given, and started at
`backend_start` when given. The window's signal runs on `Key::Signal`, so its `reader` is the pid
of the window's `Key::Meta` session, which records it when an Activity round reads its own row
(`Origin::activity_pid`). An agent reads and signals on the same session, so it gives no `reader`.
`signal_outcome` turns any other target into a failure that names why. On SQL Server
`kill_sql` is one batch with the same checks (a user session, `login_time`, the database), then
`KILL <pid>`, and `kill_outcome` reads it. A cancel is refused: SQL Server cannot stop the query
of another session and keep the session. The reader and the session
that runs the statement get the same "this session" failure. The answer is `DbBackendSignaled`
with the server's boolean (`false`: no such pid). Both have the `DbRoles` gate, and the signal
also refuses a read-only connection. Agents reach them through `AgentDb::activity` and
`AgentDb::signal_backend` (access `rw`). `cancel_backend` and `terminate_backend` read the
activity when the agent files the write: the dialog names the target's user, application, database,
state and query, and the run carries its `backend_start`. A signal that has not started when the
agent's wait ends never runs (`jobs::Claim`). A session closed while it dials answers each queued
job with a failure.

## The engine-neutral wire and SQL Server

**A wire noun is engine-neutral, and its payload is an engine enum.** `kubiq_db::admin` holds
`AdminBatch`, `TableProps` and `Principals`, each with a `Pg` and an `Ms` variant. `DbAdminApply`
carries an `AdminBatch`, `DbTablePropsResult` a boxed `TableProps` and `DbRolesResult` a
`Principals`. `DbRoles` has `database?`: SQL Server reads the users and roles of that database,
else the configured one, and PostgreSQL ignores it. `engine_has_advanced(kind)` in
`kubiq_proto::db` says which engines have an advanced mode. `DbConnection::is_advanced` is the
switch, that test and not read-only.

**A capability gate says what each engine serves.** `kubiq_proto::db::AdminFeature` names a
feature of the mode: `TableProps`, `Principals`, `Apply`, `ObjectProps`, `Activity`, `Settings`,
`Tablespaces`, `Maintenance`, `Copy`, `Backup` and `Extensions`. `served_by(kind)` answers for an
engine, and `DbConnection::serves` answers for a connection. PostgreSQL serves all. SQL Server
serves `TableProps`, `Principals`, `Apply` and `Activity`. The other engines serve none. The host calls
`jobs::require_advanced(o, conn, feature)` before a job, and the maintenance, copy and utility
jobs call it too. A refusal names the engine and the feature. The interface asks the same gate:
the Admin group, the explorer menu (`DbMenuRow::PropsTable` offers a SQL Server table only
Properties) and every panel.

**The host serves SQL Server table properties, principals and apply** through
`Connection::as_mssql()`. `MsServer` is cached for each dial. The host refuses a server before
SQL Server 2017 unless it is Azure. `DbAdminApply` checks in this order: the gate, the same engine,
read-only, validation. Then it runs `apply_pg` or `apply_ms`. `apply_ms` runs the order's steps
through `MsSql::run_batch` under `XACT_ABORT`, and maps a failure to the index of its change. The
refusals read "The SQL Server advanced mode has no {label}." and "This engine has no advanced
mode.". `preview_changes` requires `engine`. A save that changes only the advanced switch keeps the
tab and the agent sessions and redials the meta, admin, utility and signal sessions.
`AgentConn.extensions` is true only on an advanced PostgreSQL connection. The kubiq-pg-admin tools
and Schema Diff in Studio refuse a non-PostgreSQL connection by name.

**The model** (`kubiq_db::mssql`, the reads in `driver/mssql/{props,principals}.rs`):

- No statement is `USE`. A name has three parts where allowed, else the step is
  `EXEC [db].sys.sp_executesql N'…'`. `sp_rename` and the property procedures run as `[db].sys.<proc>`.
- A description is `MS_Description`, written idempotently and dropped when cleared.
- Run order (`kubiq_db::mssql::change::phase`, public, and the interface orders by it): 0 Revoke,
  1 DropRoleMember, 2 DropServerRoleMember, 3 DropRole, 4 DropUser, 5 DropServerRole, 6 DropLogin,
  7 CreateLogin, AlterLogin, SetLoginEnabled and CreateServerRole, 8 AddServerRoleMember,
  9 CreateUser, AlterUser (no rename) and CreateRole, 10 AddRoleMember, 11 other table changes in
  the user's order, 12 Grant and Deny, 13 RenameColumn and RenameIndex, 14 RenameTable,
  15 RenameLogin and AlterUser rename. Every change names objects by their names before the batch.
- `run_batch` returns `MsBatchError`: `BeforeAny`, `Step` or `Commit`. One deadline covers the
  batch. A lost COMMIT reports an unknown outcome. A failure index `u32::MAX` names no change. The
  interface says "Batch failed before any change ran", "Batch failed at COMMIT, outcome unknown"
  or "Batch failed at COMMIT, rolled back".
- A cancelled resumable index is aborted with `ALTER INDEX … ABORT`. `AlterLogin.login_type`
  selects the options that apply. SPARSE refuses DEFAULT, identity, computed and NOT NULL.
  Hypothetical indexes are skipped. Memory-optimized indexes are scripted inline.
- Azure SQL Database (engine edition 5) has no logins, no server roles and no cross-database
  names (`check_server`). `MsPrincipals.logins_hidden` says so. `MsUser.orphan_known` is true only
  when every login is visible, and only then is a user orphaned.
- One transaction with `XACT_ABORT ON`. A resumable `CREATE INDEX` runs alone. `check_server` gates
  `ONLINE` (Enterprise, Developer, Azure) and `RESUMABLE` (2019 and later, Azure).
- `version::is_advanced` needs major 14 (2017) or Azure, because the catalog reads use
  `STRING_AGG`. Index usage and statistics properties fail softly. XML and spatial indexes are not
  scripted. An aggregate in a correlated subquery must not mix outer and inner columns (error 8124),
  so the index keys read the outer `i.type` through a derived table.
- A default is the constraint `DF_<table>_<column>`. `DropColumn` does not drop it, so the caller
  sends `SetColumnDefault { default: None }` first.
- The guard has a strict type grammar and balanced parentheses for an expression. A constraint
  definition follows a strict grammar for its kind, and nothing may follow it. An expression uses
  the same tokenizer.

**A SQL Server table draws its own views**: General, Columns, Constraints, Indexes, Permissions,
Statistics and SQL (`app/db/ms_props.rs`, `ui/db/ms_props.rs`, `state/db/ms_changes.rs`). Each edit
is an `MsChange` in `ms_batch`. The preview order is the run order. The SQL Server UI phase is the
host's run-order phase times 10 plus a table step. A change after a rename names the new name.

- General edits the name, the description and the owner. The first owner choice is "Schema owner".
- Columns edit the name, type, nullability, collation, default and description. Add also takes the
  identity seed and increment, a computed expression, persisted and sparse.
- A column default is the constraint `DF_<table>_<column>`. A changed default drops the old
  constraint and adds the new one. Dropping a column with a default first drops its `DF_`
  constraint as a separate pending change. A type change on a column with a default drops the
  default before and adds it after, under its original name. A type change to a non-character type
  clears the collation. The confirm names the indexes and constraints that use a dropped or altered
  column. Removing a pending change removes its companions (`AdminChange::companions`).
- Constraints offer Drop, Add (name, definition, NOCHECK) and Check on an untrusted one
  (`WITH CHECK CHECK CONSTRAINT`). A DEFAULT constraint has no Drop. An `AddConstraint` definition
  is free text, and a column rename in the same batch does not map it (`G561`).
- Indexes offer Rename (`sp_rename … 'INDEX'`), Drop and Add. A memory-optimized table offers no
  Create index. Drop is off for an index that a
  constraint owns. Add takes the keys, INCLUDE, the filter, the fill factor, unique, clustered and
  online.
- The Privileges tab is labelled **Permissions**. A cell cycles none, Grant, With grant, Deny. A deny
  or a revoke of a permission held with the grant option uses `CASCADE`. Going from With grant back
  to Grant is `REVOKE GRANT OPTION FOR … CASCADE`. Column permissions are listed read-only.
- Statistics shows the usage rows and the statistics objects. SQL shows the scripted DDL.

**The Logins and users panel** (`app/db/ms_roles.rs`, `ui/db/ms_roles.rs`,
`state/db/ms_principals.rs`) has a Server group (logins, server roles) and a Database group (the
users and roles of the connection's database). Each group has its own Add. A row can carry a
disabled, an orphaned or a drop mark. **Show built-in principals** lists the built-in ones. The
filter reads "Filter logins and users…". The explorer count is the non-built-in logins plus the users.

- A login detail shows the type, default database, enabled, password policy and expiration, a masked
  new password and the server roles.
- A user detail shows the login with an orphaned mark and "Map to login…", the default schema and
  the database roles.
- A role detail lists its members, with add and remove. The members of a fixed role edit. A fixed
  role is not dropped.
- The dialogs create SQL and Windows logins, users for a login or without one, and server and
  database roles. The Grant dialog only adds. A password is never trimmed. Dropping a role drops
  its members first.
- A password shows as `N'xxxxxx'` in the preview. The copied SQL holds only a comment.

No SQL Server code has run against a live server (`G403`). `live_advanced_mode` is `#[ignore]`d on
`DBX_TEST_MSSQL_URL`.

## Maintenance and jobs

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
scoped dispatch around the statement that catches those events. It forwards every other event, and
a `WARNING` or `ERROR` notice too, to the previous dispatch with `current_span`, so a span opened
around a job stays current. It rebuilds the callsite cache when it ends, so the global level does
not stay at `TRACE`. The severity comes from the event level, so `INFO` and `LOG` both read `INFO`.

Stop sends `DbJobCancel` (`Runs::cancel_job`). A queued job is marked and ends `Cancelled` without
`DbJobStarted`. A running job gets `pg_cancel_backend` from a side session, sent only while that
job still runs (`CancelHandle::cancel_if`), and sent again after 1 s if it still runs, for a Stop
that came before the statement reached the server. The jobs live in the window's memory (`state/db/jobs.rs`, at
most 5 000 lines each, the log names how many older lines it dropped). The list shows the
statement, the state and the time since the start. The log shows the statement, the notices, then
the result. One redraw loop per window runs while any project has a job queued or running. A
finished job raises a quiet notification. A job still running when its window closes ends on the
server on its own.

A PostgreSQL connection over TCP gets TCP keepalives after the connect: 60 seconds idle, then a
probe every 10 seconds, 6 probes. A dead network ends a waiting job in about two minutes.
`sqlx-postgres` 0.9 does not expose the socket, so the driver lists the open descriptors before
and after the connect, and takes a new connected TCP socket to the server's port. A Unix socket,
Windows and a tunnel's remote leg get none (`G556`).

An agent reaches the same runner through `run_maintenance` and `AgentDb::maintenance`. The tool
resolves the database when it files the write, so the confirm names it. All agents share one admin
session per connection (`Key::Admin(None, _)`), closed after `IDLE` like theirs. The reaper keeps
a session with a job queued or running, so the next job does not dial a second one. A busy
session with no job queued for `STUCK` (6 h plus `IDLE`) is closed. A job waits behind another
agent's, and that wait counts against its timeout. The report keeps the first 100 and the last 100
notices, with "… N lines omitted" between them.

## Backup and restore

A database row of an advanced connection has **Backup…** and **Restore…**. Each opens a dialog
(`ui/db/utility.rs`, `Layer::DbUtility`) with the file, the options of `pg_dump` or `pg_restore`,
the schema and table patterns, and the command line as a preview, password masked
(`PGPASSWORD=••••`). A backup proposes `backups/<database>.dump`, which follows the format. A
restore's preview takes a file whose name ends in `.sql` for a plain SQL script (`dump::by_name`),
and shows only Single transaction for it. A restore always asks with the danger confirm, which
names the target database. With Create database on, the confirm says that the database is dropped
(with Clean) and made again from the archive. When the dialog opens, the window sends
`DbUtilityTools`. The note under the title names the tool, its version and its path, or says the
tool is not found. The dialog gates its options on the lower of the tool's and the server's
version. A restore file, for the job and for `DbRestoreFile`, must be in the project's folder and
be a regular file or a directory archive (`utility::resolve_restore`). List contents sends
`DbRestoreFile` (the newest `pg_restore --list` found, one read for each window at a time). Each
entry has a check box, all ticked, and an unticked entry makes a restore of the ticked ones only
(`--use-list`, a list file in a private temporary folder). No entry ticked is refused. A restore
also selects functions, triggers and indexes by name, separated by `;`, as with tables. When the found
`psql` has no `\restrict`, a plain SQL file offers Open in SQL tab: the host reads the file (at
most 8 MiB) and the window opens it in a new SQL tab on the target database. With Create database,
the Database to create field starts with the archive's database name, when the contents were
listed, else with the selected database, and it is the job's target. A Statistics choice (the
tool's default, `--statistics`, `--no-statistics`, `--statistics-only`) needs `pg_dump` 18 for a
backup and a tool and server of 18 for an archive restore. Neither statistics flag goes with
schema only or data only, and `--statistics-only` not with a section. A plain SQL restore has none
(`G557`). Run sends `DbBackup` or `DbRestore` and the job shows in the Jobs panel. Run ends in
`AppState::start_db_utility` (`app/db/utility.rs`), which files the job, sends the message and
reveals the Jobs panel. An edition's panel starts a backup or a restore through the same method,
after its own confirm.

`kubiq_db::pg::dump` builds the argument lists. It is pure and tested without a server. Every gate
is checked against the lower of the tool's version and the server's (`--large-objects` 16, else
`--blobs`). `--jobs` goes only with the directory format. The database name goes in a conninfo
string (`--dbname "dbname='x'"`), so a name with `=` adds no option. The conninfo also carries
`sslmode` and the connection's `sslrootcert`, `sslcert`, `sslkey` and `connect_timeout`. The
password never goes on the command line. `pg_restore --create` connects through `postgres`
(`template1` when the target is `postgres`), because it drops and makes the target. A plain SQL
file runs as it is written, so `psql_args` refuses every `pg_restore` option but Single transaction.

The host (`db/utility.rs`) runs the job on the connection's utility session (`Key::Utility`), one
for each window and one for the agents. It is not the admin session of the maintenance, COPY and
admin-apply jobs, so a maintenance job does not wait behind a long backup. Two backups of one
window still run one after the other. The host searches the folders of the PostgreSQL tools
setting first (Settings, Databases, PostgreSQL tools: pairs `<major>=<folder>` separated by `;`,
the newest major first), then `PATH` and the platform's install folders. The setting is a host
setting (`HostSettings::pg_tool_dirs`), so a remote host uses its own. A folder that is not an
absolute path is ignored. The host reads each candidate's `--version`, kept for the binary's path
and modification time, and takes the first that fits. On Windows the tool starts with
`CREATE_NEW_PROCESS_GROUP` and `CREATE_NO_WINDOW` (`kubiq_cells::process::spawn_hidden`), so no
console window opens and a stop still ends the group. A `pg_dump` older than the server is
refused, with the version it needs. The tool connects with the config the session dialled, so an SSH tunnel's local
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
shows each one. The confirm keeps the archive's SHA-256. The run copies the archive into a private
temporary folder (mode 0700, the size plus 256 MiB free), checks the copy against that fingerprint
and restores from it. The job owns the folder until the tool ends, also after a timeout. The
command line names the agent's file. The host start removes `kubiq-db-*` folders older than 12 h.
With `create`, the call's `database` must be the archive's name, which the confirm names.

## Import and export

A table row of an advanced connection has **Import data…** and **Export data…**. A table tab's Data
view has **Import…** and **Export…** in its view strip. Each opens the **Import / Export dialog**
(`ui/db/copy.rs`, `Layer::DbCopy`): the file, the format (CSV, text, binary), the header line, the
delimiter, the columns, the NULL text and the encoding. An import adds "Skip rows that do not
convert" (`ON_ERROR ignore`, 17), the `DEFAULT` text (16) and the reject limit (18). An export in
CSV adds "Quote every value". The footer shows the statement `kubiq_db::pg::copy` renders, gated
on the server version like maintenance. The file is a path on the host's machine, typed as text,
and a relative path is in the project's folder (`<table>.csv` by default). The default follows a
change of format, and a `/` in the table's name becomes `_`. The window never opens it. The text
format offers the header line from PostgreSQL 15 only. CSV shows `QUOTE` and `ESCAPE` (one
character each). An import in CSV also shows `FORCE_NOT_NULL` and `FORCE_NULL`: column names
separated by commas, or `*` for every column (PostgreSQL 17). With *Skip rows that do not convert*
on, a PostgreSQL 17 server adds *Log verbosity*: `default`, `verbose`, and `silent` from
PostgreSQL 18. A query export is not offered (G558). The explorer offers *Export data…*, not
*Import data…*, on a view, a materialized view and a foreign table. Their export, and that of a
partitioned table, runs `COPY (SELECT <columns> FROM <view>) TO STDOUT`, every name quoted. The host
reads the kind (`to_regclass`), as for an agent's `export_table`. Each export runs read-only.

Run sends `DbCopy` and the job shows in the Jobs panel. The host (`db/copy.rs`) runs it on the
admin session, like a maintenance job. It reads or writes the file itself and streams it through
the driver's COPY protocol (`Connection::copy_in`, `copy_out`, on `sqlx-postgres`'s `copy_in_raw`
and `copy_out_raw`). No server-side path and no `psql` are involved, so a tunnel works the same. An
import is one `COPY` in autocommit: every row goes in, or none. With `ON_ERROR ignore`, a row that
does not convert is skipped and the others go in. The host captures the server's notices as a
maintenance job does: the Jobs panel shows them as job output, and an agent's report lists them
under *Server notices* (the first and the last when there are many). `ON_ERROR ignore` says how
many rows it skipped, and `LOG_VERBOSITY verbose` names each one. An export writes a new file
beside the target, `.<file>.<job>.part`, made with `create_new`, and renames it over the file only
on success. `DbJobProgress` gives the bytes, of the file's size on import, and the Jobs panel draws
a meter when the total is known. Stop is seen between two chunks, and it sends
`pg_cancel_backend` to the server's statement. An import then sends `CopyFail`. When the server failed the import first (a row it rejected), the driver closes
the session and the job fails as disconnected, because the session is out of step with the server.
The next job opens a new session. An export reads the rest of the stream, so the session stays
usable. Export is allowed on a read-only connection, import is not. The agents' `export_table` writes a new file only: a file that is
there, or a path under `.git`, is refused. `import_table` takes a SHA-256 hash of the file when the
agent asks. The run hashes the bytes as it sends them (`Copy::digest`). Another hash at the end
fails the import with `CopyFail`, so no row goes in: "the file changed after the confirm". No row
count: sqlx reads the `CommandComplete` tag that carries it and drops it. Gaps are `G558`.

## Related docs

- [DB mode](./workbench-db.md) — connections, the explorer, table and SQL tabs, the SQL MCP servers and their advanced tools
- [The plan analyzer](./workbench-db-plan.md) — the PostgreSQL plan tab and `*.pgplan.md`
- [Transport contract](../tech/transport-contract.md) — the database family
- [Decision register](../tech/decisions.md) — `D264` and `D265`
- [UI and design](../tech/ui-and-design.md) — the `db_*` and `db_chart_*` tokens
