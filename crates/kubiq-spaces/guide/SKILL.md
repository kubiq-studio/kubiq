---
name: kubiq-spaces
description: How to build a space, a TypeScript program that draws its own interface inside Kubiq with native controls (A2UI), a canvas, HTML pages and NSH views in TSX. Use when asked to create, change, debug or package a space or plugin - an explorer, a dashboard, a board, a diagram editor, a chart page, a front end for a command-line tool.
---

# Build a space

A **space** is a folder with a manifest (`space.toml`) and a TypeScript program. The program describes
interface as data, and Kubiq draws it. The program has no DOM, no Node and no file, network or
process access of its own. Each of those is a call that the user permits.

This guide is for an agent that writes spaces. Read this page, then only the pages your task needs.
`space_docs {}` lists the pages. `space_docs {page}` gives one, for example `reference/verify.md`,
`kubiq.d.ts`, `space.schema.json` or `examples/<name>/space.toml`.

## The loop

1. `space_list {}` to see what exists. `space_new {name, template}` makes a space. The template is `a2ui`,
   `canvas` or `html`. It goes into `spaces/` of the project. When the project has a `space.toml` of its
   own, the project is the space: its path is `.`, and you make no other.
2. Write the code.
3. `space_check {path}`: every error with file and line, and warnings about the logic. Fix each error.
4. `space_test {path}`: the tests in `tests/`, with no window.
5. `space_run {path}`: the space opens in the user's window.
6. `space_screenshot {path}`: look at it. Give `view` for one panel. Look again after each change of how
   it looks.
7. `space_state {path}` and `space_logs {path}` read it. `space_act {path, steps}` and
   `space_eval {path, code}` use it.
8. `space_devtools {path}` when something is wrong or slow: the errors, the messages and the numbers.
9. Fix. A save reloads the running space by itself. `space_restart {path}` starts it again and says how it
   went. `space_stop {path}` ends it.

## A complete space

`space.toml`:

```toml run=counter/space.toml
manifest = 1

[space]
id = "example.counter"
name = "Counter"
version = "0.1.0"
api = "0.4"
entry = "src/main.tsx"
description = "Counts, and remembers the count."
icon = "hash"
```

`src/main.tsx`:

```tsx run=counter/src/main.tsx
import { ui, layout, state } from "kubiq";
import { Column, Row, Text, Button } from "kubiq/a2ui";

let count = state.get("count", 0);
const panel = ui.a2ui("counter");

function change(by: number): void {
  count += by;
  state.set("count", count);
  panel.refresh();
}

panel.render(() => (
  <Column>
    <Text variant="h2" text={`Count: ${count}`} />
    <Row>
      <Button label="Add one" variant="primary" icon="plus" onClick={() => change(1)} />
      <Button label="Reset" onClick={() => change(-count)} />
    </Row>
  </Column>
));

layout.set({ centre: panel });
```

The pattern is the same at every size: plain variables hold the truth, `render` turns them into a
tree, a handler changes the variables and calls `refresh()`. Only what changed goes to the screen.

## Choose the surface

Take the first row that fits. A space can mix them.

| The user needs | Surface | Recipe |
|---|---|---|
| Lists, tables, trees, forms, logs, details, standard charts | `ui.a2ui` | [k8s-explorer](recipes/k8s-explorer.md), [observability](recipes/observability.md), [docker-live](recipes/docker-live.md) |
| Things with a place that people move or connect: boards, graphs, maps, editors | `ui.canvas` | [kanban](recipes/kanban.md), [agent-teams](recipes/agent-teams.md), [diagram-editor](recipes/diagram-editor.md) |
| A picture that neither can draw: a force graph, a sunburst, a page from a library | `ui.html` | [chart-lab](recipes/chart-lab.md) |
| A 3D scene, a shader, thousands of moving marks | `ui.html` with `[web] webgl = true` | [html.md](reference/html.md#webgl) |
| A custom layout or control in native elements, on GPUI Fast only | `ui.nsh` | [nsh-queue](recipes/nsh-queue.md) |
| A form, a chart or a page inside a box of a board | canvas node with `surface` | [azure-map](recipes/azure-map.md) |

A2UI is native, fast and follows the theme by itself, so it is the default. An HTML page costs a
browser and a bridge. Use one for the single view that needs it, and keep its controls in A2UI.
An NSH view needs `api = "0.7"` (`"0.8"` for `kubiq/nsh/kit`, the controls with the look of Kubiq), `requires = ["gpui-fast"]` and `[ui] nsh = true`: [nsh.md](reference/nsh.md).
Kubiq on the stock GPUI does not load such a space. A space that must run on each build of Kubiq has no NSH view.

## Work in this order

1. **Say what the screen is for** in one sentence, and which tool people already know that does it.
   Copy the structure of that tool: what is left, centre, right and bottom.
2. **Start from a recipe.** Its page explains the decisions. Its complete source is the example of the
   same name: `space_docs` page `examples/<name>/<file>`.
3. **Write the model first**, in files with no `kubiq` import. Sample data comes from a fixed seed.
4. **Put the frame up** with `layout.set` and real panel titles, then fill one panel at a time.
5. **Run the loop after each panel**, not at the end: [verify.md](reference/verify.md), [testing.md](reference/testing.md).
6. **Ask the user to look** in dark and light, in a wide and a narrow window, before and after real
   clicks. A check does not find a cut label, an empty panel or a wrong colour.
7. **Ask for permissions last**, and for the least that works: [permissions.md](reference/permissions.md).
8. **Tell the user that it is ready to publish.** Pack it with `space_pack {path}` only when the user asks for
   a package: [package.md](reference/package.md).

## Rules

* Import only from `"kubiq"`, `"kubiq/a2ui"`, your own files and names in `[libs]`. There is no npm
  resolution at run time. The view of an NSH surface has [its own imports](reference/nsh.md#imports-of-a-view).
* Colour is a **tone** (`success`, `warning`, `danger`, ...), never a hex value. A page uses the CSS
  variables of the theme.
* Text on a component goes in a property: `<Text text="Pods" />`.
* A surface id, a node id and a row key are stable names from your data. An index is not a name.
* Never block. A step that runs longer than `limits.step_ms` is stopped. Split long work with a timer.
* Say what happened when a power is missing or refused. An empty panel is a bug.
* A call can open a dialog of Kubiq, and a run or a write does so each time. Make such a call from an action
  of the user, and catch `denied`.
* If a type and this guide disagree, `kubiq.d.ts` and `a2ui.d.ts` are right.

## Pages

| Page | Read it for |
|---|---|
| [program.md](reference/program.md) | State, events, refresh and binding, timers, layout, shell lines, commands, files of a large space |
| [a2ui.md](reference/a2ui.md) | Which component for which job, tables, trees, charts, forms |
| [canvas.md](reference/canvas.md) | Nodes, groups as lanes and fences, edges, drag, undo |
| [html.md](reference/html.md) | A page, its limits, the bridge, the theme, libraries in a page |
| [nsh.md](reference/nsh.md) | A view in TSX: the bridge, its limits, the NSH elements, style, lists |
| [compose.md](reference/compose.md) | Surfaces inside surfaces, one selection across all of them |
| [permissions.md](reference/permissions.md) | Files, network, processes, connections, secrets, sign-in, consent, what the safe mode blocks |
| [scopes.md](reference/scopes.md) | What the user can turn off in the settings, and how a space degrades |
| [kubiq.md](reference/kubiq.md) | The projects, tasks, agents and tools of Kubiq itself, functions and events for agents, files in the editor |
| [package.md](reference/package.md) | The manifest, libraries, pack and verify |
| [versions.md](reference/versions.md) | The `api` key, what a refusal means, deprecated names, moving to a new version |
| [verify.md](reference/verify.md) | Check, test, run, read and use the running space, debug |
| [testing.md](reference/testing.md) | The test files: steps and expectations |
| [metrics.md](reference/metrics.md) | Processor, memory, event loop: how to read the numbers and find a slow handler |
| [design.md](reference/design.md) | How to make the screen look finished |
| [limits.md](reference/limits.md) | What the platform cannot do today, and what to do instead |
