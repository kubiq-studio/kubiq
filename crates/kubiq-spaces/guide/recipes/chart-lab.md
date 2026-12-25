# Chart lab: linked charts in a page

Three d3 charts in one HTML page, between a native panel of controls and a native table. It copies the
linked views of Observable and Tableau: a selection in one chart shows in all the others. Start from it
when the picture is one that neither `Chart` nor a canvas can draw, and people select things in it. For
lines, bars or a heatmap with a zoom, start from [observability](observability.md).

Complete source: the example `chart-lab`, pages `examples/chart-lab/<file>` of `space_docs`

## Screen

```
+-- left 224 --+------------ centre ---------------+-- right 304 --+
| Controls     | Dependencies   | Size by area     | Selection     |
| areas        | (force graph)  | (sunburst)       | 3 totals      |
| link length  +----------------+------------------+ table, fill   |
| arc size     | Size and build time               | facts of the  |
| x, y, log    | (scatter, brush, histograms)      | pressed row   |
+--- a2ui -----+------------- html ----------------+----- a2ui ----+
| status: packages, selections, time from control to chart         |
```

## Decisions

* **One page for all three charts.** A brush must dim marks in the other charts in the same frame. Inside
  one page that is a function call. Three pages would send each move through the script.
* **The page holds the live selection, the script holds everything else.** The script owns the data and
  the options. It hears the selection, fills the table, and can give the selection back.
* **Two marks, not one.** `selected` is a set, made in a chart. `focus` is one id, made by a press on a
  table row. With one mark for both, a press on a row would replace the selection that filled the table.
* **Colour and shape.** Three theme colours and a grey, and a shape for each group. Two of the colours are
  close for some colour-blind readers. Histograms are grey, so that a bar does not read as a group.
* **Dropped: a graph that settles while the user watches.** `sim.tick(160)` runs before the first picture, so
  a start is calm and two runs draw the same picture.

## Files

Write them in this order.

| File | Holds |
|---|---|
| `src/repo.ts` | Data from a fixed seed, the list of measures with title and unit, totals, formats. No `kubiq` import |
| `src/controls.tsx` | The left panel, its defaults, and `toOptions(model)` |
| `src/main.tsx` | The page, the bridge, the layout, the status line |
| `web/index.html`, `web/style.css` | Three cards in a CSS grid |
| `web/lab.js`, `web/main.js` | Selection, colours and tooltip for all charts. The bridge |
| `web/scatter.js`, `web/sunburst.js`, `web/graph.js` | One chart each |
| `src/selection.tsx` | The right panel |

Each chart exports `update()` (new options, new positions), `resize()` and `paint()`. `paint()` changes only
classes and runs on each hover and brush move. Keep them apart: a brush that calls `update()` is slow.

## Build it

**1. The script.** This is the whole contract with the page. It works with one chart or with ten.

```tsx check
import { ui, layout, bind, state, batch } from "kubiq";
import { Column, Text, Button, CheckBox, Table } from "kubiq/a2ui";

interface Item { id: string; size: number; build: number }
const items: Item[] = [{ id: "web", size: 900, build: 60 }, { id: "api", size: 400, build: 22 }, { id: "ui-kit", size: 150, build: 9 }];
const controls = ui.a2ui("controls", { log: state.get("log", true) });
const result = ui.a2ui("result", { rows: items, selected: null as string | null });
const page = ui.html("charts", "web/index.html", { data: { items } });
let ids: string[] = [];

controls.render(<CheckBox label="Log scale" value={bind("/log")} />);
const sendOptions = () => page.emit("options", { log: controls.model.log });
let queued = false;
controls.onInput(() => {
  if (queued) return;                       // many changes in one step become one event
  queued = true;
  queueMicrotask(() => { queued = false; state.set("log", controls.model.log); sendOptions(); });
});

result.render(() => (
  <Column>
    <Text variant="strong" text={ids.length ? `${ids.length} of ${items.length} chosen` : `All ${items.length}`} />
    <Button label="Clear" onClick={() => page.emit("choose", [])} />
    <Table fill rowKey="id" rows={bind("/rows")} selected={bind("/selected")} columns={[{ key: "id", title: "Name", kind: "mono" }]}
      onRow={(e) => { result.set("/selected", e.context.key); page.emit("focus", e.context.key); }} />
  </Column>
));
page.on("select", (e: { ids: string[] }) => batch(() => {
  ids = e.ids;
  result.set("/rows", ids.length ? items.filter((i) => ids.includes(i.id)) : items);
  result.refresh();
}));
page.on("ready", () => {                    // at the start, and when the page loads again
  sendOptions();
  page.emit("choose", ids);
  page.emit("focus", result.model.selected);
});
layout.set({ left: controls, centre: page, right: result });   // use panels with titles and sizes
```

**2. The shared part of the page.** One function changes the selection. It paints at once, and tells the
script one time in a frame at most. An empty selection means "nothing chosen", so nothing is dim.

```js
// web/lab.js
export const lab = { items: space.data.items, options: null, selected: new Set(), source: null, focus: null };
export const dim = (id) => lab.selected.size > 0 && !lab.selected.has(id);

let paint = () => {}, queued = false;
export const onPaint = (fn) => { paint = fn; };
export function choose(ids, source) {
  lab.selected = new Set(ids);
  lab.source = source;                      // a chart that is not the source removes its brush
  paint();
  if (queued) return;
  queued = true;
  requestAnimationFrame(() => { queued = false; space.emit("select", { ids: [...lab.selected] }); });
}
```

**3. The entry of the page.** Register the listeners, then say `ready`. The script answers with the options.
With more charts, update only the ones that use the option that changed.

```js
// web/main.js
import { lab, choose, onPaint } from "./lab.js";
import * as scatter from "./scatter.js";
const charts = [scatter];
const paint = () => charts.forEach((c) => c.paint());
onPaint(paint);
space.on("options", (next) => { lab.options = next; charts.forEach((c) => c.update()); paint(); });
space.on("choose", (ids) => choose(ids, "script"));
space.on("focus", (id) => { lab.focus = id; paint(); });
space.onTheme(paint);
new ResizeObserver(() => lab.options && charts.forEach((c) => c.resize())).observe(document.body);
space.emit("ready");
```

**4. A brush that others can clear.** d3 sends brush events for moves by code too. Without the guard, clearing
the brush clears the selection that another chart has just made. Call `clear()` in `update()` too: a brush
that stays after a change of the axes lies over the wrong marks.

```js
// web/scatter.js
let quiet = false;
const brush = d3.brush().on("start brush end", (e) => { if (!quiet && e.selection) choose(inside(e.selection), "scatter"); });
function clear() { quiet = true; layer.call(brush.move, null); quiet = false; }
export function paint() {
  if (lab.source !== "scatter") clear();
  dots.attr("class", (d) => `dot${dim(d.id) ? " dim" : ""}${d.id === lab.focus ? " focus" : ""}`);
}
```

Handle a press without a drag as well: take the mark under the pointer, or clear the selection.

**5. Style by class, colour by variable.** `.dot { fill: var(--kubiq-chart-1) }` follows the theme with no
code. Read `space.theme.tokens` only to mix a colour or to choose a readable ink, each time in `paint()`.
A bare page has a `body` padding of 16 px and rounded controls. Set `body { padding: 0 }` for charts.

**6. The library.** Put d3 in `[libs]` with its version, licence and hash, and ship its licence text:
[package.md](../reference/package.md). The page then writes `import * as d3 from "d3"`. Take the whole of d3
as one file. `d3-transition` and `d3-brush` as two files would each carry their own `d3-selection`, unless you
vendor that one first and name it with `--external`.

## Traps

* **A page that loads again gets the first `data`, not the latest options.** Without the `ready` answer it
  shows the defaults, and the controls and the table show something else.
* **`d3.forceSimulation` fails when you remove nodes.** `sim.nodes(next)` starts the link force again with
  the old links. Empty the links first: `link.links([]); sim.nodes(next); link.links(nextLinks)`.
* **d3 writes into your data.** `forceLink` replaces ids by objects. Build new links for each update, and keep
  one copy of each node by id, so that a filter does not throw the positions away.
* **A linear bin does not fit a log axis.** Make bins of equal width on the screen, from the scale.
* **SVG text does not cut itself.** Shorten a label to its place and put the full name in the tooltip. Place
  graph labels from the biggest node down, and skip one that would cover another. Check labels on dim marks.
* **A narrow window needs another plan.** Under 720 px the scatter card drops its two extra histograms.
* **SVG text needs the font by name.** A bare page has it. When you write your own `font` rule, use
  `var(--kubiq-font)`, and do not bundle a font: the panels beside the page use the one of the system.

## Check it

Ask the user to do these, in both themes, in a wide and a narrow window ([verify.md](../reference/verify.md)):

1. Hold a brush half way. The other charts are dim, the table has the same count as the
   chart header and the status line.
2. Press a table row. One mark has a ring in every chart, and the selection stays.
3. Select in another chart. The brush is gone.
4. Turn a group off while part of it is selected. The selection shrinks, and the console has no error.
5. Change the theme. No mark keeps an old colour.
6. Change a control, load the page again, and compare the page with the controls.

## Change the subject

* **Sales explorer.** An item is an order line or a customer, with `region`, `product`, `amount`, `margin`,
  `date`. The scatter is amount and margin, the sunburst is region, country, product. Replace the graph
  with a map or a calendar. A date axis needs `scaleUtc`. Totals must weight a margin by its amount. Over
  about 2000 marks, draw on a `<canvas>` element and keep SVG for axes and brush, or send grouped rows.
* **Profile viewer.** The sunburst becomes a flame graph from the same tree. The table lists the slow calls.
* **Experiment results.** One scatter for each pair of measures, all on `choose`. Real data comes from a
  file or the network in the script, never in the page: [permissions.md](../reference/permissions.md).
  Send it with `page.emit("items", rows)` when it arrives, and again after each `ready`.
