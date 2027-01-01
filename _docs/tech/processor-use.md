---
id: tech-processor-use
title: Find what uses the processor
kind: tech
status: current
summary: How to record a long run of Kubiq, read the records of processor use, decide which component is responsible, and take a sample of its stacks.
read_when: Kubiq uses a lot of processor time, a long run has to be watched, or you read a `high processor use` record
updated: 2027-01-01
verified: 2027-01-01
code_anchors: [crates/kubiq-host/src/vitals.rs, crates/kubiq-proto/src/vitals.rs]
depends_on: [feat-logs, wip-indexing]
---

# Find what uses the processor

Kubiq measures its own processor time all the time and writes it to the log. This document says how
to record a run, how to read the records, and what to do next. [Logs](../features/logs.md) owns what
the log system does.

## Quick procedure

1. Start Kubiq with a log file.
2. Work as usual until the processor use is high.
3. Before you quit, take a sample of the busy process.
4. Search the log file for the warnings.
5. Use the table in "Find the cause".

## Record a run

Set `KUBIQ_LOG_FILE` to a path. Kubiq adds to that file and never shortens it, so use a new file for
each investigation.

```bash
KUBIQ_LOG_FILE="$HOME/kubiq-cpu.log" just dev
```

Do not set `RUST_LOG` to `info` or higher, because that removes the record of each minute. The same
records are in the Console panel. Select the subsystem **Coordinator** there. The panel holds the
last 5000 records only, so use the file for a run of many hours.

## The records

| Text | Level | When |
|---|---|---|
| `processor use: …` | debug | Each minute |
| `high processor use: …` | warn | After 30 seconds at 0.9 cores or more, then each five minutes while it stays high |
| `the processor use is normal again` | info | When the use falls below 0.9 cores after a warning |
| `file events were lost; the index needs a rebuild` | debug | The system dropped file events |
| `the index is rebuilt, …` | info | A rebuild ended. `elapsed_ms` is how long it took |

Search the file for the important ones:

```bash
grep -E "high processor use|normal again|events were lost|index is rebuilt" "$HOME/kubiq-cpu.log"
```

See how the use changed during the run:

```bash
grep "processor use: " "$HOME/kubiq-cpu.log"
```

## Read one record

This example is not from a real run. It is one line in the file:

```text
high processor use: 3.38 cores in 30 s, kubiq-index=2.10 unnamed=1.20 main=0.05,
bus_to_host=+12 bus_to_ui=+340 watch_events=+5210 watch_batches=+25 index_paths=+900
index_builds=+3 index_queue=4 children=claude(4121)=0.12
```

**The total.** `3.38 cores in 30 s` is the average of the Kubiq process. `1.00` is one core that is
always busy. Activity Monitor shows the same value as 338 %. The total does not include child
processes.

**The components.** The six busiest follow, in cores. A component is the name of a thread without its
id, so all `kubiq-watch-…` threads are one component.

| Component | What it is |
|---|---|
| `main` | The thread that draws the interface |
| `kubiq-index` | The index of the project |
| `kubiq-watch` | The file watch of an open project |
| `agent` | The thread that reads the messages of an agent |
| `unnamed` | Threads with no name. On macOS: background tasks of the interface, and the threads that read files for the index or a search |
| `Worker` | Background tasks of the interface, on Linux |
| `ended` | Threads that started or ended between two samples, which are two seconds apart. On Windows: the whole process |

**The counters.** A value with `+` is how much the counter grew in the period of the record.

| Counter | What it counts |
|---|---|
| `bus_to_host`, `bus_to_ui` | Messages between the interface and the host |
| `watch_events` | File events from the system, before any filter |
| `watch_batches` | Groups of changes that the watch sent |
| `index_paths` | Changed paths that the index received |
| `index_builds` | Times that the index read a whole project |
| `index_queue` | Jobs that wait for the index at this moment. It has no `+` |

**The children.** Only a warning has them. They are the four busiest processes that Kubiq started, as
`name(pid)=cores`. A space runs in a process with the name of the Kubiq program.

## Find the cause

| What the record shows | Probable cause | Next step |
|---|---|---|
| `index_builds` grows in record after record | The index reads the project again and again | Search for `events were lost`. Set the indexing level to **Off** in the settings and restart, to confirm |
| `kubiq-index` is high and `index_paths` grows, with `index_builds=+0` | Many files change | Find what writes them: a build, a test run or an agent |
| `kubiq-watch` is high and `watch_events` is very large | Many file events, often in an ignored folder | Find what writes there |
| `unnamed` is high, with `index_builds=+0` | Background tasks of the interface, or a search | Take a sample |
| `main` is high | The interface draws too often | Take a sample. Close panels one at a time and compare |
| `agent` or `bus_to_ui` is high | An agent sends many messages | Compare with an idle agent |
| `children` is high and the total is low | Another process: the agent, its build or a space | Look at that process by its pid |

A short peak is normal. A project that opens builds its index, which can use several cores. Look for
use that stays high for minutes while nothing works.

## Take a sample on macOS

The records name a component. A sample names the functions that run. Take it while the use is high,
because a restart removes the evidence.

1. Find the pid of the busy process in Activity Monitor. There can be more than one Kubiq process,
   because each space has its own.
2. Take a sample of ten seconds. Replace `<PID>`:

```bash
sample <PID> 10 -file "$HOME/kubiq-sample.txt"
```

3. Open the file and read **Sort by top of stack**, near the end. It lists the functions that were
   seen most often. Ignore the ones that wait, such as `__psynch_cvwait` and `mach_msg2_trap`.

Use a build from `just dev`. A release build has no function names, because its symbols are removed.

## Report a problem

Include these items:

- the output of the first `grep` command above
- the sample file
- the operating system, and the number of cores
- what was open: projects, agents, spaces, and the indexing level
- how long Kubiq ran before the use became high

Read both files before you share them. They hold paths and names from your machine.

## Limits

Windows gives the total only (`G702`). The background tasks of the interface are one component, with
no split (`G703`). Both are rows in [the backlog](../backlog.md).

## Related docs

- [`../features/logs.md`](../features/logs.md) — the log file, the Console panel and the sampler
- [`indexing.md`](./indexing.md) — what the index reads, and when it rebuilds
- [`operations.md`](./operations.md) — every command, and `RUST_LOG`
