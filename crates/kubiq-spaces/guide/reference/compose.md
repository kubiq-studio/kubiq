# Surfaces inside surfaces

Three places can hold any surface:

| Place | How |
|---|---|
| A panel of the layout | `{ id, title, surface }` |
| A box on a canvas | `board.node({ id, w, h, title, surface })` |
| Inside a form | `<Surface surface={other} height={240} />` |

A surface that holds itself is refused, and the depth stops at 4. Show a surface in one place at a time.

## Many panels

A region holds one stack of panels, or `groups` side by side (`row`) or one below the other (`column`). From
`api = "0.3"`. Each panel can have another kind of surface. The user can move the lines between the groups.

```ts run=panels/src/main.ts
import { ui, layout } from "kubiq";
import { Text } from "kubiq/a2ui";

const form = (id: string, text: string) => {
  const surface = ui.a2ui(id);
  surface.render(Text({ text }));
  return { id, title: id, surface };
};
const board = ui.canvas("board", { controls: true });
board.node({ id: "a", x: 0, y: 0, w: 160, h: 60, title: "A box" });

layout.set({
  left: form("tree", "In the left dock of the window"),
  centre: {
    direction: "column",
    groups: [
      { share: 2, panels: [{ id: "map", title: "Map", surface: board }] },
      { share: 1, direction: "row", groups: [form("log", "Below, on the left"), form("cost", "Below, on the right")] },
    ],
  },
});
// A new stack beside the one that holds the panel `log`.
layout.open("centre", form("more", "Opened later"), { near: "log", split: "row" });
```

```toml run=panels/space.toml
manifest = 1
[space]
id = "example.panels"
name = "Many panels"
version = "0.1.0"
api = "0.4"
```

* `share` is a weight against the other groups. Groups stand 3 deep and 8 wide at most.
* The panels of `left`, `right` and `bottom` stand in the docks of the Kubiq window when the space has a
  `centre`, at most 8 of them. `dock: false` keeps a panel in the space, and `dock: true` puts a panel of
  the centre into the tabs of the window.
* In the IDE, and when the space itself is in a side dock (`pane` in `space.toml`), every panel stands in
  the space. So the space must also work without docks.
* A panel in a dock has a × only when it is `closable`. Listen to `layout.on("close", …)`.
* Under 760 pixels of width the side regions and the groups become tabs of the centre.
* `layout.dock(side, panel)`, from `api = "0.6"`, opens a panel in the docks of the window at any time and
  brings it to the front. `side` is `left`, `right`, `bottom` or `centre`. A panel with the same `id` moves
  there.
* The panel of `layout.dock` stands in the Spaces, IDE and Explorer modes. The IDE and the Explorer show it
  for a space of the project in front and for one with `scope = "app"`. `layout.set` does not close it, unless
  it names the same `id`.
* A space holds 8 panels of `layout.dock` at one time. `layout.close`, `focus`, `update` and `on("close")`
  work for them. `closable` is `true` when the panel does not say it.

## A live form in a canvas box

```tsx run=boxed/src/main.tsx
import { ui, layout, bind } from "kubiq";
import { Column, Slider, KeyValue } from "kubiq/a2ui";

const cost = ui.a2ui("cost", { replicas: 3 });
const board = ui.canvas("board", { controls: true });

cost.render(() => {
  const n = Math.round(cost.model.replicas);
  return (
    <Column>
      <Slider label="Replicas" value={bind("/replicas")} min={1} max={10} />
      <KeyValue items={[{ key: "Replicas", value: n }, { key: "Cost", value: `$${n * 12} a month` }]} />
    </Column>
  );
});

function draw(): void {
  board.node({ id: "api", x: 0, y: 0, w: 200, h: 90, title: "api", icon: "box", status: "success", badges: [{ text: `x${Math.round(cost.model.replicas)}` }] });
}

board.node({ id: "box-cost", x: 280, y: -40, w: 280, h: 220, title: "Cost", icon: "sliders-horizontal", surface: cost });
board.edge({ id: "e", from: "api", to: "box-cost", dash: "dashed", arrow: "none" });
draw();

cost.onInput(() => { cost.refresh(); draw(); });
layout.set({ centre: board });
board.fit();
```

```toml run=boxed/space.toml
manifest = 1
[space]
id = "example.boxed"
name = "Boxed form"
version = "0.1.0"
api = "0.4"
entry = "src/main.tsx"
```

The body of a box belongs to its surface: clicks, drags, text selection and the wheel. They do not select
or move the box. The user moves it by its title row or its frame. A Ctrl or Cmd wheel always zooms the
board.

Make a box 20 % taller than its content needs. Text in a box shrinks with the zoom and the layout does
not shrink equally, so controls can wrap. Under 55 % zoom the box becomes a plain
card (option `surfaceFrom`). Lay the board out so that `fit()` stays above 60 %.

## One selection for all views

When a tree, a board and an inspector show the same things, keep one selected id and one function that
changes it. Each view calls that function, and the function updates every view.

```ts check
import { ui } from "kubiq";

const tree = ui.a2ui("tree", { selected: null as string | null });
const inspector = ui.a2ui("inspector");
const board = ui.canvas("map");
const known = new Set(["web", "api"]);

let selected: string | null = null;

function select(id: string | null): void {
  if (id === selected) return;           // stops an echo from one view to the next
  selected = id;
  tree.set("/selected", id);
  board.select(id ? [id] : []);
  inspector.refresh();
}

board.on("select", (e) => {
  const id = e.ids[0] ?? null;
  if (id !== null && !known.has(id)) return;   // the title row of a box selects the box
  select(id);
});
```

Keep the guard on the first line. A view may report a selection that the script itself set, and two
views could then answer each other for ever.

A page takes part in the same way: `page.on("pick", (id) => select(id))` one way and
`page.emit("selected", id)` the other.

The [azure-map](../recipes/azure-map.md) recipe does all of this on one board.
