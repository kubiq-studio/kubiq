# Live or Picture

The same page two times. Left has `render: "live"`, right has `render: "picture"`. It shows:

- Motion with a frame counter, text fields, a rich text field, a scroll list, hover and a card to drag.
- The time from a click to its paint, and the round trip of a call to the script.
- A native table and a chart below, with the numbers of both pages.

## What to expect

- **macOS and Windows:** the left page runs in the window. It is smooth and the input method opens at the caret.
- **Linux:** both pages are pictures, so the numbers are close to equal.

The page counts the frames that it draws. It cannot count the frames that reach the screen. Compare
the motion by eye too. "Equal" means a difference of less than 20 %.

## Files

| File | What it holds |
|---|---|
| `web/` | The page. Both surfaces load the same one |
| `src/numbers.ts` | The measures and the comparison. No `kubiq` import |
| `src/main.tsx` | The panels, the calls and the table |

The permission `web:live` is for the left page.

## Tests

- `tests/starts.json`: the two pages, the table and the text beside it. The pages do not run in a test.

## Limits today

- Neither the page nor the script can ask if a surface runs live or as pictures.
