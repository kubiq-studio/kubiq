# Chart Lab

Three linked d3 charts in an HTML page, between two native panels. The data is an invented monorepo with 68 packages. The seed is fixed.

## What it shows

- A force graph of what uses what. Press a node to choose it with its neighbours, drag it, or zoom and move the view.
- A zoomable sunburst: area, package, module. Press an arc to go in, press the centre to go up.
- A scatter plot with a brush. A histogram on each axis and two of other measures show the chosen part of the whole.
- One selection for all three. It fills the native table at the right. A press on a row marks that package in the page.
- Native controls at the left: areas, link length, grouping, names, the measure of the arcs, the two axes, log scales. They are saved in `state`.
- The status line counts the selections that came and shows the time from a control to the drawn chart.

## Files

| File | Holds |
|---|---|
| `src/repo.ts` | The data. No `kubiq` import |
| `src/controls.tsx`, `src/selection.tsx` | The two native panels |
| `src/main.tsx` | The page, the bridge, the status |
| `web/lab.js` | Selection, colours and tip, shared by the charts |
| `web/graph.js`, `web/sunburst.js`, `web/scatter.js` | One chart each |
| `vendor/d3.mjs` | d3 7.9.2, ISC, `vendor/d3.LICENSE.txt` |

## The bridge

| Event | From | Data |
|---|---|---|
| `options` | script | every option, and the time it was sent |
| `ready` | page | nothing. Also after the page loads again. The script answers with `options`, `choose` and `focus` |
| `choose` | script | a selection to put back, as in `select` |
| `clear`, `focus` | script | nothing, a package id |
| `select` | page | ids, source, label. One for each frame at most |
| `drawn` | page | the time that came with `options` |

## Colours

Blue, green and amber are close to each other for some colour-blind readers, so each area also has a shape. The fourth area is grey. Histograms are grey, so that they do not read as an area.

## Tests

- `tests/controls.json`: the area controls filter the table of the selection. The page does not run in a test.

The space bundles the whole of d3 as one file, so that its parts share one `d3-selection`.
