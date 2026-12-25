# The canvas

`ui.canvas(id, options)` is a board that pans and zooms. The script owns a document of nodes, edges and
groups. The interface draws it, handles the pointer, and reports what the user did.

```tsx run=board/src/main.tsx
import { ui, layout, state } from "kubiq";

interface Card { id: string; title: string; lane: string }
let cards = state.get<Card[]>("cards", [
  { id: "KB-1", title: "Sign the archive", lane: "todo" },
  { id: "KB-2", title: "Minimap", lane: "doing" },
  { id: "KB-3", title: "Zoom round the pointer", lane: "done" },
]);
const lanes = [{ id: "todo", title: "To do" }, { id: "doing", title: "In progress" }, { id: "done", title: "Done" }];

const board = ui.canvas("board", { controls: true });

function draw(): void {
  lanes.forEach((lane, i) => {
    const mine = cards.filter((c) => c.lane === lane.id);
    board.group({ id: lane.id, title: lane.title, layout: "column", x: i * 260, y: 0, w: 240, h: 420, gap: 8, pad: 12, accepts: true, badges: [{ text: String(mine.length) }] });
    for (const c of mine) board.node({ id: c.id, group: lane.id, h: 80, title: c.id, text: c.title });
  });
  board.order(cards.map((c) => c.id));
}

board.on("move", (e) => {
  for (const m of e.nodes) if (m.group) cards = cards.map((c) => (c.id === m.id ? { ...c, lane: m.group! } : c));
  // The board has the new order already.
  const order = board.nodes.map((n) => n.id);
  cards.sort((a, b) => order.indexOf(a.id) - order.indexOf(b.id));
  state.set("cards", cards);
  draw();
});

draw();
layout.set({ centre: board });
board.fit();
```

```toml run=board/space.toml
manifest = 1
[space]
id = "example.board"
name = "Small board"
version = "0.1.0"
api = "0.4"
entry = "src/main.tsx"
```

## Nodes

A node has a fixed anatomy: `icon`, `status` dot and `title` on the first line, `subtitle`, wrapped
`text`, a line of `badges`, and a `progress` bar. `tone` colours its edge. `busy` pulses the dot.
Shapes other than `card` (`rect`, `round`, `ellipse`, `diamond`, `hexagon`, `cylinder`, `note`, `text`)
show a title and a subtitle.

The title of a card is one line and is cut. Put a short key there and the long name in `text`. In a shape
a title with no subtitle takes two lines when the shape is high enough.

`follow` names another node. When the user moves that node, this one moves too, and so does what follows
it. When both were in one group, both go to the new group. Moved alone, a follower moves alone. A place
that the script sets with `node()` moves no other node.

`node()` merges: a call with the same id changes only the fields you give. Pass `null` for `group` and
`surface` to clear them. Skip nodes that did not change when a board has more than a few hundred.

## Groups

| `layout` | Is |
|---|---|
| `free` | A fence that grows round its nodes. You place the nodes |
| `column`, `row`, `grid` | Places its nodes in the order of the document. `column` is the lane of a board |

`accepts` lets the user drop a node into the group. `solid` gives it a filled ground. In a narrow group
the subtitle gives its width to the title and to the badges.

`remove()` of a node also removes its edges. If you keep a cache of what you drew, forget those edges
too, or they do not come back with the node.

## Edges

An edge joins two ids. `route` is `curve`, `straight` or `elbow`. Edges do not go round other nodes, so
leave a corridor or choose `fromSide` and `toSide`. A label moves along its line to a place clear of the
nodes and of the other labels, so leave about 60 px of free line somewhere on it.
`animated` shows flow. Use it for the few edges that carry it.

## What the user does

| Event | When | What to do |
|---|---|---|
| `move` | On drop, one event for the whole drag | `e.nodes` lists each node that moved, with `from`. `e.groups` lists the groups. The document has the new places. Save them, or call `node()` to put a node back |
| `select` | The selection changed | Update the inspector. Compare first, so that views do not echo |
| `connect` | A line was drawn between two ports (`connect: true`) | No edge appears by itself. Check the rule, then call `edge()` |
| `resize` | A `resizable` node got a new size | Save `w` and `h` |
| `delete` | Delete was pressed | Nothing is removed by itself. Remove it from your model, then `remove()` |
| `open` | Double click | Edit, or go into the thing |
| `ground` | A click on the empty board | Clear the selection, or place the armed tool |
| `view` | The user panned or zoomed, or the board has a new size (`resized`) | Fit again, or load more. Your own `fit()` and `view()` do not send it |
| `key` | A key that neither the board nor a command takes | Escape for an armed tool, copy and paste |

## An editor

* Keep one document in a file with no `kubiq` import, and one function `draw()` that brings the board up
  to date with it. Never read your truth back from the canvas.
* Undo is a list of documents. Push before each change. One `move` event is one step: apply all of
  `e.nodes`, then push once.
* Give `mod+z` and `mod+shift+z` to commands. A command gets its key also while the board has the
  keyboard. A text field keeps its own editing keys.
* A palette is a second small canvas with `locked: true`, or a list of buttons. A click arms a shape, and
  the next `ground` event places it.
* To put a new shape in the middle of what the user sees, read `board.viewport`. It has `x`, `y`, `w` and
  `h` in board units, and `zoom`. `w` and `h` are 0 until the board is on the screen.
* Automatic layout is a library in `[libs]`. See the [diagram-editor](../recipes/diagram-editor.md) recipe.

## View and zoom

`fit()` shows everything, in the centre, at 100 % or less. `fit({ ids })` shows some items.
`fit({ align: "top" })` keeps the content at the top, and `"left"` and `"top-left"` do the same for the
left side. To keep a board in place when a panel opens or the window changes, fit again:

```ts check
import { ui } from "kubiq";

const board = ui.canvas("board");
board.on("view", (e) => { if (e.resized) board.fit({ align: "top" }); });
```

With `locked: true` the user cannot pan or zoom, and the last `fit` holds by itself when the size or the
content changes. The wheel then scrolls what is round the canvas. Clicks and drags of nodes still work.
Add `readonly: true` for a picture that only takes clicks.

Under 55 % a node that holds a surface becomes a plain card, and under 42 % a node is a coloured mark. The
options `surfaceFrom` and `detailFrom` change these limits. Lower ones show text that is hard to read, so
lay a board out to fit above 60 % at 1100x700 first.
