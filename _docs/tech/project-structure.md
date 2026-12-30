---
id: tech-structure
title: Project structure
kind: tech
status: current
summary: Every folder in the workspace, what belongs in it, what must never go in it, and the two crates' division of labour.
read_when: you are adding a file and are not certain where it goes, or you are new to the repository
updated: 2026-12-30
verified: 2026-12-29
code_anchors: [crates/kubiq-host/src/trust.rs, crates/kubiq-proto/src/browser.rs, crates/kubiq-host/src/browser.rs, crates/kubiq-host/src/mcp/browser.rs, crates/kubiq/src/app/browser.rs, Cargo.toml, crates/kubiq-host/src/store/usage.rs, crates/kubiq-host/src/store/project_dir.rs, crates/kubiq-host/src/kb/mod.rs, crates/kubiq-host/src/lib.rs, crates/kubiq/Cargo.toml, crates/kubiq-proto/Cargo.toml, crates/kubiq-host/Cargo.toml, crates/kubiq-app/Cargo.toml, crates/kubiq-drone/Cargo.toml, crates/kubiq-tunnel/Cargo.toml, vendor/gpui-terminal/Cargo.toml, _tools/icns.py]
depends_on: [tech-architecture]
review_cycle: quarterly
---

# Project structure

## The workspace

One Cargo workspace, eighteen crates of Kubiq's own, the harness-management library they embed, the
vendored third-party crates, and everything else is documentation or tooling.

| Path | Holds |
|---|---|
| `AGENTS.md` | the always-loaded preamble — read first |
| `CLAUDE.md` | one line: it includes AGENTS.md |
| `README.md` | the public face of the project |
| `Cargo.toml` | workspace manifest and the release agent definition |
| `Justfile` | every command anyone runs — see operations.md |
| `crates/kubiq-proto/` | the contract, the bus, the log sink |
| `crates/kubiq-host/` | the headless host: processes, pseudo-terminals, projects, the work |
| `crates/kubiq-db/` | the database engine: model, SQL analysis, edit rendering, drivers behind a feature |
| `crates/kubiq-store/` | the object-store engine: the driver spec and model, and behind a feature the S3, Azure Blob and SFTP drivers, a leaf |
| `crates/kubiq-http/` | the HTTP request engine: OpenCollection files, variables, masking, curl, and behind a feature the blocking client, a leaf |
| `crates/kubiq-md/` | the markdown engine: a source-ranged block table, a leaf with no GPUI |
| `crates/kubiq-code/` | the code engine: tree-sitter symbols from text, nested, a leaf with no GPUI |
| `crates/kubiq-test/` | the test engine: the test model, one adapter for each tool, the report parsers, a leaf |
| `crates/kubiq-draw/` | the drawing engine: one diagram model, Excalidraw and draw.io onto it, a leaf |
| `crates/kubiq-tunnel/` | forwarded ports over the tunnel channel: the mux, the window's listeners, the drone's dialer |
| `crates/kubiq-process/` | how a child with no screen starts: no console window on Windows, a leaf with no dependency |
| `crates/kubiq-cells/` | what the notebook and the runbook share: who made a change, how a run ended, staleness, a leaf |
| `crates/kubiq-notebook/` | the notebook engine: the `.ipynb` file, the live notebook, the Jupyter wire, a leaf |
| `crates/kubiq-runbook/` | the runbook engine: markdown cells, their graph and their run evidence, a leaf |
| `crates/kubiq-archify/` | the Archify engine: format, validation, layout, scene, SVG, a leaf |
| `crates/kubiq-figure/` | agent figures: the model, the checks and the layout of a picture an agent draws |
| `crates/kubiq-spaces/` | the engine of the spaces: scripts, surfaces, consent, packages, the author guide, a leaf |
| `crates/kubiq/` | the desktop interface (GPUI) |
| `crates/kubiq-app/` | the binary, the only thing that names both halves |
| `crates/kubiq-drone/` | the windowless binary that serves one machine over a byte stream |
| `crates/agent-manager/` | the harness-management library and its `am` CLI |
| `vendor/gpui-terminal/` | the terminal emulator component, vendored |
| `vendor/gpui/`, `vendor/gpui_*/` | the pinned GPUI crates, patched (`vendor/README.md`) |
| `assets/` | the logos the application icon is built from |
| `_docs/` | this library |
| `_tools/` | dev-only scripts, run through `just` |
| `refs/` | read-only checkouts of other projects, for reference |
| `target/` | build output |

Two conventions in that table are worth stating outright. A leading underscore means **not shipped**:
`_docs/` and `_tools/` exist for the people and agents working on Kubiq and are absent from any
build. And `refs/` is **read-only** — it holds other projects checked out for comparison, and
nothing in it is ever edited, imported, or treated as a claim about this tree.

## The config root

The tree above is the source. The other tree Kubiq owns is the **config root** it writes at runtime —
`~/.config/kubiq` unless a flag, `KUBIQ_CONFIG_DIR` or a `kubiq.toml` moves it, and this repository's
`kubiq.toml` points it at `_data/config` so a checkout never touches the catalogue a user works with
([`operations.md`](./operations.md) owns the resolution order). Nothing Kubiq remembers goes inside a
project's own folder — `D30` — with one exception the person creating a project chooses, which is
`.kubiq/` below.

```
<config root>/
├── projects.toml            the catalogue: one record per project
├── preferences.toml         the interface's own view blob, opaque to the host
├── ui-settings.toml         Ui-layer settings, opaque to the host
├── host-settings.toml       Host-layer settings, the host parses
├── updates.toml             the self-updater's choices: channel, auto check, auto download
├── updates/<version>/       a downloaded, verified update and the helper's staging — safe to delete
├── usage.db                 what the agents spent — not a cache: losing it loses history
├── harness-history/<project>.json   Kubiq's track of the harness conversations it ran in that
│                            project, with their launch options — kept after they end, deleted
│                            when the project is forgotten
├── exec.toml                this machine's execution model instances and channel defaults
├── cache/
│   └── harness-models.toml  each harness's model + reasoning-level answers, keyed on its own
│                            version string — a cache, not a catalogue: safe to delete
```

The tree goes on with the catalogue, the homes and the projects:

```
├── catalog/                 the harness catalogue the library resolves against
├── harness-templates/       template workspaces a run is provisioned from
├── accounts/                one identity per record: credential references, never material
├── harness-homes/<account>/<harness>/   the config home that identity's harness signs into (D194)
├── agent-definitions/       agent definitions — the composition a conversation starts from
├── kubiq-agent/             the folder of the system project, which the Kubiq agent runs in (`D329`)
├── runs/                    one live workspace per run, deleted when the run ends
├── sessions/                what a finished run left behind: its meta, and the harness's transcript
├── isol8/                   the sandbox's own state, managed homes among it
└── projects/
```

One project's data directory holds the shared half:

```
    └── <project ulid>/            a project's data directory
        ├── tasks/
        │   ├── tasks.toml         that project's tasks, the user's data
        │   ├── archive/           the archive pages, a hundred tasks each
        │   ├── boards.toml        the named boards: `[[board]]` id, name, enabled (T-360)
        │   └── boards/<slug>/     one named board: its own tasks.toml and archive/
        ├── kb.toml                that project's knowledge-base roots, the user's data
        ├── db.toml                that project's database connections — never a password
        ├── data.toml              that project's object-store connections (S3, Azure Blob, SFTP) — never a secret
        ├── tasksrc.toml           that project's providers, the links of its tasks and its linked branches — never a token
        ├── plans/                 one markdown plan per task that carries a level, and its sidecar
        ├── missions/<task ulid>/  one mission's documents: docs/, guidance included
        ├── wiki/                  knowledge-base pages the user wrote here
        ├── apis.toml              that project's API sources — no secret and no machine value
        ├── apis/                  the internal API collections, one folder for each source
        ├── tests.toml             that project's test configuration
        ├── agent-definitions/     that project's own agent definitions (D174)
```

And the derived half, under `local/`:

```
        └── local/                 everything one machine derives — never committed
            ├── view.toml          that project's view blob, opaque to the host
            ├── ui/                the interface's workarea — the host makes it and never looks in
            ├── index/             the host's file index, deleted rather than repaired
            ├── db-secrets.toml    that project's sealed database passwords, this machine's key
            ├── data-secrets.toml  that project's sealed object-store secret parts, under the database key
            ├── data-local.toml    the machine's part of an object-store connection: its SSH profile and Kubiq connection ids, its ambient choice
            ├── db-agents.toml     what agents may do with each database connection, this machine's
            ├── db-structure.sqlite    the structure each database connection last listed, a cache
            ├── reviews.json       this person's review drafts that are not published
            ├── queries/           the query store: this person's private query files, never committed
            ├── query-connections.toml   the connection each query file last ran on, a cache
            ├── kb/<root ulid>/    a cloned knowledge-base repository, re-fetchable
            ├── trust.toml         the fingerprints of the project layer this machine trusts
            ├── definition-logins/ the captured login of a project's agent definitions
            ├── api-values.toml    this machine's API variable values
            ├── api-secrets.toml   the sealed API secrets
            ├── api/history/       the API request history
            ├── runbooks/          what runbook runs left on this machine
            ├── tests/             what test runs left on this machine
            ├── discovery.json     the draft of a project discovery
            └── remote/<label>/    a drone-served project's agent scratch folder, one per remote (D226)
```

**A project's data directory is two groups, not a list** (`G356`, closed). The question that sorts
them is *would another person cloning this project want it?* — the shared half at the top, the
whole derived half under `local/`. `crates/kubiq-host/src/store/project_dir.rs`'s `ProjectData` is
the one place that knows which is which: no store joins a literal onto a project's directory, and
a new per-project file is placed by answering that question rather than by picking a level.

A tree written in the flat shape that came before — `tasks.toml`, `tasks-archive/`, `view.toml`,
`ui/`, `index/`, `kb/` all at the top — is moved into this one by `project_dir::migrate`, once, as
the catalogue loads and again the first time a store asks for a directory the catalogue did not
name. Each entry is a rename within the directory, so it is never in neither place; an entry whose
new name is taken is left where it is and logged rather than merged over, which is what
makes a half-migrated directory open rather than lose anything.

`cache/` holds answers the host could re-derive by asking a harness again, never anything the user
typed or a catalogue entry losing which would lose data — `harness-models.toml` is the one file in
it today. Losing the directory costs a re-probe on the next launch, nothing more, which is what
tells a future entry whether it belongs here or under `projects.toml`'s catalogue instead.

`usage.db` fails that test, which is why it sits at the top level beside the catalogue: a harness
cannot be asked what it spent last Tuesday, so the meter is the only record of it and deleting the
file destroys data rather than costing work. It is a database rather than a file because it
accumulates and is unbounded — `D78`, and
[`../features/stats.md`](../features/stats.md) for what is in it.

`local/kb/` is the one directory under a project that Kubiq fetches rather than the user writing: a
knowledge-base root cloned from a repository lands there and never inside the project's own folder,
on `D30`. Losing it costs a re-clone, which is what puts it under `local/` while `kb.toml` — the
list of roots, the user's data — stays on the shared side.

`local/db-secrets.toml` is `db.toml`'s counterpart for what must not be shared: the database
passwords, each sealed under a key that lives in this machine's keychain, so the file is useless
anywhere else and sits under the config root whatever the project's storage mode (`D201`). Forget
removes it with the project's directory.

`local/data-secrets.toml` does the same for the object-store connections (`D277`). It holds the
secret parts of each connection (an access key, an account key, a SAS token) as one sealed JSON
object, under the database family's key and with the associated data `kubiq-data:v1:`. The file
`data.toml` is the shared list, and `local/data-local.toml` holds the ids that name this machine's
SSH profiles and Kubiq connections. It also records `ambient = true` when this machine chose the
ambient credential: a shared `cred = "ambient"` alone reads unbound (`D291`). A temporary download lands in the project's `.kubiq-tmp/`
folder, which holds a `.gitignore` that ignores everything (`G584`).

`tasksrc.toml` is on the shared side, because a teammate wants the same project providers. Version 1
holds `bindings` (one for each provider), `links` (a task and its item), `branches` (an item and a
branch that a person linked) and `[work]` (the way of working and what the steps become). It names a
connection by its id and holds no token. An unknown key is kept on the next write (`D179`).

`local/reviews.json` holds the review drafts. A draft is one person's text until it is published, so
it stays on this machine.

`local/db-agents.toml` sits beside it, under the config root whatever the storage mode, for a
reason of its own: it says which connections an agent may read or write (`access`) and which it
gets by default, and in `.kubiq/` it would be inside the project's folder, where the agents it
governs work and could grant themselves access. Each connection's `description` is shared, in
`db.toml`. A connection the file does not name has no agent access.

A `projects/<ulid>/` with no record in the catalogue is collected at the next successful load, which
is what makes forgetting a project complete even after a crash halfway through it. The `local/ui/`
directory goes with it, and that is the only thing the host ever does to it: everything under it
is the interface's, is disposable, and is reached by the path on `ProjectSnapshot` rather than over
the bus — rule 6 in [`architecture.md`](./architecture.md).

## `.kubiq/` — a project that keeps its own data

`ProjectRecord::storage` names one of two modes, chosen in the creation panel and changed
afterwards only by the move below.
**Kubiq-managed** is the tree above and is what every project is unless it says otherwise.
**Project-managed** is `D173`'s exception to `D30`: the project's data lives in a `.kubiq/` folder
inside the project's own directory, so a team commits it and every clone arrives with it.

```
<project folder>/
└── .kubiq/
    ├── .gitignore        written once, and what keeps the per-machine half uncommitted
    ├── project.toml      the project's name and metadata, in the project itself
    ├── tasks/tasks.toml  that project's tasks — the same file, in the other tree
    └── local/            the derived half, if anything here has derived any
```

`.kubiq/` has the same layout as `projects/<ulid>/` above, and the split is the layout rather than a
list: everything tracked is at the top, everything derived is under `local/`, so `.gitignore` is

```
local/
*.bak.*
*.tmp
```

and where a future entry belongs is a lookup rather than a judgement. It is written when the folder
is made and never rewritten, so a user's own edit to it stands. Every store that writes to the
shared half resolves its directory through the pointer below, so all of it follows a
project-managed project into `.kubiq/`. A project an older build moved in part — the pointer
written, `kb.toml`, `wiki/`, `plans/` and the rest still under the config root — is finished on the
next load by `project_dir::migrate_project`, which moves each such entry unless `.kubiq/` exists
holds a non-empty one of that name, in which case both stay and the clash is logged. An agent
definition's captured login (the library's `<id>/base/<harness>/` overlay) is credential state and
never goes into `.kubiq/`: it lives in `<config root>/projects/<ulid>/local/definition-logins/`,
apart from the record, whichever mode the project is in.

**What this machine trusts of the project layer is beside it, never in `.kubiq/`** (`D230`).
`<config root>/projects/<ulid>/local/trust.toml` holds a SHA-256 fingerprint per project agent
definition and per project catalog MCP entry, keyed by id; a launch refuses a project definition
whose record does not match and omits a catalog MCP that does not (`crates/kubiq-host/src/trust.rs`).
It sits on the config-root side because `.kubiq/agent-definitions/` and `.kubiq/catalog/` are inside
the folder an agent can write — a store there would be one more thing the agent could rewrite.

A path a shared setting holds — a knowledge-base folder in `kb.toml`, a SQLite file in `db.toml`, a
project definition's write grant — is stored **relative to the project's folder** when it lies
inside it, with `/` separators, and resolved back to absolute on read, so a teammate's clone points
at its own checkout (`project_dir::relative_in` / `resolve_in`). A path outside the project, or a
`~`-prefixed one, is stored as typed. A path that differs from the project folder only by a symlink
(`/tmp` against `/private/tmp`) counts as inside. A linked workspace answers the main workspace's
folder, so the list reads the same from every workspace. An absolute in-project path written before this is rewritten
relative on its next save.

The project still gets its `<config root>/projects/<ulid>/` directory, holding one file the tree
above does not show — `storage.toml`, the pointer naming where the data went — and whatever has
not moved. That is deliberate: Forget and the orphan collector sweep the same
directory they always did, and `crates/kubiq-host/src/store/project_dir.rs`'s `ProjectDirs` resolves
a store's path through that pointer rather than handing every store a catalogue to read.
`project.toml` is the project's own copy of its name; the catalogue keeps one too, as the lookup a
picker draws without opening a folder that may be unmounted, and where the two disagree the
folder's copy wins and the catalogue is corrected on load.

Forget leaves `.kubiq/` alone. It is inside the user's tree and it is committed, so removing it
would be a change to their repository rather than to what Kubiq remembers.

### Moving a project between the two

`SetProjectStorage` moves an existing project's data either way — into `.kubiq/` or back under the
config root — and `project_dir::change_mode` is the whole of it. It is a migration, not a setting,
which is why it is its own message and why `UpdateProject` still cannot express it (`D31`). The one
surface that asks for it is project settings' "Project data" row, and because the move can be
refused that row waits for an answer rather than drawing the new mode — see
[`../features/workbench.md`](../features/workbench.md).

The order is the design:

1. **Copy** every entry of `project_dir::FOLLOWS` to the destination — the whole shared half:
   `project.toml`, `tasks/`, `tasksrc.toml`, `studio.toml`, `db.toml`, `kb.toml`, `apis.toml`,
   `apis/`, `tests.toml`, `plans/`, `missions/`, `wiki/`, `wikis/`, `agent-definitions/` and `catalog/`. Each of their stores
   resolves its directory through the pointer (`ProjectDirs`, or `ProjectData::resolved` for a
   store that holds only the config root), so a moved entry lands where its reader looks. An
   allow-list is the side that fails safely: an entry nobody named stays where it is.
2. **Rewrite or remove `storage.toml`.** This is the commit point, because the pointer is the only
   thing a store reads. A crash before it leaves the project working exactly where it was, with a
   destination nothing points at; a crash after leaves a copy at the source that is garbage, not
   data. There is no moment in which a store resolves a directory that does not hold the data.
3. **Remove the source.** Past the commit, so a failure here is a log line and a directory somebody
   can delete, never a failed move. Moving *out* of `.kubiq/` also removes the `.gitignore` and then
   the folder itself — but only when nothing is left in it but `local/`, because anything else in
   there is the user's.

**`local/` never moves.** It is what this machine derived — the view blob, the workarea, the index,
the caches, cloned knowledge bases — and the destination derives it again by being asked. Copying a
machine's index into a directory a team shares would be wrong even if it were free. Today it costs
the user nothing either way: the preference store, the workarea and the index all resolve under the
config root whichever mode the project is in, so view state survives a move that the Forget-and-add
workaround loses.

A destination that holds one of those entries — a `.kubiq/` cloned from a teammate — is
refused rather than merged into. So is a project with a pane or a live conversation running in it:
see [`transport-contract.md`](./transport-contract.md) for how the host knows.

`ProjectDirs`' memo of a pointer it has read lasts exactly as long as that file: three instances of
it live in the process — one in the task store, two in the task-source family — that no message
could reach to invalidate, so each re-reads once the pointer is gone. The check is on a file under
the config root rather than on the project's own folder, so an unmounted volume still resolves into
the `.kubiq/` it belongs in.

## `vendor/`

Third-party crates the workspace compiles from source because depending on them as published is not
possible. `vendor/README.md` lists them.

`vendor/gpui/` and `vendor/gpui_*/` are seven pinned GPUI crates (`0.3.0`), patched so
`Window::render_to_image` exists in normal builds on every platform (`D244`). They are **not**
workspace members: they replace the registry crates through `[patch.crates-io]` in the root
`Cargo.toml`, a table the Studio workspace repeats. The same rules as below apply — every change
carries a `kubiq-vendor:` comment, `vendor/patches/` holds the diff against the registry copy, and
`vendor/README.md` says how to reapply it on a GPUI bump.

`vendor/gpui-terminal/` is the terminal emulator a pane is drawn by: it parses VT with
`alacritty_terminal` and takes any `Read`/`Write` pair, which is what lets a pane be handed a bus
endpoint rather than a pseudo-terminal. It is a copy of an upstream project, not Kubiq's own code,
and the rules that follow from that are the whole point of the folder:

- **Keep it close to upstream.** A change here is either a rebase onto a newer upstream revision, or
  a minimal patch that upstream's version cannot carry — the crate is vendored because upstream
  is written against an older `gpui` release than the one Kubiq names (`=0.3.0`).
- **Record every divergence.** `vendor/gpui-terminal/README.md` names the upstream revision, the
  licence, and each file that differs and why. A rebase reapplies exactly that list, so a patch
  missing from it is a patch the next rebase drops.
- **Never Kubiq's own code.** No `AppState`, no theme token, no message type. Anything Kubiq wants
  from the emulator is passed in as configuration or a callback; anything Kubiq wants to add on top
  belongs in `crates/kubiq/src/ui/`.

## The two crates

The division is sharp and worth learning before touching either.

| | `crates/kubiq` | `crates/agent-manager` |
|---|---|---|
| Is | The application | A library, plus a CLI over it |
| Owns | Windows, panes, terminals, layout, focus, process supervision | Composing a harness run: skills, MCP servers, accounts, ephemeral config |
| Knows about | Terminals and the harnesses it hosts | Harnesses and their configuration surfaces |
| Depends on | GPUI, `gpui-terminal`, `portable-pty` | No UI, no terminal emulation |
| Documented in | `_docs/` — this library | `crates/agent-manager/_docs/` — its own |

The dependency runs one way: the application embeds the library. The library has no idea Kubiq
exists. That is what lets the same composition logic serve the terminal and the window, and it is
the reason `agent-manager` builds with `--no-default-features` — the application needs the core, not
the CLI or the TUI. The boundary in detail is in [`agent-manager.md`](./agent-manager.md).

`kubiq-host` itself carries a matching split, in `crates/kubiq-host/Cargo.toml`'s `[features]` table:
features that gate a slice of its module tree and the dependencies only that slice needs, plus
`full` — what `default` turns on — which is `git`, `index`, `harness`, `listener`, `desktop`, `db`,
`share`, `data` and `api`, and what `coordinator` needs. `elk` and `assist-apple` are outside `full`,
and `kubiq-app` turns them on. An
ordinary `cargo build` is unaffected; the split exists for a lean embedder that wants the pseudo-terminal, file and machine-facts core without the rest. `crates/kubiq-drone` is that embedder — a
windowless binary Kubiq puts on another machine, serving its terminal, files, search and facts over
one duplex byte stream. It depends on `kubiq-host` with `--no-default-features` and on `kubiq-proto`,
never on `crates/kubiq`, and [`../features/drone.md`](../features/drone.md) is what it does.

| Feature | Gates | Dependencies |
|---|---|---|
| `git` | `git/`, `repos/`, `files/diff.rs` | `git2`, `similar` |
| `index` | `index/` (the full-text index and the symbol table), `nav/`, and the `Job.index` field in `search/` and `watch/` | `tantivy`, `kubiq-code` |
| `harness` | `agent`, `conversation`, `conversation_record`, `gc`, `quota`, `mcp`, `assist`, `cli_shortcut`, `work`, `store/usage.rs`, `plan::service` (`Plans`, `Handle`, `Target`, `Saver` — checks a task's level through `work`) | `agent-manager`, `rusqlite` |
| `listener` | `remote`, `connectors`, `web_assets` | `rustls` and its certificate crates, `tiny_http`, `ureq`, `rand` |
| `desktop` | `notifications`, `shell_integration` (beside `cli_shortcut`: *Open in Kubiq* on Explorer's right-click menu, through per-user registry keys), and deleting to the platform's trash | `notify-rust`, `trash`, `winreg` (Windows only) |
| `db` | `db/` (turns on `harness` and `listener`) | `kubiq-db`, `ring`, `base64`, `rustls` |
| `data` | the object-store drivers of `data/` (turns on `db`) | `kubiq-store/drivers` |
| `api` | `api/` (turns on `db`) | `kubiq-http` |
| `share` | `share/` (turns on `harness` and `listener`) | `tungstenite`, `zip`, `ring`, `base64` |

**`harness` and `listener` are not independently buildable, whatever the table above suggests**
(T-235). Each gate is *written* as if its feature stood alone, but the lib does not compile with
only one of the pair on: `connectors/store.rs` names `agent_manager`, and so needs `harness` even
though `connectors` sits behind `listener`; `assist/` names `crate::connectors`, and so needs
`listener` even though `assist` sits behind `harness`. The configurations this crate really builds
in are nothing, `git`, `index`, `desktop`, the `harness` + `listener` pair and the features that turn
that pair on, and `full` — and a
`[[test]]` naming a module behind either half of that pair has to require **both**, which is why
`tasksrc_sync` and `tasksrc_outbound` do. The `[features]` table in `crates/kubiq-host/Cargo.toml`
carries the same warning; untangling it is not filed as work.

`coordinator` itself is gated on `full`, because it needs all of them. `links` is deliberately **not**
gated — a byte scanner with no dependency of its own, gating it would fork `pty`'s read loop for a
crate it never pulls in. What stays in every build: `pty/`, `files/` minus `diff.rs`, `browse`,
`path`, `host_path`, `shells`, `host_meta`, `watch/`, `search/`, `projects`, `health`, `config`,
`atomic`, `store/` minus `usage.rs`, `reply`, `links`, `environment`, `plan::blocks`, `plan::lines`,
`plan::provenance` — a plan sidecar's block matcher and provenance layer read and write with no
dependency on `work`, so its format stays readable without the `harness` feature. A `Diff` request without `git`
and a `Trash` path operation without `desktop` each answer `FileError::Failed` naming what the build
lacks, rather than going unanswered. `just relay` builds this lean configuration and checks that
no gated crate that it names reached its tree — [`operations.md`](./operations.md) owns the
recipe.

`crates/kubiq` carries two features of its own. `html-figures`, in its `default`, pulls in the
`takumi` HTML renderer for agent figures. `quickjs` pulls in `rquickjs` (the package `quickjs-jit`, `D341`) — the embedded
interpreter behind the kitchen sink's script page — and a `[[test]]` target that requires it, so a
build without the feature compiles no test that needs an interpreter. It is **not** in that
crate's `default`: `crates/kubiq-app` turns it on, so the one manifest that names both halves is
the one place it is switched off — asked for weakly, `kubiq?/quickjs` (`D162`), so naming it on a
headless build does not drag the interface crate back in. A build against `crates/kubiq` (the `ui`
feature on) with `quickjs` off is a complete Kubiq with no C interpreter in the process, and the
script page reads correctly against that — it says the build carries none. `kubiq-app`'s own `ui`
feature (`D162`) is the coarser switch, gating `crates/kubiq` itself: off, the process is the
headless build `operations.md` describes, with no script page and no interpreter question to ask. The facade's `validate` and `transpile` go through `oxc`, an ungated dependency of
`crates/kubiq` — pure Rust, no C, and a parse rather than an evaluation — so a build with no
interpreter still syntax-checks a buffer and still compiles TypeScript to JavaScript. `D127` is the
interpreter and its cost, `D128` the front end in front of it.

## Inside Kubiq's crates

Module by module, and what must never appear in each. The generated tree, with every file, is in
[`code-map.md`](./code-map.md). Which crate a module sits in is itself the first rule: the
interface does not depend on the host, so a module in the wrong crate does not compile.

| Path | Holds | Never holds |
|---|---|---|
| `kubiq-proto/src/messages.rs` | The transport contract enum and its payload records | Anything that fails to serialise |
| `kubiq-proto/src/settings.rs` | Which half owns a settings blob, and the host's own record | A Ui-layer field |
| `kubiq-proto/src/ids.rs` | The contract's id newtypes, and the one generator behind them | A second id scheme |
| `kubiq-proto/src/bus.rs` | The hub, a client's end of it, and a pane's `Read`/`Write` byte-stream ends | A pane's contents, a descriptor, or any knowledge of what the bytes mean |
| `kubiq-proto/src/wire.rs` | The socket wire format — a length-prefixed MessagePack frame, via `rmp-serde` — that a later network pump drives over `bus::detached()`'s endpoints | A socket, a thread, or any notion of a connection |
| `kubiq-proto/src/log.rs` | The process-wide sink every subsystem writes to | Anything either half has to be handed |
| `kubiq-proto/src/blocks.rs` | The mdast walk that splits a markdown document into annotatable blocks — shared logic rather than a message, because the host's index and the window's optimistic cache must split a document identically and neither half may depend on the other (`D163`) | A block id, a sidecar, or anything about what an annotation *says* |
| `kubiq-proto/src/repos.rs` | A remote repository, a clone's request, its stages and its errors, and the one repository-URL parser both halves call | A token, a credential, or a `git2` type |
| `kubiq-proto/src/browser.rs` | The browser records: `BrowserCmd`, `BrowserContentFormat`, `BrowserHistoryEntry` and the history and timeout constants | A webview type, or a reply's JSON shape beyond the command it answers |
| `kubiq-proto/src/git.rs` | A project's repository as it crosses the bus: overview, working-tree map, errors | A `git2` type, a path on disk |
| `kubiq-proto/src/drone/` | The generated manifest of cross-built drone binaries, the `uname -sm` → triple map, the local cache path and the hash verifier — here rather than in `kubiq-host` because `crates/kubiq` shells to `ssh` itself and cannot name that crate | A signature, a fetch, or a path on a remote machine |
| `kubiq-host/src/coordinator.rs` | Spawn, supervise and reap harness processes; answer the bus | Rendering, layout, colour |
| `kubiq-host/src/remote.rs` | The listener that lets a UI on another machine attach: an accept thread, a thread per connection, a token handshake over HTTP, then raw `wire` frames onto an ordinary `Hub::connect()` client | A special case for any message family, TLS, or a second kind of client |
| `kubiq-host/src/git/` | A project's repository, observed and written off the coordinator's thread | A write that nobody asked for: a status walk leaves the index stat cache alone |
| `kubiq-host/src/repos/` | Listing a remote's repositories, and cloning one into a folder, on a thread of its own per clone | A read of an existing repository — that is `git/` — or a write into one |
| `kubiq-host/src/repos/lend.rs` | The token of a connection as a git credential, for the connection's own host only (`D305`) | A second rule for where a token goes |
| `kubiq-host/src/tasksrc/` | The project providers: `mod.rs` (the `TaskProvider` trait, the `Registry`), `forge.rs` (the `Forge` trait), `rights.rs`, `wire.rs` (the HTTP path), `line.rs`, `store.rs` (`tasksrc.toml`), `sync.rs`, `outbound.rs` and `service.rs` (the copies), `github/`, `trello.rs`, and `projects/` (the service: lists, verbs, pull requests, drafts, agent tools) | A provider's name outside its own module, a provider call on the coordinator's thread, or a git call outside `projects/` |
| `kubiq-proto/src/providers.rs` | The records of the project provider family: requests, events, rights, refusals, items, pull requests and drafts | A text for one provider, or a token |
| `kubiq-db/src/` | The database engine: `model.rs`/`plan.rs` (the types the wire carries), `conn.rs` with `conn/databricks.rs`, `conn/mongo.rs` and `conn/cosmos.rs`, `doc.rs` (the document model), `value.rs`, `sql.rs`, `edit.rs`, and, behind the `drivers` feature, `driver/` — the five relational engines (Databricks over REST), the `DocConnection` trait (`doc.rs`) and the MongoDB (official sync driver) and Cosmos DB NoSQL (REST) drivers | A GPUI type, a Kubiq crate, or a driver outside `driver/` |
| `kubiq-md/src/` | The markdown engine: `build.rs` (the block table), `find.rs`, `autolink.rs`; every block carries its source byte range | A GPUI type or a Kubiq crate |
| `kubiq-code/src/` | The code engine: `lib.rs` — `extract` (definitions with `end_line`, `parent`, `depth`), `enclosing`, `symbol_at`, the grammar table; `project.rs` — `symbols` (with containers), `supertypes`, `classify` (an occurrence as `Definition`, `Reference` or `Text`), which the host's symbol table and references search call; `queries/markdown/tags.scm` (the headings query) | A GPUI type or a Kubiq crate |
| `kubiq-proto/src/nav.rs` | The nav family's records: `NavTarget`, `NavHit`, `NavRole`, `SymbolKind`, `KindHint` | A parser type, or a path that is not project-relative |
| `kubiq-host/src/index/symbols.rs` | The symbol table the `full` level keeps: `Table` (by file, by name, by type), `FileSyms::of` (one parse), `score` (the symbol list's order). In memory, written only by the index thread | A write to disk, or a parse on the coordinator's thread |
| `kubiq-host/src/nav/` | Code navigation's worker, two threads: `lookup.rs` (definitions — kind preference, receiver narrowing, ranking — and the symbol list), `references.rs` (a whole-word search classified by `kubiq-code`), `files.rs` (the files that contain a name: index candidates or the walk). Behind `index` | A message family of its own beyond the nav family, or a call on the coordinator's thread |
| `kubiq-test/src/` | The test engine (`D272`): `lib.rs` (the model), `adapter.rs` and `adapters/` (one adapter for each tool and the `Registry`), `parse/` (the closed report parsers), `tree.rs` (discovery merged with results), `shell.rs` (the command text) | A GPUI type, a Kubiq crate or a process |
| `kubiq-host/src/tests/` | A project's tests on the host: `mod.rs` (`Tests`, one thread for each request and each run), `run.rs` (the run through `exec::plan_for` and the login shell, `D273`), `store.rs` (`tests.toml`, the last run), `unit.rs` | A parse of a report that `kubiq-test` owns, or a call on the coordinator's thread |
| `kubiq-host/src/discovery/` | Project discovery (`D274`): `mod.rs` (`Discoveries`, Start, Try, Save), `draft.rs` (propose, decide, accepted items), `section.rs` (the section seam and the tests section) | A write before Save, or a decision that the agent makes |
| `kubiq-host/src/exec/` | The execution model (`D275`): `mod.rs` (`ExecKind`, `Registry`, the `install` service and `plan_for`), `user.rs` (the `user` kind), `store.rs` (`exec.toml`), `env.rs` (the environment layers) | A launch that skips `plan_for` for a channel it governs |
| `kubiq-host/src/mcp/testing.rs`, `mcp/discovery.rs` | The `kubiq-tests` server (run, results, cancel) and the `kubiq-discovery` server (propose, withdraw, note, done) | A tool that saves a discovery |
| `kubiq-http/src/` | The HTTP request engine: OpenCollection files, variables, masking, curl, and behind `client` the blocking client | A GPUI type or a Kubiq crate |
| `kubiq-process/src/` | `command` and `no_window` for a child that has no screen (`D349`) | A process group, a pane or a dependency |
| `kubiq-cells/src/` | The shared layer of the cell documents: `Origin`, `RunStatus`, `RunMarks`, `CellDocument`, and behind `process` the process control | A common document type |
| `kubiq-notebook/src/` | The notebook engine: the `.ipynb` file, the live notebook, outputs, the Jupyter wire | A GPUI type, another Kubiq crate than `kubiq-cells`, or I/O |
| `kubiq-runbook/src/` | The runbook engine: format, model, lint, graph, evidence, and behind `service` the worker | A GPUI type or a stored derived state |
| `kubiq-archify/src/` | The Archify engine: format, validation, layout, scene, SVG | A GPUI type, a process, a socket or a window |
| `kubiq-figure/src/` | Agent figures: the model the wire holds, the page and A2UI checks, the time limit, and behind `draw` the layout | A GPUI type |
| `kubiq-spaces/src/` | The spaces (`D312`): the messages, the manifest, the scopes and the manifest check, and behind `engine` the runtime, its worker process, the powers, the tests and the packages. `guide/`, `sdk/` and `showcases/` are compiled in | A GPUI type or another Kubiq crate |
| `kubiq-host/src/spaces/`, `mcp/spaces.rs` | One engine for each window, the project folders and rules it asks for, and the `kubiq-spaces` tools | An answer to a consent card |
| `kubiq-draw/src/` | The drawing engine (`D222`): `model.rs` (the group tree a painter walks), `excalidraw.rs` (the scene parser and its stacking order), `drawio.rs` (mxGraph, compressed and multi-page), `bounded.rs` (both of them with limits, for a source an agent wrote), `svg.rs` (a drawing as SVG markup), `xml.rs` (how deep an XML text nests, asked before a parser that recurses), `colour.rs`, `codec.rs` | A GPUI type, a Kubiq crate, or a theme colour |
| `kubiq-tunnel/src/` | Forwarded ports (`D227`) over any `Read`/`Write` duplex, std threads: `mux.rs` (the multiplexer, its credit and in-flight cap), `rate.rs` (the link's token bucket), `local.rs` (`TunnelManager`, the window's loopback listeners and their status), `remote.rs` (`serve` and its `AllowList`, the drone's dialer), `http.rs` (the HTTP kind's rewrites, both directions: `Host`, the host-bearing headers, response bodies), `tls.rs` (`upstream_tls`), `pipe.rs` (a socket spliced to a stream). Depends on `kubiq-proto` only | A GPUI type, a host or drone type, a carrier's channel setup, or a `Message` |
| `kubiq-store/src/` | The object-store engine: `spec.rs` (`DriverSpec`, `AuthKind`, `FieldSpec`), `model.rs` (`ObjectStore`, `Listing`, `StoreError`), `cred.rs` (`Credential`, `TokenSource`, `Transport`), and, behind the `drivers` feature, `driver/` — S3 and Azure Blob over blocking `ureq` REST, and SFTP v3 over a piped `ssh` | A GPUI type, a Kubiq crate, or an async runtime |
| `kubiq-host/src/data/` | A project's object stores, host side: `mod.rs`'s `Data` service, `registry.rs` (the drivers by id, always compiled), `store.rs` (`data.toml`, `data-local.toml`), `secrets.rs` (the sealed parts), `cred.rs` (the only reader of a secret: a credential reference becomes a driver `Credential`), `session.rs` (a worker per connection, the read-only gate, the transfers), behind the `data` feature | A call on the coordinator's thread, a secret sent to the interface |
| `kubiq-host/src/db/` | A project's databases, host side: `mod.rs`'s `Db` service, `store.rs` (`db.toml`), `secrets.rs` (the sealed passwords), `session.rs` (a worker thread per tab) and `jobs.rs` (each message as a job, the read-only layers) and `docs.rs` (a document session's jobs and its read-only gate), behind the `db` feature | A call on the coordinator's thread, a decrypted password sent to the interface |
| `kubiq-host/src/kb/` | A project's knowledge-base roots: `mod.rs`'s `Kb` holds the list (one TOML file per project, in `store.rs`) and derives each root's state; `sync.rs` fetches or refreshes a git root on a thread of its own, behind `git`. Listing and reading still run on `files/`'s worker | A project's own tree — that is `files/` — or a second implementation of the glob `KbRoot::admits` is |
| `kubiq-host/src/files/browse.rs` | Listing one absolute directory on the host's own filesystem before any project exists — the host browse family's worker logic, with its own 2,000-entry ceiling independent of the file family's | A project-relative path, or the containment `path.rs` enforces once a project's root is known |
| `kubiq-host/src/host_path.rs` | Absolute host paths as they cross the wire: stripping the verbatim prefix for display and normalising separators before a filesystem call, on every platform by doing nothing elsewhere | A project-relative path, or any knowledge of what the path is for |
| `kubiq-host/src/pty/` | Pseudo-terminal streams, reading, writing, backpressure | Terminal emulation |
| `kubiq-host/src/config.rs` | Where the config root is, and how it is found | A setting; the bootstrap file names a directory and nothing else |
| `kubiq-host/src/store/` | What the host writes down: the catalogue, a project's tasks, the view state and settings behind four traits, and the concrete stores that need no trait beside them | Any opinion about what a Ui-layer blob means |
| `kubiq-host/src/store/project_dir.rs` | Where one project's data directory is — the pointer a store resolves through, the `.kubiq/` folder, its `.gitignore` and its `project.toml` | A catalogue read, or any opinion about what is in the files it places |
| `kubiq-host/src/trust.rs` | Which project-layer definitions and catalog MCPs this machine trusts: the fingerprint store under the config root's `local/`, the seeding on upgrade, the launch check (`D230`) | A sandbox rule, or anything about the global layer |
| `kubiq-host/src/store/usage.rs` | The usage meter: `usage.db`, its two tables, its `PRAGMA user_version` migrations and the accumulating upsert into them | A trait, a second implementation, or an opinion about how a bucket is drawn |
| `kubiq-host/src/projects.rs` | The catalogue as the host runs it, the reservation of each project's `ui/` workarea, and the palette index a project gets when its creator names none | What a palette index looks like, an opinion about layout, or a read of anything inside a workarea |
| `kubiq-host/src/settings.rs` | Application settings as the host runs them: Ui opaque, Host parsed | An opinion about what a Ui-layer blob means |
| `kubiq-host/src/work/` | A project's tasks as the host keeps them, the live agents over them, and the sessions it mocks | Where anything is drawn, or an invented reply from an agent |
| `kubiq-host/src/watch/` | One `notify` watch per open project, debounced and coalesced, and the project-relative paths it reports | An absolute path on the wire, an opinion about what a reader should redraw |
| `kubiq-host/src/agent.rs` | Agent-type definitions and the registry over them | Hard-coded harness knowledge that belongs in the library |
| `kubiq-host/src/browser.rs` | The internal browser's host half: the history worker over `store/browser_history.rs` (`local/browser-history.json`), and the table an `kubiq-browser` command waits in until its window replies | A web view, or a choice of window — the coordinator addresses a command |
| `kubiq-host/src/mcp/` | The MCP surface Kubiq exposes to the agents it hosts: one loopback listener, the built-in servers that `mcp/catalogue.rs` names, and the registry that says which agent is calling | Anything the hosted agent should not reach |
| `kubiq/src/app/` | `AppState`: the panes, the focused pane, the dock and its panels, the workbench state, and window creation. `mod.rs` holds the struct, the free window functions and the key bindings; `boot.rs` the constructor; `shell.rs` chrome and the `Render` impl; `wire.rs` `receive()` and the pane calls; `panels.rs` the dock; and one file per screen — `explorer`, `editor`, `git`, `agents`, `graph`, `board`, `chat`, `sink`, `picker`, `projects`, `settings` | Process handles, PTY handles, disk |
| `kubiq/src/app/hosts.rs` | `Bus`, the window's multiplexer over every host it is attached to; `HostRef`, the UI-local `HostId`, and the routing that resolves a message to one host | A `HostId` in a `Message`, or any knowledge that a host has of another host |
| `kubiq/src/state/remote.rs` | The "Connect to a remote host" modal's state and steps, the `AttemptId` a stale dial result is checked against, and the pure `parse_connection_string` / `with_default_port` a test pins down with no socket | A socket, a thread, or any blocking call |
| `kubiq/src/app/remote_connect.rs` | The client half of the remote-attach transport: dial, the `GET /attach` handshake, and the two pump threads that drive a dialled `TcpStream` through `bus::detached()` onto a `Client` the modal registers | A special case for any message family, or a GPUI type |
| `kubiq/src/ui/remote_connect.rs` | The modal itself: its four steps drawn as the body and footer change | A socket call, or parsing of a connection string |
| `kubiq/src/{state,app,ui}/db/` | DB mode, one folder per layer: the state on the open project, the handlers that are the only senders and receivers of the database family, and the explorer, table tab, SQL tab and connection form | A `kubiq_db::driver` name — the interface links the pure half only — or a decrypted password |
| `kubiq/src/{state,app,ui}/browser.rs` | The internal browser, one file per layer: the tabs, history and address rules; the lifecycle and the API the MCP handler calls; the action bar over `ui/web_view.rs`'s native webview | A proto type outside the browser family, or a page served from `web_export` |
| `kubiq/src/web_export/` | The on-demand local HTTP server that serves a project's own files read-only, for browsing in a web browser — its own project-root reads, its own `tiny_http` thread, no bus traffic | A proto message, a call into `kubiq-host` |
| `kubiq/src/ui/` | One module per screen area: shell, titlebar, project menu, rail, explorer, editor, terminal, logs, status bar, empty page, settings overlay, `chat/`, `agents/`, `teams/`, `board/` | Anything that names the host |
| `kubiq/src/ui/agents/` | The Agents screen: the sidebar of every agent the host reports, and one column per conversation — its tabs, its thread and its composer | Anything that ends an agent; a close that means more than benching one |
| `kubiq/src/ui/teams/` | The Teams screen: the graph of who spawned whom and its tasks drawer | A position a record would have to carry |
| `kubiq/src/ui/work.rs` | What a work record reads as: the token an activity, a bucket or a role takes | A second mapping for a state one screen wants to draw differently |
| `kubiq/src/ui/dock/` | The window's arrangement: the panel adapter over those areas, and Kubiq's skin over the component library's dock | State of its own — a panel holds what identifies it and reads the rest |
| `kubiq/src/ui/kit/` | Reusable primitives, and only what the component library lacks | Application state, sample data, or the name `AppState` |
| `kubiq/src/theme.rs` | The colour palette and its tokens | A literal colour used anywhere else |
| `kubiq/src/state/` | Pane and application state machines, the workbench, explorer, editor and chat state, what a panel is and where it may sit, the projections of the host's catalogue and of a project's work, the three views over that work — `agents.rs` for the columns, `orchestration.rs` for the graph, `board.rs` for the board — and the fixture that still seeds the chat | Rendering, or any component-library type |
| `kubiq-app/src/lib.rs` | The boot as a library: `Stores` (the four boxed store traits), `Boot` (what an edition composes — the stores it hands in) and `run(boot)`, the whole start sequence: config root, host, theme, key bindings, the first window | Any logic, including window construction — that is `app::open_project_window` |
| `kubiq-app/src/main.rs` | Three lines: `run(Boot::default())`. The base edition's binary, entire | A step of the boot — a second binary composing these crates must not be able to skip one |
| `kubiq-drone/src/relay.rs` | The run loop that answers the bus on a machine Kubiq is not running on: the pty map, a `files` worker, a `host_meta` sampler, the seeded catalogue, and a catch-all arm that refuses every family it does not serve | A coordinator, an index, a keychain, or any knowledge of a harness |
| `kubiq-drone/src/socket.rs` | The unix socket a detached drone is found again through, its `0600`/`0700` modes, the two-verb preamble, and the multiplexer that only *holds* the process | A protocol change, or anything that talks to a multiplexer rather than through the socket |
| `kubiq-drone/src/state.rs` | The JSON state file beside that socket, written atomically and refreshed on a slow cadence, and the list-and-prune a caller adopts by | The authority on whether a drone is there — that is the socket answering |
| `kubiq-drone/src/search.rs` | One-shot execs of `rg`, `ag` or `grep`, translated into the search family's own messages | A walker, a matcher, or any index |

The "never holds" column is the enforcement of the architecture's rules in file terms. A
`portable-pty` type under `ui/`, or a GPUI type in `messages.rs`, is a violation you can grep for —
and the crate split makes most of them a violation you cannot compile.

`kubiq-proto/Cargo.toml` carries two dependencies for `wire.rs`: `rmp-serde` encodes and decodes the
MessagePack body a frame carries, and `serde_bytes` is what keeps the three byte-vector fields on
the hot path a single `bin` blob apiece instead of one MessagePack integer per byte.
[`transport-contract.md`](./transport-contract.md)'s framing section says why this format and not
postcard or bincode.

`kubiq/Cargo.toml` carries four dependencies for the embedded web panel, all gated to
`[target.'cfg(any(target_os = "macos", target_os = "windows"))'.dependencies]`: `gpui-webview`
(the wry binding of GPUI Kit, so a child webview is laid out by a GPUI element rather than a
second window), `gpui-kit` (named for its features alone, which select the engine that
`gpui-webview` draws on), `wry` 0.57 and `raw-window-handle`. Every other platform compiles none of
the four and keeps the external browser a web panel falls back to. On Linux `gpui-webview` needs GTK
and X11.

GPUI is `gpui` and `gpui_platform` `=0.3.0` from crates.io, compiled from the patched copies in
`vendor/`. Every crate naming `gpui` names that same requirement, and `zed-scap` is the crates.io
release it resolves to. The kit is GPUI Kit `=1.2.0` from crates.io: `gpui-component` and
`gpui-kit-assets` in `crates/kubiq/Cargo.toml` and `crates/kubiq-app/Cargo.toml`, with
`gpui-webview` and `gpui-kit`. `tree-sitter` is 0.27.

The feature `gpui-fast` on `kubiq`, `kubiq-app` and `gpui-terminal` swaps in GPUI Fast `=0.1.25`
(`D340`), which is neither vendored nor patched. It moves together with `gpui-component`, because one
release of GPUI Kit names both engine versions. The default feature `gpui-pre` names stock GPUI. A
build names exactly one of the two, and the crate root refuses both or neither (`D340`).

The feature `nsh` on `kubiq`, `kubiq-app`, `kubiq-host` and `kubiq-spaces` adds the views of `ui.nsh` (`D341`).
It implies `gpui-fast`. `kubiq` names `nsh-platform-gpui` in `ui/spaces/nsh.rs` only, and `kubiq-spaces` names
the compiler, which has no GPUI. All NSH crates are `=0.11.1`. `vendor/` has four of them, changed
(`vendor/README.md`).

## Where a new file goes

1. Is it a colour, a font, or a size the layout depends on? → `theme.rs`, referenced everywhere else.
2. Does it draw, and does it know about the workbench? → a module under `ui/`.
3. Does it draw, and would a second caller want it? → `ui/kit/`, naming no application type.
4. Does it own a process, a file descriptor or a path on disk? → `crates/kubiq-host/`.
5. Does it cross the bus? → its type goes in `crates/kubiq-proto/`, its handling on both sides.
6. Does it know how a *harness* is configured or launched? → `crates/agent-manager`, not here.
7. Is it a patch to somebody else's crate? → `vendor/`, with a line in that crate's `README.md`.
8. Is it a script a person runs? → `_tools/`, with a `just` recipe in front of it.

Anything that fits none of these is worth a question before it is worth a file.

## `_tools/`

Dev-only scripts, most of them Python. `_tools/README.md` has the conventions.

| Script | Does |
|---|---|
| `_tools/docs.py` | Lints, indexes and drift-checks this library. Fronted by the `docs-*` recipes |
| `_tools/dump.py` | Prints many source files in one call — globs, directories and line ranges — for reading a corner of the tree without one command per file. Fronted by `just dump`, `dump-list` and `dump-outline` |
| `_tools/icns.py` | Builds the macOS application icon from `assets/`. Fronted by `just icns`, consumed by `just bundle` |
| `_tools/icons.py` | Checks the icon set, generates its code and draws the review sheets. Fronted by the `icons-*` recipes |
| `_tools/webassets.py` | Mirrors a web panel's vendor tree and emits its manifest. Fronted by the `web-assets*` recipes |
| `_tools/drone.py` | Hashes the cross-built `kubiq-drone` binaries into the manifest. Fronted by the `drone-manifest*` recipes |
| `_tools/helpbundle.py` | Validates `help/` and packs the help bundle. Fronted by the `help-*` recipes |
| `_tools/licenses.py` | Writes `assets/third-party.json` for the About modal. Fronted by the `licenses*` recipes |
| `_tools/codex_schema.py` | Compares the installed Codex app-server's method set with the bridge's snapshot |
| `_tools/headless-shots.sh`, `_tools/ux-shots.py`, `_tools/ux/` | Screenshot the real window, on a machine with or without a display |
| `_tools/settings-lint.sh` | Guards the settings UI. `just verify` includes it |
| `_tools/tape-subagents.py` | Reads a tape of a conversation and reports each subagent's time and cost |
| `_tools/teamsim/` | Simulates the Teams graph layout |
| `_tools/toolchain-smoke.sh` | Shows what a sandbox policy takes away from a build |
| `_tools/canvas-walls.mjs` | Probes the isolation of the companion canvas (`D295`) |
| `_tools/Info.plist` | The property list `just bundle` copies into the macOS application |

Nothing in `_tools/` is imported by the crates, and nothing in the crates is imported by it.

## `_docs/` and `refs/`

`_docs/` is described by its own map, [`../INDEX.md`](../INDEX.md), and governed by
`_docs/_meta/librarian.md`. Two of its folders hold something other than Kubiq's own knowledge:
`_docs/design/` holds wireframes, prototypes and captured artifacts rather than documents, and is
excluded from documentation checks; `_docs/references/` holds the specifications of protocols Kubiq
speaks but does not own, kept close to the code that implements them and exempt from the length and
fence caps that shape a document written here.

`refs/` holds other repositories checked out for reference. Its contents are never edited and never
cited as if they were part of this tree — the documentation linter treats a path under `refs/` as
external precisely so nobody mistakes one for a claim about Kubiq.

## The browser target

`crates/kubiq` and each crate that it depends on compile for `wasm32-unknown-unknown` (`D343`). No binary
of this workspace uses that target. These rules keep it possible:

- **Read the clock through `web_time`** in the interface, in `kubiq-proto` and in an engine that the
  interface calls. `web_time` is `std::time` itself on a native target. In a browser, `Instant::now()` of
  `std` compiles and panics.
- **Put a dependency with C code under `[target.'cfg(not(target_family = "wasm"))'.dependencies]`.** Examples
  are the grammars of the component library and `aws-lc-rs`.
- **Never block the interface thread on a channel.** A page has one thread. `HostEnd::recv_async` and
  `PaneOutput` have a form that does not block.
- **Gate with `target_family = "wasm"`.** A feature that a page cannot have answers with an error or with
  nothing.
- **Do not draw a control that a page cannot serve.** `kubiq::IN_PAGE` is true in a browser build. Hide the
  control when the interface itself starts a process, opens a socket, reads a file, opens a dialog of the
  system or opens a window. Keep it when it sends a message to the host. `HostRef::Local` does not answer this
  question, because the host of a page is its `Local` one.

Both engines compile for the target (`D340`). **Add a project** opens the folder picker of the host there.

## Rationale

**Why a workspace rather than one crate?** Because `agent-manager` has a life outside Kubiq: it ships
its own `am` CLI and is meant to be embedded by other tools. Folding it into the application would
make every harness-configuration fix an application release, and would let application types leak
into a library that must stay front-end agnostic.

**Why does the library keep its own `_docs/`?** Documentation lives with the thing it documents, so
that a crate extracted from this workspace leaves with its own manual. The cost is one boundary to
state — which is [`agent-manager.md`](./agent-manager.md), and it is stated once.

## Related docs

- [`architecture.md`](./architecture.md) — why the modules divide this way
- [`code-map.md`](./code-map.md) — the generated file-by-file tree
- [`operations.md`](./operations.md) — the commands that build and run all of this
- [`agent-manager.md`](./agent-manager.md) — the embedded library's boundary
