---
id: feat-workbench-db-advanced
title: DB advanced mode — PostgreSQL administration
kind: feature
status: draft
summary: DB mode's PostgreSQL advanced mode — the table tab's property views and their pending batch, the Admin group and its Activity, Roles, Tablespaces and Settings panels, the object panels, maintenance and the Jobs panel, backup and restore, import and export, and the host's property read, `PgChange` rendering and job runners behind them.
read_when: you are changing an advanced PostgreSQL connection — a property view, the Pending strip, an Admin panel, an object panel, a maintenance, backup, restore, import or export job, a `PgChange`, or an advanced SQL MCP tool
updated: 2026-12-13
verified: 2026-11-10
code_anchors: [crates/kubiq/src/ext/db_admin.rs, crates/kubiq-host/src/db/reach.rs, crates/kubiq-db/src/pg/mod.rs, crates/kubiq-db/src/pg/ddl.rs, crates/kubiq-db/src/pg/acl.rs, crates/kubiq-db/src/pg/change.rs, crates/kubiq-db/src/pg/scram.rs, crates/kubiq-db/src/driver/postgres/props.rs, crates/kubiq/src/state/db/changes.rs, crates/kubiq/src/state/db/roles.rs, crates/kubiq/src/app/db/roles.rs, crates/kubiq/src/ui/db/roles.rs, crates/kubiq/src/app/db/table_props.rs, crates/kubiq/src/ui/db/table_edit.rs, crates/kubiq/src/ui/db/table_props.rs, crates/kubiq-db/src/pg/maintenance.rs, crates/kubiq-db/src/pg/version.rs, crates/kubiq-db/src/driver/postgres/notice.rs, crates/kubiq-host/src/db/maintenance.rs, crates/kubiq/src/state/db/maintenance.rs, crates/kubiq/src/state/db/jobs.rs, crates/kubiq/src/app/db/maintenance.rs, crates/kubiq/src/ui/db/maintenance.rs, crates/kubiq/src/ui/db/jobs.rs, crates/kubiq-db/src/pg/dump.rs, crates/kubiq-host/src/db/utility.rs, crates/kubiq-host/src/mcp/sql/utility.rs, crates/kubiq/src/state/db/utility.rs, crates/kubiq/src/app/db/utility.rs, crates/kubiq/src/ui/db/utility.rs, crates/kubiq-db/src/pg/copy.rs, crates/kubiq-db/src/driver/postgres/copy.rs, crates/kubiq-host/src/db/copy.rs, crates/kubiq-host/src/mcp/sql/copy.rs, crates/kubiq/src/state/db/copy.rs, crates/kubiq/src/app/db/copy.rs, crates/kubiq/src/ui/db/copy.rs, crates/kubiq-db/src/pg/objects.rs, crates/kubiq-db/src/driver/postgres/objects.rs, crates/kubiq/src/state/db/object.rs, crates/kubiq/src/app/db/object.rs, crates/kubiq/src/ui/db/object.rs]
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

## The property read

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

## Changes and roles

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

## Backup and restore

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

## Related docs

- [DB mode](./workbench-db.md) — connections, the explorer, table and SQL tabs, the SQL MCP servers and their advanced tools
- [The plan analyzer](./workbench-db-plan.md) — the PostgreSQL plan tab and `*.pgplan.md`
- [Transport contract](../tech/transport-contract.md) — the database family
- [Decision register](../tech/decisions.md) — `D264` and `D265`
- [UI and design](../tech/ui-and-design.md) — the `db_*` and `db_chart_*` tokens
