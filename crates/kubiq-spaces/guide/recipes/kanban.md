# Kanban: a board with limits, swimlanes and undo

A sprint board with lanes, cards that people drag, an editor and undo. It copies the board of Jira or
Linear. Start from it when things move between named stages and people edit their facts.

Complete source: the example `kanban`, pages `examples/kanban/<file>` of `space_docs`

## Screen

```
+------------------------- centre -------------------------+-- right 300 --+
| filter  assignee  priority      Lanes|By epic  < >  New  | Card editor   |
|----------------------------------------------------------| or, with no   |
| Backlog | Ready 4/5 | In progress 5/4 | Review | Done    | selection,    |
|  cards  |  cards    |  cards, warning |        |         | sprint totals |
+------- one a2ui surface with a canvas inside ------------+---- a2ui -----+
| status: card count, lanes over the limit, what undo takes back           |
```

## Decisions

* **The board is data with no canvas in it.** One array of cards, and its order is the order in each
  lane. The canvas is redrawn from it. A move, an edit, a delete and undo are then one kind of change.
* **Undo keeps whole boards.** A board is small. Each entry has a label for the status line. A change
  that changes nothing returns the same object, so it makes no entry.
* **A lane is a `column` group.** The group places the cards and shows the drop mark. It is `locked`, so
  that nobody drags a lane, and it `accepts`.
* **A limit is a tone, a subtitle and a badge.** A group has no limit of its own. Count the whole board,
  not the filtered cards.
* **Swimlanes are a cell for each epic and lane.** A dashed `free` fence holds the five cells of an epic.
  A second row of lane groups is the header. No layout does rows and columns at once.
* **The filter sits above the canvas in one surface**, with `<Surface surface={canvas} />`. It stays with
  the board when panels change.

## Files

Write them in this order.

| File | Holds |
|---|---|
| `src/board.ts` | Cards, lanes and limits, `move`, `update`, `add`, `remove`, history, filter. No `kubiq` import |
| `src/data.ts` | The sample sprint, epics and people. No `kubiq` import |
| `src/canvas.ts` | `draw(board, visible, swim)`, the card node, the cell ids |
| `src/panel.tsx` | The editor and the sprint summary |
| `src/main.tsx` | Toolbar, canvas events, `apply()`, commands, layout |

## Build it

The first three blocks are a complete small board.

**1. The model.** `move` puts a card in a lane before another card.

```ts run=sprint-mini/src/board.ts
export interface Card { key: string; title: string; lane: string }
export interface History { present: Card[]; past: Card[][]; future: Card[][] }

export function move(cards: Card[], key: string, lane: string, before: string | null): Card[] {
  const card = cards.find((c) => c.key === key);
  if (!card) return cards;
  const rest = cards.filter((c) => c !== card);
  const at = before === null ? -1 : rest.findIndex((c) => c.key === before);
  rest.splice(at < 0 ? rest.length : at, 0, { ...card, lane });
  const order = (list: Card[]) => list.filter((c) => c.lane === lane).map((c) => c.key).join();
  return card.lane === lane && order(cards) === order(rest) ? cards : rest;
}

export const commit = (h: History, next: Card[]): History =>
  next === h.present ? h : { present: next, past: [...h.past, h.present].slice(-30), future: [] };
export const undo = (h: History): History => h.past.length
  ? { present: h.past.at(-1)!, past: h.past.slice(0, -1), future: [...h.future, h.present] } : h;
export const redo = (h: History): History => h.future.length
  ? { present: h.future.at(-1)!, past: [...h.past, h.present], future: h.future.slice(0, -1) } : h;
```

**2. Draw, drop and undo.** When a drop arrives, the canvas document already has the new order. The next
node in the same group is the card to insert before. One drag is one event, also with many cards, so it
is one step of the history. A drop outside a lane has no group: draw again, and the card goes back.

```tsx run=sprint-mini/src/main.tsx
import { ui, layout, state, commands } from "kubiq";
import * as model from "./board";

const lanes = [{ id: "ready", title: "Ready", limit: 5 }, { id: "doing", title: "In progress", limit: 2 }];
let history = state.get<model.History>("history", { past: [], future: [], present: [
  { key: "A-1", title: "Sign the archive", lane: "ready" },
  { key: "A-2", title: "Retry a payment", lane: "doing" },
] });
const board = ui.canvas("board", { controls: true });

function draw(): void {
  lanes.forEach((lane, i) => {
    const mine = history.present.filter((c) => c.lane === lane.id);
    const over = mine.length > lane.limit;
    board.group({
      id: lane.id, title: lane.title, x: i * 220, y: 0, w: 204, h: 500, layout: "column", solid: true,
      pad: 8, gap: 8, locked: true, accepts: true, tone: over ? "warning" : "muted",
      subtitle: over ? `over the limit of ${lane.limit}` : `limit ${lane.limit}`,
      badges: [{ text: `${mine.length} / ${lane.limit}`, tone: over ? "warning" : "muted" }],
    });
    for (const c of mine) board.node({ id: c.key, group: lane.id, w: 188, h: 80, title: c.key, text: c.title });
  });
  board.order(history.present.map((c) => c.key));
}

function apply(next: model.History): void {
  history = next;
  state.set("history", history);
  draw();
}

board.on("move", (e) => {
  let cards = history.present;
  // From the last card to the first, so that the card to insert before is in its place already.
  for (const m of [...e.nodes].reverse()) {
    if (!m.group) continue;
    const mates = board.nodes.filter((n) => n.group === m.group).map((n) => n.id);
    cards = model.move(cards, m.id, m.group, mates[mates.indexOf(m.id) + 1] ?? null);
  }
  apply(model.commit(history, cards));
});
board.on("view", (e) => { if (e.resized) board.fit({ align: "top" }); });
const undo = () => apply(model.undo(history)), redo = () => apply(model.redo(history));
commands.add({ id: "undo", title: "Undo", icon: "undo-2", key: "mod+z", run: undo });
commands.add({ id: "redo", title: "Redo", icon: "redo-2", key: "mod+shift+z", run: redo });

layout.set({ centre: board });
draw();
board.fit({ align: "top" });
```

```toml run=sprint-mini/space.toml
manifest = 1
[space]
id = "example.sprint-mini"
name = "Sprint board"
version = "0.1.0"
api = "0.4"
entry = "src/main.tsx"
```

**3. A card node.** The title line is short: put the key there and the card title in `text`. The icon and
`tone` show the priority, badges hold the epic, the person and `3/5`, and `progress` is the bar. In a
filter, draw only the cards that pass and remove the rest. See [canvas.md](../reference/canvas.md).

**4. Swimlanes.** The fence grows round its cells. The cell id carries both answers of a drop, so one
`move` handler changes the lane and the epic.

```ts check
import { ui } from "kubiq";

const board = ui.canvas("board");
export const cellId = (lane: string, epic: string) => `cell:${epic}:${lane}`;

export function row(epic: string, y: number, rows: number, lanes: string[]): void {
  board.group({ id: `epic:${epic}`, title: epic, pad: 0, locked: true, accepts: false });
  lanes.forEach((lane, i) => board.group({
    id: cellId(lane, epic), group: `epic:${epic}`, x: i * 214, y, w: 204, h: rows * 112 + 16,
    layout: "column", solid: true, pad: 8, gap: 8, locked: true, accepts: true,
  }));
}
```

**5. The editor and the other changes.** The right panel is an A2UI form, filled when the selection or
the board changes and read on Save: see Forms in [a2ui.md](../reference/a2ui.md). Give each field a `key`
with the card key, so that one card does not reuse the field of another. New card asks for the title with
`ui.prompt`. The canvas `delete` event removes nothing by itself: remove the card from the model. Both go
through `commit`, so undo covers them. Show totals when nothing is selected.

**6. Keep it.** `state` holds the history and the view. Do not save the filter: a board that opens with
hidden cards looks broken. After a reload, seed only when nothing is saved.

## Traps

* **Undo keys belong to the commands.** They also work while the board has the keyboard. Do not handle
  them again in the `key` event.
* **A drop that changes nothing must still draw.** Outside a lane the card stays where the hand left it.
* **Undo must fix the selection.** The selected card can be gone. Clear it, or fill the form again.
* **The history grows in `state`.** `state` holds 1 MiB. Thirty copies of 200 cards do not fit. Keep
  fewer copies, or save only the board.
* **An empty undo is a disabled button** with a `disabledReason`, not a button that does nothing.
* **A lane that grows can end below the edge.** Fit again when that matters, but not after each drop, or
  the board moves under the hand.
* **`chart-1` and `chart-2` are close.** Check epic badges in both themes.

## Check it

Use steps with places, such as `{"drag":[{"node":"ATL-101"},{"node":"ATL-112"}]}` and
`{"click":{"text":"Save changes"}}` ([verify.md](../reference/verify.md)). Look in both themes and sizes.

1. Hold a card over another lane: the drop mark is between two cards. Drop it: the counts change, and a
   lane over its limit turns to the warning tone.
2. Move a card inside a lane. Undo twice. Both cards are back.
3. Edit a title, save, reload. The title and the history stay.
4. Type in the filter. Lane badges keep the totals, and the status line says how many cards show.
5. Switch to swimlanes and drag a card to another lane of its epic.
6. At 1100x700 the Save and Delete buttons of the editor are in view.

## Change the subject

* **CRM pipeline.** Lanes are deal stages, a card is a deal. Put the sum of values in the lane subtitle
  and drop the limits. Swimlanes by owner.
* **Incident board.** Lanes are Open, Triage, Mitigated, Closed, and the tone is the severity. Incidents
  arrive on a timer. Keep them out of the undo history: save only what the person changed, such as a lane
  for each incident id, or an undo removes a new incident.
