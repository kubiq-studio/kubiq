# Observability: a live dashboard with zoom and filters

One dashboard of stats, charts and tables on a simulated shop platform. It copies Grafana. Start from it
when people watch numbers over time, narrow the window and pick one series. For objects that people
browse and act on, start from [k8s explorer](k8s-explorer.md). For linked charts of a new kind, start
from [chart lab](chart-lab.md).

Complete source: the example `observability`, pages `examples/observability/<file>` of `space_docs`

## Screen

```
+ toolbar: name, environment, service | zoom badge, Reset | 15m 1h 6h 24h, refresh, Live +
| Stat span 3        | Stat span 3        | Stat span 3        | Stat span 3             |
| Requests by status (stacked) span 8                  | Error budget (gauge) span 4     |
| Latency p50 p95 p99, threshold, drag = zoom span 7   | Traffic (bar), press span 5     |
| CPU by host (heatmap) span 8                         | Alerts (table) span 4           |
| Services (table) span 6                  | Slow endpoints (table) span 6               |
+ one a2ui surface, centre only, flush: Column [ Toolbar, Scroll [ Grid of 12 columns ] ] +
```

## Decisions

* **One surface, all native.** One surface has one model, so one choice reaches each panel. The
  `Toolbar` stays outside the `Scroll`.
* **Each value is a function of absolute time.** `value(seed, service, t)` needs no stored state. Any
  window, zoom and environment then agree with each other.
* **Keep computed history between ticks.** A tick asks for almost the same moments again. Cache each
  sample. Without the cache one tick took more than 300 ms, with it a small part of that.
* **Bucket edges are multiples of the step.** An old bar then never changes, and only the newest grows.
* **Filters belong to the dashboard, not to a panel.** Environment, service and window are in one `view`
  object, and each panel reads it.
* **Zoom is a second window that wins over the range.** A badge shows it, "Reset zoom" removes it, and a
  choice of range also removes it.
* **A zoomed or paused dashboard stands still.** People read what they selected.
* **A story in the data.** A slow payment provider for three minutes. It shows in the latency, the errors,
  the alerts and the CPU. A flat dashboard cannot be checked.
* **Fixed heights and spans**, chosen at 1100 px. Panels in one row stretch to the tallest, so give them
  close heights (180 to 192).

## Files

| File | Holds |
|---|---|
| `src/sim.ts` | Services, the incident, samples, buckets, alerts. No `kubiq` import |
| `src/format.ts` | Clock, spans, milliseconds, percent |
| `src/view/data.ts` | `view`, zoom, and one `model()` with every number on the screen |
| `src/view/toolbar.tsx`, `panels.tsx` | The tree. Values are `bind` paths |
| `src/main.tsx` | The surface, `draw()`, controls, commands, the clock |

## Build it

**1. A signal with no state.** A hash of the step gives noise. The same question gives the same answer.

```ts check
const hash = (n: number) => { let h = Math.imul(n ^ 0x9e3779b9, 2246822507); h ^= h >>> 13; return (h >>> 0) / 4294967296; };
const cache = new Map<number, number>();

export function sample(t: number): number {
  let v = cache.get(t);
  if (v === undefined) {
    if (cache.size > 20000) cache.clear();
    const x = t / 60, i = Math.floor(x), f = x - i;
    cache.set(t, (v = 100 + 20 * (hash(i) * (1 - f) + hash(i + 1) * f)));
  }
  return v;
}

export function buckets(from: number, to: number, n: number) {
  const step = (to - from) / n;
  const start = Math.ceil(to / step) * step - n * step;
  return Array.from({ length: n }, (_, i) => {
    const a = start + i * step;
    const t = a + step / 2;
    return { t, value: sample(Math.round(Math.min(t, to))) };
  });
}
```

**2. One model, sent by parts.** Bind every number. `draw()` computes the model and sends only the values
that moved. The tree then stays the same from tick to tick.

```tsx check
import { ui, bind, batch } from "kubiq";
import { Column, Scroll, Grid, Cell, Stat, Panel, Chart } from "kubiq/a2ui";

const dash = ui.a2ui<any>("dash", { rps: 0, labels: [], series: [] });
function put(pointer: string, value: unknown): void {
  if (JSON.stringify(dash.get(pointer)) !== JSON.stringify(value)) dash.set(pointer, value);
}
dash.render(
  <Column>
    <Scroll>
      <Grid columns={12} gap={8}>
        <Cell span={3}><Stat label="Requests per second" value={bind("/rps")} /></Cell>
        <Cell span={9}>
          <Panel title="Latency" icon="timer">
            <Chart kind="line" height={190} unit="ms" min={0} labels={bind("/labels")} series={bind("/series")}
              onRange={(e) => console.log(e.context.from, e.context.to)} />
          </Panel>
        </Cell>
      </Grid>
    </Scroll>
  </Column>,
);
batch(() => {
  put("/rps", 2990);
  put("/labels", ["14:00", "14:01"]);
  put("/series", [{ name: "p95", tone: "chart-2", values: [120, 140] }]);
});
```

**3. Stats.** Each has a value, a change against the window before (`delta`, `deltaTone`), a `tone` from
a limit and a `spark` from the same buckets. State the limit in the `caption`. A heatmap takes one
series for each row, and `labels` for the columns. A gauge takes one series with one value.

**4. Zoom.** `onRange` gives two indexes. Keep the times behind the labels of the last draw, and turn
indexes into times. Widen each end by half a step, and set a smallest window.

```ts check
export const view = { zoom: null as null | { from: number; to: number } };

export function zoomTo(times: number[], a: number, b: number): boolean {
  if (times.length < 2 || a === b) return false;
  const half = (times[1]! - times[0]!) / 2;
  let from = times[Math.min(a, b)]! - half;
  let to = times[Math.max(a, b)]! + half;
  if (to - from < 60) { const mid = (from + to) / 2; from = mid - 30; to = mid + 30; }
  view.zoom = { from, to };
  return true;
}
```

**5. Filter by a press.** A row gives `e.context.key`. A bar gives `e.context.index`, so keep the list of
names behind the labels. A second press on the chosen name removes the filter. When a service is chosen,
the traffic panel changes to its routes, and its title says so.

**6. A tree that depends on `view`.** Give `render` a function for the parts that appear and go: the zoom
badge, the Reset button, a panel title. Call `dash.refresh()` after `draw()` changes `view`. Show the
badge text from the model.

**7. The clock.** Time moves each second. The screen follows at the chosen rate (off, 1, 5 or 30 s).
Draw nothing while paused or zoomed. Add a pinned Pause, and a Refresh that steps one second. Wait 4 s
before the first tick. See [program](../reference/program.md) for `commands` and `ui.status`.

## Traps

* **Route names are long.** Cut the common prefix before you use them as bar labels.
* **A percentile is not a sum.** Weight a latency by traffic, or compute it from the raw samples. Do the
  same for an average of rates.
* **A zoom can ask for a moment in the future.** The newest bucket ends after now. Clamp `t` to `to`.
* **A live chart can move during a drag.** The range can then be off by one bucket. Pause first when it
  must be exact.
* **The cache grows with each zoom.** Give it a limit, and clear it when it is full.
* **Aligned buckets move in steps.** At 15 minutes and 30 bars, the bars change each 30 s. Do not read a
  still picture as a stopped clock: show the state (`Live`, `Paused`, `Zoomed`) in the toolbar.
* **Today a script does not know the width of the window.** Spans are fixed. Check each panel at 1100 px.

## Check it

Ask the user to do these in a wide and a narrow window, in both themes ([verify](../reference/verify.md)).
Run the `pause` command first: `space_act` with `[{"command":"pause"}]`.

1. Drag over the incident. Each panel shows that window, the badge gives the times, and Reset goes back.
2. Press a bar or a row. Stats, charts and tables show one service. Press it again.
3. Change the range and the environment. No panel keeps old numbers.
4. Scroll to the end. Each table is full or says why it is empty.

Then run without the pause. Read `space_state` two times, 15 s apart. The labels of the time charts move
on. The Stats tab of the developer drawer shows the longest step.

## Change the subject

With real data, let a poll fill a store, and let `model()` read only the store. Show the age of the
last answer, and a failed state for each source.

* **Database monitor.** Filters: server, database. Stats: queries per second, p95, connections, replica
  lag. Stacked bars by statement type, a gauge for disk, a heatmap of locks by table, a table of slow
  queries. A press on a query filters the rest.
* **CI health dashboard.** Filters: repository, branch. The x axis is days, so the buckets are days.
  Stats: success rate, median duration, queue time, flaky tests. A press on a bar shows the jobs of one
  workflow.
* **AWS cost and health.** Filters: account, region. Lines of spend by service, a gauge of the budget
  left, a table of alarms. Real data arrives late and costs money to ask: cache it, and refresh in
  minutes. It needs [permissions](../reference/permissions.md).
