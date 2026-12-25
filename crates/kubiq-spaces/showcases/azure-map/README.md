# Azure Map

A resource map of one simulated Azure subscription. It is the test of composition: a tree, a
canvas and an inspector that show one choice, and three other surfaces that live on the canvas.

## What it shows

- **Tree** (left): subscription, resource group, resource. A health tone on each resource, a count
  of problems on each group, and a filter for what needs attention.
- **Map** (centre): each resource group is a fence, each resource is a card with a type icon, a
  health dot, its SKU and its live load. Traffic runs on animated lines. The width and the label of
  a line follow the requests a second. A line to a failed resource is red.
- **Three boxes on the map**, each a surface of its own inside a node:
  - an A2UI **cost form**: scope, budget and reserved capacity change the forecast at once,
  - an A2UI **metrics chart** that follows the selection and moves each second,
  - an **HTML page** (`web/`) that draws the request flow as a Sankey picture in SVG.
- **Inspector** (right): the chosen resource with live figures, Restart and Stop, properties and
  connections. A group, a line and the subscription each have a view.
- **One selection.** A click on a card, a tree row, a band of the page or a table row of the
  inspector selects the same resource in all of them.
- **Fixed seed.** `[settings] seed` starts the generator. The script of incidents is part of the
  simulation: SQL runs hot, the API slows down behind it, the function app fails. A restart cures
  the incident of the cycle.

## Files

| File | What it holds | Imports `kubiq` |
|---|---|---|
| `src/sim.ts` | the estate, the tick, incidents, cost, the flow picture | no |
| `src/format.ts` | numbers as text | no |
| `src/app.ts` | the estate, the selection, the hooks between views | yes |
| `src/view/board.ts` | the canvas: fences, cards, lines, the three boxes | yes |
| `src/view/boxes.tsx` | the cost form and the chart | yes |
| `src/view/flow.ts`, `web/*` | the HTML box and its page | yes / page |
| `src/view/tree.tsx`, `src/view/inspector.tsx` | the side panels | yes |

## Tests

- `tests/selection.json`: one selection moves the map, the tree and the inspector.
- `tests/cost.json`: the cost form changes the forecast against the budget.
- `tests/restart.json`: restart a resource from the inspector.

## What the model lacked

- A surface inside a node does not scale as one picture. Its text follows the zoom and its
  layout does not. Under 55 % zoom it is replaced by a plain card, so the map is laid out by hand to
  stay over 55 % at 1100x700.
- The title row of a box selects its node. The `select` handler must tell boxes from resources.
- A canvas has no layout for nodes inside a `free` group. All places are numbers in the script.
