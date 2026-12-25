# K8s explorer: a tree, a table and the details of one object

A browser for the resources of a live system, on a simulated cluster. It copies the three panels of
Lens. Start from it when people find an object in a hierarchy, read its state and logs, and act on it.
For charts over time, start from [observability](observability.md).

Complete source: the example `k8s-explorer`, pages `examples/k8s-explorer/<file>` of `space_docs`

## Screen

```
+-- left 200 --+----------------- centre -----------------+-- right 284 --+
| Explorer     | title, count, filter, namespace, All|Bad |   Details     |
| cluster      | table of one kind (fill)                 | name, state   |
|  Nodes     4 |                                          | actions       |
|  shop        +------------- Split 0.64 ------------------+ tabs:         |
|   Pods    14 | Logs of the chosen pod          following | Overview, YAML|
| other cluster| log, follows new lines                   | Events        |
+--- a2ui -----+----------------- a2ui -------------------+---- a2ui -----+
| title row: Pause   status: cluster, ready pods, warnings, clock          |
```

## Decisions

* **All native, three surfaces.** Trees, tables, logs and tabs exist as controls. They keep selection,
  sort and scroll by themselves.
* **A simulation with a fixed seed, one `tick()` per second.** It needs no permission and no network.
  Two runs show the same names, so two pictures compare. No `Math.random`, no real clock.
* **One `view` object is the truth.** Namespace, kind, chosen key, filter. The three panels draw from it.
  An action changes it and draws all three.
* **The selection drives the details and the log.** There is always a chosen row, so the right side is
  never blank at the start. The first choice is the unhealthy pod, not the first row.
* **A chosen pod that leaves passes the selection on** to the newest pod of the same deployment. A
  delete or a rollout then keeps the log on the screen.
* **Send only what changed.** Rows and log lines are in the data model, and a value goes out only when
  it differs from the last one.
* **Keep history in the simulation.** Each pod holds its last 24 samples. A spark never needs a rebuild.
* **Fixed widths for every column but the name**, chosen at 1100 px.
* **Show failure states on purpose:** a crash loop with its boot log, a rolling update, a node under
  memory pressure, an offline cluster with a way back.

## Files

| File | Holds |
|---|---|
| `src/sim.ts` | The cluster, its scenarios and actions. No `kubiq` import |
| `src/format.ts` | Ages, CPU and memory as text |
| `src/view/app.ts` | `view`, the cluster, selection, actions with their confirms |
| `src/view/nav.tsx`, `list.tsx`, `detail.tsx` | One panel each |
| `src/view/cells.ts`, `yaml.ts` | Status cells and tones, the manifest text |
| `src/main.tsx` | Layout, commands, status, the clock |

Write them in this order. Test `sim.ts` alone first with `space_test`.

## Build it

**1. A world that moves.** One seeded generator, one `tick()`. Schedule each scenario by the tick number.

```ts check
function rng(seed: number): () => number {
  return () => {
    seed = (seed + 0x6d2b79f5) | 0;
    let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}
export class World {
  t = 0;
  pods = [{ name: "api-1", app: "api", phase: "Running", cpu: [] as number[] }];
  private random: () => number;
  constructor(seed: number) { this.random = rng(seed); }
  tick(): void {
    this.t += 1;
    for (const p of this.pods) p.cpu = [...p.cpu, Math.round(40 + this.random() * 20)].slice(-24);
    if (this.t === 6) this.pods.push({ name: "api-2", app: "api", phase: "Pending", cpu: [] });
  }
}
```

**2. A table that keeps its place.** Give `rowKey`. Put rows and selection in the model. Compare before
you set, because each `set` sends.

```tsx check
import { ui, bind } from "kubiq";
import { Table } from "kubiq/a2ui";

const list = ui.a2ui("main", { rows: [] as object[], selected: null as string | null, sort: { key: "name" } });
export function put(pointer: string, value: unknown): void {
  if (JSON.stringify(list.get(pointer)) !== JSON.stringify(value)) list.set(pointer, value);
}
list.render(
  <Table fill rowKey="key" rows={bind("/rows")} selected={bind("/selected")} sort={bind("/sort")}
    columns={[{ key: "name", title: "Name", kind: "mono" }, { key: "status", title: "Status", kind: "status", width: 150 },
      { key: "cpu", title: "CPU", kind: "spark", width: 52 }]}
    actions={[{ icon: "trash-2", label: "Delete", name: "delete" }]}
    onRow={(e) => put("/selected", e.context.key)}
    onAction={(e) => console.log(e.context.action, e.context.key)} />,
);
put("/rows", [{ key: "api-1", name: "api-1", status: { text: "Running", tone: "success" }, cpu: [3, 5, 4] }]);
```

Give the `Table` a `key` per kind (`table-pods`), so that each kind has its own columns and scroll.

**3. Follow the selection.** Call this on each draw, with the keys that are visible.

```ts check
export function follow(selected: string | null, visible: string[], app: string | null,
  pods: { name: string; app: string; born: number }[]): string | null {
  if (selected && visible.includes(selected)) return selected;
  const heir = pods.filter((p) => p.app === app && visible.includes(p.name)).sort((a, b) => b.born - a.born)[0];
  return heir?.name ?? visible[0] ?? null;
}
```

Get `app` from the rows of the last draw. The pod that left is no longer in the world.

**4. The toolbar.** A bound `TextField`, `Select` or `Segmented` writes the model. That alone changes no
rows. Listen with `onInput` or `onChange`, store the value in `view`, and draw again. Put the field in a
`Column weight={1}`, so that it takes the free width. Show `4 of 14` when a filter hides rows, and name
the filter in the `empty` text.

**5. The tree.** Each node has a badge with a count and the worst tone below it. Bind `nodes`, `selected`
and `expanded`. Use ids that carry the choice (`shop|pods`), so `onSelect` needs no lookup.

**6. The details and the log.** The details are a surface with a function tree. Read the chosen object,
and return `Empty` when there is none. Put actions above the tabs, so they work from each tab. `Log`
takes lines `{ time, level, source, text }` and `follow`. Put the last 60 lines in the model. Each
control is in [a2ui](../reference/a2ui.md).

**7. Actions.** Confirm what destroys. The world moves while the dialog is open, so act by name.

```tsx check
import { ui } from "kubiq";

export async function deletePod(name: string, remove: (name: string) => void, draw: () => void): Promise<void> {
  const yes = await ui.confirm({ title: "Delete this pod?", text: `${name} stops. A new pod takes its place.`,
    ok: "Delete pod", danger: true });
  if (!yes) return;
  remove(name);
  ui.toast(`Deleting ${name}`, "warning");
  draw();
}
```

**8. The clock.** Draw everything in one `batch`. Add a pinned Pause command and a Refresh command that
runs one tick. Wait 4 s before the first tick, so that the first screen stands still and can be read.

```tsx check
import { commands, batch } from "kubiq";

let paused = false;
const tick = () => batch(() => { /* world.tick(), then draw each panel */ });
const command = () => commands.add({ id: "pause", title: paused ? "Resume" : "Pause", icon: paused ? "play" : "pause",
  pinned: true, run: () => { paused = !paused; command(); } });
command();
commands.add({ id: "refresh", title: "Refresh", icon: "rotate-cw", run: tick });
setTimeout(() => setInterval(() => { if (!paused) tick(); }, 1000), 4000);
```

Sizes and `flush` for the three regions are in [program](../reference/program.md).

## Traps

* **A rebuilt value looks new.** Make a new list for each draw and compare its JSON. A change in place
  of the old list compares equal and is never sent.
* **Sum the whole and the shown part apart.** The count badge needs both.
* **Today a script does not know the width of a panel.** It cannot drop columns on a narrow window. Keep
  few columns. Give the pod name `cut: "middle"`, because its end tells two pods apart.
* **Three toasts are on the screen at most, and they can cover the lower part of the details.** Show one only
  after a user action, and give the toasts of one action the same `id`, so that the last replaces the first.

## Check it

Write tests ([testing](../reference/testing.md)). Click by label: `{"click":"Delete pod"}`. Name a
`component` when a label is on the screen two times. Start a test with `{"command":"pause"}`, and move
time with `{"command":"refresh"}`. Ask the user to look in both themes.

1. Sort by a number column, then select a row. Both stay after two ticks.
2. Type in the filter. The badge says `n of m`, and the details follow a visible row.
3. Delete the chosen pod. A new one starts. When the old one is gone, the selection moves.
4. Open each kind and each tab. Nothing is blank without a reason.
5. Open the offline cluster, and come back.

Then run with no pause and read `space_state` after about 10 s and 25 s. You
see the rolling update, then the node warning in the tree, the table and the status line.

## Change the subject

* **AWS resource browser.** Tree: profile, region, service. Kinds: instances, functions, buckets,
  queues. Details: facts, tags and policy (`Code`), recent events. Actions: stop, start, invoke, with a
  confirm that names the account. An account without access is the offline cluster.
* **Database monitor.** Tree: server, database, schema. Kinds: tables, indexes, sessions, locks. The
  lower pane shows the slow query log of the chosen session. Action: end a session.
* **CI health dashboard.** Tree: organisation, repository. Kinds: runs, jobs, runners. A new run takes
  the selection of the run it replaces (same branch and workflow). The log is the job output. Actions:
  run again, cancel.

For real data, keep the methods of `sim.ts` and fill their lists from polls. Draw from the last answer,
and never wait for the network in a tree. It needs [permissions](../reference/permissions.md), a loading
state and a failed state.
