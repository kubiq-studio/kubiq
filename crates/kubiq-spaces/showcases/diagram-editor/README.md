# Diagram Editor

The test of "can an editor be written as a space". A palette, a board, an inspector and a JSON
tab work on one document with undo.

## What it shows

- **Palette** (left): nine shapes drawn as real canvas nodes. Click one, then click the board.
  A double click puts it in the middle of the view.
  Three templates that are real diagrams: a checkout flowchart, a web platform with three frames,
  an order state machine.
- **Board**: move, resize, connect from the dots on a shape, select many, group in a frame, drag
  into and out of a frame. Ctrl+Z, Ctrl+Shift+Z, Ctrl+C, Ctrl+X, Ctrl+V, Ctrl+D, Ctrl+G, Delete.
- **Auto-layout** through dagre, with four directions. Frames stay whole.
- **Inspector** (right): label, shape, tone, fill, size, line route, stroke and arrow. With many
  shapes: align (six ways) and distribute (two ways).
- **JSON tab**: the document as text, "Save to file", and an import that checks the text and says
  what is wrong with it.
- **Undo and redo** for every change, with the name of the step in the status line. A drag of many
  shapes and a run of typing are one step each.
- **State survives a reload**: the document and the board options are in `state`.

## Files

| File | What it holds | Imports `kubiq` |
|---|---|---|
| `src/model.ts` | the document, every edit as a pure function, `serialise` and `parse` | no |
| `src/history.ts` | the undo stack, with runs that join | no |
| `src/arrange.ts` | align, distribute, snap | no |
| `src/layout.ts` | dagre layout (imports `dagre` from `[libs]`) | no |
| `src/templates.ts` | the three diagrams | no |
| `src/app.ts` | the store and the actions | yes |
| `src/view/*` | board, palette, editor toolbar, inspector, JSON tab | yes |

## Tests

- `tests/shapes.json`: place a shape, delete one and undo.
- `tests/import.json`: import a diagram from JSON, open a template and undo.

## What the model lacked

- No drag from the palette to the board. The palette arms a tool instead.
- No text input on a shape. A double-click opens a prompt.
- A script cannot read the clipboard. Copy and paste of shapes work inside the space.
- A wide diagram becomes marks in a small window.
- A title in a shape has two lines at most.
- The history is not kept over a reload. Only the document is.
