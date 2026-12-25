# Diagram editor: a document, a board and undo

An editor for flowcharts and architecture diagrams: a palette, a board, an inspector and a JSON tab over
one document with undo. It copies draw.io and Excalidraw. Start from it when the user makes the thing on
the board and expects every change to be undoable. For a board that only shows data, start from
[azure-map](azure-map.md).

Complete source: the example `diagram-editor`, pages `examples/diagram-editor/<file>` of `space_docs`

## Screen

```
+-- left 220 --+---------------- centre -----------------+-- right 268 --+
| Shapes       | [Board] [JSON]                          | Inspector     |
| 9 shapes     | undo redo | dup del | group  dir  Auto  | label, shape  |
| (a canvas    +-----------------------------------------+ tone, size    |
|  in a form)  |                                         | or: align,    |
| Templates    |        canvas, connect: true            | distribute    |
+--- a2ui -----+---- a2ui toolbar over a canvas ---------+----- a2ui ----+
| status: name, counts, selection, last edit, saved                      |
```

The centre is a form: a `Toolbar` and a `Surface` that holds the canvas. The JSON tab is a second panel
of the centre: export on the left, import on the right.

## Decisions

* **One document, never changed in place.** `Diagram` holds shapes, links and frames. Each edit is a
  function `(diagram, arguments) => diagram` that returns a new object and shares what did not change.
  Undo then needs no inverse operations: the history is a list of documents.
* **The canvas is a picture of the document.** One `draw()` brings the board up to date. Handlers change
  the document and call `draw()`. No code reads a place or a selection back from the canvas as truth.
* **History joins runs.** Typing a label is one input for each letter. Each push carries a key, and a push
  with the same key inside 800 ms replaces the last entry. A drag needs no key: five shapes are one `move`
  event.
* **The palette arms a tool.** A click on a palette shape sets `tool`. The next `ground` event places
  the shape and clears the tool. Escape clears it too. A double click puts the shape in the middle of the
  view. Today there is no drag between two surfaces.
* **The palette is a small canvas with `readonly` and `locked`** inside the left form, so each entry is drawn by the same
  code as the shape that it makes. Buttons with icons were tried first and did not look like the shapes.
* **Layout is dagre, in a file with no `kubiq` import.** A document goes in, places come out, and the
  result is one history step named "Auto-layout".
* **A frame is a dagre cluster.** The graph is `compound: true`, and each shape has its frame as parent.
* **Dropped: a history that survives a reload.** `state` keeps the document only. 200 documents do not
  fit in 1 MiB.

## Files

Write them in this order. The first five have no `kubiq` import, so they can be tested alone.

| File | Holds |
|---|---|
| `src/model.ts` | `Diagram` and every edit as a pure function. `serialise`, and a strict `parse` that answers `{ok, diagram}` or `{ok: false, error}` |
| `src/history.ts` | `start`, `push` with runs, `undo`, `redo`, labels |
| `src/arrange.ts` | `align` (six ways), `distribute` (two ways), `snap`, over plain boxes |
| `src/layout.ts` | `autoLayout(diagram, {direction})` with dagre |
| `src/templates.ts` | Three real diagrams as data |
| `src/app.ts` | The store: history, selection, tool, clipboard. One function for each user action |
| `src/view/board.ts` | The canvas, `drawBoard()`, and every canvas event |
| `src/view/palette.tsx`, `editor.tsx`, `inspector.tsx`, `code.tsx` | One panel each |
| `src/main.tsx` | Layout, commands, status line |

## Build it

**1. The history.** It is generic and small. The caller gives the clock, so the file needs none.

```ts check
export interface History<T> { past: { value: T; label: string }[]; present: T; future: { value: T; label: string }[]; run: { key: string; at: number } | null }

export const start = <T,>(present: T): History<T> => ({ past: [], present, future: [], run: null });

export function push<T>(h: History<T>, value: T, label: string, run?: { key: string; at: number; within: number }): History<T> {
  if (value === h.present) return h;                    // an edit that changed nothing is no step
  const joined = !!run && !!h.run && h.run.key === run.key && run.at - h.run.at <= run.within && h.past.length > 0;
  const past = joined ? h.past : [...h.past, { value: h.present, label }].slice(-200);
  return { past, present: value, future: [], run: run ? { key: run.key, at: run.at } : null };
}

export function undo<T>(h: History<T>): History<T> {
  const last = h.past.at(-1);
  if (!last) return h;
  return { past: h.past.slice(0, -1), present: last.value, future: [...h.future, { value: h.present, label: last.label }], run: null };
}
```

`redo` is the mirror. An edit must return the same object when nothing changes, or a click adds an empty step.

**2. One door for every change.** All actions end in `commit`. It pushes, saves and draws.

```ts check
import { state } from "kubiq";

interface Diagram { name: string; shapes: { id: string; x: number; y: number }[] }
let past: Diagram[] = [];
let present: Diagram = state.get<Diagram>("diagram", { name: "Untitled", shapes: [] });
let lastRun = { key: "", at: 0 };
export const hooks = { redraw: () => {} };              // set by main.tsx, so that views do not import each other

export function commit(next: Diagram, run?: string, within = 800): void {
  if (next === present) return;
  const now = Date.now();
  const joined = run !== undefined && run === lastRun.key && now - lastRun.at <= within;
  if (!joined) past = [...past, present];
  lastRun = { key: run ?? "", at: now };
  present = next;
  state.set("diagram", present);
  hooks.redraw();
}
```

**3. Draw only what changed.** Keep the last record of each id as text. A tick or an edit then sends a
few records, not the whole board.

```ts check
import { ui, type CanvasNode } from "kubiq";

const board = ui.canvas("board", { connect: true, controls: true, grid: true });
let drawn = new Map<string, string>();

export function drawBoard(nodes: CanvasNode[]): void {
  const next = new Map<string, string>();
  for (const n of nodes) {
    const text = JSON.stringify(n);
    next.set(n.id, text);
    if (drawn.get(n.id) !== text) board.node(n);
  }
  for (const id of drawn.keys()) if (!next.has(id)) board.remove(id);
  drawn = next;
}
```

Do the same for edges and groups, with groups first. After an undo that removed a node, its edges are
gone from the canvas too. Forget them in `drawn`, or they do not come back with a redo.

**4. Canvas events become actions.** Each handler is one line that calls the store.

```ts
board.on("select", (e) => select(e.ids));
board.on("move", (e) => commit(e.nodes.reduce((d, m) => model.place(d, m.id, m.x, m.y, m.group), doc()), "Move"));
board.on("resize", (e) => commit(model.resize(doc(), e.id, e.w, e.h), "Resize", `size:${e.id}`));
board.on("connect", (e) => commit(model.connect(doc(), e.from, e.to), "Connect"));
board.on("delete", (e) => { app.selection = e.ids; removeSelected(); });
board.on("ground", (e) => { if (app.tool) addAt(app.tool, e); });
board.on("open", async (e) => {
  const label = await ui.prompt({ title: "Label", value: model.shapeOf(doc(), e.id)?.label ?? "" });
  if (label !== null) commit(model.patchShapes(doc(), [e.id], { label }), "Change label");
});
```

`connect` draws nothing by itself. `model.connect` refuses a link to the same shape and a second link
for the same pair, and returns the same document, so `commit` does nothing.

**5. Keys.** Undo, duplicate and group are commands with a `key`. They work everywhere, also while the
board has the keyboard. Copy and paste mean the board only while it has the keyboard, so they stay in its
`key` event. That event gets only the keys that no command takes.

```ts
commands.add({ id: "undo", title: "Undo", icon: "undo-2", key: "mod+z", run: undo });
commands.add({ id: "duplicate", title: "Duplicate the selection", icon: "copy-plus", key: "mod+d", run: duplicate });
const KEYS: Record<string, () => void> = { "mod+c": copySelected, "mod+x": cut, "mod+v": pasteClip, escape: () => setTool(null) };
board.on("key", (e) => KEYS[e.key]?.());
```

**6. Layout with dagre.** Put the library in `[libs]`: [package.md](../reference/package.md). Give each
edge label a size, or labels lie on shapes. dagre answers centres. Move the result so that its top left
corner is where the old top left corner was, or the diagram jumps away.

```ts
import dagre from "dagre";
const g = new dagre.graphlib.Graph({ compound: true, multigraph: true });
g.setGraph({ rankdir: direction, nodesep: 48, ranksep: 44 });
g.setDefaultEdgeLabel(() => ({}));
for (const f of d.frames) g.setNode(f.id, {});
for (const s of d.shapes) { g.setNode(s.id, { width: s.w, height: s.h }); if (s.frame) g.setParent(s.id, s.frame); }
for (const l of d.links) g.setEdge(l.from, l.to, l.label ? { width: l.label.length * 6 + 12, height: 16 } : {}, l.id);
dagre.layout(g);
const place = (id: string, w: number, h: number) => ({ x: g.node(id).x - w / 2, y: g.node(id).y - h / 2 });
```

**7. The inspector writes through runs.** Bind each field to the model of the form. In `onInput`, commit
with the field as run key, so that a word is one step. After each `draw()`, copy the selected shape into
the model with `set`. Skip that copy for the field that the user is typing in.

**8. Import.** `parse` checks the structure before anything changes, and a failure is one sentence in a
`Status` under the field. An import is one history step.

## Traps

* **A fit after every draw fights the user.** Fit once at the start, and again only when the document is
  replaced: a template, an import, or an undo across one of them. The source counts how many shape ids
  survive a step and fits when fewer than half do.
* **dagre with frames gets very wide** when links run between shapes of one frame. A frame then spans
  several ranks. Keep each frame to one rank in the templates, and use a smaller `ranksep` for left to
  right.
* **`readonly` alone still pans and zooms.** A palette needs `locked: true` too.
* **A diamond holds two short lines.** A subtitle takes the second one. Put a longer text in a note.
* **A script writes the clipboard and never reads it.** Copy and paste of shapes work inside the space only.
  Import takes a text that the user pastes into the field.
* **`board.viewport` has no size before the board is on the screen.** Read it in a handler, not at the
  start. When a shape is in the middle already, put the next one beside it.

## Check it

Do these with pointer steps at 1440x900, then look at 1100x700 in both themes
([verify.md](../reference/verify.md)):

1. Arm a palette shape, click the ground. One shape, the tool is off, the status line names the step.
2. Drag from a port to another shape. One line. Do it again: no second line and no new history step.
3. Select four shapes with shift, align left, distribute. Undo twice, redo twice. The pictures match.
4. Drag three selected shapes. One undo puts all three back.
5. Open a template, undo. The old diagram is back and fits the board.
6. Paste broken JSON into the import. The board does not change and the status says why.
7. Change something, reload, and read the console: the document is restored.

## Change the subject

* **Workflow builder.** A shape is a step with a `kind` (trigger, action, branch) and typed settings.
  `connect` checks a rule: one trigger, no cycle, a branch has two exits. Use `fromSide` and `toSide` to
  tell the exits apart. The inspector is a form for each kind. Add a pure `validate(diagram)` and show
  its result as badges on nodes. Keep `history.ts`, `app.ts` and `layout.ts` as they are.
* **Network topology editor.** Frames are sites or subnets, shapes are devices with an icon and a status.
  When the devices come from live data and the user only arranges them, keep places in `state` by device
  id, drop the palette, and read [azure-map](azure-map.md) for the live part.
