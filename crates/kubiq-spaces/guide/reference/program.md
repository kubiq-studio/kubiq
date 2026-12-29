# The program

## How it runs

Each open space has its own JavaScript engine on its own thread. The entry module runs once. After
that the program only reacts: to a handler, a timer or the answer of a call. One reaction is a
**step**. All surface changes of a step go to the screen together at its end.

There is no `window`, `document`, `require`, `fetch` or `process`. There are `console`, timers,
`structuredClone`, `URL`, `TextEncoder`, `performance.now` and `crypto.randomUUID`.

## Two ways to change a panel

**Refresh** is the normal way. Keep data in variables, and let `render` build the whole tree. The SDK
compares the new tree with the last one and sends only the components that differ.

**Binding** is for controls. `bind("/filter")` joins a property to the data model of the surface. The
control writes there while the user types, and `onInput` tells you.

```tsx check
import { ui, layout, bind } from "kubiq";
import { Column, Toolbar, TextField, Select, Table } from "kubiq/a2ui";

interface Pod { key: string; name: string; state: string }
const pods: Pod[] = [{ key: "a", name: "web-1", state: "Running" }, { key: "b", name: "api-1", state: "Failed" }];

const list = ui.a2ui("list", { filter: "", state: "all" });

list.render(() => {
  const { filter, state } = list.model;
  const rows = pods.filter((p) => p.name.includes(filter) && (state === "all" || p.state === state));
  return (
    <Column>
      <Toolbar>
        <TextField value={bind("/filter")} placeholder="Filter by name" weight={1} />
        <Select value={bind("/state")} width={140} options={["all", "Running", "Failed"].map((v) => ({ label: v, value: v }))} />
      </Toolbar>
      <Table fill rowKey="key" rows={rows} empty="No pod matches."
        columns={[{ key: "name", title: "Name", kind: "mono" }, { key: "state", title: "State", kind: "status", width: 120, tones: { Running: "success", Failed: "danger" } }]} />
    </Column>
  );
});
list.onInput(() => list.refresh());
layout.set({ centre: list });
```

Use a binding for values that the user edits. Use plain variables for everything else. A long list
that changes each second can also sit in the model: `list.set("/rows", rows)` sends the
rows and leaves the components alone. Your render function still runs, so keep it cheap.

`batch(fn)` joins changes to several surfaces into one message. Use it in a tick that updates a
canvas, a panel and the status line.

## State that survives

`state` is a small JSON store (1 MiB) that survives a reload and a restart. Save what the user made,
not what you can compute. Read it with a fallback, and treat it as data from an older version of your
own program:

```ts check
import { state } from "kubiq";

interface Board { version: 1; cards: string[] }
const saved = state.get<Partial<Board>>("board", {});
const board: Board = saved.version === 1 && Array.isArray(saved.cards) ? (saved as Board) : { version: 1, cards: [] };
state.set("board", board);
```

`space.reloaded` is true after a reload. Module variables start again, so what must stay is in `state`.

## Timers and live data

```ts check
import { batch, commands, ui } from "kubiq";

let paused = false;
function tick(): void { batch(() => { /* step the model, then refresh the panels */ }); }

setInterval(() => { if (!paused) tick(); }, 1000);

function pauseCommand(): void {
  commands.add({
    id: "pause", title: paused ? "Resume" : "Pause", icon: paused ? "play" : "pause", pinned: true,
    run: () => { paused = !paused; pauseCommand(); ui.status([{ id: "live", text: paused ? "Paused" : "Live" }]); },
  });
}
pauseCommand();
```

Give every live space a pause. People need it to read a moving screen, and your tests need
it to get the same result twice.

Compute history once and add to it. A program that rebuilds 15 minutes of points on each tick is the
usual reason for a slow space. The Stats tab names the slowest handlers: [metrics.md](metrics.md).

## Layout

`layout.set` takes four regions: `left`, `centre`, `right`, `bottom`. A region is one surface, one
panel or a list of panels that become tabs. `size` is in pixels.

```tsx check
import { ui, layout } from "kubiq";
import { Text } from "kubiq/a2ui";

const nav = ui.a2ui("nav"), main = ui.a2ui("main"), detail = ui.a2ui("detail"), log = ui.a2ui("log");
for (const s of [nav, main, detail, log]) s.render(<Text text={s.id} />);

layout.set({
  left: { size: 220, panels: [{ id: "nav", title: "Explorer", icon: "list-tree", surface: nav, flush: true }] },
  centre: { panels: [{ id: "main", title: "Pods", icon: "box", surface: main, flush: true }] },
  right: { size: 300, panels: [{ id: "detail", title: "Details", icon: "panel-right", surface: detail }] },
  bottom: { size: 260, panels: [{ id: "log", title: "Logs", icon: "scroll-text", surface: log, flush: true }] },
});
layout.update("main", { badge: "14" });
```

`flush` removes the padding. Use it for a table, a tree, a log and a canvas. Leave it out for a form.
A left region of 200 to 240 and a right region of 280 to 320 leave room for the centre at 1100 px.

## A line of the shell

`proc` runs one program with its arguments. For a pipe or a redirect, the manifest holds a whole line. The
user sees it on the card. Needs `api = "0.5"`. It does not work on Windows.

```toml
[[permissions.shell]]
name = "log"
command = 'git log --oneline -n "$count" | head -n 50'
params = { count = "[0-9]{1,4}" }
# timeout_ms = 30000   stream = true   env = ["PROJECT_ID"]
```

```ts check
import { shell } from "kubiq";

export async function log(count: number): Promise<string> {
  const out = await shell.run("log", { count });
  if (out.code !== 0) throw new Error(out.stderr);
  return out.stdout;
}
```

* The line runs with `/bin/sh -c`. A parameter is a variable of that shell. Its value is never a part of the
  text of the line.
* A parameter name is in lower case. It does not end in `_proxy`, and it does not start with `npm_` or
  `pnpm_`. A row has 16 at most.
* The command uses each parameter of `params`.
* The command and the expressions hold no backtick. Write `$(…)` in a command, and `\x60` in an expression.
* Each value must match its whole expression. A missing or unknown parameter is an error.
* Write each parameter inside double quotes: `"$count"`. `space_check` warns when you do not, and for
  `eval`, `sh -c` and `$((`, which read a value as code.
* A value that starts with `-` can still be an option of the program. Put `--` before it, or make the
  expression refuse it.
* `shell.spawn` is `proc.spawn` for a line with `stream = true`. It counts in the limit of 8 programs.
* The environment, the folder and `env` are those of [`proc`](permissions.md#ask-for-the-least).

## Commands, status and messages

* `commands.add` puts an action in the menu of the space, which is behind its three dots. `pinned` puts it
  before the others. Give a command that the user needs often a `key`, or a button in a form. Adding the same
  id replaces it.
* `ui.status` sets the line at the bottom. Use it for counts and connection state.
* `ui.toast` confirms something that the user did. Do not use it for background events.
* `await ui.confirm({ title, text, ok, danger: true })` before anything that destroys.
* `await ui.prompt({ title, value })` for one short text. It gives `null` when the user cancels.

## Files of a large space

| File | Holds | Imports `kubiq` |
|---|---|---|
| `src/sim.ts` or `src/model.ts` | Data, rules, the undo stack, the simulation | No |
| `src/format.ts` | Numbers, ages and sizes as text | No |
| `src/app.ts` | The current selection and the hooks between views | Yes |
| `src/view/*.tsx` | One file for each panel | Yes |
| `src/main.tsx` | `layout.set`, commands, timers | Yes |

The files with no import are the ones you can reason about and test alone. Keep every rule there.

## Errors

A handler that throws does not stop the space. The error is in the console with the file and line of
your TypeScript. An error in the entry module does stop it. After a reload with a syntax error the last
good version keeps running, under a banner.

Every power returns a promise. Catch it where the user waits for the result, and draw the failure in
the same panel.
