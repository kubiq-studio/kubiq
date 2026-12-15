---
id: inbox-test-runner
title: Proposal — a multi-stack test runner with a test explorer, debug-a-test and agent tools
kind: proposal
status: proposal
summary: An agent writes a per-project test recipe (commands, placeholders, output format), a human trusts it per machine, and Kubiq owns a closed set of parsers and a host test worker, so tests for Python, Node and TypeScript, Java, .NET, Go and Rust become one structured result stream; agent-first, with end-of-run formats and a built-in MCP server in phase 0, the execution model of the starting agent, a results list, debug-a-test through the debugger proposal, then watch, coverage, shims and a dashboard, with a phased build order, the decisions it would add and the open questions.
read_when: you are deciding how Kubiq discovers and runs tests, how an agent gets structured test results, how a test is debugged, or what the IDE mode needs for a test explorer
updated: 2026-12-15
depends_on: [inbox-debugger, inbox-execution-model, feat-panes, feat-workbench-ide, feat-workbench, tech-architecture, tech-transport, tech-decisions]
---

**Kubiq would run tests as structured events instead of terminal text: one test worker in the host,
a per-project recipe that an agent writes and a human trusts, a closed set of parsers that Kubiq owns,
and one model that the results view and an MCP server read, with the explorer and the dashboard later.** An agent that today
runs `pytest` or `go test` in a pane gets a screenful of text and a process exit code, and spends
tokens guessing which test failed and why; a tree of tests with a status each, a failure with its
message and location, and a rerun-failed button is cheaper for the agent and clearer for the human.

"Task" means a kanban card in this repository, so a test execution is a **run** here. A runbook run
also has that name, so wire types say `TestRun`, for example `TestRunId`.

**The scope is agent-first.** An agent waits for the end of a run, so live status is a nicety for a
human. Phase 0 reads end-of-run formats and builds no explorer tree from discovery. The IDE mode
lives in the base. The runbook QA slice in Studio consumes these results.

## 1. What exists, what is missing

**A run today is a pseudo-terminal pane and an exit code.** `ToolDef` in
`crates/kubiq-proto/src/tools.rs` carries a command, arguments, environment and a starting folder;
`RunTool` starts it in a pane ([the pane flow](../features/panes-and-terminals.md), `D101`). The
only results are the raw `TerminalOutput` bytes and `PaneExited.code`. Runner sources
(`RunnerSource` in `crates/kubiq-host/src/runners/mod.rs`; just, make and mise) discover named
targets for the run picker (`D197`), but a target is a command line, not a test.

| Want | Today |
|---|---|
| Know which test failed | An agent reads terminal text; each framework prints differently |
| A tree of tests with a status | Nothing |
| Run one test, one file, a filter | Type the command by hand |
| Rerun the failures, debug one test, coverage, flaky tests | Nothing; debugging needs the [debugger proposal](./debugger-proposal.md) |

A pane is an opaque byte stream by rule, so none of this can be added on top of `RunTool`.

## 2. The model

The shape is borrowed from the VS Code Testing API and neotest: a tree of items, a run that targets
a subset of it, and a stream of events.

| Noun | Meaning |
|---|---|
| Test item | A node: workspace, project or package, file, suite or class, test, parameter case. Carries a name, a location (file, line) and the stable id below |
| Test id | Stable per stack and per project: pytest node id, Go `package/TestX/sub`, Rust `binary::path::name`, .NET fully qualified name, Java `pkg.Class#method`, a Node `file > describe > test` path. The parser owns the format; the rest of Kubiq treats it as an opaque string |
| Profile | Run, Debug or Coverage |
| Selector | Data, not a command: items, files, a name pattern, failed-only, tags. The recipe's placeholders turn it into that project's flags |
| `TestRunId` | A `ulid_id!` in `crates/kubiq-proto/src/ids.rs`, one per run |
| Run event | Discovered, RunStarted, TestStarted, TestPassed, TestFailed, TestSkipped, Output, RunFinished |

A failed event carries the duration, the message, expected and actual when the framework gives them,
the location of the failing frame, the stack and the captured output. A finished event carries the
counts. Results are persisted per project: the last run in full, plus the last N runs as one row per
test, which is what the dashboard and flaky detection read. Where that lives is open question 1.

## 3. Architecture

The rules in [`AGENTS.md`](../../AGENTS.md) hold: the UI and the host talk only through messages,
and the UI never assumes the tests run locally.

| Piece | Where | What it is |
|---|---|---|
| Test crate | a new leaf crate, called `kubiq-test` here (no existing crate has that name), precedent `crates/kubiq-db` | Small and closed: the model, the recipe schema and placeholder expansion, the parsers. No process code in the default feature; spawning behind a host-only feature, as the debugger proposal does for `kubiq-dap` |
| Test worker | `crates/kubiq-host/src/watch/mod.rs` is the pattern | Job plus mailbox, a thread per run. Builds on the captured-process executor of the shared cell layer (`crates/kubiq-cells/src/process.rs`, `CellExecutor` in `crates/kubiq-host/src/cells.rs`), not a new pipe spawner. Runs with pipes, not a pty. Owns the process tree and cancellation |
| Test family | a new module in kubiq-proto, precedent `crates/kubiq-proto/src/db.rs` | Messages plus `TestRunId` |
| Presets and parsers registry | `runner_sources` on `kubiq_app::Contributions` (`crates/kubiq-app/src/lib.rs`) is the pattern | An open seam for presets, so Studio or a spike can add one without touching the base. Later than phase 0 |
| MCP server | `crates/kubiq-host/src/mcp/catalogue.rs` | A new built-in row, section 6 |

### The split: the agent writes the recipe, Kubiq parses

**How to run a project's tests is project-specific and variable; reading the result is
deterministic.** Monorepos, custom scripts, docker or compose wrappers, Makefile targets and flag
combinations differ per project and per month, so Kubiq does not hard-code them, which is also the
base rule for launching harnesses. An agent inspects the project and writes a **recipe**; Kubiq owns
a small closed set of parsers and does the running, streaming and display.

### The recipe

A per-project `tests` manifest in the project's data directory (`ProjectData` in
`crates/kubiq-host/src/store/project_dir.rs`). A project-managed project keeps that directory in
`.kubiq/` (`D173`), so a team can commit the recipe. It declares one or more **test targets** (a
monorepo has several):

| Field | Meaning |
|---|---|
| Label, working directory, environment | Framework label for the icon and grouping; where and with what. The pytest interpreter comes from the environment resolver (`crates/kubiq-host/src/env_resolver.rs`) |
| Commands | Argv templates for run all, run selection, rerun failed, and optionally discover and coverage |
| Placeholders | `{ids}`, `{files}`, `{pattern}`, expanded by Kubiq from the selector (the crate does only this) |
| Output format | One parser per command, from the closed set below |
| Debug template | A DAP launch or attach template per the [debugger proposal](./debugger-proposal.md), naming its adapters |
| Shim | Optionally a Kubiq-shipped reporter shim by name, for stacks with no native stream |

The first parsers, in phase 0:

- **JUnit XML**, the universal end-of-run format: pytest `--junitxml`, jest-junit, the vitest junit
  reporter, Gradle and Maven natively, a dotnet JUnit logger or TRX, nextest JUnit and gotestsum.
- **Go `test2json`** and **nextest `libtest-json`**, native, live and free.

TAP, TRX and the Kubiq NDJSON event schema that the reporter shims emit come later. The recipe picks
one parser per command. Shims are Kubiq-shipped assets under `<config root>/tests/<stack>/`,
referenced by name and loaded by flag or environment variable, **never written into the user's
project**. No shim exists until a human asks for live status in the explorer.

A few **presets** give a zero-agent default for the common cases (`go test -json`, nextest); they
come after phase 0. Everything else comes from an agent. Section 4 is the reference the setup agent
is given, not a set of hard-coded adapters.

### The setup flow

A skill or agent definition plus MCP tools (section 6). The agent inspects the project and drafts
the recipe. **Nothing runs on the host before approval.** This is the approve-before-execute rule
of the runbook proposal. `tests_recipe_validate` only parses. The agent runs the commands in its
own shell, which may be confined, and passes the captured output plus the chosen format. Kubiq
answers whether the parser got events and gives the first parse errors.

`tests_recipe_propose` returns at once. It arms a dialog the way `ask_user_question` does
(`crates/kubiq-host/src/armed.rs`, `D210`). The dialog is raised when the agent's turn ends, and the
recipe is saved after the human answers, because its commands run arbitrary code. A changed recipe
is shown as a diff.

The recipe is also fingerprinted per machine, like agent definitions and catalog MCPs
(`crates/kubiq-host/src/trust.rs`, `D230`). A cloned or agent-edited recipe does not run until a
human trusts it on this machine. When a recipe later breaks, Kubiq says so: a parse failure or zero
tests in the results is a **recipe stale** signal, and the UI offers "ask an agent to fix it", which
reopens the flow with the failing output attached.

### The worker and the messages

A run spawns the command with piped output through the shared cell layer, reads lines on a thread
and sends events in batches. The pty is kept out of it because a pty merges stdout and stderr and
adds colour and line wrapping that a parser must undo. The raw output is still wanted by a human,
so the worker mirrors it into a console view (optionally a pty-less log pane, open question 2).
Trimmed output and paging for the agent can follow the runbook's retained-log tools in
`crates/kubiq-host/src/mcp/catalogue.rs`.

| Direction | Messages |
|---|---|
| UI to host | run tests (selector, profile), cancel run, query results (a run, a test, history), and optionally list tests |
| Host to UI | run event batches, run finished, results, and optionally tests discovered |

A new row goes in the [transport contract](../tech/transport-contract.md), with a dispatch arm in
the coordinator, a receiver in `crates/kubiq/src/app/wire.rs` and an arm in the id mapping in
`crates/kubiq/src/app/hosts.rs`. The pane id rule is met as the debugger proposal does: the run
carries the pane id of its console, or the project's pane when it has none. The worker, the process
and the files are all on the host's side, so a remote host works unchanged.

### Reporter shims

Most stacks have no stable live stream in their default output. The recipe uses the framework's
native file report (JUnit XML or TRX) read at the end. That loses live status, which an agent does
not need. The shims Kubiq would ship, once a human asks for live status in the explorer: a pytest
plugin through `-p` and `PYTHONPATH`, a vitest or jest reporter file, a Gradle init script with a
test listener, a JUnit Platform listener jar for Maven, a VSTest logger assembly. Each writes one
JSON object per line.

### Discovery

Discovery is an optional recipe command. Phase 0 builds the tree from results, not from discovery.
The command is a listing command, or, for a stack with no listing command, a static parse. The outline in
`crates/kubiq/src/ui/outline.rs` extracts names and lines through tree-sitter but not attributes or
decorators, so it cannot tell a test from a function; a static parse needs its own queries (Java
`@Test`, `describe` and `it` calls, `t.Run` literals).

## 4. Per stack: the setup agent's reference

This section is what the setup agent is given and what the presets are cut from; it is not code
Kubiq hard-codes. Commands and flags came from reading documentation, and every one marked (verify)
has not been run here. Parsers must be tolerant of output schemas: ignore unknown fields.

| Stack | Detect | Discover | Select a subset | Live results | Debug | Coverage | Watch |
|---|---|---|---|---|---|---|---|
| Python, pytest | pytest.ini, `[tool.pytest.ini_options]`, conftest, dependency | `pytest --collect-only -q` | node id, `-k`, `-m`, `--lf` | injected plugin; `--junitxml` fallback | debugpy | pytest-cov to lcov | Kubiq-side |
| Node, vitest | config file, dependency | `vitest list --json` | file plus `-t` | custom reporter | js-debug | v8 or istanbul lcov | native |
| Node, jest | config file, dependency | `--listTests` (files only) plus static parse | `-t` | custom reporter | js-debug | lcov | native |
| Node, node:test | `node --test` scripts | none; static parse | `--test-name-pattern` | custom reporter | js-debug | `--experimental-test-coverage` (verify) | `--watch` |
| Java | Gradle or Maven plus JUnit | static parse, or JUnit Console Launcher | `--tests`, `-Dtest` | init script or listener jar; XML fallback | java-debug attach | JaCoCo XML | `--continuous` |
| .NET | test project with a test SDK or framework package | `dotnet test --list-tests` | `--filter` | VSTest logger; TRX fallback | netcoredbg | coverlet cobertura | `dotnet watch test` |
| Go | go.mod plus `_test.go` | `go test -list` | `-run` | `go test -json` | delve test mode | `-coverprofile` | Kubiq-side |
| Rust | Cargo.toml | nextest list JSON, or libtest `--list` | nextest filterset, or name `--exact` | nextest libtest-json-plus; libtest text | CodeLLDB | `cargo llvm-cov` lcov | Kubiq-side |

### Python

- **pytest.** Discover with `pytest --collect-only -q` (node ids `path::Class::test[param]`); select
  by node id, `-k`, `-m` or `--lf`. Live results from a shim plugin (`-p`) hooking
  `pytest_runtest_logreport`, or pytest-reportlog JSONL if installed. Coverage: pytest-cov with
  `--cov-report=lcov`. Run under the project's virtualenv interpreter; xdist reports through
  workers, so the plugin must run in the controller (verify).
- **unittest.** No collect flag: a bootstrap script with `TestLoader` and a custom `TestResult`.

### Node and TypeScript

- **vitest.** `vitest list --json` (4.1 adds `--static-parse`; verify the schema); select by file and
  `-t` (file:line, verify); a custom reporter writes NDJSON from `onTestCaseResult`.
- **jest.** `--listTests` yields files only, so names come from a static parse; `-t` selects; a
  custom reporter streams, `--json` is the end-of-run fallback.
- **node:test.** No listing; `--test-name-pattern` selects; a custom reporter or the built-in JUnit
  reporter gives results.
- **Package manager and monorepo.** The lockfile picks `npm`, `pnpm`, `yarn` or `bun`; the nearest
  config wins.
- **Debug.** One process so js-debug sees one target: vitest `--pool=forks` with one fork or
  `--no-file-parallelism` (flags changed in vitest 4, verify), jest `--runInBand`, node
  `--test-isolation=none` (verify); `--testTimeout=0`. Coverage: v8 or istanbul lcov.

### Java

The weakest listing story: JUnit has no first-class list command.

- **Discover.** A static parse of `@Test`, or the JUnit Console Launcher `discover` (1.10 and later,
  verify) with the project classpath, or jdtls with java-test.
- **Select.** Gradle `--tests 'pkg.Class.method'` (`--rerun`, verify); Maven `-Dtest='Class#method'`
  with `-Dsurefire.failIfNoSpecifiedTests=false`.
- **Live.** A Gradle init script `TestListener` writing NDJSON; for Maven a `TestExecutionListener`
  jar through ServiceLoader. Fallback: the XML in `build/test-results/test` or
  `target/surefire-reports`, one file per class.
- **Debug.** `gradle test --debug-jvm` (port 5005, suspended) or `mvn test -Dmaven.surefire.debug`,
  then attach; `maxParallelForks` 1. **Coverage.** JaCoCo XML, not lcov, so a parser to add.

### .NET

- **Two runners.** VSTest and Microsoft.Testing.Platform (MTP); telling them apart from the project
  file, and the MTP flags, need verifying.
- **Discover.** `dotnet test --list-tests` (text, not JSON), or the MTP executable `--list-tests`.
- **Select.** VSTest `--filter "FullyQualifiedName~X"`; MTP differs (verify).
- **Live.** A VSTest logger assembly via `--test-adapter-path` and `--logger`; TRX fallback.
- **Debug.** VSTest `VSTEST_HOST_DEBUG=1` prints the testhost process id and waits: parse it and
  attach netcoredbg. MTP: launch the test executable under netcoredbg. **Coverage.** coverlet
  cobertura. **Watch.** `dotnet watch test`.

### Go

The best stream of any stack.

- **Discover.** `go test -list '.*' ./...` lists top-level tests only; subtests come from a static
  `t.Run` parse or appear when the run reports them.
- **Select.** `-run '^TestX$/^sub$'` with `-count=1` so the cache does not answer.
- **Live.** `go test -json` (`test2json`): `Time`, `Action` (start, run, pause, cont, pass, fail,
  skip, output, bench), `Package`, `Test`, `Elapsed`, `Output`; output arrives interleaved per test.
- **Debug.** delve test mode with `-test.run`, `-test.timeout=0`, `-test.parallel=1`.
  **Coverage.** `-coverprofile`, Go's own format.

### Rust

- **Discover.** `cargo nextest list --message-format json` (documented, stable), or per binary
  `cargo test -- --list --format terse`. Nextest is used when `cargo nextest --version` succeeds.
- **Select.** nextest `-E 'test(=name)'`; libtest `name -- --exact`.
- **Live.** nextest with `NEXTEST_EXPERIMENTAL_LIBTEST_JSON=1` and `--message-format
  libtest-json-plus` is experimental: pin the version, keep the parser tolerant. libtest's own JSON
  is nightly-only (RFC 3558), so plain libtest means pretty text; nextest can write JUnit at the end.
- **Debug.** `cargo test --no-run --message-format=json` gives the executable; run it under CodeLLDB
  with `[name, --exact, --nocapture, --test-threads=1]`, cwd the crate root, cargo environment
  (`CARGO_MANIFEST_DIR`). **Coverage.** `cargo llvm-cov --lcov`. **Watch.** Kubiq-side.

## 5. Debug a test

Per the debugger proposal, the recipe's debug template expands, with the selection, into a
`kubiq-dap` launch or attach config and the session is an ordinary `DebugSessionId` in the debug
worker; the test runner adds no debugger code, and the setup agent writes the template. What makes
a test debuggable:

| Pitfall | Handling |
|---|---|
| A breakpoint outlives the test timeout | Disable timeouts in the debug profile: pytest `--timeout=0`, vitest `--testTimeout=0`, Go `-test.timeout=0` |
| Parallel workers hide the target | Force one: `-p no:xdist` or `-n0`, `--runInBand`, `-test.parallel=1`, `--test-threads=1`, `maxParallelForks` 1 |
| Coverage distorts stepping | The Debug profile never carries coverage flags (`--no-cov`) |
| Build first; attach after suspend | Rust and .NET build before the launch; Java and .NET start suspended, wait for the port or process id, then attach |

The F-key bindings and the toolbar are the debugger proposal's. A test result shows a debug button,
and when the debug session ends the run closes with the result the framework reported, so a human
can debug the failure and still see it on the tree.

## 6. The agent surface

A new built-in server, `KUBIQ_TESTS`, slug `kubiq-tests`. The slug `test` already exists in the
catalogue; it is the wiring proof, not a test runner, hence the new name. Answers are TOON. The
recommendation is to add it to `WORKER_MCPS`, the set every worker agent gets.

| Tool | What it does |
|---|---|
| tests_recipe_get | The current recipe, and whether it is flagged stale |
| tests_recipe_propose | Submit a drafted recipe. It answers at once. A dialog is armed, and the recipe is saved after the human answers |
| tests_recipe_validate | Parse output that the agent captured in its own shell, with the chosen format. Answers whether the parser got events, with the first parse errors. Runs nothing |
| tests_list | A compact tree, filtered by path or pattern, with the last status of each test. Built from results, or from discovery when the recipe has it |
| tests_run | A selector and a profile (run or coverage), waiting or async; answers a run id and a summary |
| tests_results | A run's failures first: message, location, trimmed output and diff; `only_failed` and `max_items` caps |
| tests_rerun_failed | Rerun the failures of a run |
| tests_debug | Start a debug session on one test; answers a `DebugSessionId` usable with the debugger proposal's tools. Phase 2 |
| tests_coverage | Uncovered ranges for a file. Later phase |
| tests_cancel | Stop a run |

Phase 0 ships `tests_run`, `tests_results`, `tests_rerun_failed`, `tests_cancel` and the recipe
tools.

Design rules:

- **Failures first, truncated with a count.** A passing run answers in one line; a failing run
  answers the failures, each capped, with how much was cut.
- **Shared runs.** A run an agent starts appears in the explorer, attributed to it, and the agent
  sees the human's runs, as with the debug session.
- **Concurrency.** One run per project and test target at a time. A request with the same selector
  attaches to the running one. Any other request queues.
- **Execution model.** A run a human starts uses the tests channel's execution model, `user` by
  default. A run an agent starts through the MCP server (`tests_run`, `tests_rerun_failed`,
  `tests_debug`) uses **the starting agent's execution model**, isol8 when that agent is confined.
  The [execution model proposal](./execution-model-proposal.md) owns the seam. A model that cannot
  be applied refuses the run. It never falls back to `user`.
- **Trust.** The recipe is the gate: its commands run arbitrary code, so saving or changing one needs
  approval, a changed recipe is shown as a diff, and a cloned or agent-edited recipe waits for
  trust on this machine. Running a trusted recipe is not a free action for a confined agent. The
  host worker runs as the user, so a run that skipped the agent's execution model would let a
  confined agent do what its own shell cannot. That is the reason for the rule above. No gate per
  run by default. Open question 3 asks whether a setting adds one for `tests_run` and `tests_debug`.
- **Two guides.** The server's instructions teach the run loop: list, run a narrow selector, read
  failures, fix, rerun failed, then the file, then everything. A setup skill teaches the recipe
  loop: inspect, draft, validate, propose, and reuse a preset where one fits.

## 7. UI changes in IDE mode

See [the IDE workbench](../features/workbench-ide.md). The IDE mode is in the base. Studio's
runbook QA slice consumes these results. Phase 0 needs only a minimal results list. The rest of this
section is later phases. The editor gap is the same as the debugger proposal's: no gutter marker or
click API and no open-file-at-line helper, and those are prerequisites for the gutter items.

### Panels

`PanelKind` in `crates/kubiq/src/state/dock.rs` gets new variants, with arms in
`crates/kubiq/src/ui/dock/mod.rs`.

| Panel | Kind | Notes |
|---|---|---|
| Test explorer | edge, like Outline | A tree with a status icon per node, a filter, run and debug buttons on each node, group by file or suite, show only failed. The tree widget in `crates/kubiq/src/ui/explorer.rs` is the default for every tree; `crates/kubiq/src/ui/db/plan.rs` is the precedent for a collapsible tree with a hot node |
| Test results | bottom tab, like Logs | The selected test: message, expected against actual diff, stack with clickable frames (needs open-at-line), captured output. A filtered console as in `crates/kubiq/src/ui/logs.rs` |
| Test dashboard | centre panel, or a section of the Control screen | Pass, fail and skip counts, duration, slowest tests, flaky tests from history, a per-run timeline, coverage percentage. The precedent is `crates/kubiq/src/ui/stats/mod.rs`; a table can reuse `crates/kubiq/src/ui/db/grid.rs` |

### Editor, chrome and input

| Item | Where |
|---|---|
| Run and debug glyphs above a test, pass and fail markers, a coverage gutter | The editor gutter, with the debugger proposal's options. Until it exists, the explorer plus navigator commands are the fallback |
| "Test at cursor" | tree-sitter queries per language, the same ones static discovery uses |
| Navigator commands: run test at cursor, run file, rerun failed, debug test at cursor | The command palette |
| Key bindings | Chosen next to the debugger's F-keys; `crates/kubiq/src/app/mod.rs` binds under the "Workbench" context and no clash has been checked (verify) |
| Status bar counts | `crates/kubiq/src/ui/status_bar.rs`, a closed function today |
| Run picker | Tests stay separate from `ToolDef`. An npm runner source exists (`crates/kubiq-host/src/runners/npm.rs`), but a recipe target only contributes a "Run tests" entry to the picker in `crates/kubiq/src/ui/run_tool_menu.rs` and `crates/kubiq/src/state/run_picker.rs` (`D197`) |
| Settings section per test target: enable, recipe status and "edit with an agent", watch on save | `SettingsSectionSpec` in `crates/kubiq/src/ext/settings.rs` |
| Theme tokens: pass, fail, skip, covered, uncovered | `crates/kubiq/src/theme.rs`, a value in both palettes |

`kubiq_app::Contributions` (`crates/kubiq-app/src/lib.rs`) opens `mcp_servers`, `ext_panels` and
`ext_receivers` beside rail modes, settings sections, bar menus, runner kinds, viewers, task
providers and runner sources. The presets registry would be
a new open seam, with an icon and label per framework following `crates/kubiq/src/ext/runner.rs`.

### Watch mode and coverage

**Watch.** A framework's own watch (vitest, jest, `gradle --continuous`, `dotnet watch test`) is a
run that never finishes until cancelled. For the rest, Kubiq subscribes to `ProjectFilesChanged`,
which `crates/kubiq-host/src/watch/mod.rs` already coalesces (150 ms quiet, 1.2 s cap), and reruns the
failed set plus the tests in changed test files; mapping a source file to its tests is a heuristic.

**Coverage.** The recipe names a report file and its format (lcov, JaCoCo, cobertura, Go profile).
The model keeps covered and uncovered line ranges per file, which the dashboard, `tests_coverage`
and the gutter read. It is a profile, never the default: it slows runs and disturbs debugging.

## 8. Phasing

| Phase | Scope | Rough cost |
|---|---|---|
| 0 | The recipe, the parsers (JUnit XML, Go `test2json`, nextest `libtest-json`), the worker, the MCP tools (`tests_run`, `tests_results`, `tests_rerun_failed`, `tests_cancel` and the recipe tools), a minimal results list. No explorer tree, no presets, no debug | 1.5 to 2 weeks |
| 1 | Presets, the explorer tree, optional discovery commands, TAP and TRX parsers | 2 weeks |
| 2 | Debug a test. Blocked on the debugger proposal: no DAP crate is in the tree | 1 to 2 weeks |
| 3 | Reporter shims for live status, only when a human asks for it, and .NET and Java reference recipes | 2 to 3 weeks |
| 4 | Watch mode, coverage and its gutter | 2 weeks |
| 5 | Dashboard, history and flaky detection, static discovery polish, test at cursor | 2 to 3 weeks |

Phase 0 needs no gutter and no tree: an agent sets up the recipe, runs tests and reads failures,
and the human reads the results list. The explorer and the dashboard of section 7 land in the later
phases.

## 9. Decisions this would add

- Tests are a run model of their own (items, selector, structured events), not a `ToolDef` in a pane.
  **Cost:** a second way to run a command exists beside `RunTool`.
- How to run a project's tests is a per-project recipe that an agent writes and the user approves;
  Kubiq hard-codes no stack's command line, and owns only a closed set of parsers. **Cost:** a
  project has no tests until a recipe exists, except where a preset applies.
- Recipe approval is an armed dialog (`D210`), and a changed recipe is re-approved. **Cost:** an
  agent cannot reconfigure tests unattended, and the save waits for the end of the agent's turn.
- The recipe lives in the project's data directory, so a team can commit it, and it is fingerprinted
  per machine (`D230`). **Cost:** a cloned or agent-edited recipe does not run until a human trusts
  it on this machine.
- Validation only parses. The agent runs the commands in its own shell and passes the output.
  **Cost:** the agent needs a shell that can run the tests, and Kubiq cannot check that the
  commands work on the host.
- A broken recipe is reported as stale (a parse failure or zero tests) and offered to an agent to
  repair. **Cost:** the worker has to tell "no tests" from "parser saw nothing".
- The first phase is agent-first. It reads end-of-run formats (JUnit XML, `test2json`,
  `libtest-json`) and builds no tree from discovery. Reporter shims come only when a human asks for
  live status. Watch mode, coverage and the dashboard come later. **Cost:** no live status in the
  explorer at first, and a shim to maintain per stack later.
- The worker builds on the captured-process executor of the shared cell layer. **Cost:** the test
  worker follows the cell layer's changes.
- A run an agent starts uses the starting agent's execution model, `user` by default for a human.
  A model that cannot be applied refuses the run and never falls back to `user`. **Cost:** a
  confined agent cannot run tests where its model is unavailable, and the tests channel depends on
  the execution model proposal.
- The IDE mode is in the base, and Studio's runbook QA slice consumes the results. **Cost:** the
  base carries a feature that Studio needs.
- One run per project and test target. A request with the same selector attaches to the running
  one, and any other request queues. **Cost:** a human can wait behind an agent's run.
- Tests stay separate from `ToolDef`. A recipe target only adds a "Run tests" entry to the run
  picker. **Cost:** two ways to start a command stay in the picker.
- Wire types say `TestRun`, because "run" also names a runbook run. **Cost:** a longer name.
- The agent and the human share runs, and the MCP server is a client of the worker, not a second
  runner. **Cost:** attribution is required.
- A debugged test is a debug session through the debugger proposal's worker. **Cost:** the test
  runner depends on the debug phases for one of its profiles.
- Run history is persisted per project as one row per test per run, bounded. **Cost:** a new store.

## 10. Open questions

1. Where run history lives and how much: the project store, or a file under the project's data folder.
2. Whether the raw output of a run is a pty-less log pane or only a view in the results panel.
3. Whether `tests_run` also asks the human by default, beyond the recipe approval and the per-machine
   trust.
4. How presets and agent recipes coexist: a preset as a fallback when no recipe exists, a template
   the agent starts from, or both; and whether a preset upgrade can silently change behaviour.
5. Recipe versioning: a schema version, and what happens to a recipe when the schema or a parser
   changes.
6. Existing MCP test servers (privsim/mcp-test-runner, `@paretools/test`, jwilger/mcp-pytest-runner,
    djankies/vitest-mcp) are small and of unverified maturity. Each spawns its own run, invisible to
    the UI; in-host wins for shared runs, but the tool names could be borrowed.

## Related docs

- [Debugger proposal](./debugger-proposal.md) — the sessions, adapters and key bindings a debugged test uses
- [Panes and terminals](../features/panes-and-terminals.md) — `RunTool` and the pane flow this does not replace
- [The IDE workbench](../features/workbench-ide.md) — the mode the panels live in
- [Architecture](../tech/architecture.md) — the rules the Test family follows
- [Decisions](../tech/decisions.md) — `D101` and `D197`
- [Execution model proposal](./execution-model-proposal.md) — the seam that picks how a run executes
- [HITL registered dialogs](./hitl-registered-dialogs.md) — the dialog design behind a possible gate on each run
- [QA checks proposal](./qa-checks-proposal.md) — custom HTTP, SQL and script checks in the same run model
