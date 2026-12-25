# Sprint board

A kanban board for one sprint. It shows:

- Five lanes with counts and limits. A lane over its limit shows a warning.
- Cards with a key, a title, the priority, the epic, the assignee and the subtask progress.
- Drag between lanes and inside a lane. Undo and redo (`mod+z`, `mod+shift+z`).
- A new card, delete, and an editor in the right panel.
- A filter by text, assignee and priority. A switch to swimlanes by epic.
- A board that stays after a reload, through `state`.

## Files

| File | What it holds |
|---|---|
| `src/board.ts` | The board model and its history. No `kubiq` import |
| `src/data.ts` | The sample sprint |
| `src/canvas.ts` | The board as canvas groups and nodes |
| `src/panel.tsx` | The right panel |
| `src/main.tsx` | The toolbar, events and commands |

## Tests

- `tests/edit.json`: edit a card and undo.
- `tests/move-and-filter.json`: move a card to another lane and filter the board.
- `tests/delete.json`: delete a card and bring it back.

## Limits today

- A card is one title line, one subtitle, wrapped text, badges and one bar. The key goes in the
  title and the card title goes in the text.
- A lane has no limit and no warning fill. The space sets a tone, a subtitle and a badge.
- Swimlanes have no layout. The space draws header groups and one cell group for each epic and lane.
