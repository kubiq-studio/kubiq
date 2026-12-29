# Check, test, run and debug

Do this loop after each panel.

1. Write the code.
2. `space_check {path}`. It reports each problem with file and line. Fix the errors, then read the warnings.
3. `space_test {path}`. It runs `tests/*.json` with no window: [testing.md](testing.md).
4. `space_run {path}`. It opens the space in the user's window, next to its source.
5. `space_screenshot {path}`. Look at the picture.
6. `space_state {path}` and `space_logs {path}` to read what it holds and what it wrote.
   `space_act {path, steps}` to use it.
7. `space_devtools {path}` when something is wrong or slow.
8. Fix, and save. A save reloads the running space by itself. `space_restart {path}` starts it again.

`space_validate {text}` checks the text of a `space.toml` before you write it. It reports each problem
with line, key and message, and what the consent card would ask.

## Check

`space_check {path}` answers `ok`, the numbers of errors and warnings, and `problems`, the errors first.

| Level | What |
|---|---|
| Error | The syntax of a script or of `space.toml`, a name declared twice, a `break` outside a loop, an import that leads nowhere, a name that the API does not have, a module that the script engine does not compile, an assignment to a constant or an import, a library with another hash, a test file with an unknown step |
| Warning | A name that is not declared, an import or a variable that nothing uses, code that never runs, a deprecated name, a syntax error in a script that no module imports |

* An error stops the space, a test or a publish. A warning does not.
* `space_check {path, file, text}` checks a text as if `file` had it, before you write it.
* A name that starts with `_` can stay unused. `declare const name: string;` declares a name that comes from
  elsewhere, and so does a `.d.ts` file in the space.
* The check does not check types.

`space_test` does the check first. With an error in it, no test runs, `ran` is `false`, and `check` has the
problems.

**A check and a test without errors do not mean that the screen is right.** Look at the picture.

## Run

`space_run` answers when the space is ready, when it stopped, or when it waits for the user on the
consent card. In the last case, tell the user what the card asks and why. A call to `space_run` for an
open space starts it again. `space_stop {path}` closes it, with its programs and its tab.

`space_restart {path}` starts a running space again from its files, also one that stopped. It answers the
status, the reason and the console lines since then. `not restarted` says that the new version does not load,
and that the version of before still runs. The saved state stays. To start with no state, call
`space_eval` with `state.clear()` first.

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

## Read the console

`space_logs {path}` gives the newest lines, the oldest of them first, and a `cursor`. Give the cursor as
`after` in the next call, and only the new lines come. `level` is the least level: `warn` gives warnings and
errors. `dropped` is the number of lines that are gone, because Kubiq keeps 500. `reason` says why the space
stopped. After a stop, the last console stays until the window closes.

## Run code

`space_eval {path, code}` runs code in the running space and gives its value or its error:

```json
{ "path": "board", "code": "state.get(\"cards\").length" }
```

* The code sees the names of the entry module. It is an expression or statements, and `await` works.
* It has 10 s for its value. A step that runs longer than `step_ms` is cut off, and three in a row stop the
  space.
* It is no click of the user. `ui.clipboard.write` throws, as in a timer.
* It works only in a space of your project. A space of the library can have permissions that the user gave
  to its own code, so Kubiq refuses there. The same holds for the step `eval` of `space_act`.

Use it to look at a value or to try one call. Write what must stay in the files.

## Look inside

`space_devtools {path, part}` gives what the developer tools of the window show. No tab of the user changes.

| `part` | What it gives |
|---|---|
| `summary` | The status, the last errors, the surfaces and the main numbers |
| `errors` | The reason of a stop, and the last error lines with their stacks |
| `messages` | The last messages between the interface and the script: `kind`, `subject`, `size`, `at` in milliseconds, and the start of the `body`. `cursor` and `after` work as in `space_logs`. Kubiq keeps 200 |
| `stats` | Memory, processor, the times of the steps, timers, programs, powers and pages: [metrics.md](metrics.md). The numbers of the pages come with the second call |
| `inspector` | The modules, the timers, the surfaces, the permissions and the keys of the state |

What the user selected, answered, copied, typed or did in a control has no body. What you send with
`space_act` has one.

## Look at the screen

`space_screenshot {path, view}` gives a picture of the running space. `view` is the id of a panel or of a
surface. Without it you get the whole space, and the text says which panels are behind another tab. Look
after `space_run`, after each change of how the space looks, and after real use.

The picture holds the space alone. There is none while a card, a dialog or a menu covers the window, or while
the user looks at another project. The error says what to ask of the user. The part of a page in a live
browser is blank, so ask the user to look at that. Kubiq on GPUI Fast gives no picture at all, thus none of a
space with an NSH view. Ask the user to look.

You see the theme and the window size that the user has. Ask the user to look in the other theme, and in a
narrow window. Then ask these questions:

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
* The developer tools of a running space are one panel of the bottom dock, with a tab for each. **Console** also
  runs code. **Checks** has the problems and the tests. **Inspector** shows the tree of a surface with its data.
  **Messages** lists what goes between the script and the interface. **Stats** shows
  processor, memory, the slowest handlers, calls and pages: [metrics.md](metrics.md).
* A reload keeps `state`, not plain variables. If something is lost after a save, it was not in `state`.

| You see | Look at |
|---|---|
| Nothing changes after a click | Did the handler call `refresh()`? Does the component have a stable `id`? |
| An input loses its text or its focus | The key or the `id` changes on each render |
| An empty panel | `space_state`: is the surface in the layout, and is its data there? |
| Data that is not what you expect | `space_eval`: read the value in the script |
| "Stopped" after some seconds | A step ran longer than `step_ms`. `space_devtools` with `stats` shows the longest step |
| Slow, with no error | `space_devtools` with `stats`: the first handler of the table, then [metrics.md](metrics.md). With `messages`: a large message each second means that you send everything and not the change |
| A page stays grey | A blocked address in `space_logs` |
| A call fails only for some users | The `message` of the error, then [permissions.md](permissions.md) and [scopes.md](scopes.md) |

## Outside Kubiq

With a checkout and no Kubiq, the program `spaces-cli` does the same work: `new`, `check`, `test`,
`run` (with `--steps`, `--kubiq`, `--allow-all`, `--stats`), `pack`, `verify`, `unpack`, and `keygen` with
`pack --key` to sign a package.
