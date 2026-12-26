# Check, test, run and debug

Do this loop after each panel.

1. Write the code.
2. `space_check {path}`. It reports problems with file and line, the modules and the sizes.
3. `space_test {path}`. It runs `tests/*.json` with no window: [testing.md](testing.md).
4. `space_run {path}`. It opens the space in the user's window, next to its source.
5. `space_state {path}` to read what the screen holds. `space_act {path, steps}` to use it.
6. Fix, and save. A save reloads the running space by itself.

`space_validate {text}` checks the text of a `space.toml` before you write it. It reports each problem
with line, key and message, and what the consent card would ask.

**A check and a test without errors do not mean that the screen is right.** Read the state, and ask the
user to look at the window.

## Run

`space_run` answers when the space is ready, when it stopped, or when it waits for the user on the
consent card. In the last case, tell the user what the card asks and why. A call to `space_run` for an
open space reloads it.

## Read and use the running space

`space_state {path, part}` gives what the space holds now. `part` is `surfaces`, `layout`, `console` or
`all`.

`space_act {path, steps}` sends steps to the running space. They have the grammar of a test:

```json
[
  { "click": "Add card" },
  { "fill": { "text": "Title", "value": "Write the notes" } },
  { "command": "save" },
  { "wait": 300 },
  { "expect": { "text": "Write the notes" } }
]
```

This acts on the real space, with real permissions and real data. Do not send steps that delete or change
something that the user did not ask you to change.

## Look at the screen

There is no tool that takes a picture. Ask the user to look, or to send a screenshot. Ask for dark and
light, a wide and a narrow window, at the start and after real use. Then ask these questions:

1. Can a person say in two seconds what this screen is for?
2. Is any text cut, any panel empty with no reason, any number without a unit?
3. Is the most important thing the most visible one?
4. Is what is selected shown in every view?
5. Does the light theme look as finished as the dark one?

[design.md](design.md) has the rest of the list.

## Debug

* `console.log`, `.warn` and `.error` go to the console with the file and the line of your source. An error
  that nobody catches is written there and the space goes on. The user sees only that nothing happened.
  So catch it where you can say something useful.
* The developer tools of a running space are tabs of the bottom dock. **Console** also runs code. **Checks** has
  the problems and the tests. **Inspector** shows the tree of a surface with its data, and has two more tabs:
  **Messages** lists what goes between the script and the interface. **Stats** shows
  processor, memory, the slowest handlers, calls and pages: [metrics.md](metrics.md).
* A reload keeps `state`, not plain variables. If something is lost after a save, it was not in `state`.

| You see | Look at |
|---|---|
| Nothing changes after a click | Did the handler call `refresh()`? Does the component have a stable `id`? |
| An input loses its text or its focus | The key or the `id` changes on each render |
| An empty panel | `space_state`: is the surface in the layout, and is its data there? |
| "Stopped" after some seconds | A step ran longer than `step_ms`. Stats shows the longest step |
| Slow, with no error | Stats: the first handler of the table, then [metrics.md](metrics.md). Messages: a large message each second means that you send everything and not the change |
| A page stays grey | A blocked address in the console |
| A call fails only for some users | The `message` of the error, then [permissions.md](permissions.md) and [scopes.md](scopes.md) |

## Outside Kubiq

With a checkout and no Kubiq, the program `spaces-cli` does the same work: `new`, `check`, `test`,
`run` (with `--steps`, `--kubiq`, `--allow-all`, `--stats`), `pack`, `verify`, `unpack`, and `keygen` with
`pack --key` to sign a package.
