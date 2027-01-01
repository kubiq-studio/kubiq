---
id: feat-logs
title: Logs
kind: feature
status: current
summary: One sink every subsystem writes its diagnostics to, and the console panel that reads it back with a subsystem selector and a level floor.
read_when: you are adding a log event, adding or renaming a subsystem, changing what the console shows or where it sits, or chasing why something the application did left no trace
updated: 2027-01-01
verified: 2026-12-15
code_anchors: [crates/kubiq-proto/src/log.rs, crates/kubiq-proto/src/vitals.rs, crates/kubiq-host/src/vitals.rs, crates/kubiq/src/state/logs.rs, crates/kubiq/src/ui/logs.rs, crates/kubiq/src/state/dock.rs, crates/kubiq-app/src/lib.rs]
depends_on: [tech-architecture, feat-panes]
review_cycle: monthly
---

# Logs

## Purpose

Kubiq runs several things at once that can fail independently: each window, the coordinator,
a pseudo-terminal and a reader thread per pane, and the harness library composing a run underneath
all of it. When one of them misbehaves, the question is always the same — what did the others say
while it happened. The log system answers it in one place: every subsystem's diagnostics land in one
ring, and the console reads that ring with the two controls the question needs, which subsystem and
how loud. It sits where the user puts it: a panel in the window's dock, beside a terminal, in a
group of its own, or wherever it has been dragged to. `KUBIQ_LOG_FILE` gives the same records a
second home that outlives the process — see below.

## Behaviour

**A subsystem logs with `tracing` and nothing else.** There is no sink to acquire, no handle to
thread through a signature and no registration step. `tracing::info!` from anywhere in the process
is collected, which is what makes the system central rather than a convention: a crate that has
never heard of Kubiq — the harness library, the emulator, the framework — is collected on the same
terms as Kubiq's own modules.

**A record's subsystem is derived, not declared.** The event's target is the emitting module's path,
and the map from module to subsystem lives in one function. Ten subsystems: **UI** for the window,
its screens, the state they draw and the emulator; **Coordinator** for the coordinator, the
conversation bridge, the bus and the processor time of the process; **PTY** for pseudo-terminals; **Harness** for the embedded library
and, in this crate, `kubiq_host::agent` — the seam where Kubiq composes a run, signs an account's
config home in, and retires a run directory; **MCP** for the surface Kubiq exposes to the agents it
hosts; **Search** for the file search worker, the project watcher and the index; **Database** (`Subsystem::Db`) for
the database engine's statement log (`kubiq_db`, under the target `kubiq_db::sql`) and the host's
sessions (`kubiq_host::db`), whose lines carry the project, connection, session, elapsed time and
row count but never a connection string or a password; **Web** for a web panel's
vendor bundle fetch, its loopback server, its bridge and the embedded browser; **Connectors** for the
sign-ins, app registrations and token refreshes of external services (`kubiq_host::connectors`), whose
lines never carry a token or a secret; and **External** for
everything else that logs. Nothing falls through — an unrecognised target is External, not missing.

**Records travel one way.** Producers write and never read. The console reads and writes nothing a
producer can see, and the only thing it asks of the sink is to be emptied. That is what makes a sink
shared by both halves something other than a way around the bus: it carries no pane state, no path
and no handle, and neither half learns anything from it — see `D24`.

**The ring holds five thousand records and says what it dropped.** The oldest goes when the next one
arrives, and the count of what went is kept and reported beside the record count, because a console
that silently loses its beginning is a console that lies.

**One ring for the whole process.** Every window's console shows every window's subsystems, which is
the point: one host serves every window, and a question about one window is often asked from
another. Clearing empties it for all of them at once.

**What reaches the ring is `RUST_LOG`'s decision.** With nothing set, Kubiq's own modules and the
harness library are collected down to debug and everything else only when it complains —
`kubiq=debug,kubiq_app=debug,kubiq_host=debug,kubiq_proto=debug,kubiq_db=debug,agent_manager=debug,gpui_terminal=debug,warn`.
The same filter feeds a writer on standard error, so a run from a terminal reports without the
console being open — and a headless `--serve` run, which opens no window at all, has that writer as
its only report. A double-clicked run has no such report at all: `detach_console` in
`crates/kubiq-app/src/lib.rs` points its standard error at `NUL` once the launch is alone in its
console, so that writer's output goes nowhere and the ring, read through this console panel, is the
whole of what such a run can show. [`../tech/operations.md`](../tech/operations.md) owns the
commands that set the filter and `detach_console`'s own mechanism.

**`KUBIQ_LOG_FILE` gives the diagnostics a third home that outlives the process.** The ring is
emptied by `clear()` and gone at the next restart; standard error is gone the moment the terminal
that held it closes. Naming a path in `KUBIQ_LOG_FILE` opens it — created if missing — and appends
the same formatted lines a terminal would have seen, under the same filter, for as long as the
process runs. It is append-only and unrotated: a long investigation grows one file, on purpose,
rather than losing its beginning to a rotation policy. It holds no secrets, for the same reason the
ring does not — see below. A path that cannot be opened is not a reason to fail `install()`: the
file layer is simply not added, and the ring and standard error report exactly as they would
without it.

**A panic always leaves a trace, with or without `KUBIQ_LOG_FILE`.** `install()` chains a panic hook
in front of the existing one: on any thread it appends a timestamp, the thread name, the message,
the location and a forced backtrace to `crash.log` (`log::crash_log_path()` — `~/Library/Logs/Kubiq`
on macOS, `%LOCALAPPDATA%\Kubiq\Logs` on Windows, `$XDG_STATE_HOME/kubiq` or `~/.local/state/kubiq`
elsewhere), emits the same text as an `error` record (so the ring and `KUBIQ_LOG_FILE` get it), then
runs the previous hook so standard error still reports. Both binaries and the drone mode reach it
through `install()`. The file is append-only and unrotated; a directory that cannot be created is
skipped silently.

**The Harness subsystem is the structured bridges reporting.** A harness driven as a conversation
speaks JSON on a pipe, and `crates/agent-manager/src/io/` is where that is read: every frame it
decodes into an event is a `debug` record naming the event, and every raw frame, in both
directions, is a `trace` record naming the direction and the line. The events are what a transcript
that draws nothing is diagnosed from; the raw frames are what a mapping that drops something is.
The host's own side of the same conversation logs under Coordinator, because that is where
`crates/kubiq-host/src/conversation.rs` lives.

**Raw frames are asked for by name.** A prompt and the contents of every file a harness reads travel
in them, so the default filter's `agent_manager=debug` collects the decoded events and leaves the
frames out; `RUST_LOG=agent_manager::io=trace` is what turns them on for a run that needs them. The
reason is not the one that keeps terminal bytes out below — it is that a diagnostic ring is a poor
place to keep the user's own code, and a reader who wants it there should have said so. No control
in the console asks for it, which is a row in [`../backlog.md`](../backlog.md).

**The log says where the processor time goes.** Each minute, a `debug` record names the components
that used the processor, in cores, and what the work counters grew by. When the process uses 0.9
cores or more for 30 seconds, a `warn` record says the same, with the busiest processes that Kubiq
started. It comes again each five minutes while the use stays high, and an `info` record says when it
ends. Both are in Coordinator, so a run of many hours with `KUBIQ_LOG_FILE` set can be read back:

```text
high processor use: 3.38 cores in 30 s, kubiq-index=3.31 main=0.05 ended=0.02, bus_to_host=+12 … index_builds=+9 index_queue=4 children=claude(4121)=0.12
```

A component is the name of a thread without its id. `main` is the thread that draws. `ended` is the
time of threads that started or ended between two samples. `unnamed` is the threads with no name.
On macOS that includes the background tasks of the interface, and on Linux they are `Worker`. On
Windows the whole process is `ended`.

**Terminal bytes are never logged.** A harness drives a screen at full refresh; putting that stream
in a diagnostic ring would cost more than the harness it is diagnosing and would leak what the agent
said into a buffer nobody asked for. What is logged about a pane is its lifecycle: opened at a size,
started, stream ended, exited, failed.

**The console is a panel.** It has its own tab, its own toolbar and its own place in the
arrangement, so it is dragged, tabbed beside a terminal, split, zoomed and moved to any region of
the dock like anything else in it, which is what lets a pane and the console be read at once. **It
is opened on demand and closes like anything else.** A fresh window's arrangement does not
hold it: the `Logs` row on the new-pane control's menu is what puts it on screen — the region it
sits in opens and its tab comes to the front — and its tab's × takes it away again. That row is
drawn whether or not a project is open, which is the state the console is most worth reaching in. A
window that was left with the console open comes back with it, like every other panel in a saved
arrangement.

**The console's panel holds the keyboard while it is displayed.** A pane that is off screen must
not keep receiving keystrokes, so a panel that is not a terminal becoming its group's displayed tab
leaves no pane focused at all, and a terminal panel becoming one hands the keyboard back to its
harness. Nothing types into a terminal nobody can see.

**The tab reports the loudest thing the ring holds.** A record at `WARN` or above puts a dot of its
own colour on the console's tab and the same colour on the panel's left edge, so it is visible while
the console is a background tab; clearing the ring clears both. That is the whole notification
surface — nothing steals the view from the agent the user is watching.

**Three controls decide what is drawn.** The subsystem selector picks one subsystem or `All`; the level
selector sets a floor, so `WARN` means warnings and errors; the search field keeps only the rows whose
message or subsystem contains its text, ignoring case, and marks every match in the row on the
search-hit ground. The three compose. Escape in the field empties it (and, on an empty field, goes on
to the window); Cmd+C and Cmd+A in the field are the field's, not the console's. All three sit in the
console's own toolbar row, above the records and beside the record count, the follow switch and
`Clear`, and all three are the window's own state, so two windows can watch the same ring through
different filters.

**A row states when, how loud, from where and what.** Time in the reader's own zone to the
millisecond, the level as a coloured word, the subsystem, and the message with any structured fields
appended as `key=value`. A warning or an error carries its status colour on the message as well as
the level word, which is what makes one findable in a wall of debug. A message is one line and is
cut off by default; the toolbar's **Wrap lines** toggle (the `view-wrap` icon with a tooltip, kept in
the window's memory like the filter) lets it wrap to its full height instead. A wrapped message
breaks at the panel's width — time, level and subsystem keep their columns and the message takes
the rest — and a row is measured again when the panel's width changes.

**Rows are selectable.** A click selects one row, shift-click extends from the last plain click to
the clicked row, and cmd-click (Ctrl elsewhere) toggles one in or out; the selection is drawn with
the selected surface token and is kept by sequence number, so the ring dropping its front does not
slide it. Cmd+C (Ctrl+C elsewhere) copies the selected rows while the console holds the keyboard —
it takes it on a click — as plain text, one row per line, in the displayed order `time level
subsystem message`. A right-click on a row opens a menu: **Copy** (the selection if the row is in
it, otherwise the clicked row), **Copy message** (the same rows, message text only) and **Select
all** (every row the filter shows). Clearing the ring clears the selection.

**Following keeps the tail in view.** With it on, an arriving record scrolls the list; with it off,
the list stays where the reader put it. Records keep arriving either way.

**A burst is one redraw.** The sink nudges each console when a record arrives, the nudge carries
nothing, and the window coalesces whatever else arrives behind a short settling delay. That is also
what stops a record emitted while drawing from redrawing the frame that emitted it.

## Contract

No transport message. The sink is process-wide and both halves write to it directly, which is the
one thing in Kubiq that crosses the UI/coordinator line without the bus, and the reason it is
recorded as a decision rather than left as an exception. When the coordinator becomes its own
process, its records need the transport like everything else; that is filed in
[`../backlog.md`](../backlog.md).

State: `LogState` for the console's filter, its search (`set_query`, `search`, `match_ranges`), its
follow and wrap flags, the selection and the row
menu (`LogPress`, `LogAction`, `row_text`, `rows_text`), `PanelKind::Logs` for the panel
itself, and `MenuId::LogSubsystem` and `MenuId::LogLevel` for the two selectors and `MenuId::LogRow` for the row
menu. The arrangement the
panel sits in, and the focus rule it takes part in, belong to
[`panes-and-terminals.md`](./panes-and-terminals.md).

## Implementation

`crates/kubiq-proto/src/log.rs` is the sink. `install()`, called from the binary before the window and the
host exist, puts two or three layers behind one `EnvFilter`: the ring, a plain writer on standard
error, and — when `KUBIQ_LOG_FILE` names a path that opens — `file_layer()`'s writer on that file,
append-only, `with_ansi(false)` since a file has no terminal to colour. `file_layer()` returns
`None` when the variable is unset or the path cannot be opened, and `install()` folds that `None`
into the same `.with(...)` chain rather than branching on it, so a bad path costs nothing beyond
the file layer it did not add. The ring layer turns an event into a `LogRecord` — sequence number,
timestamp, level, subsystem, target, and the message with its fields — and pushes it into a
`VecDeque` of shared records under a mutex. `Subsystem::of` is the module-to-subsystem map, and it
tests the specific prefixes first, because `kubiq_host::pty` is also `kubiq_host`, and the bare
`kubiq` arm is last because every one of Kubiq's crates starts with it, so a host module that no
earlier arm names files under UI. A target is the emitting
module's path, so it carries the crate name: the map is `kubiq_host::pty`, `kubiq_host::coordinator`,
`kubiq_host::conversation`, `kubiq_host::vitals`, `kubiq_proto::bus`, `kubiq_host::mcp`,
`kubiq_host::search`, `kubiq_host::watch`, `kubiq_host::index`, and — tested before the bare `kubiq` arm — `kubiq_host::web_assets`,
`kubiq::web_export`, `kubiq::app::web_panel` and `kubiq::ui::web_view` for Web, and `kubiq_host::agent`
for Harness, and a crate renamed without the map following it files every record under External
while compiling perfectly.

`logs()` is the ring, held in a `OnceLock`. `snapshot()` filters and hands back shared records, so a
console's read costs a pointer each and never holds the lock across a frame; `counts()` answers the
record readout and `loudest()` the tab's dot; `clear()` empties both; `subscribe()` hands out a
channel a window is nudged through, and a listener whose window has gone is dropped on the next
push.

`crates/kubiq/src/state/logs.rs` holds `LogState`: the chosen subsystem, the level floor, the search
query and its generation, the follow flag, and the index arithmetic the two selectors are drawn and
answered with. The search runs after the sink's own filter, in the window (`AppState::log_rows`),
because the sink's `Filter` is shared by every reader and knows nothing about text. It holds no
records — those belong to the sink, which is why the console's state is a default rather than a
fixture.

`crates/kubiq/src/ui/logs.rs` draws the panel. `render()` is the whole of it, a toolbar row over the
records; the toolbar is the search field (`AppState::log_search`, mirrored into `LogState` on every
change) and `actions()` — the two selectors, the record readout, the wrap and follow switches and
`Clear` — and `body()` is a `gpui::list` of rows (variable height, so a wrapped row measures itself; it is reset
when the first row, the filter, the search or the wrap flag changes and spliced when rows only
arrive; the list itself drops every measurement when its width changes) on a
surface like a pane's, with the row menu as a child. Rows pad rather than margin, which the list
cannot see, and a row is `w_full`: the list lays each row out as a root with its width only as
*available* space, and an auto-width flex row there is sized to the sum of its children rather than
to that width — the message cell is then never squeezed and a long message is clipped at the
panel's edge instead of wrapped. `line()` is a row as drawn, without its pointer handling, so a test
can lay it out. `level_colour()`
is what a level is reported in, on a row and on the tab's dot alike.

`AppState` owns the filter state, the list's scroll handle, and the task started in `for_project()`
that drains the sink's nudges and asks the window to redraw. The console's keyboard belongs to its
panel, like every other panel's. `pick_log_subsystem()`, `pick_log_level()`, `toggle_log_follow()`
and `clear_logs()` are the rest.

`crates/kubiq-host/src/vitals.rs` writes the records of the processor time. The coordinator starts
one sampler thread for each process. It reads the time of every thread each two seconds: from
`/proc/self/task` on Linux and from the Mach thread list on macOS. `Alarm` decides when high use is a
warning. The counters are in `crates/kubiq-proto/src/vitals.rs`, because the bus counts there and
both halves can add to them. A new counter is one `static` and one row of `ALL`.

The events themselves are spread across the subsystems that own them: a window opening, a workspace
started or failed, a conversation started, updated, failed or stopped, a pane closed and its harness
killed, a pseudo-terminal opened at a size, a pane's stream ending, a pane exiting, and a message
that arrived at the half that may only send it. The harness library's own are all under
`crates/agent-manager/src/io/`, one per bridge.

`crates/kubiq-proto/tests/log_sink.rs` drives the sink the way a subsystem does — real `tracing`
events, read back through `snapshot()` — and covers the classification, the two filters composing,
the nudge and the clear. `crates/kubiq/tests/logs.rs` covers the two pickers on the indexing the
console draws them with, the selection, the copied text and the search with its match ranges, none
of which needs a window — and one layout test that does: it draws `line()` in a `gpui::list` and
asserts a wrapped long message is several lines tall and grows when the list narrows.

## Failure

| What happens | Result |
|---|---|
| Nothing matches the filter | The console says which subsystem and level found nothing; the controls keep their selection |
| The ring fills | The oldest records go, and the header reports how many |
| `install()` is called twice | The first collector stays; the second is dropped rather than replacing it |
| A record arrives while the console is a background tab | It is kept in the ring, and a warning or an error shows on the tab's dot; a collapsed region draws nothing for it |
| A record is emitted while the window draws | Coalesced behind the settling delay, so it cannot drive the frame that emitted it |
| A window closes | Its listener is dropped on the next push; the ring and every other console are untouched |
| `RUST_LOG` names a filter that excludes a subsystem | That subsystem's records never reach the ring, and the console cannot show what was not collected |
| `KUBIQ_LOG_FILE` names a path that cannot be opened | `install()` proceeds without the file layer; the ring and standard error report exactly as they would with the variable unset |

## Related docs

- [`panes-and-terminals.md`](./panes-and-terminals.md) — the panes the console shares the dock with, and the focus rule it takes part in
- [`workbench.md`](./workbench.md) — the shell the dock sits in
- [`../tech/processor-use.md`](../tech/processor-use.md) — how to read the records of processor use and find the cause
- [`../tech/architecture.md`](../tech/architecture.md) — the two halves, and the rule the sink is measured against
- [`../tech/decisions.md`](../tech/decisions.md) — `D24`, why the sink is shared and what it costs, and `D42`, the dock the console is a panel in
- [`../tech/ui-and-design.md`](../tech/ui-and-design.md) — the tokens the rows are coloured with and the console's size constants

## Next steps

- Open the console from the keyboard, and from a click on an error the status bar reports.
- Write the ring to a file on request, for a bug report that outlives the process.
- Reach the raw harness frames from the console, rather than only from `RUST_LOG`.
- Carry the coordinator's records over the transport once it is its own process.
