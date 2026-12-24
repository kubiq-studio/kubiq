---
id: inbox-test-runner
title: Proposal — a multi-stack test runner with test adapters, a test explorer, debug-a-test and agent tools
kind: proposal
status: proposal
summary: Kubiq ships a closed base set of test adapters (Maven, Gradle, vitest, jest, node:test, dotnet test, cargo nextest or cargo test, go test, pytest) with an open seam for more and a custom escape hatch; project discovery, at the user's request, declares a project's test suites; every suite runs under one execution model per machine (an agent-started run under the agent's own), each tool writes its most standard report format into a Kubiq-placed file read by a closed set of parsers, and an explorer tree merges discovery with results so a human and an agent run all, a suite, a node, a selection or the failures through one interface; then debug-a-test, watch, coverage, history and shims, with a phased build order, the decisions it would add and the open questions.
read_when: you are deciding how Kubiq discovers and runs tests, which test tools it knows, how an agent gets structured test results, how a test is debugged, or what the IDE mode needs for a test explorer
updated: 2026-12-24
depends_on: [inbox-debugger, inbox-execution-model, inbox-project-setup, feat-panes, feat-workbench-ide, feat-workbench, tech-architecture, tech-transport, tech-decisions]
---

> **Implementation status, 2026-12-24: partially implemented.** Phase 0 is built. More adapters, debug, watch, coverage, dashboard, history and shims are not.
> This block was checked against the code. Where the text below states another status, this block is correct.
>
> **Done**
>
> - `crates/kubiq-test` has adapters for pytest, `go test`, nextest, `cargo test`, vitest and jest, and four parsers.
> - The host worker runs suites with one run per suite and keeps the last run (`crates/kubiq-host/src/tests/`).
> - The interface has the Tests and Test results panels (`PanelKind::Tests`, `TestResults`).
> - The `kubiq-tests` server offers config, list, run, results and cancel, and worker agents get it (`mcp/catalogue.rs`, `WORKER_MCPS`).
> - Project discovery proposes and saves suites with a trust fingerprint (`crates/kubiq-host/src/discovery/`, `tests/store.rs`).
>
> **Missing**
>
> - Adapters for Maven, Gradle, `dotnet test`, node:test and `custom`, and the TRX parser.
> - Debug of a test.
> - Watch mode and coverage.
> - The dashboard, run history and flaky detection.
> - Reporter shims.
> - The origin rule for agent runs.
> - Run picker, context menu, key binding, Settings section and editor gutter entries (`G574`).
> - Clickable absolute stack frames (`G575`).
>
> **Built in a different shape**
>
> - A run goes through `plan_for` of the tests channel with the `user` kind.

**Phase 0 is built.** `crates/kubiq-test` holds the model, the base adapters and the parsers. The host worker is `crates/kubiq-host/src/tests/`. The wire is `crates/kubiq-proto/src/tests.rs`, the agent server is `kubiq-tests` and the interface is `state/tests.rs`, `app/tests.rs` and `ui/tests.rs`. `D272` and `D273` record the choices. `G567` to `G571`, `G574`, `G575` and `G576` list the gaps. No feature document owns the tests yet. The librarian files one.

**Kubiq would run tests as structured events instead of terminal text.** One test worker runs in the
host. Kubiq ships one **test adapter** per test tool. A project declares its **test suites**, and
project discovery writes them. A closed set of parsers reads each tool's standard report. The
explorer tree, the results view and an MCP server read one model, so a human and an agent use the
same actions: run all, run a suite, run a node, run a selection, rerun failed, cancel.

An agent that runs `pytest` in a pane today gets a screenful of text and an exit code, and spends
tokens to guess which test failed. A test execution is a **run** here ("task" is a kanban card).
A runbook run also has that name, so wire types say `TestRun`.

**The scope is agent-first.** An agent waits for the end of a run, so live status is a nicety for a
human. Phase 0 reads end-of-run reports and needs no shim. The IDE mode lives in the base. The
runbook QA slice in Studio consumes these results.

## 1. What exists, what is missing

**A run today is a pseudo-terminal pane and an exit code.** `ToolDef` in
`crates/kubiq-proto/src/tools.rs` carries a command, arguments, environment and a starting folder.
`RunTool` starts it in a pane ([the pane flow](../../features/panes-and-terminals.md), `D101`). The
only results are the raw `TerminalOutput` bytes and `PaneExited.code`. Runner sources
(`RunnerSource` in `crates/kubiq-host/src/runners/mod.rs`: just, make and mise) discover named
targets for the run picker (`D197`), but a target is a command line, not a test.

Nothing gives a tree of tests with a status, a run of one test or one file without typing the
command, a rerun of the failures, coverage or flaky tests. Debugging needs the
[debugger proposal](../backlog/debugger-proposal.md). A pane is an opaque byte stream by rule, so none of
this can be added on top of `RunTool`.

## 2. The model

The shape comes from the VS Code Testing API and neotest: a tree of items, a run that targets a
part of it, and a stream of events.

| Noun | Meaning |
|---|---|
| Test suite | One set of tests in a project: a name, an adapter, a root folder relative to the project, adapter parameters (module, profile, extra arguments) and variables. A monorepo has several |
| Test configuration | The project's suites. Project discovery produces it |
| Test adapter | The code that knows one test tool: detection, discovery, selection, run all, rerun failed, the report file and its parser |
| Test item | A node of the tree: suite, package or module, file or class, test, parameter case. It has a name, a location (file, line) and the stable id below |
| Test id | Stable per tool and per project: pytest node id, Go `package/TestX/sub`, Rust `binary::path::name`, .NET fully qualified name, Java `pkg.Class#method`, a Node `file > describe > test` path. The adapter owns the format. The rest of Kubiq treats it as an opaque string |
| Profile | Run, Debug or Coverage |
| Selector | Data, not a command: all, a suite, a node, a set of test ids, failed-only. The adapter turns it into that tool's flags |
| `TestRunId` | A `ulid_id!` in `crates/kubiq-proto/src/ids.rs`, one per run |
| Run event | Discovered, RunStarted, TestStarted, TestPassed, TestFailed, TestSkipped, Output, RunFinished |

A failed event carries the duration, the message, expected and actual when the tool gives them, the
location of the failing frame, the stack and the captured output. A finished event carries the
counts. Results are persisted per project: the last run in full, plus the last N runs as one row per
test, which the dashboard and flaky detection read. Open question 1 asks where that lives.

## 3. Architecture

The rules in [`AGENTS.md`](../../../AGENTS.md) hold: the UI and the host talk only through messages,
and the UI never assumes the tests run locally.

| Piece | Where | What it is |
|---|---|---|
| Test crate | A new leaf crate, called `kubiq-test` here. Precedent `crates/kubiq-db` | The model, the adapter trait, the base adapters, placeholder expansion for `custom`, the parsers. No process code in the default feature. Spawning is behind a host-only feature, as the debugger proposal does for `kubiq-dap` |
| Test worker | `crates/kubiq-host/src/watch/mod.rs` is the pattern | Job plus mailbox, a thread per run. Builds on the captured-process executor of the shared cell layer (`crates/kubiq-cells/src/process.rs`, `CellExecutor` in `crates/kubiq-host/src/cells.rs`). Pipes, not a pty. Owns the process tree and cancellation |
| Test family | A new module in kubiq-proto. Precedent `crates/kubiq-proto/src/db.rs` | Messages plus `TestRunId` |
| Adapter registry | `test_adapters` on `kubiq_app::Contributions` (`crates/kubiq-app/src/lib.rs`). Precedent `runner_sources` | The base adapters, plus an open seam so Studio or a spike adds one without touching the base |
| MCP server | `crates/kubiq-host/src/mcp/catalogue.rs` | A new built-in row, section 6 |

### The split: Kubiq owns an adapter per tool

**This reverses an earlier draft, in which an agent wrote argv templates per project.** A
per-project command line gives each project a different interface. The owner wants one interface
for agents and humans: run all, run a node, run a selection, rerun failed. That needs code that
knows each tool. So Kubiq ships a closed base set of adapters: Maven and Gradle (Java), vitest, jest
and node:test (JavaScript and TypeScript), `dotnet test` (.NET), cargo nextest with `cargo test` as
fallback (Rust), `go test` (Go) and pytest (Python). An adapter owns
detection hints (the files and dependencies that show the tool), discovery (a listing command or a
static parse), selection (how a tree node or a set of test ids becomes the tool's flags), run all,
rerun failed (the failed set as a selection), the report file and its parser, and debug and
coverage hints for the later phases.

An edition or a spike adds an adapter through `test_adapters`. An added adapter picks a parser from
the closed set. A **`custom`** adapter is the escape hatch for a tool with no adapter. It keeps argv
templates for run all, run selection, rerun failed and an optional discovery command, with the
placeholders `{ids}`, `{files}`, `{pattern}` and `{report}`. It names one parser from the closed set.

### Suites and the test configuration

The test configuration lives in the project's data directory (`ProjectData` in
`crates/kubiq-host/src/store/project_dir.rs`). A project-managed project keeps that directory in
`.kubiq/` (`D173`), so a team can commit it. Each suite has the fields of section 2. The root
folder is where the process starts. For `custom`, the adapter parameters hold the templates and the
parser. Suite variables hold no secrets. "Run all" runs every suite. The pytest interpreter comes
from the environment resolver (`crates/kubiq-host/src/env_resolver.rs`). The lockfile picks a Node
suite's package manager: `npm`, `pnpm`, `yarn` or `bun`.

### One execution model for the test configuration

The [execution model proposal](./execution-model-proposal.md) owns the seam. The test configuration
picks **one execution model instance**, and every suite uses it. Instances are per machine, so the
pick is a per-machine binding, not a field of the committed configuration. No suite has a model of
its own. The default is the tests channel's default, the "user" instance.

**Until the execution model lands, a run goes through the user's login shell.** The worker starts
each adapter's command as `$SHELL -l -c '<command>'` (`/bin/sh -l -c` when `$SHELL` is unset) in the
suite's root folder, with Kubiq's own environment and the suite's variables. The login shell
sources the user's profile, so a desktop launch on macOS gets `JAVA_HOME`, nvm's `node` and the
other variables a terminal has. There is no binding and no origin rule in that interim. The
execution model then replaces the login shell with the bound instance, and the rules below apply. On Windows the interim shell
is PowerShell with `-NoProfile -Command` (verify).

- **The origin rule overrides the binding.** A run that an agent starts through the MCP server uses
  the starting agent's execution model: its full resolved isol8 run. That is the agent's policy
  layers from its definition and its launch, the "isolated" instance's environment configuration,
  and the tests channel's built-in grants, so the report folder is writable.
- **Fail closed.** A model that cannot be applied refuses the run. It never falls back to `user`.
- **Variables.** A suite's variables are the item's variables, layer 6 in the execution model's
  merge order. Secrets go in the instance's variables, which are per machine, never in the committed
  configuration.
- **Paths.** The report path crosses the model's path mapping on the way in. Failure locations and
  stack frames from a container, WSL or `ssh` model are remote paths. They cross the mapping back,
  so a frame opens the local file.

### Output: the standard report of each tool

**Each tool writes the most standard format it emits without extra packages.** Phase 0 and phase 1
add no shim and install nothing in the project.

| Parser | Read for |
|---|---|
| JUnit XML | pytest `--junitxml`, Maven Surefire and Gradle XML reports, the vitest junit reporter, the node:test junit reporter, nextest JUnit |
| TRX | `dotnet test --logger trx` |
| test2json | `go test -json` |
| jest JSON | jest `--json --outputFile`. jest-junit is a package, so the adapter does not use it |
| libtest text | `cargo test` plain output, parsed line by line (verify) |

The parsers are a closed set. They ignore unknown fields. Kubiq places each report file per run:
the adapter's `{report}` path is a file in the project's data directory, under a folder per run, and
it crosses the execution model's path mapping. Where a tool cannot redirect its report (Gradle), the
adapter reads the tool's own report folder and keeps only the files written during the run (verify).

### The worker and the messages

A run spawns the command with piped output through the shared cell layer. A thread reads the lines
and the worker sends events in batches. A pty would merge stdout and stderr and add colour that a
parser must undo. The worker mirrors the raw output into a console view (open question 2).
Trimmed output and paging for the agent follow the runbook's retained-log tools in `crates/kubiq-host/src/mcp/catalogue.rs`.

| Direction | Messages |
|---|---|
| UI to host | list tests (a suite or node), run tests (selector, profile), cancel run, query results (a run, a test, history) |
| Host to UI | tests discovered, run event batches, run finished, results |

A new row goes in the [transport contract](../../tech/transport-contract.md), with a dispatch arm in
the coordinator, a receiver in `crates/kubiq/src/app/wire.rs` and an arm in the id mapping in
`crates/kubiq/src/app/hosts.rs`. The pane id rule is met as the debugger proposal does: the run
carries the pane id of its console, or the project's pane when it has none. The worker, the process
and the files are on the host's side, so a remote host works unchanged.

### Test discovery and the tree

**The tree shows every test, run or not.** It is test discovery, per adapter, merged with results. A
test that never ran shows with no status. A test that a run reports and discovery missed is added.
The hierarchy is suite, package or module, file or class, test, parameter case.

A tool with no listing command gets its tree from a static parse, or fills in from results.
Section 4 says which per adapter. The outline in `crates/kubiq/src/ui/outline.rs` extracts names and
lines through tree-sitter but not attributes or decorators, so it cannot tell a test from a
function. A static parse needs its own queries: Java `@Test`, `describe` and `it` calls, `t.Run`
literals.

### Configuration: project discovery

[Project discovery](./project-setup-proposal.md) owns the flow. It runs only when the user asks.
Its tests section works like this:

1. **Prefill.** Each adapter's detection runs on the project, and the discovery view proposes
   suites before any agent starts. Detection replaces the presets of the earlier draft.
2. **Explore.** A human picks an agent and adds a prompt. The agent explores the project and
   proposes suites into a draft through the `discovery_*` MCP tools (`discovery_propose`,
   `discovery_remove`, `discovery_note`, `discovery_done`).
3. **Review.** The human sees the summary of the draft on the left and the agent chat on the right.
4. **Try.** A per-suite "Try" button runs test discovery under the test configuration's execution
   model. It is a human act. The result shows the test count or the first errors.
5. **Save.** Save writes the configuration. **Save is the approval.** Kubiq's own write records the
   per-machine trust fingerprint (`D230`, `crates/kubiq-host/src/trust.rs`).

**An edit outside the discovery view is untrusted.** A configuration that a human edits by hand,
that an agent edits, or that arrives with a clone does not run until a human approves it on this
machine.

**Stale configuration.** A test discovery failure, a parse failure or zero tests in a suite is a
**stale** signal. The UI offers "Reconfigure with an agent", which opens the discovery view on the
tests section with the failure attached.

### Reporter shims

Live status needs a stream that most tools do not emit by default. Shims come only when a human
asks for live status: a pytest plugin, a vitest or jest reporter, a Gradle init script, a JUnit
Platform listener jar, a VSTest logger. Each writes one JSON object per line. They are
Kubiq-shipped assets under `<config root>/tests/<stack>/`, **never written into the user's
project**.

## 4. The adapter reference

Commands and flags come from the tools' documentation. Every one marked (verify) has not been run
here. "Tree" says where the tree comes from when the tool cannot list.

| Adapter | Detect | Discover | Output | Debug | Coverage |
|---|---|---|---|---|---|
| pytest | `pytest.ini`, `[tool.pytest.ini_options]`, `conftest.py`, dependency | `pytest --collect-only -q` | JUnit XML | debugpy | pytest-cov, lcov |
| vitest | config file, dependency | `vitest list --json` (verify the schema) | JUnit XML | js-debug | v8 or istanbul, lcov |
| jest | config file, dependency | `--listTests` (files only), names from a static parse | jest JSON | js-debug | lcov |
| node:test | `node --test` in a script | none. Static parse | JUnit XML | js-debug | `--experimental-test-coverage` (verify) |
| Maven | `pom.xml` plus a JUnit dependency | none. Static parse, fills from results | JUnit XML | java-debug attach | JaCoCo XML |
| Gradle | `build.gradle(.kts)` plus JUnit | none. Static parse, fills from results | JUnit XML | java-debug attach | JaCoCo XML |
| `dotnet test` | a test project with a test SDK or framework package | `dotnet test --list-tests` (text) | TRX | netcoredbg | coverlet, cobertura |
| `go test` | `go.mod` plus `_test.go` | `go test -list '.*'`, subtests from a static `t.Run` parse or results | test2json | delve test mode | `-coverprofile` |
| nextest | `Cargo.toml`, `cargo nextest --version` succeeds, and the project's nextest config has a JUnit profile | `cargo nextest list --message-format json` | JUnit XML | CodeLLDB | `cargo llvm-cov`, lcov |
| `cargo test` | `Cargo.toml`, no nextest | `cargo test -- --list --format terse` | libtest text | CodeLLDB | `cargo llvm-cov`, lcov |

### Python: pytest

Select a test or a case by node id `path::Class::test[param]`, a file or a folder by path. Rerun
failed passes the failed ids, not `--lf`, which reads pytest's own cache. Output
`--junitxml={report}`, under the project's virtualenv interpreter.

### JavaScript and TypeScript: vitest, jest, node:test

- **vitest.** Select a file by path, a test by `-t <name>` with its file. `file:line` selection
  exists in newer versions (verify). Output `--reporter=junit --outputFile={report}` (verify the
  flag shape). The tree comes from `vitest list --json`.
- **jest.** Select a file by path, a test by `-t <name>` (`--testNamePattern`). Output
  `--json --outputFile={report}`. The tree has files from `--listTests` and names from a static parse
  of `describe` and `it`, then fills from results.
- **node:test.** Select by file, and by `--test-name-pattern`. Output
  `--test-reporter=junit --test-reporter-destination={report}` (verify the Node version). The tree
  comes from a static parse, then results.
- **Debug.** One process, so js-debug sees one target: vitest `--no-file-parallelism` or one fork
  (flags changed in vitest 4, verify), jest `--runInBand`, node `--test-isolation=none` (verify).
  Timeouts off: `--testTimeout=0`.

### Java: Maven and Gradle

JUnit has no first-class list command. The tree comes from a static parse of `@Test`, and fills in
from the reports. The JUnit Console Launcher `discover` (1.10 and later, verify) is a later option.

- **Maven.** Select with `-Dtest='Class#method'` (a class, or a list separated by commas) and
  `-Dsurefire.failIfNoSpecifiedTests=false`. A module parameter adds `-pl <module> -am`. Output: the
  Surefire XML, placed with `-Dsurefire.reportsDirectory={report}` (verify).
- **Gradle.** Select with `--tests 'pkg.Class.method'`. A module parameter picks the task path
  `:<module>:test`. `--rerun` forces a run of an up-to-date task (verify). Output: the XML under
  `build/test-results/<task>/`, which the command line cannot redirect (verify).
- **Debug.** `gradle test --debug-jvm` (port 5005, suspended) or `mvn test -Dmaven.surefire.debug`,
  then attach. `maxParallelForks` 1.

### .NET: dotnet test

- **Two runners.** VSTest and Microsoft.Testing.Platform (MTP). The adapter tells them apart from
  the project file (verify). MTP needs its own TRX extension and flags (verify).
- **Select.** VSTest `--filter "FullyQualifiedName=X"`, or `~` for a prefix such as a class or a
  namespace. MTP differs (verify).
- **Output.** `--logger "trx;LogFileName={report}"`. The tree has names from `--list-tests` and no
  file locations. Locations fill in from the stack in the results.
- **Debug.** VSTest `VSTEST_HOST_DEBUG=1` prints the testhost process id and waits. The adapter
  parses it and attaches netcoredbg. MTP launches the test executable under netcoredbg.

### Go: go test

- **Select.** `-run '^TestX$/^sub$'` per package path, with `-count=1` so the cache does not answer.
- **Output.** `go test -json` (test2json) is a live stream on stdout, so no report file is needed.
- **Debug.** delve test mode with `-test.run`, `-test.timeout=0`, `-test.parallel=1`.

### Rust: nextest, cargo test

- **Select.** nextest `-E 'test(=name)'`, joined with `|` for a set. `cargo test` takes one name
  filter with `--exact`, so a set of ids runs one process per binary with one filter each (verify).
- **nextest output.** The adapter reads nextest only through its standard output, JUnit XML. JUnit
  is configured in a nextest profile in the project's `.config/nextest.toml`. When the project has
  such a profile, the adapter runs it and reads the JUnit file. When it has none, the suite uses the
  `cargo test` adapter. The adapter never edits the project and never uses nextest's experimental
  formats.
- **cargo test output.** libtest's JSON is nightly-only (RFC 3558). Plain libtest text gives
  `test <name> ... ok|FAILED|ignored` lines and a failures section, parsed line by line (verify).
- **Debug.** `cargo test --no-run --message-format=json` gives the executable. It runs under CodeLLDB
  with `[name, --exact, --nocapture, --test-threads=1]`, the crate root as working folder and the
  cargo environment (`CARGO_MANIFEST_DIR`).

## 5. Debug a test

Per the debugger proposal, the adapter turns the selected node into a `kubiq-dap` launch or attach
config. The session is an ordinary `DebugSessionId` in the debug worker. The test runner adds no
debugger code. The debug hints in section 4 are the adapter's input. What makes a test debuggable:

| Pitfall | Handling |
|---|---|
| A breakpoint outlives the test timeout | The Debug profile turns timeouts off: pytest `--timeout=0`, vitest `--testTimeout=0`, Go `-test.timeout=0` |
| Parallel workers hide the target | Force one: `-n0`, `--runInBand`, `-test.parallel=1`, `--test-threads=1`, `maxParallelForks` 1 |
| Coverage distorts stepping | The Debug profile never carries coverage flags (`--no-cov`) |
| Build first, attach after suspend | Rust and .NET build before the launch. Java and .NET start suspended, wait for the port or the process id, then attach |

A debug session uses the test configuration's execution model, under the same origin rule. Each
tree node has a debug action. When the session ends, the run closes with the tool's result, so the
failure stays on the tree.

## 6. The agent surface

A new built-in server, `KUBIQ_TESTS`, slug `kubiq-tests` (the slug `test` is the wiring proof).
Answers are TOON. The recommendation is to add it to `WORKER_MCPS`, the set every worker agent
gets. **The tools mirror the UI's actions one to one**, so the agent and the human share one
interface.

| Tool | What it does |
|---|---|
| tests_config_get | The suites, their trust state on this machine and whether a suite is stale |
| tests_list | The tree, filtered by a node (a suite, a package, a file), with the last status of each test |
| tests_run | All, a suite, a node, a set of ids, or `failed`, with a profile (run or coverage). Waiting or async. Answers a run id and a summary |
| tests_results | A run's failures first: message, location, trimmed output and diff. `only_failed` and `max_items` caps |
| tests_cancel | Stop a run |
| tests_debug | Start a debug session on one node. Answers a `DebugSessionId` for the debugger proposal's tools. Phase 2 |
| tests_coverage | Uncovered ranges for a file. Later phase |

The agent does not configure tests through this server. [Project discovery](./project-setup-proposal.md)
owns the suite draft and its `discovery_*` tools.

Design rules:

- **Failures first, truncated with a count.** A passing run answers in one line. A failing run
  answers the failures, each capped, with how much was cut.
- **Shared runs.** A run an agent starts appears in the explorer, attributed to it. The agent sees
  the human's runs, as with the debug session.
- **Concurrency.** One run per (project, suite, execution model instance) at a time. A request with
  the same selector attaches to the running one. Any other request queues.
- **Trust.** A run needs a configuration that a human approved on this machine. The host worker runs
  as the user, so a run that skipped the agent's execution model would let a confined agent do what
  its own shell cannot. That is the reason for the origin rule (section 3). No gate per run by
  default (open question 3).
- **One guide.** The server's instructions teach the run loop: list, run a narrow node, read the
  failures, fix, rerun failed, then the file, then the suite, then all.

## 7. UI changes in IDE mode

See [the IDE workbench](../../features/workbench-ide.md). The IDE mode is in the base. Studio's
runbook QA slice consumes these results. The editor gap is the same as the debugger proposal's: no
gutter marker or click API and no open-file-at-line helper. Those are prerequisites for the gutter
items and for clickable frames.

### Panels

`PanelKind` in `crates/kubiq/src/state/dock.rs` gets new variants, with arms in
`crates/kubiq/src/ui/dock/mod.rs`.

| Panel | Kind | Notes |
|---|---|---|
| Test explorer | edge, like Outline. Phase 0 | The tree of section 3, a status icon per node, a filter, "show only failed". Run on each node, debug later. A toolbar for run all, rerun failed and cancel. Selection runs the checked nodes. The tree widget in `crates/kubiq/src/ui/explorer.rs` is the default for every tree. `crates/kubiq/src/ui/db/plan.rs` is the precedent for a collapsible tree with a hot node |
| Test results | bottom tab, like Logs. Phase 0 | The selected test: message, expected against actual diff, stack with clickable frames (needs open-at-line), captured output. A filtered console as in `crates/kubiq/src/ui/logs.rs` |
| Test dashboard | centre panel, or a section of the Control screen. Later | Pass, fail and skip counts, duration, slowest tests, flaky tests from history, a per-run timeline, coverage percentage. The precedent is `crates/kubiq/src/ui/stats/mod.rs`. A table can reuse `crates/kubiq/src/ui/db/grid.rs` |

A stale suite shows a banner at its root with "Reconfigure with an agent".

### Editor, chrome and input

| Item | Where |
|---|---|
| Run and debug glyphs above a test, pass and fail markers, a coverage gutter | The editor gutter, with the debugger proposal's options. Until it exists, the explorer and the navigator commands are the fallback |
| "Test at cursor" | tree-sitter queries per language, the same ones static discovery uses |
| Navigator commands: run all, run test at cursor, run file, rerun failed, debug test at cursor | The command palette |
| Key bindings | Chosen next to the debugger's F-keys. `crates/kubiq/src/app/mod.rs` binds under the "Workbench" context, and no clash has been checked (verify) |
| Status bar counts | `crates/kubiq/src/ui/status_bar.rs`, a closed function today |
| Run picker | Each suite only contributes a "Run tests" entry to `crates/kubiq/src/ui/run_tool_menu.rs` and `crates/kubiq/src/state/run_picker.rs` (`D197`) |
| Settings section: suites, trust state, the execution model binding, "Reconfigure with an agent", watch on save | `SettingsSectionSpec` in `crates/kubiq/src/ext/settings.rs` |
| Adapter icons and labels | A UI registry beside `test_adapters`, following `crates/kubiq/src/ext/runner.rs` |
| Theme tokens: pass, fail, skip, covered, uncovered | `crates/kubiq/src/theme.rs`, a value in both palettes |

### Watch mode and coverage

**Watch.** A tool's own watch (vitest, jest, `gradle --continuous`, `dotnet watch test`) is a run
that does not finish until it is cancelled. For the rest, Kubiq subscribes to `ProjectFilesChanged`,
which `crates/kubiq-host/src/watch/mod.rs` already coalesces (150 ms quiet, 1.2 s cap). It reruns the
failed set plus the tests in changed test files. Mapping a source file to its tests is a heuristic.

**Coverage.** The adapter names the report file and its format (lcov, JaCoCo, cobertura, Go
profile). The model keeps covered and uncovered line ranges per file, which the dashboard,
`tests_coverage` and the gutter read. Coverage is a profile, never the default: it slows runs and
disturbs debugging.

## 8. Phasing

| Phase | Scope | Rough cost |
|---|---|---|
| 0 | The test crate and the adapter seam. The adapters for pytest, `go test`, nextest and `cargo test`, vitest and jest. The parsers JUnit XML, test2json, jest JSON, libtest text. The worker runs commands through the user's login shell until the execution model lands. The worker on the shared cell layer. The `kubiq-tests` MCP server. The explorer tree with run actions. The results view. The tests section of project discovery | 4 to 5 weeks |
| 1 | Maven, Gradle, `dotnet test` and node:test, the TRX parser, the Java static parse, `custom` | 2 to 3 weeks |
| 2 | Debug a test. Blocked on the debugger proposal: no DAP crate is in the tree | 1 to 2 weeks |
| 3 | Watch mode, coverage and its gutter | 2 weeks |
| 4 | Dashboard, history and flaky detection, test at cursor | 2 to 3 weeks |
| 5 | Reporter shims for live status, only when a human asks for it | 2 to 3 weeks |

Java and .NET are in phase 1 because their discovery costs more: Java needs a static parse, and
.NET has two runners. If the cost allows, they move into phase 0.

## 9. Decisions this would add

- Tests are a run model of their own (items, selector, structured events), not a `ToolDef` in a
  pane. A suite only adds a "Run tests" entry to the run picker. **Cost:** a second way to run a
  command exists beside `RunTool`, and both stay in the picker.
- Kubiq owns an adapter per test tool, in a closed base set with an open `test_adapters` seam. This
  reverses the earlier draft, in which an agent wrote the command lines. **Cost:** Kubiq follows
  each tool's flag changes, and a tool without an adapter needs `custom`.
- Each tool writes its most standard report without extra packages, into a file that Kubiq places
  per run in the project's data directory. A closed set of parsers reads it, and an added adapter
  picks one. **Cost:** no live status for most tools until shims exist, Gradle's report folder needs
  special handling, and a tool with another format needs a base change.
- A project has one or more test suites, and "run all" runs every suite. **Cost:** a monorepo needs
  a suite per tool and per root.
- The test configuration binds one execution model instance per machine, and every suite uses it.
  **Cost:** a project that needs two models for two suites cannot have them.
- A run an agent starts uses the agent's full resolved isol8 run, and a model that cannot be applied
  refuses the run. Remote failure locations cross the path mapping back. **Cost:** a confined agent
  cannot run tests where its model is unavailable, and every model with mapped paths must map stack
  frames correctly.
- The tree is discovery merged with results, and shows tests that never ran. **Cost:** Maven,
  Gradle, jest and node:test need a static parse, with tree-sitter queries of their own.
- Project discovery writes the configuration, and Save is the approval. Kubiq's own write records
  the per-machine fingerprint (`D230`). An edit outside the discovery view is untrusted until a
  human approves it on this machine. **Cost:** an agent cannot reconfigure tests unattended, and a
  cloned or hand-edited configuration does not run at once.
- A stale suite (test discovery or parse failure, zero tests) opens the discovery view on the tests
  section. **Cost:** the worker has to tell "no tests" from "parser saw nothing".
- The MCP tools mirror the UI's actions one to one, and the MCP server is a client of the worker,
  not a second runner. **Cost:** attribution is required, and a new UI action needs a tool.
- One run per (project, suite, execution model instance). A request with the same selector attaches
  to the running one, and any other request queues. **Cost:** a human can wait behind an agent's run.
- The worker builds on the captured-process executor of the shared cell layer. **Cost:** the test
  worker follows the cell layer's changes.
- The IDE mode is in the base, and Studio's runbook QA slice consumes the results. **Cost:** the
  base carries a feature that Studio needs.
- A debugged test is a debug session through the debugger proposal's worker. **Cost:** the test
  runner depends on the debug phases for one of its profiles.
- Run history is persisted per project as one row per test per run, bounded. **Cost:** a new store.

## 10. Open questions

1. Where run history lives and how much: the project store, or a file under the project's data folder.
2. Whether the raw output of a run is a pty-less log pane or only a view in the results panel.
3. Whether `tests_run` also asks the human by default, beyond the configuration's approval and the
   per-machine trust.
4. Config schema versioning: a schema version, and what happens to a configuration when the schema
   or an adapter changes.
5. Existing MCP test servers (privsim/mcp-test-runner, `@paretools/test`, jwilger/mcp-pytest-runner,
   djankies/vitest-mcp) are small and of unverified maturity. Each spawns its own run, invisible to
   the UI. In-host wins for shared runs, but the tool names could be borrowed.

## Related docs

- [Project discovery proposal](./project-setup-proposal.md) — the discovery view that writes the test configuration
- [Execution model proposal](./execution-model-proposal.md) — the seam that picks how a run executes
- [Debugger proposal](../backlog/debugger-proposal.md) — the sessions, adapters and key bindings a debugged test uses
- [Panes and terminals](../../features/panes-and-terminals.md) — `RunTool` and the pane flow this does not replace
- [The IDE workbench](../../features/workbench-ide.md) — the mode the panels live in
- [Architecture](../../tech/architecture.md) — the rules the Test family follows
- [Decisions](../../tech/decisions.md) — `D101`, `D197` and `D230`
- [HITL registered dialogs](./hitl-registered-dialogs.md) — the dialog design behind a possible gate on each run
- [QA checks proposal](../backlog/qa-checks-proposal.md) — custom HTTP, SQL and script checks in the same run model
