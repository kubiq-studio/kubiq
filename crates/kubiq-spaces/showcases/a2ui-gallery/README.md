# A2UI Gallery

Every A2UI component, live, in six groups. It shows:

- A tree of groups and examples on the left. A press on an example shows it alone.
- Examples that work. Each control writes to the model of its surface.
- The model as JSON and the last events on the right.
- The JSX of each example, from the button in its title. The text is cut from the source file, so it is always the real one.
- A count in the status line. It becomes a warning when a component has no example.

## Files

| File | What it holds |
|---|---|
| `src/groups/*.tsx` | The examples, one file for each group. Add an example here |
| `src/example.ts` | The type of an example and of a group |
| `src/source.ts` | Cuts the JSX of an example out of its file |
| `src/main.tsx` | The tree, the panels and the commands |

`source.ts` reads the text between `render: () => (` and the line `      ),`. Keep that shape.

## Tests

- `tests/groups.json`: each component has an example, and groups open.
- `tests/source.json`: an example shows its source, and a button fires a toast.

## Limits today

- `Code` does not wrap, so long JSX lines are cut at the edge.
- `Modal` shows its content under the trigger and not over the window.
- `Image` never loads a picture. It draws the description.
- `Split` and `Grid` stack in a narrow place. The types do not say so.
