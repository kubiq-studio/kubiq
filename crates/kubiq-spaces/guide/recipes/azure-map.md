# Azure map: a tree, a board and boxes that hold other surfaces

A live map of one cloud subscription: resource groups as fences, resources as cards, traffic on the
lines, with a tree on the left and an inspector on the right. A cost form, a chart and an HTML page sit
on the board itself. It copies the resource visualiser of a cloud portal. Start from it when several
views show the same things and one choice must show in all of them. For a board that the user edits,
start from [diagram-editor](diagram-editor.md).

Complete source: the example `azure-map`, pages `examples/azure-map/<file>` of `space_docs`

## Screen

```
+-- left 216 --+------------------- centre --------------------+-- right 284 --+
| Resources    |  [edge]    [app]     [data]    +- Cost ------+| Inspector     |
| subscription |  fd        web       storage   | a2ui form   || name, state   |
|  group       |  gateway   api       sql       +-------------+| 2 stats       |
|   resource   |  [ops]     bus       cosmos    +- Metrics ---+| Restart, Stop |
|              |  vault     func      redis     | a2ui chart  || properties    |
|              |  insights  +- Request flow --+ +-------------+| connections   |
|              |  logs      | html page       |                |               |
+--- a2ui -----+----------- canvas, 3 boxes with surfaces -----+----- a2ui ----+
| status: clock, traffic, open alerts, forecast, seed                          |
```

## Decisions

* **One simulation, in a file with no `kubiq` import.** `Estate` holds resources, flows and a log.
  `tick()` moves it one second. The generator has a seed, and incidents follow a script by tick number,
  so two runs draw the same pictures.
* **One selected id and one function that changes it.** The tree, the board, the page and the tables of
  the inspector all call `hooks.select(id)`. It sets the id and draws everything. No view talks to
  another view.
* **The inspector is a function of the selection**: a resource, a group, a line, or the subscription
  when nothing is chosen. An empty inspector wastes the best place for an overview.
* **Boxes go on the board when they belong to the picture.** The cost form changes a forecast for a
  scope, the chart follows the selection, and the page shows the same traffic as the lines. Put a thing
  in a side panel when it has more than about six controls or needs a scroll.
* **Places are numbers in the script.** A column and a row for each resource, and fixed rectangles for
  the boxes. The whole board is about 940 by 730 units, so that it fits at 1100x700.
* **Dropped: zoom to a group on a tree click.** It pushed the boxes off the screen, and the next click
  looked like a jump. A selection changes marks, not the view.

## Files

| File | Holds | Imports `kubiq` |
|---|---|---|
| `src/sim.ts` | `Estate`, `tick`, incidents, `restart`, `toggle`, `cost(query)`, `flowPicture()` | No |
| `src/format.ts` | Money, counts, milliseconds and percent as text | No |
| `src/app.ts` | The estate, `view.selected`, `hooks.redraw`, `hooks.select`, `chosen()` | Yes |
| `src/view/boxes.tsx` | The cost form and the chart, two forms | Yes |
| `src/view/flow.ts`, `web/*` | The page and its bridge | Yes, and the page |
| `src/view/board.ts` | Fences, cards, lines, and the three box nodes | Yes |
| `src/view/tree.tsx`, `src/view/inspector.tsx` | The side panels | Yes |
| `src/main.tsx` | `draw()`, `select`, layout, commands, the timer | Yes |

Write `sim.ts` first, then the board with plain cards, then the selection, then the boxes.

## Build it

**1. A seeded simulation.** Never call `Math.random` or `Date.now` in it. Warm it up in the constructor,
so that the first picture has a full history.

```ts check
export function mulberry(seed: number): () => number {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

export class Estate {
  ticks = 0;
  readonly load: number[] = [];
  #random: () => number;
  constructor(seed: number, warm = 60) { this.#random = mulberry(seed); for (let i = 0; i < warm; i++) this.tick(); }
  tick(): void {
    this.ticks += 1;
    this.load.push(1000 + 200 * Math.sin(this.ticks / 40) + (this.#random() - 0.5) * 80);
    if (this.load.length > 60) this.load.shift();       // add one point, drop one point
  }
}
```

List the flows in the order that the traffic runs. One pass then gives each target the sum of its
sources. A stopped resource passes nothing on, so the lines after it go quiet with no extra code.

**2. One selection.** This is the whole rule. The compare on the first line stops echoes.

```ts check
import { ui, batch } from "kubiq";

const tree = ui.a2ui("tree", { selected: null as string | null });
const inspector = ui.a2ui("inspector");
const board = ui.canvas("map", { controls: true });
const page = ui.html("flow", "web/index.html", { data: { selected: null } });
const BOXES = ["box-cost", "box-metrics", "box-flow"];
let selected: string | null = null;

export function select(id: string | null): void {
  if (id === selected) return;
  selected = id;
  batch(() => {
    tree.set("/selected", id);
    board.select(id ? [id] : []);
    page.emit("selected", id);
    inspector.refresh();
  });
}

board.on("select", (e) => {
  const id = e.ids.find((x) => !BOXES.includes(x));
  if (!id && e.ids.length) return;                      // the title row of a box selects the box
  select(id ?? null);
});
page.on("pick", (id: string | null) => select(id));
```

In the tree, `onSelect={(e) => select(e.context.id)}`. When the selection comes from elsewhere, add the
group of the resource to `/expanded`, or the tree marks a row that is closed.

**3. Cards from the model.** One function makes the node of a resource. The second badge says the most
important thing now: the rate when all is well, the fault when it is not.

```ts
function card(r: Resource): CanvasNode {
  const health = estate.health(r);                      // "success" | "warning" | "danger" | "muted"
  return {
    id: r.id, group: r.group, x: COLUMN[r.id] * 224, y: TOP[r.id], w: 168, h: 84,
    title: r.name, subtitle: r.kind.title, icon: r.kind.icon, status: health,
    tone: health === "success" ? "default" : health, busy: r.state !== "Running" && r.state !== "Stopped",
    badges: [{ text: r.sku }, r.state === "Failed" ? { text: `${errors(r)} errors`, tone: "danger" } : { text: rate(r), tone: "info" }],
  };
}
```

Send a record only when its JSON changed since the last draw. Edges carry data too: the label is the
rate, the width grows with it, the tone is the health of the target. Keep a place that the user
dragged: remember it in the `move` handler and merge it over the computed place.

**4. Boxes.** A box is a node with a `surface`. The surface is an ordinary form or page that the script
keeps drawing. See [compose.md](../reference/compose.md) for the rules of nesting.

```ts
board.node({ id: "box-cost", title: "Cost this month", icon: "circle-dollar-sign", surface: costForm, x: 648, y: -30, w: 264, h: 392, resizable: true });
board.node({ id: "box-flow", title: "Request flow", icon: "git-fork", surface: flowPage, x: 224, y: 414, w: 368, h: 264, resizable: true });
```

The form keeps its inputs in its own model and asks the pure file for the answer:
`cost(estate, { scope, reserved, budget })`. Its `onInput` calls the global `draw()`, because the status
line and the inspector show the forecast too.

**5. The page.** The script sends a finished picture: columns of bars and links with values and tones.
The page only draws it, and reports a click. See [html.md](../reference/html.md) for the bridge.

```js
// web/flow.js
let last = space.data;
space.on("picture", (data) => { last = data; draw(); });
new ResizeObserver(draw).observe(svg);
// in draw(), for a bar that stands for a resource:
g.addEventListener("click", () => space.emit("pick", node.resource));
```

Colour by class and CSS variable (`.t-warning { --c: var(--kubiq-warning) }`), so that a change of the
theme needs no code. Compare the JSON of the picture with the last one before `emit`.

**6. The tick.** One timer, one `batch`, every view.

```ts
function draw(): void {
  batch(() => { drawBoard(); drawTree(); inspector.refresh(); costForm.refresh(); chartForm.refresh(); drawFlow(); status(); });
}
setInterval(() => { if (!view.paused) { estate.tick(); draw(); } }, 1000);
```

**7. Actions.** Restart and Stop change the estate, show a toast and call `draw()`. Stop asks first with
`ui.confirm({ title, text, ok: "Stop", danger: true })`. Give the space a pinned Pause command too.

## Traps

* **The title row of a box selects the box node.** Without the filter in step 2, a move of a box clears the
  selection, and the chart in it changes its subject. A click inside the box selects nothing.
* **Under 55 % zoom a box becomes a plain card** (option `surfaceFrom`). `fit()` decides the zoom from the size of the board and
  of the window. Keep the board small enough for 60 % at 1100x700, and look at that size.
* **A box does not shrink as one picture.** Text shrinks with the zoom, the layout does not. At 56 % a
  `Segmented` with four long labels wraps and pushes the chart out of the box. Use short labels, and
  make a box 20 % taller than its content at 100 %.
* **A table has a widest fixed part.** With two fixed columns of 92 and 56 in a 284 px panel, the last
  column left the panel. Keep one flexible column and one fixed column under about 120 px.
* **A live space gives different values in each run.** Start every test with
  `{"command":"pause"}`.

## Check it

Ask the user to do these, clock paused ([verify.md](../reference/verify.md)):

1. Click a card. The tree row is marked, its group is open, and the inspector and the chart box name it.
2. Click a tree row. The card has the selection ring.
3. Click a bar in the page. The tree, the board, the chart and the inspector all change.
4. Click a group row. The inspector shows the group, and the board does not move.
5. Press Stop and confirm. The card is muted, the lines to and from it say "no traffic", the button says
   Start. Press Restart on another resource: the state is "Restarting", and the alert count falls.
6. Click the budget track and choose a scope. The forecast, the bar and the status line agree.
7. Turn on "needs attention". The tree shows only groups and resources with a fault.
8. Look at 1100x700 in both themes. Each box still shows its surface.

## Change the subject

* **Network topology viewer.** Fences are sites or subnets, cards are devices, edges are links with
  throughput. Real data arrives in the script: poll, map each device to the same `card()`, and keep
  `select` as it is. When the list of devices changes, remove the nodes that left, and place new ones
  with a layout library as in [diagram-editor](diagram-editor.md). Hand-made places do not work for
  data of unknown size. The boxes become an alarm list and a traffic chart for the chosen link.
* **Cost explorer.** Keep the tree and the cost form, move the form to the right panel, and replace the
  board by a treemap in a page. The pure `cost(query)` function stays the centre of the program.
