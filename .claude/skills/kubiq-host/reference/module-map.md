# Every module in scope, and its surface

`crates/kubiq-host/src/lib.rs` is the index — its `//!` header lists every module with one line
each. This file covers the ones this skill owns. `agent.rs` and `conversation.rs` belong to
**kubiq-agents**; `remote.rs` to the hub/communication skill; `files/`, `search/`, `index/`, `nav/`,
`connectors/`, `git/`, `repos/` and `assist/` to their own. `db/` (behind the `db` feature) is the
database service: `mod.rs` `Db`, `store.rs`, `secrets.rs`, `session.rs`, `jobs.rs` — see
`_docs/features/workbench-db.md`. `api/` (behind the `api` feature) is the HTTP request service:
`mod.rs` `Api`, `store.rs`, `values.rs`, `secrets.rs`, `collection.rs`, `scope.rs`, `send.rs`,
`history.rs` — see `_docs/features/workbench-api.md`.

## `coordinator.rs` — the run loop (~3600 lines, the centre)

`pub fn start(host, root, projects, work, settings, pending)` spawns the thread named
`kubiq-coordinator` and is the only public item. Everything else is private to `Coordinator`.

### Constants

| Constant | Value | Why |
|---|---|---|
| `INITIAL_COLS` / `INITIAL_ROWS` | `80` / `24` | The harness must start before the emulator has bounds; `TerminalResize` corrects it a frame later |
| `CONVERSATION_POLL` | 500ms | A harness that ends on its own sets a flag and sends nothing, so the loop's wait is bounded while any conversation or clone is live |
| `SUGGEST_DEADLINE` | 60s | Generation cannot be interrupted, so this bounds the wait rather than the work |

### The state it holds

| Field | Is |
|---|---|
| `host: HostEnd` | The one end every client is read through, and every answer addressed on |
| `root: ConfigRoot` | The resolved config root and which of the four answers produced it |
| `projects`, `work`, `settings` | The catalogue, a project's tasks, the two settings layers (`Arc`, because flow threads write the same record). `settings.host()` reads the file; `settings.host_shared()` answers from a cache every write through `Settings` replaces, for reads made per request (the nav family's excludes) |
| `connectors`, `repos`, `agents`, `ai_providers`, `assist` | The service objects; each does its slow work on a thread of its own |
| `project_providers` | `tasksrc::projects::Projects`, the project providers. `collect_provider_asks` answers its calls into the catalogue and the missions on every turn, and `mission_changed` tells it that a step changed |
| `db: Db` | The database service (`db` feature): a session thread per table or SQL tab, an admin thread for the connection list; the family's messages go to `Db::handle`, `client_gone` drops a window's sessions |
| `catalogue: Arc<FileHarnessCache>` | The on-disk model/reasoning cache, keyed on the harness binary's version string (`D60`) |
| `files`, `git`, `search`, `index`, `nav` | Worker threads, `start()`ed in `new()` and alive for the process. `nav` is two: lookups, and references searches |
| `panes: HashMap<PaneId, Pty>` | The pseudo-terminals |
| `owners: HashMap<PaneId, ClientId>` | **The whole routing table.** Everything a pane emits goes to its owner; nobody else may drive it |
| `pane_projects: HashMap<PaneId, ProjectId>` | So a pane opening or closing changes the picker's count |
| `focused: HashMap<ClientId, PaneId>` | One focused pane *per window* — two windows have two, and neither is more focused |
| `watchers: HashMap<(ClientId, ProjectId), Watcher>` | One filesystem watch per window per open project |
| `conversations`, `conversation_owners`, `pending_conversations` | The agents skill's; the same two routing reasons as panes |
| `logins: HashMap<PaneId, PendingLogin>` | Whether an account's sign-in worked (`D194`) is only answerable once its process exits — the pending entry carries the harness, the account and its home |
| `active_searches`, `active_suggests`, `active_navs` | `Arc<AtomicBool>` cancel flags, doubling as "this is over" — the worker sets the flag on its way out. The next request reaps set entries; `active_navs` is also reaped every turn of the run loop (`reap_navs`) |
| `workspace_asks`, `agents_asks`, `code_asks` | Channels from the MCP listener's call threads to the run loop: `project-info`'s workspace tools and `kubiq-nav`'s scope ask, drained every turn (`collect_workspace_asks`, `collect_code_asks`) |
| `held_projects: HashMap<ClientId, Vec<ProjectId>>` | The projects each window holds (`ProjectsHeld`, `D325`). `watchers` knows only the one on screen |
| `digests: HashMap<AgentId, digest::Shared>` | What each conversation does now, for `kubiq-agents`. It outlives the process and goes with the conversation |
| `window_facts` | The session and the serving remotes of each window, from `ProjectsHeld`: what the host needs to start an agent for it |
| `crew: Crew` | The agents that work with other agents (`crew.rs`, `D326`): who started whom, each inbox, the cards that wait and the leases. `coordinator/crew.rs` runs the acts, `flush_mail` and `report_ended_turns` on each pass. `start_agent` is the one start, for `agent_start` and for a mission (`D327`) |
| `proposed`, `cross` | An agent over several projects (`coordinator/cross.rs`, `D328`): the projects that a window must still open or clone for one, and what runs an accepted call in another project. The table of what crosses is `mcp/cross.rs`: a read at once, a write with a card, data with a card also for a read (`D331`) |
| `started: Instant` | Uptime, measured from the coordinator's thread rather than from `main` |
| `agents_this_run: usize` | A counter, not a length: what it counts has gone |
| `usage: Option<Arc<Usage>>` | `None` when the database would not open — an unwritable root costs token history, never the session |
| `pending: Vec<Reply>` | What the catalogue wanted said before a window existed; delivered to the first attach |

### The methods worth knowing

| Method | Does |
|---|---|
| `run` | The loop. Wait → one event → `reap_conversations` → `register_clones` → `flush_due` |
| `dispatch` | The `match` over `Message`, family by family. Its `other` arm warns rather than dropping |
| `client_here` | Sends `HostInfo { config_root, is_default }`, then drains `pending` |
| `client_gone` | The deliberate teardown — see `runtime.md` |
| `owns` | The gate on every pane message |
| `answer` | `Vec<Reply>` → `To::Everyone` or `To::Client` |
| `sinks` | The two mailboxes a flow thread gets: the asker, and everyone |
| `stats` | One `HostStats` sampled here and now; usage read failures are a log line and empty rows |
| `spawn_workspace` | The spawn path, in order — below |
| `resolve_cwd` / `refuse_spawn` | Record lookup, `health::probe`, `files::path::resolve` of `rel_path`; a refusal re-probes when the folder itself was the reason |
| `pane_gone` | `agents.retire(pane_id)` (the run directory), `login_gone`, then `projects.pane_closed` |
| `watch_project` / `index_level` / `settle_index` | The watch and the index for one open project |
| `register_clones` | Drains finished clones into the catalogue — a clone's own thread cannot touch `Projects` |

### The spawn path, in order

`resolve_cwd` (record → `health::probe` → `rel_path`) → mint `PaneId` → `agent_type` or
`shells::default_program()` → `Agents::compose` when the library knows the type, else
`Program::plain` → `Composed::exec` → `pty::spawn` at 80×24 → **insert the owner** →
`forward_output` on a mailbox → `pty::reap` → `panes.insert` → `projects.pane_opened` →
`WorkspaceSpawned`. Every failure before the owner insert answers `PaneError` or `ProjectError`
and retires the run directory.

## `pty/mod.rs` — the only place a descriptor or a process lives

| Item | Is |
|---|---|
| `READ_CHUNK` | 8 KiB. Larger chunks mean fewer messages under a flood |
| `struct Pty` | `master`, `writer`, `killer` (the fallback where no process table can be read) and `tree` |
| `struct Program` | `program`, `args`, `env`, `env_remove`, `env_clear`. `Program::plain` is the shell case |
| `spawn(program, folder, cols, rows)` | Opens the pair, sets `TERM=xterm-256color` and `COLORTERM=truecolor` **before** the program's own env (so a confined run keeps its answer), spawns, **drops the slave**, takes the writer, and notes the child's pid and start time in a `stop::Tree` |
| `Pty::forward_output(pane_id, out, scan_links)` | The reader thread. `scan_links` is on only for a login pane. It reads to the end of the stream even when nobody is drawing the pane, so a stopping harness never blocks on a full terminal |
| `Pty::write` / `Pty::resize` | Keystrokes in; geometry to the kernel |
| `Pty::stop` / `Pty::close(after)` | Stop everything the pane started, on a thread. `close` keeps the pseudo-terminal open until then, drops it, and runs `after` |
| `stop.rs` | The process tree by pid and start time, the orphans by the `KUBIQ_PANE_RUN` value in their environment, the signals and `CLOSE_GRACE` (5 s). `kill_all` is for the quit and panic hooks |
| `reap(pane, pane_id, child, out)` | A thread that waits and sends `PaneExited { code }` once. `-1` when the wait itself failed |
| `command_for` (private) | A no-argument shell becomes a login shell via `new_default_prog` + `SHELL`; everything else is built plainly |
| `spawn_cwd` (private) | Strips Windows' `\\?\` and `\\?\UNC\` verbatim prefixes — file operations want them, `cmd.exe` refuses them as a working directory |

## `projects.rs` — the catalogue as the host runs it

| Item | Is |
|---|---|
| `SHARED_WORKAREA = "ui"` | The interface's own directory under the config root, belonging to no project |
| `DEBOUNCE = 400ms` | A panel drag fires continuously; preferences coalesce per scope. Long enough that a drag is one write, short enough that quitting straight after keeps it |
| `Projects::open` | Loads the catalogue; a corrupt file is preserved and reported through `pending` |
| `list` / `list_projects` / `records` / `record` | The projection and the `Reply` carrying it |
| `add` / `forget` / `update` / `locate` / `opened` / `refresh` | The project family. `forget` drops the record first and the directory second — `gc` collects a crash between the two |
| `workarea(id)` / `index_dir(id)` | The two reserved directories, both under `projects/<ulid>/local/` — the interface's and the host's, via `store::project_dir::ProjectData` |
| `point_ephemeral_at` / `sweep_ephemeral` | The one tree an ephemeral clone's folder may be deleted from (`D74`); swept once at startup |
| `get_preferences` / `set_preferences` / `next_due` / `flush_due` / `flush` | The debounce, driven by the run loop |
| `pane_opened` / `pane_closed` / `open_count` | The count only this half can know; `open_count` is a `stats()` reading |

Colour arrives from the interface — the palette is the interface's, so `add` and `update` take one
rather than choosing (`D31`).

## `store/`

Four traits in `store/mod.rs`, and two concrete types beside them:

| Trait / type | Durability rule |
|---|---|
| `ProjectStore` | The host's to parse and act on. Corrupt ⇒ preserved aside and reported |
| `TaskStore` | The catalogue's class, per project so per file. `load` returning `None` means *never written*, which is not the same as no tasks — the seeding rule turns on it |
| `PreferenceStore` | Opaque. The host stores a string it never reads; a failed write is a log line |
| `SettingsStore` | Two layers: `Ui` opaque, `Host` parsed (JSON on the wire, TOML on disk) — `D46` |
| `FileHarnessCache` (`store/harness.rs`) | A *cache*, not a catalogue: missing, corrupt or too-new loads as empty and the next probe rewrites it |
| `browser_history` (`store/browser_history.rs`) | A project's browsing history at `local/browser-history.json`, behind the worker in `browser.rs`: a file that will not parse is preserved aside, one from a newer Kubiq is read as empty and never overwritten |
| `Usage` (`store/usage.rs`) | A database, because it accumulates and is unbounded — `D78` |
| `HistoryTracks` (`history.rs`) | Kubiq's track of the harness conversations it ran, one file per project at `<config root>/harness-history/<project id>.json`, read on first use, keyed by harness and harness session id, at most 500 rows per project. A row keeps the launch options a resume restores, `grants` host-side only. Not collected when a conversation ends. `forget` deletes a project's file on `ForgetProject`. `open` splits the old single `harness-history.json` by project once and removes it. A file that will not parse is preserved aside. One from a newer Kubiq is read and never overwritten |

`StoreError` has four shapes, and the distinctions are load-bearing: `Io`, `Parse { preserved_as }`
(the file has already been moved aside), `UnknownVersion { found, supported }` (**not** corruption —
the file is left exactly as it is), and `NotDurable` (an earlier write failed; mutations still apply
in memory and the user is told once).

Versions: `CATALOGUE_VERSION`, `TASKS_VERSION`, `PREFERENCE_VERSION`, `SETTINGS_ENVELOPE_VERSION`
and `HARNESS_CACHE_VERSION` are all `1` today.

`store/memory.rs` is the fallback for an unwritable config root as well as the test double, which is
why every memory store carries `fail_writes`, `fail_load` and a `writes()` counter.

`store/usage.rs`: `HOUR = 3600`, `MINUTE = 60`, `MIGRATIONS` as a const array whose index is the
version (applied on `PRAGMA user_version`). `open` creates the file, sets WAL, migrates and empties
the minute table; `record`, `history(since)` and `this_run()` are the rest. Every dimension column is
`TEXT NOT NULL` with `''` as "not said" — SQLite treats two `NULL`s as distinct in a unique index,
so a nullable column would silently stop the accumulating upsert from accumulating.

## `work/`

| Item | Is |
|---|---|
| `Work` | Tasks (durable, per project, `tasks.toml`) plus `mocks`, `live` agents and `live_sessions` (invented or ephemeral, never written) |
| `Handle` | Cloneable `Arc<Mutex<Work>>` the coordinator and the MCP listener share (`D120`) |
| `open` / `forget` / `list` / `tasks` / `labels` / `create_label` | The work family's entry points, plus the list and tag helpers the MCP server uses |
| `create`, `update`, `move_task`, `assign`, `delete` | Task edits (`D40` — one infallible `UpdateTask`, with move and assign as their own messages) |
| `add_step`, `rename_step`, `remove_step`, `move_step`, `toggle_step`, `update_step` | Steps |
| `add_comment`, `add_window_comment` | Comments; the caller stamps `CommentAuthor` (`D121`). The second is for a window, and takes the name of a plugin (`D310`) |
| `assign_agent`, `send_to_agent` | Into the mock thread — nothing answers (`G52`) |
| `add_live_agent`, `remove_live_agent`, `live_agent_names` | The real agents, which sit in the same lists as the mocks (`G94`) |
| `sealed`, `warned` | A project whose file this build may not write; and telling the user once |
| `work/mock.rs` | `sessions()`, `tasks()`, `agents()` — five sessions and eleven agents behind **ULID literals**, because a seeded task points at a session id forever and a per-boot ULID would empty every session pill on the second run. Two projects therefore share mock ids (`G48`). `tasks()` is a *seed*: editing a row changes what a new project starts with, never what an existing one holds |

The whole shape is `D39`: the work is the host's, tasks are written down per project, and sessions
and agents stay its mocks.

## The small modules

| Module | Holds | Never holds |
|---|---|---|
| `tests/` | The test worker: `Tests` (one thread for each request and run), `run.rs` (a run through `exec::plan_for(Channel::Tests, …)` and `$SHELL -l -c`), `store.rs` (`tests.toml`, last run), `unit.rs`. The model is `crates/kubiq-test`  | A wait on the coordinator's thread |
| `notebook/` | The notebook worker (`D239`): `mod.rs` (the open documents, the run queue, save and the disk check, the clipboards, the widgets), `kernel.rs` and `zmtp.rs` (a local kernel), `server.rs` (a kernel on a Jupyter Server, feature `jupyter-server`; `server_none.rs` without it), `news.rs` (what the bound agent is told). The model is `crates/kubiq-notebook` | An async runtime, or a server's token in a log, an error or a file |
| `discovery/` | `Discoveries`, the host-owned draft (`local/discovery.json`), `draft.rs`, the section seam in `section.rs`  | A wait on the coordinator's thread |
| `figures/` | `Figures`, the figures each agent drew: `store.rs` (`sessions/<agent id>/figures/<fig id>.json`), `placing.rs` (where the pump puts each card in the transcript, a canvas too: `Feed`, `Cards`), `illustrator.rs` (the background agent that draws a brief: the queue, the attempts, the thread that drives it), the layout-engine seam `Registry`, and `formats()`: `html` only where `start_with` heard that the interface has an engine | A drawing: the `kubiq-figure` crate draws |
| `canvas/` | `Canvases`, the live page beside a conversation: `mod.rs` (the requests and the limits), `runs.rs` (the canvas agent's turns, its idle stop and its resume), `page.rs` (the tools of `kubiq-canvas-page`), `prompt.rs` and `templates/`, `store.rs` (`sessions/<agent id>/canvas/<can id>/`), `save.rs` (*Save to project*), `bundle.rs` (reads a pack) | Text of the page for the conversation's agent, or a wait on the coordinator's thread |
| `tasksrc/` | The project providers (`D301`): the `TaskProvider` and `Forge` traits, `Registry`, `rights.rs` (the only place a right is computed, `enforce` before each write), `wire.rs` (HTTP status to `Refusal`), `line.rs` (a gate and a line of changes for each `tasksrc.toml`), `store.rs` (`tasksrc.toml`, the `Tried` marks, `RemoteText`), `sync.rs`/`outbound.rs`/`service.rs` (copies in step), `github/`, `trello.rs`, `scenario.rs` (one story for every provider), and `projects/` (behind `git`): the service, its verbs, pull requests, `local/reviews.json` and the agent tools | A provider's name outside its module, a call to a provider on the coordinator's thread, a write that skips `rights::enforce` |
| `repos/lend.rs` | `is_own_host`, `credential`, `Lent`: a connection's token for git, for its own host only (`D305`) | A second rule for where a token goes |
| `shelf.rs` | `Shelf` and `Files`: one thread at a time has the files of an agent, and one worker does the disk work of the figures and the canvases in order | A lock held over disk work |
| `exec/` | The execution service, a process-wide `OnceLock` set by `install` before the coordinator starts. `ExecKind`, `Registry`, `plan_for`, `user.rs`, `store.rs` (`exec.toml`), `env.rs`  | A wait on the coordinator's thread |
| `config.rs` | `ConfigRoot { path, source }`, `RootSource` (`Flag` / `Env` / `Bootstrap(path)` / `Default`), `BOOTSTRAP = "kubiq.toml"`, `default_config_root`, `discover_bootstrap`, `resolve`, `resolve_from_env` | A second answer to a question a store already answers |
| `atomic.rs` | `write_atomic`, `write_atomic_with(mode)`, `preserve_aside(path, now)` | A write that is not temp-fsync-rename in the same directory |
| `reply.rs` | `Reply::Asker` / `Reply::Everyone`, `message`, `is_broadcast`, `into_message` | The bus itself |
| `gc.rs` | `orphans(root, keep)`, `collect(root, keep)` over `projects/<ulid>/` | A deletion of a directory whose name is not a ULID, or a run after a failed load |
| `health.rs` | `probe(path) -> ProjectHealth` — one `symlink_metadata`, so a broken link is `NotADirectory` (a fact) and not `Missing` (which would invite a Locate that cannot help) | A second stat per record at boot |
| `runners/` | `RunnerSource` (`id`, `discover(root)`), `Registry` (`with_defaults` = just, make, mise; `register` substitutes by id; `discover`), `RunnerTarget::into_tool`, `capture` bounded by `CLI_TIMEOUT` (2s, via `shells::locate`). The coordinator owns the cache (`discovered`), `scan_runners` and `collect_scans` | A store, a write to `ProjectRecord::tools`, or a call on the coordinator's thread |
| `shells.rs` | `CANDIDATES`, `EXTRA_DIRS`, `default_program`, `available`, `is_shell`, `repair_path` | A launcher for anything on disk — the set is fixed and bounded |
| `cli_shortcut.rs` | `handle(action)` over `Query` / `Install` / `Remove`; `MARKER = "kubiq-target:"`, `NAME` (`kubiq.cmd` on Windows) | A path parameter — nothing it exposes takes one |
| `shell_integration.rs` | `handle(action)` on `cli_shortcut`'s shape, behind `desktop`; on Windows three HKCU `Software\Classes` verbs marked `KubiqTarget`, elsewhere `supported: false` (`D198`) | A stored flag — the registry is read back every time |
| `links.rs` | `LinkScanner::new` / `feed`, `TAIL_CAP = 4 KiB`, `SEEN_CAP = 16` | A URL parser or a VT parser |
| `watch/mod.rs` | `Job { project_id, root, excludes, index, reply_to }`, `Watcher`, `start(job)`, `QUIET = 150ms`, `BOUND = 64` | An absolute path on the wire, or an opinion about what a reader redraws |
| `browser.rs` | The internal browser's host half: the history worker and `Commands`, the table an `kubiq-browser` call waits in (30s, `client_gone` releases a window's rows); the coordinator picks the window (`D224`) | A web view, or a window choice made anywhere but the coordinator |
| `spaces/` | The engines of the spaces, one for each window (`mod.rs`), and the work behind their powers: `connections.rs`, `secrets.rs`, `instances.rs` (the databases, stores and tabs to select), `tools.rs` (through `mcp::server::Desk`) and `agent_runs.rs` (own agents, `run_for_space` in `agent.rs`). `trace.rs` is the ring of messages that `space_devtools` reads. The engine checks each call first, in `kubiq-spaces/src/`. It also compiles the views of `ui.nsh` (`nsh.rs`, feature `nsh`) | An answer to a consent card or to a dialog of Kubiq |
| `mcp/` | One loopback listener (`D102`), `server::Desk` (the one dispatch of the handlers, for the listener and for the tools of a space, `D320`), `space_user.rs` (how a handler asks the user of a space: `confirm`, `site`, `selected`. `AgentFacts::space_user` is `None` for an agent. The ways of a space are `sql/space.rs`, `store/space.rs` and `browser/space.rs`, `D322`, `D323`), the catalogue (`test`, `project-info`, `manage-kubiq-tasks`, `use-task`, and `kubiq-browser` — `mcp/browser.rs`, twelve tools, in no default set, eight concurrent calls — and `kubiq-remote` — `mcp/remote.rs`, eight `remote_*` tools on the same shape, its `RemoteCalls` table keyed by `RemoteCallId`, injected by the coordinator for a `StartConversation.remote` launch (`D226`) — and `kubiq-nav` — `mcp/code_nav.rs`, `find_definition`, `find_references` and `project_symbols` for every hosted agent (`ALWAYS_MCPS`): a `CodeAsk` gets the agent folder's `nav::Scope` from the run loop, and the call's own thread runs `nav::lookup` / `nav::references::collect`), the registry (`AgentFacts.remote` is the bound remote), `kubiq-tests` (`mcp/testing.rs`, run and read a project's tests, short answers, a run attributed to the agent) and `kubiq-discovery` (`mcp/discovery.rs`, injected into a discovery's agent only, it proposes and never saves) and `kubiq-figure` (`mcp/figure.rs`, one tool, `draw_figure`, for every hosted agent unless `HostSettings::figures` is off; a format only a window draws is a `FigureRender` that waits in `browser::Commands`) and `kubiq-canvas` with `kubiq-canvas-page` (`mcp/canvas.rs`: the first for an agent in a chat while `HostSettings::canvas` is on, the second only for the agent that writes the page), and task tools that share `work::Handle` (`D120`); `mcp/sql/` is the `kubiq-sql-read`/`kubiq-sql-write` pair — `encode` (TOON), `blobs` (the `(agent, id)` cache), `confirm` (every write filed as a `PendingWrite`, armed as a confirm dialog and run by `Coordinator::settle_batch` on its own thread only after *Apply*, `D262`) and the tools over `db::AgentDb`, each call on its own thread, at most 8 (`D202`) | A round trip through the coordinator |

`shells::repair_path` is `D62`: a desktop-launched host asks the user's login shell for its `PATH`
once, with `-lic`, because the environment a Finder launch inherits is exactly the one that cannot
be trusted. `available()` checks `PATH`, that repaired `PATH` and `EXTRA_DIRS`, and always includes
`default_program()` whatever it is. `shells::user_path` is the ACP registry check's probe of the same
`PATH` (Unix `$SHELL -l -i -c` under `setsid`, read between markers; Windows PowerShell), and
`acp.rs` holds the registry check and adapter install jobs (five-minute timeout, each on its own
thread) and turns `HostSettings::acp_agents` into harnesses (`D213`). `gc::collect_conversations`
runs once at start on a thread of its own; a conversation's `restorable` flag keeps its run
directory until retention collects it (`D216`).

`cli_shortcut` writes a *script*, not a symlink (`D56`): on macOS it runs `open -a Kubiq.app` so
`kubiq .` reaches the running window through LaunchServices instead of starting a second application.

## Known gaps in this area

| Gap | Is |
|---|---|
| `G19`, `G60` | The session family is `SpawnWorkspace` / `WorkspaceSpawned` / `CloseWorkspace` and nothing else. `CreateSession`, `AttachToSession`, `ListSessions` and their records are in the transport contract and in no code |
| `G38` | `spawn_workspace` probes a folder and resolves a path on the coordinator's thread, which every pane's keystrokes pass through |
| `G46` | The catalogue, view state and tasks are written from the run loop, so a config root on a network mount blocks it |
| `G30` | Health is probed at load, on open and on request; the watch never re-probes the record |
| `G47` | The host answers work messages and never pushes one — nothing tells a window an agent moved on its own |
| `G48` | Mock session and agent ids are the same literals in every project |
| `G53` | `store/` is in no document's `code_anchors`, so a change to a trait or an on-disk format is told it owes nothing |
| `G94` | Live agents sit beside mock ones in the same list |
